//! The engine (spec 9.3): owns the seams, config, caches and ledger, and turns observations
//! into snapshots and deltas, and plans and runs stops through `crate::stop`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use directories::BaseDirs;

use crate::config::Config;
pub use crate::config::McpScope;
use crate::enrich::{self, Caches, EnrichContext};
use crate::error::{PortError, ProbeError};
use crate::ledger::{self, Ledger};
use crate::model::{
    Lease, Listener, ListenerId, ProcKey, Protocol, Snapshot, SnapshotDelta, StaleReason,
};
use crate::ports::{self, FreePortRequest, FreePorts, Leases, MAX_LEASE};
use crate::probe::{Actuator, Clock, Probe, Want};
use crate::raw::{DiagLevel, Diagnostic, HostInfo, RawSnapshot};
use crate::stop::{self, StopEvent, StopOptions, StopPlan, StopReport};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    /// Tier A: sockets, connections, the process list, containers, interfaces.
    Fast,
    /// Tier A, then tier B details for every holder and its ancestors (two observations).
    Full,
}

/// Which surface is asking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallerKind {
    Tui,
    Cli,
    Mcp {
        session: Option<ProcKey>,
        scope: McpScope,
        /// Root of the server's working project, for the `project` scope.
        project: Option<PathBuf>,
    },
}

/// Policy input: the surface, whether devports runs elevated and whether `--force` was given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    pub kind: CallerKind,
    pub elevated: bool,
    pub force: bool,
}

