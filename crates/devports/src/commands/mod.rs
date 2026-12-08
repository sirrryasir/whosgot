//! Shared command plumbing: context, config, engine, selection and sorting.

use std::collections::BTreeMap;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use devports_core::config::Config;
use devports_core::engine::{Caller, CallerKind, Depth, Engine};
use devports_core::filter::{self, Query};
use devports_core::model::{ExposureLevel, Listener, ListenerId, Protocol, Snapshot};
use devports_core::schema::sanitize;
use devports_core::schema::{DocOptions, ListenerDoc, RefusalDoc, SnapshotDoc, StopHintDoc};
use devports_core::stop::{StopOptions, UnitKind};

use crate::cli::{ColorWhen, FilterArgs, Global, ProtoArg, ShapeArgs, SortKey, StateArg};
use crate::error::{CliError, UNEXPECTED};
use crate::output::human::Style;

pub mod completions;
pub mod config;
pub mod ctrl;
pub mod doctor;
pub mod find_free;
pub mod free;
pub mod kill;
pub mod leases;
pub mod log;
pub mod ls;
pub mod man;
pub mod mcp;
pub mod open;
pub mod schema;
pub mod stale;
pub mod stop;
pub mod tui;
pub mod version;
pub mod wait;
pub mod who;

pub type Outcome = Result<i32, CliError>;

pub struct Ctx {
    pub g: Global,
    pub out_tty: bool,
    pub in_tty: bool,
    pub style: Style,
}

impl Ctx {
    pub fn new(g: Global) -> Self {
        let out_tty = std::io::stdout().is_terminal();
        let no_color = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
        let dumb = std::env::var("TERM").is_ok_and(|t| t == "dumb");
        let color = match g.color {
            ColorWhen::Always => true,
            ColorWhen::Never => false,
            ColorWhen::Auto => out_tty && !no_color && !dumb,
        };
        Self {
            style: Style {
                color,
                ascii: g.ascii,
            },
            in_tty: std::io::stdin().is_terminal(),
            out_tty,
            g,
        }
    }

    /// A note for the person at the keyboard; silent with `--quiet`.
    pub fn note(&self, msg: &str) {
        if !self.g.quiet {
            eprintln!("{msg}");
        }
    }

    pub fn verbose(&self, msg: &str) {
        if self.g.verbose > 0 {
            eprintln!("devports: {msg}");
        }
    }

    /// Stop commands need a config they can trust (spec 8): a broken file is an error.
    pub fn config_strict(&self) -> Result<Config, CliError> {
        Config::load(self.g.config.as_deref()).map_err(|e| {
            CliError::usage(e.to_string())
                .hint("Fix the file, or run `devports config check` to see where.")
        })
    }

    /// Read-only commands warn about a broken config and use the defaults.
    pub fn config_lenient(&self) -> Config {
        Config::load(self.g.config.as_deref()).unwrap_or_else(|e| {
            eprintln!("devports: warning: {e}; using defaults for this run.");
            Config::default()
        })
    }

    pub fn engine(&self, config: Config) -> Result<Engine, CliError> {
        crate::wire::build_engine(&self.g, config).map_err(CliError::unexpected)
    }

    pub fn doc_opts(&self, config: &Config) -> DocOptions {
        DocOptions {
            redact: !self.g.no_redact && config.general.redact,
            ..DocOptions::default()
        }
    }

    pub fn include_hidden(&self, config: &Config, sel: &Selection) -> bool {
        self.g.all || config.general.show_hidden || sel.names_hidden
    }
}

/// A snapshot and its documents, one per listener in the same order.
pub struct View {
    pub snap: Arc<Snapshot>,
    pub doc: SnapshotDoc,
}

impl View {
    pub fn listener_doc(&self, id: &ListenerId) -> Option<(&Listener, &ListenerDoc)> {
        let i = self.snap.listeners.iter().position(|l| &l.id == id)?;
        Some((&self.snap.listeners[i], &self.doc.listeners[i]))
    }
}

pub fn observe(engine: &mut Engine, depth: Depth) -> Result<Arc<Snapshot>, CliError> {
    engine
        .refresh(depth)
        .map(|(s, _)| s)
        .map_err(|e| CliError::new(UNEXPECTED, e.to_string()))
}

pub fn view(
    engine: &mut Engine,
    depth: Depth,
    opts: &DocOptions,
    with_hints: bool,
) -> Result<View, CliError> {
    let snap = observe(engine, depth)?;
    let mut opts = opts.clone();
    if with_hints {
        opts.stop = snap
            .listeners
            .iter()
            .map(|l| (l.id.clone(), stop_hint(engine, &snap, l)))
            .collect::<BTreeMap<_, _>>();
    }
    let doc = SnapshotDoc::from_snapshot(&snap, &opts);
    Ok(View { snap, doc })
}

