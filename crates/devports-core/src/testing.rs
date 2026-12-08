//! Fakes for the seams, behind the `testing` feature.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use serde::Deserialize;

pub use crate::error::ScenarioError;
use crate::error::{ActionError, ProbeError};
use crate::model::{ProcKey, Protocol};
use crate::probe::{Actuator, Clock, ContainerRef, Probe, Signal, Want};
use crate::raw::{
    Diagnostic, HostInfo, Interface, RawConnCount, RawContainer, RawProcess, RawSnapshot, RawSocket,
};

#[derive(Deserialize)]
struct Scenario {
    #[serde(default)]
    snapshot: Vec<ScenarioSnapshot>,
}

#[derive(Deserialize)]
struct ScenarioSnapshot {
    #[serde(with = "humantime_serde")]
    at: SystemTime,
    host: HostInfo,
    #[serde(default)]
    socket: Vec<RawSocket>,
    #[serde(default)]
    process: Vec<RawProcess>,
    #[serde(default)]
    connection: Vec<RawConnCount>,
    /// Absent means no engine was reachable.
    #[serde(default)]
    container: Option<Vec<RawContainer>>,
    #[serde(default)]
    interface: Vec<Interface>,
    #[serde(default)]
    diagnostic: Vec<Diagnostic>,
}

impl From<ScenarioSnapshot> for RawSnapshot {
    fn from(s: ScenarioSnapshot) -> Self {
        Self {
            taken_at: s.at,
            host: s.host,
            sockets: s.socket,
            connections: s.connection,
            processes: s.process,
            containers: s.container,
            interfaces: s.interface,
            diagnostics: s.diagnostic,
        }
    }
}

/// Returns scripted snapshots in order, then repeats the last one.
pub struct FakeProbe {
    snapshots: Vec<RawSnapshot>,
    next: usize,
}

impl FakeProbe {
    pub fn from_snapshots(snapshots: Vec<RawSnapshot>) -> Option<Self> {
        (!snapshots.is_empty()).then_some(Self { snapshots, next: 0 })
    }

    pub fn from_scenario(path: impl AsRef<Path>) -> Result<Self, ScenarioError> {
        let path = path.as_ref();
        let name = path.display().to_string();
        let text = std::fs::read_to_string(path).map_err(|source| ScenarioError::Read {
            path: name.clone(),
            source,
        })?;
        let scenario: Scenario = toml::from_str(&text).map_err(|source| ScenarioError::Parse {
            path: name.clone(),
            source,
        })?;
        let snaps: Vec<RawSnapshot> = scenario.snapshot.into_iter().map(Into::into).collect();
        Self::from_snapshots(snaps).ok_or(ScenarioError::Empty(name))
    }
}

