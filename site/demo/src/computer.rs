//! The sample computer: processes, ports and containers in memory. Signals end its processes.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use serde::Deserialize;
use whosgot_core::error::{ActionError, ProbeError};
use whosgot_core::model::{
    ProcKey, Project, ProjectId, ProjectSource, Protocol, Snapshot, Vcs, VcsKind,
};
use whosgot_core::probe::{Actuator, Clock, ContainerRef, Probe, Signal, Want};
use whosgot_core::raw::{
    HostInfo, Interface, RawConnCount, RawContainer, RawProcess, RawSnapshot, RawSocket,
};

/// 2026-12-08T14:16:40Z, the time in laptop.toml.
const SAMPLE_TIME: Duration = Duration::from_secs(1_796_739_400);

/// Starts at the sample's own time and runs at normal speed.
pub struct SampleClock(Instant);

impl Default for SampleClock {
    fn default() -> Self {
        Self(Instant::now())
    }
}

impl Clock for SampleClock {
    fn now(&self) -> SystemTime {
        SystemTime::UNIX_EPOCH + SAMPLE_TIME + self.0.elapsed()
    }
}

#[derive(Deserialize)]
struct File {
    snapshot: Vec<Sample>,
}

#[derive(Deserialize)]
struct Sample {
    #[serde(with = "humantime_serde")]
    at: SystemTime,
    host: HostInfo,
    socket: Vec<RawSocket>,
    process: Vec<RawProcess>,
    connection: Vec<RawConnCount>,
    container: Vec<RawContainer>,
    interface: Vec<Interface>,
}

#[derive(Clone)]
pub struct Computer(Arc<Mutex<RawSnapshot>>);

impl Computer {
    pub fn sample() -> Result<Self, String> {
        let file: File =
            toml::from_str(include_str!("../laptop.toml")).map_err(|e| e.to_string())?;
        let s = file.snapshot.into_iter().next().ok_or("no sample")?;
        Ok(Self(Arc::new(Mutex::new(RawSnapshot {
            taken_at: s.at,
            host: s.host,
            sockets: s.socket,
            connections: s.connection,
            processes: s.process,
            containers: Some(s.container),
            interfaces: s.interface,
            diagnostics: Vec::new(),
        }))))
    }

    fn lock(&self) -> MutexGuard<'_, RawSnapshot> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn verify(s: &RawSnapshot, k: &ProcKey) -> Result<(), ActionError> {
    match s.processes.iter().find(|p| p.pid == k.pid) {
        None => Err(ActionError::NotFound),
        Some(p) if p.start_raw != k.start_raw => Err(ActionError::IdentityChanged),
        Some(_) => Ok(()),
    }
}

fn end(s: &mut RawSnapshot, pids: &[u32]) {
    s.processes.retain(|p| !pids.contains(&p.pid));
    s.sockets
        .retain(|x| x.holders.is_empty() || x.holders.iter().any(|h| !pids.contains(h)));
    s.connections
        .retain(|c| c.holder.is_none_or(|h| !pids.contains(&h.pid)));
}

impl Probe for Computer {
    fn observe(&mut self, _: &Want) -> Result<RawSnapshot, ProbeError> {
        Ok(self.lock().clone())
    }
}

impl Actuator for Computer {
    fn signal(&mut self, target: &ProcKey, _: Signal) -> Result<(), ActionError> {
        let mut s = self.lock();
        verify(&s, target)?;
        end(&mut s, &[target.pid]);
        Ok(())
    }

    fn signal_group(&mut self, pgid: u32, leader: &ProcKey, _: Signal) -> Result<(), ActionError> {
        let mut s = self.lock();
        verify(&s, leader)?;
        let pids: Vec<u32> = s
            .processes
            .iter()
            .filter(|p| p.pgid == Some(pgid))
            .map(|p| p.pid)
            .collect();
        end(&mut s, &pids);
        Ok(())
    }

    fn close_gracefully(&mut self, target: &ProcKey, _: &[ProcKey]) -> Result<(), ActionError> {
        self.signal(target, Signal::Term)
    }

    fn wait_exit(&mut self, targets: &[ProcKey], _: Duration) -> Vec<ProcKey> {
        let s = self.lock();
        targets
            .iter()
            .filter(|k| verify(&s, k).is_ok())
            .copied()
            .collect()
    }

    fn container_stop(
        &mut self,
        c: &ContainerRef,
        _: Duration,
        _: bool,
    ) -> Result<(), ActionError> {
        let mut s = self.lock();
        let all = s.containers.get_or_insert_default();
        let Some(i) = all.iter().position(|x| x.id == c.id) else {
            return Err(ActionError::NotFound);
        };
        let gone = all.remove(i);
        s.sockets.retain(|x| {
            !x.holders.is_empty() || gone.ports.iter().all(|p| p.host_port != x.local.port())
        });
        Ok(())
    }

    fn container_restart(&mut self, _: &ContainerRef, _: Duration) -> Result<(), ActionError> {
        Ok(())
    }

    fn can_bind(&mut self, _: Protocol, port: u16) -> bool {
        self.lock().sockets.iter().all(|s| s.local.port() != port)
    }
}

/// whosgot finds projects by reading folders. The sample has no disk, so they are given here.
pub fn projects(snap: &Snapshot) -> Arc<Snapshot> {
    let project = |name: &str, root: &str, branch: &str, worktree: Option<&str>| Project {
        id: ProjectId(root.into()),
        name: name.into(),
        root: root.into(),
        package_path: None,
        markers: vec![".git".into()],
        vcs: Some(Vcs {
            kind: VcsKind::Git,
            branch: Some(branch.into()),
            worktree: worktree.map(Into::into),
            main_root: worktree.map(|_| "/home/dev/Dev/shop/web".into()),
        }),
        source: ProjectSource::Cwd,
    };
    let shop = project("shop", "/home/dev/Dev/shop", "main", None);
    let fix = project(
        "shop-web",
        "/home/dev/Dev/shop/.worktrees/fix-cart/web",
        "fix/cart-total",
        Some("fix-cart"),
    );
    let docs = project("docs-site", "/home/dev/Dev/docs-site", "main", None);
    let mut s = snap.clone();
    for l in &mut s.listeners {
        l.project = match l.port {
            3000 | 3001 | 3210 | 3211 | 5433 | 9000 | 9001 | 46363 => Some(shop.id.clone()),
            3212 => Some(fix.id.clone()),
            3100 => Some(docs.id.clone()),
            _ => None,
        };
    }
    s.projects = vec![shop, fix, docs];
    Arc::new(s)
}
