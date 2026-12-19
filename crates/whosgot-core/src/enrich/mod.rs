//! Enrichers: pure functions from raw facts and earlier results to model fields.
//! Order follows spec 9.1: merge, containers, project, framework, origin, exposure, activity,
//! staleness, category; then config visibility and never-stale rules on the whole snapshot.

pub mod activity;
pub mod category;
pub mod containers;
pub mod exposure;
pub mod framework;
pub mod merge;
pub mod origin;
pub mod project;
pub mod staleness;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::filter;
use crate::ledger::Ledger;
use crate::model::{
    Container, Process, Project, ProjectSource, Protocol, Restricted, Snapshot, Verdict,
};
use crate::probe::Clock;
use crate::raw::RawSnapshot;
use crate::rules::{Rules, norm};

#[derive(Debug, Default)]
pub struct Caches {
    pub project: project::ProjectCache,
    pub cpu: activity::CpuSamples,
}

pub struct EnrichContext<'a> {
    pub config: &'a Config,
    pub rules: &'a Rules,
    pub clock: &'a dyn Clock,
    pub caches: &'a mut Caches,
    pub ledger: &'a mut Ledger,
    pub home: Option<PathBuf>,
}

/// Stands in for the holder of an engine-only row, so image rules can run.
fn placeholder(c: &Container) -> Process {
    Process {
        key: crate::model::ProcKey {
            pid: 0,
            start_raw: 0,
        },
        started_at: c.started_at.unwrap_or(c.created_at),
        ppid: None,
        name: String::new(),
        title: None,
        exe: None,
        exe_deleted: false,
        cmdline: None,
        cwd: None,
        cwd_deleted: false,
        user: None,
        uid: None,
        pgid: None,
        sid: None,
        tty: None,
        env_markers: Vec::new(),
        marker_values: Vec::new(),
        cgroup: None,
        cpu_time: None,
        cpu_percent: None,
        rss_bytes: None,
        restricted: Restricted::default(),
    }
}

/// Compose working directory or Dev Container folder, when it exists on this host.
fn container_project(
    c: &Container,
    home: Option<&Path>,
    cache: &mut project::ProjectCache,
) -> Option<Project> {
    let dir = c
        .compose
        .as_ref()
        .and_then(|cp| cp.working_dir.clone())
        .or_else(|| {
            c.labels_subset
                .get("devcontainer.local_folder")
                .map(PathBuf::from)
        })
        .filter(|d| d.is_dir())?;
    let mut p = project::detect(&dir, home, cache)?;
    p.source = ProjectSource::ContainerLabel;
    Some(p)
}