impl Probe for FakeProbe {
    fn observe(&mut self, _want: &Want) -> Result<RawSnapshot, ProbeError> {
        let i = self.next.min(self.snapshots.len() - 1);
        self.next = self.next.saturating_add(1);
        Ok(self.snapshots[i].clone())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Call {
    Signal(ProcKey, Signal),
    SignalGroup {
        pgid: u32,
        leader: ProcKey,
        sig: Signal,
    },
    /// The target and the unit's processes passed with it.
    CloseGracefully(ProcKey, Vec<ProcKey>),
    WaitExit(Vec<ProcKey>),
    ContainerStop {
        id: String,
        kill: bool,
    },
    ContainerRestart(String),
    CanBind(Protocol, u16),
}

/// Records every call. Results are scripted in order (default Ok). Processes listed in
/// `alive` die on a signal that reaches them, unless they are in `ignores_term`, which
/// survive Term and only die on Kill. `signal` verifies identity like the real actuator:
/// a pid that is not alive is `NotFound`, a live pid with another start is `IdentityChanged`.
/// A group signal needs a live leader in that group (like `pidfd` on the leader) and reaches
/// only the live processes whose `pgids` entry is that group. `ignores_kill` survive even KILL.
#[derive(Default)]
pub struct FakeActuator {
    pub calls: Vec<Call>,
    pub results: VecDeque<Result<(), ActionError>>,
    pub alive: BTreeSet<ProcKey>,
    pub ignores_term: BTreeSet<ProcKey>,
    pub ignores_kill: BTreeSet<ProcKey>,
    pub pgids: BTreeMap<ProcKey, u32>,
    pub busy_ports: BTreeSet<u16>,
    /// When set, `wait_exit` advances it by the timeout while any target survives.
    pub clock: Option<FakeClock>,
}

impl FakeActuator {
    fn next_result(&mut self) -> Result<(), ActionError> {
        self.results.pop_front().unwrap_or(Ok(()))
    }

    fn verify(&self, target: &ProcKey) -> Result<(), ActionError> {
        if self.alive.contains(target) {
            Ok(())
        } else if self.alive.iter().any(|k| k.pid == target.pid) {
            Err(ActionError::IdentityChanged)
        } else {
            Err(ActionError::NotFound)
        }
    }

    fn deliver(&mut self, target: &ProcKey, sig: Signal) {
        let survives = self.ignores_kill.contains(target)
            || (sig == Signal::Term && self.ignores_term.contains(target));
        if !survives {
            self.alive.remove(target);
        }
    }
}

impl Actuator for FakeActuator {
    fn signal(&mut self, target: &ProcKey, sig: Signal) -> Result<(), ActionError> {
        self.calls.push(Call::Signal(*target, sig));
        self.next_result()?;
        self.verify(target)?;
        self.deliver(target, sig);
        Ok(())
    }

    fn signal_group(
        &mut self,
        pgid: u32,
        leader: &ProcKey,
        sig: Signal,
    ) -> Result<(), ActionError> {
        self.calls.push(Call::SignalGroup {
            pgid,
            leader: *leader,
            sig,
        });
        self.next_result()?;
        self.verify(leader)?;
        if self.pgids.get(leader) != Some(&pgid) {
            return Err(ActionError::IdentityChanged);
        }
        let members: Vec<ProcKey> = self
            .alive
            .iter()
            .filter(|k| self.pgids.get(k) == Some(&pgid))
            .copied()
            .collect();
        if members.is_empty() {
            return Err(ActionError::NotFound);
        }
        for k in members {
            self.deliver(&k, sig);
        }
        Ok(())
    }

    fn close_gracefully(&mut self, target: &ProcKey, unit: &[ProcKey]) -> Result<(), ActionError> {
        self.calls
            .push(Call::CloseGracefully(*target, unit.to_vec()));
        self.next_result()?;
        self.verify(target)?;
        self.deliver(target, Signal::Term);
        Ok(())
    }

    fn wait_exit(&mut self, targets: &[ProcKey], timeout: Duration) -> Vec<ProcKey> {
        self.calls.push(Call::WaitExit(targets.to_vec()));
        let survivors: Vec<ProcKey> = targets
            .iter()
            .filter(|t| self.alive.contains(t))
            .copied()
            .collect();
        if let (Some(c), false) = (&self.clock, survivors.is_empty()) {
            c.advance(timeout);
        }
        survivors
    }

    fn container_stop(
        &mut self,
        c: &ContainerRef,
        _timeout: Duration,
        kill: bool,
    ) -> Result<(), ActionError> {
        self.calls.push(Call::ContainerStop {
            id: c.id.0.clone(),
            kill,
        });
        self.next_result()
    }

    fn container_restart(
        &mut self,
        c: &ContainerRef,
        _timeout: Duration,
    ) -> Result<(), ActionError> {
        self.calls.push(Call::ContainerRestart(c.id.0.clone()));
        self.next_result()
    }

    fn can_bind(&mut self, proto: Protocol, port: u16) -> bool {
        self.calls.push(Call::CanBind(proto, port));
        !self.busy_ports.contains(&port)
    }
}

/// Settable clock. Clones share one time.
#[derive(Clone)]
pub struct FakeClock(Arc<Mutex<SystemTime>>);

impl FakeClock {
    pub fn new(start: SystemTime) -> Self {
        Self(Arc::new(Mutex::new(start)))
    }

    fn lock(&self) -> MutexGuard<'_, SystemTime> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn set(&self, t: SystemTime) {
        *self.lock() = t;
    }

    pub fn advance(&self, d: Duration) {
        *self.lock() += d;
    }
}

impl Clock for FakeClock {
    fn now(&self) -> SystemTime {
        *self.lock()
    }
}

/// A `FakeActuator` the test keeps a handle to while the engine owns a clone.
#[derive(Clone)]
pub struct SharedActuator(pub Arc<Mutex<FakeActuator>>);

impl SharedActuator {
    pub fn new(a: FakeActuator) -> Self {
        Self(Arc::new(Mutex::new(a)))
    }

    pub fn lock(&self) -> MutexGuard<'_, FakeActuator> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn calls(&self) -> Vec<Call> {
        self.lock().calls.clone()
    }
}

impl Actuator for SharedActuator {
    fn signal(&mut self, target: &ProcKey, sig: Signal) -> Result<(), ActionError> {
        self.lock().signal(target, sig)
    }

    fn signal_group(
        &mut self,
        pgid: u32,
        leader: &ProcKey,
        sig: Signal,
    ) -> Result<(), ActionError> {
        self.lock().signal_group(pgid, leader, sig)
    }

    fn close_gracefully(&mut self, target: &ProcKey, unit: &[ProcKey]) -> Result<(), ActionError> {
        self.lock().close_gracefully(target, unit)
    }

    fn wait_exit(&mut self, targets: &[ProcKey], timeout: Duration) -> Vec<ProcKey> {
        self.lock().wait_exit(targets, timeout)
    }

    fn container_stop(
        &mut self,
        c: &ContainerRef,
        timeout: Duration,
        kill: bool,
    ) -> Result<(), ActionError> {
        self.lock().container_stop(c, timeout, kill)
    }

    fn container_restart(
        &mut self,
        c: &ContainerRef,
        timeout: Duration,
    ) -> Result<(), ActionError> {
        self.lock().container_restart(c, timeout)
    }

    fn can_bind(&mut self, proto: Protocol, port: u16) -> bool {
        self.lock().can_bind(proto, port)
    }
}
