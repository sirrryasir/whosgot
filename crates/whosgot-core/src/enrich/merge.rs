//! Merge raw sockets into listeners (spec 3.3): one per (protocol, port, primary holder).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::SystemTime;

use crate::model::{
    Activity, Bind, Category, Exposure, ExposureLevel, Field, FirewallHint, Listener, ListenerId,
    ListenerSource, Origin, ProcKey, Process, Protocol, RestrictCause, Restricted, Staleness, Uid,
};
use crate::raw::{RawProcess, RawSnapshot, RawSocket};

use super::exposure::bind_scope;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Owner {
    Proc(ProcKey),
    /// No holder process is known. `vanished`: the OS named holders, but none of them was in
    /// the process list (they exited between the socket and process reads).
    Uid {
        uid: Option<u32>,
        vanished: bool,
    },
}

type Sock<'a> = (&'a RawSocket, Vec<ProcKey>);

pub fn merge(raw: &RawSnapshot) -> (Vec<Listener>, Vec<Process>) {
    let by_pid: HashMap<u32, &RawProcess> = raw.processes.iter().map(|p| (p.pid, p)).collect();

    let mut groups: BTreeMap<(Protocol, u16, Owner), Vec<Sock<'_>>> = BTreeMap::new();
    for s in &raw.sockets {
        let holders: Vec<ProcKey> = s
            .holders
            .iter()
            .filter_map(|pid| by_pid.get(pid).map(|p| p.key()))
            .collect();
        // Holder pids missing from the process list are dropped: they are gone.
        let owner = match primary(&holders, &by_pid) {
            Some(k) => Owner::Proc(k),
            None => Owner::Uid {
                uid: s.uid,
                vanished: !s.holders.is_empty(),
            },
        };
        groups
            .entry((s.protocol, s.local.port(), owner))
            .or_default()
            .push((s, holders));
    }

    let listeners = groups
        .into_iter()
        .map(|((proto, port, owner), socks)| build(raw, &by_pid, proto, port, &owner, &socks))
        .collect();
    let processes = raw
        .processes
        .iter()
        .map(|p| process(p, raw.taken_at))
        .collect();
    (listeners, processes)
}

/// The holder that is an ancestor of all others (prefork master), else the oldest.
/// Variables whose value an origin rule needs (spec 3.9). Every other value is dropped here.
const VALUE_ALLOWLIST: &[&str] = &["TERM_PROGRAM", "VSCODE_GIT_ASKPASS_NODE"];

fn primary(holders: &[ProcKey], by_pid: &HashMap<u32, &RawProcess>) -> Option<ProcKey> {
    let ancestor_of_all = holders.iter().find(|c| {
        holders
            .iter()
            .filter(|o| o.pid != c.pid)
            .all(|o| is_ancestor(c.pid, o.pid, by_pid))
    });
    ancestor_of_all.copied().or_else(|| {
        // An unknown start time sorts after every known one: it is not evidence of age.
        holders.iter().copied().min_by_key(|k| {
            let started = by_pid.get(&k.pid).and_then(|p| p.started_at);
            (started.is_none(), started, k.start_raw, k.pid)
        })
    })
}

fn is_ancestor(anc: u32, of: u32, by_pid: &HashMap<u32, &RawProcess>) -> bool {
    let mut cur = of;
    for _ in 0..64 {
        match by_pid.get(&cur).and_then(|p| p.ppid) {
            Some(pp) if pp == anc => return true,
            Some(pp) if pp != cur => cur = pp,
            _ => return false,
        }
    }
    false
}

