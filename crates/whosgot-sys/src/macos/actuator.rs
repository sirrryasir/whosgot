//! macOS identity: `proc_pidinfo` start time in microseconds. There is no pidfd, so `kill`
//! follows an immediate re-check (spec 9.6).
// shortcut: a pid reused inside the window between re-check and kill is possible; kqueue
// EVFILT_PROC would close it. Upgrade if a reuse is ever observed.

use crate::macos::bsd;
use crate::unix_actuator::{Identity, UnixActuator};

pub(crate) struct SysIdentity;

impl Identity for SysIdentity {
    fn start_raw(&self, pid: u32) -> Option<u64> {
        bsd(pid).filter(|b| !b.zombie).map(|b| b.start_micros)
    }

    fn ppid(&self, pid: u32) -> Option<u32> {
        bsd(pid).map(|b| b.ppid)
    }
}

pub(crate) fn new() -> UnixActuator<SysIdentity> {
    UnixActuator::new(SysIdentity)
}