/// `view` with the document options this run uses; config problems show under `-v`.
pub fn observe_view(
    ctx: &Ctx,
    engine: &mut Engine,
    depth: Depth,
    config: &Config,
    with_hints: bool,
) -> Result<View, CliError> {
    let v = view(engine, depth, &ctx.doc_opts(config), with_hints)?;
    if ctx.g.verbose > 0 {
        for d in &v.snap.diagnostics {
            ctx.verbose(&format!("{}: {}", d.code, d.message));
        }
    }
    Ok(v)
}

pub fn caller(snap: &Snapshot, force: bool) -> Caller {
    Caller {
        kind: CallerKind::Cli,
        elevated: snap.host.elevated,
        force,
    }
}

/// What a stop of this one listener would do right now (`listener.stop`).
pub fn stop_hint(engine: &Engine, snap: &Snapshot, l: &Listener) -> StopHintDoc {
    let opts = StopOptions {
        many: true,
        ..StopOptions::default()
    };
    let plan = engine.plan_stop(
        snap,
        std::slice::from_ref(&l.id),
        &opts,
        &caller(snap, false),
    );
    let Some(u) = plan.units.first() else {
        return StopHintDoc {
            allowed: false,
            method: "none".into(),
            pids: Vec::new(),
            container: None,
            needs_force: false,
            refusal: None,
        };
    };
    let method = match (u.kind, u.processes.len()) {
        (UnitKind::Container, _) => "container",
        (UnitKind::ProcessGroup, _) => "process-group",
        (UnitKind::ProcessChain, n) if n > 1 => "process-tree",
        (UnitKind::ProcessChain, _) => "process",
        (UnitKind::ServiceManaged, _) => "none",
    };
    let forced = caller(snap, true);
    StopHintDoc {
        allowed: u.refusal.is_none(),
        method: method.into(),
        pids: u.processes.iter().map(|k| k.pid).collect(),
        container: u.container.as_ref().and_then(|c| {
            snap.containers
                .iter()
                .find(|x| x.id == c.id)
                .map(|x| sanitize::text(&x.name))
        }),
        needs_force: u
            .refusal
            .as_ref()
            .is_some_and(|r| r.code.overridable_by(&forced, true)),
        refusal: u.refusal.as_ref().map(|r| RefusalDoc {
            code: r.code.as_str().into(),
            message: sanitize::text(&r.message),
        }),
    }
}

// ---------------------------------------------------------------- selection

/// The filter flags (spec 5.1), parsed once.
#[derive(Default)]
pub struct Selection {
    ports: Vec<(u16, u16)>,
    projects: Vec<String>,
    frameworks: Vec<String>,
    origins: Vec<String>,
    /// Rank and whether the match is exact.
    exposure: Vec<(u8, bool)>,
    protos: Vec<Protocol>,
    states: Vec<&'static str>,
    categories: Vec<String>,
    users: Vec<String>,
    containers: Vec<String>,
    pids: Vec<u32>,
    queries: Vec<Query>,
    cwd: Option<PathBuf>,
    /// Any selector was given.
    pub any: bool,
    /// The selection names rows the default view hides.
    pub names_hidden: bool,
}

fn rank(l: ExposureLevel) -> u8 {
    match l {
        ExposureLevel::Loopback => 0,
        ExposureLevel::Host => 1,
        ExposureLevel::Lan => 2,
        ExposureLevel::Vpn => 3,
        ExposureLevel::Public => 4,
    }
}

fn lower(v: &[String]) -> Vec<String> {
    v.iter().map(|s| s.to_lowercase()).collect()
}

