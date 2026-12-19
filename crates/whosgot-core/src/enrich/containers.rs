//! Container mapping (spec 3.6, steps 2 to 4; step 1 is the container source's list call).
//! The engine API is the source of truth for published ports, not the socket table.

use std::collections::BTreeMap;

use crate::enrich::exposure::{bind_scope, overlaps};
use crate::enrich::merge::blank;
use crate::model::{Bind, Container, Listener, ListenerId, ListenerSource, Process};
use crate::raw::{DiagLevel, Diagnostic, RawContainer, RawSnapshot};
use crate::rules::{Rules, norm};

/// Processes that hold a published port on a container's behalf (spec 3.6 step 2).
const ENGINE_HOLDERS: &[&str] = &[
    "docker-proxy",
    "dockerd",
    "com.docker.backend",
    "vpnkit",
    "orbstack helper",
    "limactl",
    "rootlessport",
    "gvproxy",
    "wslrelay",
];

pub(crate) fn engine_holder(p: &Process) -> bool {
    let name = norm(&p.name);
    ENGINE_HOLDERS.contains(&name.as_str())
        // `ssh` port forwards owned by Lima or Colima.
        || (name == "ssh"
            && p.cmdline.iter().flatten().any(|a| {
                let a = a.to_ascii_lowercase();
                a.contains("lima") || a.contains("colima")
            }))
}

/// An `ssh` whose command line could not be read: it may be a Lima or Colima forward or the
/// user's own tunnel. Neither attached nor reported as a conflict.
fn undecided(p: &Process) -> bool {
    norm(&p.name) == "ssh" && p.cmdline.is_none()
}

/// Labels an origin rule keys on; compose data stands in when labels were not passed on.
fn labels_subset(c: &RawContainer, rules: &Rules) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = c
        .labels
        .iter()
        .filter(|(k, _)| {
            rules
                .origins
                .iter()
                .flat_map(|r| &r.label)
                .any(|p| k.starts_with(p.as_str()))
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    if let Some(cp) = &c.compose {
        out.entry("com.docker.compose.project".into())
            .or_insert_with(|| cp.project.clone());
        out.entry("com.docker.compose.service".into())
            .or_insert_with(|| cp.service.clone());
    }
    out
}

fn to_model(c: &RawContainer, rules: &Rules) -> Container {
    Container {
        id: c.id.clone(),
        engine: c.engine,
        endpoint: c.endpoint.clone(),
        name: c.name.clone(),
        image: c.image.clone(),
        state: c.state.clone(),
        created_at: c.created_at,
        started_at: c.started_at,
        compose: c.compose.clone(),
        ports: c.ports.clone(),
        labels_subset: labels_subset(c, rules),
        restart_policy: c.restart_policy.clone(),
    }
}

/// Attaches containers to OS listeners, synthesises engine-only listeners and reports
/// published ports held by an ordinary process. `None` containers: no engine reachable.
pub fn map(
    listeners: &mut Vec<Listener>,
    processes: &[Process],
    raw: &RawSnapshot,
    rules: &Rules,
) -> (Vec<Container>, Vec<Diagnostic>) {
    let Some(raw_containers) = raw.containers.as_deref() else {
        return (Vec::new(), Vec::new());
    };
    let proc_of = |l: &Listener| {
        l.process
            .and_then(|k| processes.iter().find(|p| p.key == k))
    };
    let mut diags = Vec::new();
    let mut synthesised: Vec<Listener> = Vec::new();

    for c in raw_containers {
        for pp in &c.ports {
            let hits: Vec<usize> = listeners
                .iter()
                .enumerate()
                .filter(|(_, l)| {
                    l.protocol == pp.protocol
                        && l.port == pp.host_port
                        && l.binds
                            .iter()
                            .any(|b| overlaps(pp.host_ip, b.address, b.v6_only))
                })
                .map(|(i, _)| i)
                .collect();
            if hits.is_empty() {
                // Step 3: published with no OS socket (userland proxy off, NAT only).
                let id = ListenerId::new(pp.protocol, pp.host_port, None, Some(&c.id.0));
                let bind = Bind {
                    address: pp.host_ip,
                    interface: None,
                    scope: bind_scope(pp.host_ip, &raw.interfaces),
                    v6_only: None,
                };
                match synthesised.iter_mut().find(|l| l.id == id) {
                    Some(l) if !l.binds.iter().any(|b| b.address == pp.host_ip) => {
                        l.binds.push(bind)
                    }
                    Some(_) => {}
                    None => {
                        let mut l = blank(id, pp.protocol, pp.host_port, ListenerSource::Engine);
                        l.binds.push(bind);
                        l.container = Some(c.id.clone());
                        synthesised.push(l);
                    }
                }
                continue;
            }
            for i in hits {
                let holder = proc_of(&listeners[i]);
                match holder {
                    Some(p) if undecided(p) => {}
                    Some(p) if !engine_holder(p) => diags.push(Diagnostic {
                        code: "port.conflict".into(),
                        level: DiagLevel::Warn,
                        message: format!(
                            "port {}/{} is published by container {} but held by {} (pid {})",
                            pp.host_port,
                            pp.protocol.as_str(),
                            c.name,
                            p.name,
                            p.key.pid
                        ),
                        hint: Some(
                            "Stop one of them or publish the container on another port.".into(),
                        ),
                    }),
                    _ => {
                        let l = &mut listeners[i];
                        if l.container.is_none() {
                            l.container = Some(c.id.clone());
                            l.source = ListenerSource::Both;
                            if l.process.is_none() {
                                l.id = ListenerId::new(l.protocol, l.port, None, Some(&c.id.0));
                            }
                        }
                    }
                }
            }
        }
    }

    // Step 4: host-network containers; the process is on the host, its cgroup names the
    // container.
    for l in listeners.iter_mut().filter(|l| l.container.is_none()) {
        let Some(cg) = l
            .process
            .and_then(|k| processes.iter().find(|p| p.key == k))
            .and_then(|p| p.cgroup.as_deref())
        else {
            continue;
        };
        if let Some(c) = raw_containers
            .iter()
            .find(|c| c.id.0.len() >= 12 && cg.contains(c.id.0.as_str()))
        {
            l.container = Some(c.id.clone());
            l.source = ListenerSource::Both;
        }
    }

    listeners.extend(synthesised);
    listeners.sort_by(|a, b| (a.protocol, a.port, &a.id).cmp(&(b.protocol, b.port, &b.id)));
    let containers = raw_containers.iter().map(|c| to_model(c, rules)).collect();
    (containers, diags)
}