impl Caller {
    /// Short name of the surface: `tui`, `cli`, `mcp:<pid>:<start>`.
    pub fn label(&self) -> String {
        match &self.kind {
            CallerKind::Tui => "tui".into(),
            CallerKind::Cli => "cli".into(),
            CallerKind::Mcp {
                session: Some(k), ..
            } => format!("mcp:{}:{}", k.pid, k.start_raw),
            CallerKind::Mcp { session: None, .. } => "mcp".into(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WaitRequest {
    pub ports: Vec<u16>,
    /// Wait for the ports to become free instead of listening.
    pub free: bool,
    pub timeout: Duration,
    pub interval: Duration,
    /// Give up when this process exits.
    pub pid: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WaitOutcome {
    Ready,
    TimedOut,
    Cancelled,
    ProcessExited,
    ProbeFailed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct WaitReport {
    pub outcome: WaitOutcome,
    pub elapsed: Duration,
    /// Listeners on the requested ports at the end.
    pub listeners: Vec<ListenerId>,
}

pub struct Engine {
    probe: Box<dyn Probe>,
    pub(crate) actuator: Box<dyn Actuator>,
    pub(crate) config: Config,
    pub(crate) clock: Arc<dyn Clock>,
    /// devports' own pid: it and its ancestors are never in a plan.
    pub(crate) self_pid: u32,
    caches: Caches,
    ledger: Ledger,
    ledger_open: bool,
    pub(crate) state_dir: Option<PathBuf>,
    home: Option<PathBuf>,
    last: Arc<Snapshot>,
    refreshed: bool,
}

fn empty_snapshot() -> Snapshot {
    Snapshot {
        taken_at: UNIX_EPOCH,
        host: HostInfo {
            hostname: String::new(),
            os: std::env::consts::OS.into(),
            wsl: None,
            elevated: false,
            uid: None,
            user: None,
        },
        interfaces: Vec::new(),
        listeners: Vec::new(),
        processes: Vec::new(),
        projects: Vec::new(),
        containers: Vec::new(),
        diagnostics: Vec::new(),
    }
}

fn warn(code: &str, message: String) -> Diagnostic {
    Diagnostic {
        code: code.into(),
        level: DiagLevel::Warn,
        message,
        hint: None,
    }
}

/// A listener without the fields that move every tick, for change detection.
fn stable(l: &Listener) -> Listener {
    let mut c = l.clone();
    c.activity.samples = 0;
    c.activity.last_active_at = None;
    c.activity.observed_since = None;
    c.staleness.idle_for = None;
    c.staleness.reasons.retain(|r| {
        !matches!(
            r,
            StaleReason::NoConnectionsFor(_) | StaleReason::NoCpuFor(_)
        )
    });
    c
}

fn delta(old: &Snapshot, new: &Snapshot) -> SnapshotDelta {
    let before: HashMap<&ListenerId, &Listener> =
        old.listeners.iter().map(|l| (&l.id, l)).collect();
    let now: BTreeSet<&ListenerId> = new.listeners.iter().map(|l| &l.id).collect();
    let mut d = SnapshotDelta::default();
    for l in &new.listeners {
        match before.get(&l.id) {
            None => d.added.push(l.id.clone()),
            Some(o) if stable(o) != stable(l) => d.changed.push(l.id.clone()),
            Some(_) => {}
        }
    }
    d.removed = old
        .listeners
        .iter()
        .filter(|l| !now.contains(&l.id))
        .map(|l| l.id.clone())
        .collect();
    d
}

/// Socket holders and their ancestors: the processes tier B describes.
fn detail_keys(raw: &RawSnapshot) -> Vec<ProcKey> {
    let by_pid: BTreeMap<u32, _> = raw.processes.iter().map(|p| (p.pid, p)).collect();
    let mut out = BTreeSet::new();
    for pid in raw.sockets.iter().flat_map(|s| &s.holders) {
        let mut cur = by_pid.get(pid);
        while let Some(p) = cur {
            if !out.insert(p.key()) {
                break;
            }
            cur = p.ppid.and_then(|pp| by_pid.get(&pp));
        }
    }
    out.into_iter().collect()
}

impl Engine {
    pub fn new(
        probe: Box<dyn Probe>,
        actuator: Box<dyn Actuator>,
        config: Config,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            probe,
            actuator,
            config,
            clock,
            self_pid: std::process::id(),
            caches: Caches::default(),
            ledger: Ledger::default(),
            ledger_open: false,
            state_dir: Config::default_state_dir(),
            home: BaseDirs::new().map(|b| b.home_dir().to_path_buf()),
            last: Arc::new(empty_snapshot()),
            refreshed: false,
        }
    }

    /// Keep the ledger and leases in `state_dir` instead of the platform location.
    pub fn with_paths(mut self, state_dir: PathBuf) -> Self {
        self.state_dir = Some(state_dir);
        self.ledger = Ledger::default();
        self.ledger_open = false;
        self
    }

    /// Plan as if devports were this pid (tests place devports inside a fake tree).
    pub fn with_self_pid(mut self, pid: u32) -> Self {
        self.self_pid = pid;
        self
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Probe at the given depth, enrich, diff against the previous snapshot.
    pub fn refresh(&mut self, depth: Depth) -> Result<(Arc<Snapshot>, SnapshotDelta), ProbeError> {
        let mut want = Want::all();
        want.containers = self.config.containers.enabled;
        let raw = if depth == Depth::Full {
            // The first pass only finds the holders; its result is replaced by the second,
            // so it does not ask the container engines (a slow engine would cost its cap twice).
            let first = Want {
                containers: false,
                ..want.clone()
            };
            want.process_details = detail_keys(&self.probe.observe(&first)?);
            self.probe.observe(&want)?
        } else {
            self.probe.observe(&want)?
        };

        let mut diags = Vec::new();
        if !self.ledger_open {
            self.ledger_open = true;
            if let Some(dir) = &self.state_dir {
                let path = dir.join("ledger.json");
                self.ledger = Ledger::open(&path).unwrap_or_else(|e| {
                    diags.push(warn(
                        "ledger.unreadable",
                        format!(
                            "cannot read {}: {e}; history is kept in memory",
                            path.display()
                        ),
                    ));
                    Ledger::default()
                });
            }
        }

        let mut ctx = EnrichContext {
            config: &self.config,
            rules: &self.config.rules,
            clock: &*self.clock,
            caches: &mut self.caches,
            ledger: &mut self.ledger,
            home: self.home.clone(),
        };
        let mut snap = enrich::run(&raw, &mut ctx);
        if let Err(e) = self.ledger.record(&snap) {
            diags.push(warn(
                "ledger.unwritable",
                format!("cannot write the activity ledger: {e}"),
            ));
        }
        snap.diagnostics
            .extend(self.config.diagnostics.iter().cloned());
        snap.diagnostics.extend(diags);

        let snap = Arc::new(snap);
        let d = delta(&self.last, &snap);
        self.last = Arc::clone(&snap);
        self.refreshed = true;
        Ok((snap, d))
    }

    pub fn snapshot(&self) -> Arc<Snapshot> {
        Arc::clone(&self.last)
    }

    /// Pure: decide what a stop would do. Never touches the system.
    pub fn plan_stop(
        &self,
        snap: &Snapshot,
        targets: &[ListenerId],
        opts: &StopOptions,
        caller: &Caller,
    ) -> StopPlan {
        let input = stop::PlanInput {
            config: &self.config,
            self_pid: self.self_pid,
            now: self.clock.now(),
        };
        stop::plan(snap, targets, opts, caller, &input)
    }

    /// Re-validate against a fresh observation, then act. Reports progress through the callback.
    pub fn execute_stop(
        &mut self,
        plan: &StopPlan,
        on_event: &mut dyn FnMut(StopEvent),
    ) -> StopReport {
        stop::execute(self, plan, on_event)
    }

    /// Free ports per spec 5.3: not held, not leased, not avoided, and a test bind succeeds.
    /// With `reserve`, records an advisory lease in the state directory.
    pub fn find_free(
        &mut self,
        req: &FreePortRequest,
        caller: &Caller,
    ) -> Result<FreePorts, PortError> {
        if !self.refreshed {
            // A failed probe leaves the empty snapshot; the test bind still guards.
            let _ = self.refresh(Depth::Fast);
        }
        let snap = self.snapshot();
        let now = self.clock.now();
        let mut req = req.clone();
        req.avoid.extend(&self.config.find_free.avoid);
        let lease = req.reserve.map(|d| Lease {
            holder: caller.label(),
            purpose: req.label.clone(),
            expires_at: now + d.min(MAX_LEASE),
        });
        let actuator = &mut self.actuator;
        let mut search = |leases: &mut Leases| {
            // A lease ends when it expires or a listener appears on its port.
            leases.retain(|port, l| {
                l.expires_at > now && !snap.listeners.iter().any(|x| x.port == *port)
            });
            let mut r = req.clone();
            r.avoid.extend(leases.keys());
            let found = ports::find_free(&snap, &r, &mut |p, port| actuator.can_bind(p, port));
            if let (Ok(ps), Some(l)) = (&found, &lease) {
                for p in ps {
                    leases.insert(*p, l.clone());
                }
            }
            found
        };
        let mut found = None;
        match &self.state_dir {
            Some(dir) => {
                let path = dir.join("leases.json");
                ledger::locked_update(&path, |l: &mut Leases| {
                    let before = l.clone();
                    found = Some(search(l));
                    *l != before
                })
                .map_err(|e| PortError::Leases(e.to_string()))?;
            }
            // shortcut: no state directory, no lease store; leases are not kept.
            None => found = Some(search(&mut Leases::new())),
        }
        let ports = found.unwrap_or(Err(PortError::NoFreePort {
            from: req.from,
            to: req.to,
        }))?;
        Ok(FreePorts { ports, lease })
    }

    /// Unexpired leases, by port. Expired ones are dropped from the file.
    pub fn leases(&self) -> Result<Leases, PortError> {
        let now = self.clock.now();
        self.update_leases(|l| {
            let n = l.len();
            l.retain(|_, x| x.expires_at > now);
            l.len() != n
        })
    }

    /// Removes the lease on `port`; false if there was none.
    pub fn release_lease(&self, port: u16) -> Result<bool, PortError> {
        let mut had = false;
        self.update_leases(|l| {
            had = l.remove(&port).is_some();
            had
        })?;
        Ok(had)
    }

    fn update_leases(&self, f: impl FnOnce(&mut Leases) -> bool) -> Result<Leases, PortError> {
        match &self.state_dir {
            Some(dir) => ledger::locked_update(&dir.join("leases.json"), f)
                .map_err(|e| PortError::Leases(e.to_string())),
            None => Ok(Leases::new()),
        }
    }

    /// The live advisory lease on a port, read from the state directory.
    pub fn lease_of(&self, port: u16) -> Option<Lease> {
        ports::lease_at(self.state_dir.as_deref()?, port, self.clock.now())
    }

    /// Release leases this caller took (spec 7.3: when the server exits).
    pub fn release_leases(&self, ports: &[u16], holder: &str) {
        if let Some(dir) = &self.state_dir {
            let _ = ports::release_at(dir, ports, holder);
        }
    }

    /// Poll until every port listens (or, with `free`, none does), the timeout passes, the
    /// watched process exits or `cancel` fires.
    pub fn wait(&mut self, req: &WaitRequest, cancel: &CancelToken) -> WaitReport {
        let start = self.clock.now();
        let report = |outcome, elapsed, listeners| WaitReport {
            outcome,
            elapsed,
            listeners,
        };
        loop {
            let elapsed = self.clock.now().duration_since(start).unwrap_or_default();
            if cancel.is_cancelled() {
                return report(WaitOutcome::Cancelled, elapsed, Vec::new());
            }
            let snap = match self.refresh(Depth::Fast) {
                Ok((s, _)) => s,
                Err(e) => {
                    return report(WaitOutcome::ProbeFailed(e.to_string()), elapsed, Vec::new());
                }
            };
            let hits: Vec<ListenerId> = snap
                .listeners
                .iter()
                .filter(|l| l.protocol == Protocol::Tcp && req.ports.contains(&l.port))
                .map(|l| l.id.clone())
                .collect();
            let all = req.ports.iter().all(|p| {
                snap.listeners
                    .iter()
                    .any(|l| l.protocol == Protocol::Tcp && l.port == *p)
            });
            if (req.free && hits.is_empty()) || (!req.free && all) {
                return report(WaitOutcome::Ready, elapsed, hits);
            }
            if req
                .pid
                .is_some_and(|pid| !snap.processes.iter().any(|p| p.key.pid == pid))
            {
                return report(WaitOutcome::ProcessExited, elapsed, hits);
            }
            if elapsed >= req.timeout {
                return report(WaitOutcome::TimedOut, elapsed, hits);
            }
            std::thread::sleep(req.interval);
        }
    }
}
