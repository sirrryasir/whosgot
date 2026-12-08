//! FreeBSD (spec 11.1, a v0.2 target built in CI from v0.1): sockets from `listeners`,
//! processes from `sysinfo`. Stopping is refused: `sysinfo` gives the start time in whole
//! seconds only, which cannot prove a process is the one planned (spec 9.6), so the
//! actuator fails closed until a precise start stamp is read.

use std::time::Duration;

use devports_core::error::ActionError;
use devports_core::model::{ProcKey, Protocol};
use devports_core::probe::{Actuator, ContainerRef, Signal};

pub(crate) use crate::sysinfo_procs::SysinfoProcs as OsProcs;

pub(crate) fn elevated() -> bool {
    rustix::process::geteuid().is_root()
}

pub(crate) fn uid() -> Option<u32> {
    Some(rustix::process::getuid().as_raw())
}

/// Unix compares ownership by uid, which is always known here.
pub(crate) fn user() -> Option<String> {
    None
}

pub(crate) mod actuator {
    pub(crate) fn new() -> super::Refusing {
        super::Refusing
    }
}

pub(crate) struct Refusing;

fn refused() -> ActionError {
    ActionError::Unsupported("stopping processes is not supported on FreeBSD yet".into())
}

impl Actuator for Refusing {
    fn signal(&mut self, _: &ProcKey, _: Signal) -> Result<(), ActionError> {
        Err(refused())
    }

    fn signal_group(&mut self, _: u32, _: &ProcKey, _: Signal) -> Result<(), ActionError> {
        Err(refused())
    }

    fn close_gracefully(&mut self, _: &ProcKey, _: &[ProcKey]) -> Result<(), ActionError> {
        Err(refused())
    }

    /// Nothing was signalled, so every target is still there.
    fn wait_exit(&mut self, targets: &[ProcKey], _: Duration) -> Vec<ProcKey> {
        targets.to_vec()
    }

    fn container_stop(
        &mut self,
        _: &ContainerRef,
        _: Duration,
        _: bool,
    ) -> Result<(), ActionError> {
        Err(ActionError::Unsupported(
            "containers are stopped through the engine".into(),
        ))
    }

    fn container_restart(&mut self, _: &ContainerRef, _: Duration) -> Result<(), ActionError> {
        Err(ActionError::Unsupported(
            "containers are restarted through the engine".into(),
        ))
    }

    fn can_bind(&mut self, proto: Protocol, port: u16) -> bool {
        crate::can_bind(proto, port)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without a precise start stamp nothing may be signalled: every stop path refuses.
    #[test]
    fn stop_is_refused_on_freebsd() {
        let mut a = actuator::new();
        let k = ProcKey {
            pid: std::process::id(),
            start_raw: 1,
        };
        for s in [Signal::Term, Signal::Kill] {
            assert!(matches!(a.signal(&k, s), Err(ActionError::Unsupported(_))));
            assert!(matches!(
                a.signal_group(k.pid, &k, s),
                Err(ActionError::Unsupported(_))
            ));
        }
        assert!(matches!(
            a.close_gracefully(&k, &[k]),
            Err(ActionError::Unsupported(_))
        ));
        assert_eq!(a.wait_exit(&[k], Duration::ZERO), vec![k]);
    }
}
