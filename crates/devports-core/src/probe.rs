//! The two seams: `Probe` observes the machine, `Actuator` changes it.

use std::time::{Duration, SystemTime};

use crate::error::{ActionError, ProbeError};
use crate::model::{ContainerId, ProcKey, Protocol};
use crate::raw::RawSnapshot;

/// What a probe should collect. Tier A is cheap and always wanted, tier B is per process.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Want {
    pub sockets: bool,
    pub connections: bool,
    pub process_list: bool,
    pub process_details: Vec<ProcKey>,
    pub containers: bool,
    pub interfaces: bool,
}

impl Want {
    /// Every tier A source, no tier B details.
    pub fn all() -> Self {
        Self {
            sockets: true,
            connections: true,
            process_list: true,
            process_details: Vec::new(),
            containers: true,
            interfaces: true,
        }
    }
}

pub trait Probe: Send {
    fn observe(&mut self, want: &Want) -> Result<RawSnapshot, ProbeError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Signal {
    Term,
    Kill,
    Int,
    Hup,
}

/// A container on a specific engine endpoint.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ContainerRef {
    pub id: ContainerId,
    pub endpoint: String,
}

pub trait Actuator: Send {
    /// Verifies identity first.
    fn signal(&mut self, target: &ProcKey, sig: Signal) -> Result<(), ActionError>;
    fn signal_group(&mut self, pgid: u32, leader: &ProcKey, sig: Signal)
    -> Result<(), ActionError>;
    /// Windows: WM_CLOSE or CTRL_BREAK.
    fn close_gracefully(&mut self, target: &ProcKey) -> Result<(), ActionError>;
    /// Returns the survivors.
    fn wait_exit(&mut self, targets: &[ProcKey], timeout: Duration) -> Vec<ProcKey>;
    fn container_stop(
        &mut self,
        c: &ContainerRef,
        timeout: Duration,
        kill: bool,
    ) -> Result<(), ActionError>;
    fn container_restart(&mut self, c: &ContainerRef, timeout: Duration)
    -> Result<(), ActionError>;
    /// Test bind, for find-free.
    fn can_bind(&mut self, proto: Protocol, port: u16) -> bool;
}

pub trait Clock: Send + Sync {
    fn now(&self) -> SystemTime;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
}