impl Selection {
    pub fn parse(f: &FilterArgs, pids: &[u32]) -> Result<Self, CliError> {
        let mut s = Selection {
            projects: f.project.clone(),
            frameworks: lower(&f.framework),
            origins: lower(&f.origin),
            categories: lower(&f.category),
            users: lower(&f.user),
            containers: lower(&f.container),
            pids: pids.to_vec(),
            protos: f
                .proto
                .iter()
                .map(|p| match p {
                    ProtoArg::Tcp => Protocol::Tcp,
                    ProtoArg::Udp => Protocol::Udp,
                })
                .collect(),
            states: f
                .state
                .iter()
                .map(|x| match x {
                    StateArg::Active => "active",
                    StateArg::Idle => "idle",
                    StateArg::Stale => "stale",
                    StateArg::Unknown => "unknown",
                })
                .collect(),
            ..Selection::default()
        };
        for p in &f.port {
            let (a, b) = p.split_once('-').unwrap_or((p, p));
            match (a.trim().parse::<u16>(), b.trim().parse::<u16>()) {
                (Ok(a), Ok(b)) if a >= 1 && a <= b => s.ports.push((a, b)),
                _ => {
                    return Err(CliError::usage(format!(
                        "bad port or range {p:?}; use 3000 or 3000-3010"
                    )));
                }
            }
        }
        for e in &f.exposure {
            let (exact, name) = e
                .strip_prefix('=')
                .map_or((false, e.as_str()), |n| (true, n));
            let level = match name {
                "loopback" => ExposureLevel::Loopback,
                "host" => ExposureLevel::Host,
                "lan" => ExposureLevel::Lan,
                "vpn" => ExposureLevel::Vpn,
                "public" => ExposureLevel::Public,
                _ => {
                    return Err(CliError::usage(format!("unknown exposure level {e:?}"))
                        .hint("Levels: loopback, host, lan, vpn, public. Prefix = for an exact match."));
                }
            };
            s.exposure.push((rank(level), exact));
        }
        for (on, q) in [
            (f.orphaned, "is:orphaned"),
            (f.mine, "is:mine"),
            (f.restricted, "is:restricted"),
        ] {
            if on {
                s.queries
                    .push(filter::parse(q).map_err(CliError::unexpected)?);
            }
        }
        if let Some(q) = &f.filter {
            s.queries.push(filter::parse(q).map_err(|e| {
                CliError::usage(format!("{e} in --filter {q:?}"))
                    .hint("See the filter syntax in the TUI help (press ?).")
            })?);
        }
        s.names_hidden = s.queries.iter().any(Query::names_hidden)
            || s.categories
                .iter()
                .any(|c| c == "system" || c == "tool-internal");
        if s.projects.iter().any(|p| is_path(p)) {
            s.cwd = std::env::current_dir().ok();
        }
        s.any = !(s.ports.is_empty()
            && s.projects.is_empty()
            && s.frameworks.is_empty()
            && s.origins.is_empty()
            && s.exposure.is_empty()
            && s.protos.is_empty()
            && s.states.is_empty()
            && s.categories.is_empty()
            && s.users.is_empty()
            && s.containers.is_empty()
            && s.pids.is_empty()
            && s.queries.is_empty());
        Ok(s)
    }