fn build(
    raw: &RawSnapshot,
    by_pid: &HashMap<u32, &RawProcess>,
    proto: Protocol,
    port: u16,
    owner: &Owner,
    socks: &[Sock<'_>],
) -> Listener {
    let mut holders: Vec<ProcKey> = socks
        .iter()
        .flat_map(|(_, h)| h.iter().copied())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let primary = match owner {
        Owner::Proc(k) => Some(*k),
        Owner::Uid { .. } => None,
    };
    if let Some(p) = primary {
        holders.retain(|k| *k != p);
        holders.insert(0, p);
    }

    let mut binds: Vec<Bind> = Vec::new();
    for (s, _) in socks {
        let address = s.local.ip();
        if binds.iter().any(|b| b.address == address) {
            continue;
        }
        let interface = raw
            .interfaces
            .iter()
            .find(|i| i.addrs.contains(&address))
            .map(|i| i.name.clone());
        binds.push(Bind {
            address,
            interface,
            scope: bind_scope(address, &raw.interfaces),
            v6_only: s.v6_only,
        });
    }

    let proc_uid = primary.and_then(|k| by_pid.get(&k.pid)).and_then(|p| p.uid);
    let uid = socks.iter().find_map(|(s, _)| s.uid).or(proc_uid);
    let (id, restricted) = match owner {
        Owner::Proc(k) => (
            ListenerId::new(proto, port, Some(k), None),
            by_pid
                .get(&k.pid)
                .map(|p| p.restricted.clone())
                .unwrap_or_default(),
        ),
        Owner::Uid { uid: u, vanished } => (
            ListenerId::owner_unknown(proto, port, *u),
            Restricted {
                is_restricted: true,
                missing: vec![Field::Holders],
                cause: Some(if *vanished {
                    RestrictCause::Vanished
                } else if u.is_some() && *u != raw.host.uid {
                    RestrictCause::OtherUser
                } else {
                    RestrictCause::Unsupported
                }),
            },
        ),
    };

    Listener {
        binds,
        process: primary,
        holders,
        owner_uid: uid.map(|u| Uid(u.to_string())),
        restricted,
        ..blank(id, proto, port, ListenerSource::Os)
    }
}

/// A listener with nothing known beyond its identity; enrichers fill the rest.
pub(crate) fn blank(
    id: ListenerId,
    proto: Protocol,
    port: u16,
    source: ListenerSource,
) -> Listener {
    Listener {
        id,
        protocol: proto,
        port,
        binds: Vec::new(),
        source,
        process: None,
        holders: Vec::new(),
        owner_uid: None,
        restricted: Restricted::default(),
        container: None,
        project: None,
        framework: None,
        origin: Origin::unknown(),
        exposure: Exposure {
            level: ExposureLevel::Loopback,
            wildcard: false,
            reachable: Vec::new(),
            firewall: FirewallHint::Unknown,
            notes: Vec::new(),
            warn: false,
        },
        activity: Activity::default(),
        staleness: Staleness::unknown(),
        category: Category::Unknown,
        hidden_by_default: false,
        skip_in_bulk: false,
        url: None,
        service: None,
        lease: None,
    }
}

fn process(p: &RawProcess, taken_at: SystemTime) -> Process {
    Process {
        key: p.key(),
        // A refused start time falls back to the snapshot time.
        started_at: p.started_at.unwrap_or(taken_at),
        ppid: p.ppid,
        name: p.name.clone(),
        title: p.title.clone(),
        exe: p.exe.clone(),
        exe_deleted: p.exe_deleted,
        cmdline: p.cmdline.clone(),
        cwd: p.cwd.clone(),
        cwd_deleted: p.cwd_deleted,
        user: p.user.clone(),
        uid: p.uid.map(|u| Uid(u.to_string())),
        pgid: p.pgid,
        sid: p.sid,
        tty: p.tty.clone(),
        env_markers: p.env_markers.iter().map(|(n, _)| n.clone()).collect(),
        marker_values: p
            .env_markers
            .iter()
            .filter(|(n, _)| VALUE_ALLOWLIST.contains(&n.as_str()))
            .filter_map(|(n, v)| Some((n.clone(), v.clone()?)))
            .collect(),
        cgroup: p.cgroup.clone(),
        cpu_time: p.cpu_time,
        cpu_percent: None,
        rss_bytes: p.rss_bytes,
        restricted: p.restricted.clone(),
    }
}