pub fn run(raw: &RawSnapshot, ctx: &mut EnrichContext<'_>) -> Snapshot {
    let now = ctx.clock.now();
    let (mut listeners, mut processes) = merge::merge(raw);
    let (containers, mut diagnostics) = containers::map(&mut listeners, &processes, raw, ctx.rules);
    let interval = activity::sample_cpu(&mut processes, &mut ctx.caches.cpu, now);
    let by_pid: HashMap<u32, &Process> = processes.iter().map(|p| (p.key.pid, p)).collect();
    ctx.caches
        .project
        .set_extra_markers(&ctx.config.project_markers.add);
    ctx.caches.project.next_refresh();

    let mut projects: BTreeMap<String, Project> = BTreeMap::new();
    for l in &mut listeners {
        let proc = l.process.and_then(|k| by_pid.get(&k.pid).copied());
        let cont = l
            .container
            .as_ref()
            .and_then(|id| containers.iter().find(|c| &c.id == id));
        let home = ctx.home.as_deref();
        let by_rule = project::from_rules(
            &ctx.config.projects,
            l,
            proc,
            cont,
            home,
            &mut ctx.caches.project,
        );
        // A container row's holder is usually an engine proxy: its cwd says nothing.
        let found = match (by_rule, cont) {
            (Some(rule), _) => rule,
            (None, Some(c)) => container_project(c, ctx.home.as_deref(), &mut ctx.caches.project)
                .or_else(|| {
                    proc.filter(|p| !containers::engine_holder(p))
                        .and_then(|p| {
                            project::for_process(p, ctx.home.as_deref(), &mut ctx.caches.project)
                        })
                }),
            (None, None) => proc.and_then(|p| {
                project::for_process(p, ctx.home.as_deref(), &mut ctx.caches.project)
            }),
        };
        if let Some(p) = found {
            l.project = Some(p.id.clone());
            projects.entry(p.id.0.clone()).or_insert(p);
        }
        let project = projects.get(l.project.as_ref().map_or("", |id| id.0.as_str()));

        let stand_in = cont.map(placeholder);
        // Host-network containers have a real holder; engine proxies stand for the image.
        let own = proc.filter(|p| !containers::engine_holder(p));
        l.framework = match (cont, stand_in.as_ref()) {
            (Some(c), Some(s)) => {
                framework::detect(own.unwrap_or(s), project, Some(&c.image), ctx.rules)
            }
            _ => proc.and_then(|p| framework::detect(p, project, None, ctx.rules)),
        };
        l.framework = framework::check_forward(l.framework.take(), proc, l.port);
        l.url = framework::guess_url(
            l.port,
            l.protocol == Protocol::Tcp,
            l.framework.as_ref(),
            proc,
            ctx.rules,
        );
        let chain = ancestors(proc, &by_pid);
        if let Some(c) = cont {
            l.origin = origin::from_container(c, ctx.rules);
        } else if let Some(p) = proc {
            l.origin = origin::detect(&chain, p, p.cgroup.as_deref(), None, ctx.rules);
        }

        l.exposure = exposure::level(&l.binds, &raw.interfaces, raw.host.wsl.as_ref());
        l.exposure.warn =
            exposure::warn(&l.exposure, &l.binds, &raw.interfaces, &ctx.config.exposure);

        let (act, active_now) = activity::measure(
            l,
            &raw.connections,
            &processes,
            ctx.ledger,
            now,
            interval,
            ctx.config.stale.cpu_floor_percent,
        );
        l.activity = act;
        l.staleness =
            staleness::verdict(l, proc, project, cont, active_now, now, &ctx.config.stale);

        let chain = category::ChainRules {
            matchers: &ctx.rules.tool_internal,
            rules: ctx.rules,
            fw_category: l
                .framework
                .as_ref()
                .and_then(|f| ctx.rules.framework(&f.id))
                .and_then(|r| r.category),
            ancestors: chain,
            ephemeral_from: category::ephemeral_start(&raw.host.os),
        };
        (l.category, l.hidden_by_default, l.skip_in_bulk) = category::classify(l, proc, &chain);
    }
    drop(by_pid);
    diagnostics.extend(raw.diagnostics.iter().cloned());

    let mut snap = Snapshot {
        taken_at: raw.taken_at,
        host: raw.host.clone(),
        interfaces: raw.interfaces.clone(),
        listeners,
        processes,
        projects: projects.into_values().collect(),
        containers,
        diagnostics,
    };
    apply_config(&mut snap, ctx.config);
    snap
}

/// `[stale] never_stale`, then `[hide]` and `[show]` (show wins).
fn apply_config(snap: &mut Snapshot, cfg: &Config) {
    let queries = |qs: &[String]| -> Vec<filter::Query> {
        qs.iter().filter_map(|q| filter::parse(q).ok()).collect()
    };
    let (never, hide_q, show_q) = (
        queries(&cfg.stale.never_stale),
        queries(&cfg.hide.filters),
        queries(&cfg.show.filters),
    );
    let s: &Snapshot = snap;
    let hits = |l: &crate::model::Listener, v: &crate::config::Visibility, q: &[filter::Query]| {
        let name = l
            .process
            .and_then(|k| s.processes.iter().find(|p| p.key == k))
            .map(|p| norm(&p.name));
        v.ports.contains(&l.port)
            || v.categories.contains(&l.category)
            || name.is_some_and(|n| v.processes.iter().any(|p| norm(p) == n))
            || q.iter().any(|q| q.matches(l, s))
    };
    let changes: Vec<(bool, Option<bool>)> = s
        .listeners
        .iter()
        .map(|l| {
            let cap = never.iter().any(|q| q.matches(l, s));
            let vis = if hits(l, &cfg.show, &show_q) {
                Some(false)
            } else if hits(l, &cfg.hide, &hide_q) {
                Some(true)
            } else {
                None
            };
            (cap, vis)
        })
        .collect();
    for (l, (cap, vis)) in snap.listeners.iter_mut().zip(changes) {
        if cap && l.staleness.verdict == Verdict::Stale {
            l.staleness.verdict = Verdict::Idle;
        }
        if let Some(h) = vis {
            l.hidden_by_default = h;
        }
    }
}

/// Parent chain of `p`, nearest first, bounded so a ppid cycle cannot loop.
fn ancestors<'a>(p: Option<&'a Process>, by_pid: &HashMap<u32, &'a Process>) -> Vec<&'a Process> {
    let mut out = Vec::new();
    let mut cur = p;
    while let Some(ppid) = cur.and_then(|c| c.ppid) {
        if out.len() >= 64 {
            break;
        }
        let Some(parent) = by_pid.get(&ppid).copied() else {
            break;
        };
        out.push(parent);
        cur = Some(parent);
    }
    out
}