    /// Restrict to these verdicts too (`stale` does this on top of the user's flags).
    pub fn require_states(&mut self, only: &[&'static str]) {
        if self.states.is_empty() {
            self.states = only.to_vec();
        } else {
            self.states.retain(|s| only.contains(s));
            if self.states.is_empty() {
                // Nothing can match both: an impossible state keeps the selection empty.
                self.states.push("none");
            }
        }
    }

    pub fn matches(&self, l: &Listener, d: &ListenerDoc, snap: &Snapshot) -> bool {
        let any_eq = |want: &[String], have: &[Option<&str>]| {
            want.is_empty()
                || have
                    .iter()
                    .flatten()
                    .any(|h| want.iter().any(|w| h.eq_ignore_ascii_case(w)))
        };
        (self.ports.is_empty() || self.ports.iter().any(|(a, b)| (*a..=*b).contains(&l.port)))
            && self.project_ok(l, d, snap)
            && any_eq(
                &self.frameworks,
                &[
                    d.framework.as_ref().map(|f| f.id.as_str()),
                    d.framework.as_ref().map(|f| f.name.as_str()),
                ],
            )
            && any_eq(
                &self.origins,
                &[
                    d.origin.id.as_deref(),
                    Some(d.origin.kind.as_str()),
                    d.origin.name.as_deref(),
                ],
            )
            && (self.exposure.is_empty()
                || self.exposure.iter().any(|(r, exact)| {
                    let have = rank(l.exposure.level);
                    if *exact { have == *r } else { have >= *r }
                }))
            && (self.protos.is_empty() || self.protos.contains(&l.protocol))
            && (self.states.is_empty() || self.states.contains(&d.staleness.verdict.as_str()))
            && any_eq(&self.categories, &[Some(d.category.as_str())])
            && self.user_ok(d)
            && (self.containers.is_empty()
                || d.container.as_ref().is_some_and(|c| {
                    self.containers
                        .iter()
                        .any(|w| c.name.eq_ignore_ascii_case(w) || c.id.starts_with(w.as_str()))
                }))
            && (self.pids.is_empty()
                || l.holders
                    .iter()
                    .chain(&l.process)
                    .any(|k| self.pids.contains(&k.pid)))
            && self.queries.iter().all(|q| q.matches(l, snap))
    }

    fn user_ok(&self, d: &ListenerDoc) -> bool {
        self.users.is_empty()
            || self.users.iter().any(|w| {
                let names = [
                    d.owner.as_ref().and_then(|o| o.user.as_deref()),
                    d.process.as_ref().and_then(|p| p.user.as_deref()),
                ];
                let uid = d.owner.as_ref().map(|o| o.uid.as_str());
                names.iter().flatten().any(|n| n.eq_ignore_ascii_case(w))
                    || uid == Some(w.as_str())
                    || (w == "root" && uid == Some("0"))
            })
    }

    fn project_ok(&self, l: &Listener, d: &ListenerDoc, snap: &Snapshot) -> bool {
        self.projects.is_empty()
            || self.projects.iter().any(|p| {
                if is_path(p) {
                    self.path_project(p, snap)
                        .is_some_and(|id| l.project.as_ref() == Some(id))
                } else {
                    d.project.as_ref().is_some_and(|pd| {
                        pd.name.eq_ignore_ascii_case(p) || pd.display_name.eq_ignore_ascii_case(p)
                    })
                }
            })
    }

    /// The deepest project whose root contains this path (`.` is the current directory).
    fn path_project<'a>(
        &self,
        p: &str,
        snap: &'a Snapshot,
    ) -> Option<&'a devports_core::model::ProjectId> {
        let cwd = self.cwd.clone()?;
        let abs = if p == "." { cwd } else { cwd.join(expand(p)) };
        let abs = abs.canonicalize().unwrap_or(abs);
        snap.projects
            .iter()
            .filter(|pr| {
                let root = pr.root.canonicalize().unwrap_or_else(|_| pr.root.clone());
                abs.starts_with(&root)
            })
            .max_by_key(|pr| pr.root.components().count())
            .map(|pr| &pr.id)
    }
}

fn is_path(p: &str) -> bool {
    p == "." || p.starts_with(['/', '~']) || p.starts_with("./") || p.starts_with("../")
}

fn expand(p: &str) -> PathBuf {
    match (p.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => Path::new(&home).join(rest),
        _ => PathBuf::from(p),
    }
}

/// Indices of the listeners to show, in sort order.
pub fn select(v: &View, sel: &Selection, include_hidden: bool, shape: &ShapeArgs) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..v.snap.listeners.len())
        .filter(|&i| {
            let l = &v.snap.listeners[i];
            (include_hidden || !l.hidden_by_default) && sel.matches(l, &v.doc.listeners[i], &v.snap)
        })
        .collect();
    sort(&mut idx, &v.doc.listeners, shape.sort, shape.reverse);
    idx
}

pub fn sort(idx: &mut [usize], docs: &[ListenerDoc], key: Option<SortKey>, reverse: bool) {
    let key = key.unwrap_or(SortKey::Port);
    idx.sort_by(|&a, &b| {
        let (x, y) = (&docs[a], &docs[b]);
        let by = match key {
            SortKey::Port => std::cmp::Ordering::Equal,
            SortKey::Pid => x
                .process
                .as_ref()
                .map(|p| p.pid)
                .cmp(&y.process.as_ref().map(|p| p.pid)),
            SortKey::Project => x
                .project
                .as_ref()
                .map(|p| p.display_name.to_lowercase())
                .cmp(&y.project.as_ref().map(|p| p.display_name.to_lowercase())),
            SortKey::App => crate::output::human::app(x)
                .to_lowercase()
                .cmp(&crate::output::human::app(y).to_lowercase()),
            SortKey::Origin => x
                .origin
                .id
                .as_deref()
                .unwrap_or(&x.origin.kind)
                .cmp(y.origin.id.as_deref().unwrap_or(&y.origin.kind)),
            SortKey::Up => x.uptime_secs.cmp(&y.uptime_secs),
            SortKey::State => x.staleness.verdict.cmp(&y.staleness.verdict),
            SortKey::Conn => x.activity.connections.cmp(&y.activity.connections),
            SortKey::Exposure => x.exposure.level.cmp(&y.exposure.level),
        };
        by.then(x.port.cmp(&y.port))
            .then(x.protocol.cmp(&y.protocol))
            .then(x.id.cmp(&y.id))
    });
    if reverse {
        idx.reverse();
    }
}
