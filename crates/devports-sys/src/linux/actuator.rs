//! Linux identity: `/proc` start stamps, and signals through `pidfd` (Linux 5.3+), which
//! cannot hit a reused pid.

use devports_core::error::ActionError;
use devports_core::model::ProcKey;
use rustix::fd::{AsRawFd, OwnedFd};
use rustix::io::Errno;
use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal};

use super::procfs;
use crate::unix_actuator::{Identity, UnixActuator};

pub(crate) struct ProcIdentity;

impl Identity for ProcIdentity {
    fn start_raw(&self, pid: u32) -> Option<u64> {
        procfs::start_raw(pid)
    }

    fn ppid(&self, pid: u32) -> Option<u32> {
        procfs::ppid(pid)
    }

    fn pin(&self, pid: u32) -> Result<Option<OwnedFd>, ActionError> {
        let Some(pid) = i32::try_from(pid).ok().and_then(Pid::from_raw) else {
            return Err(ActionError::NotFound);
        };
        match classify_open(pidfd_open(pid, PidfdFlags::empty())) {
            Opened::Pinned(fd) => Ok(Some(fd)),
            Opened::Fallback => Ok(None),
            Opened::Fail(e) => Err(e),
        }
    }

    fn signal_pinned_group(&self, pin: &OwnedFd, sig: Signal) -> Option<Result<(), ActionError>> {
        // PIDFD_SIGNAL_PROCESS_GROUP is not in rustix 1.x, so this is one raw syscall.
        const PIDFD_SIGNAL_PROCESS_GROUP: libc::c_uint = 1 << 2;
        // SAFETY: pidfd_send_signal(fd, sig, NULL info, flags) reads no memory: the info pointer
        // is null, and `pin` is an open pidfd for the duration of the call.
        let r = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                pin.as_raw_fd(),
                sig.as_raw(),
                std::ptr::null::<libc::c_void>(),
                PIDFD_SIGNAL_PROCESS_GROUP,
            )
        };
        let r = if r == 0 {
            Ok(())
        } else {
            // An unreadable errno is not a reason to fall back to killpg.
            Err(Errno::from_io_error(&std::io::Error::last_os_error()).unwrap_or(Errno::IO))
        };
        classify_group_send(r)
    }

    fn handle_signal(&self, t: &ProcKey, sig: Signal) -> Option<Result<(), ActionError>> {
        let fd = match self.pin(t.pid) {
            Ok(Some(fd)) => fd,
            Ok(None) => return None, // kernel without pidfd: kill after the check
            Err(e) => return Some(Err(e)),
        };
        // The fd pins the process that owns the pid, so a matching start stamp proves identity.
        if let Err(e) = check_identity(self.start_raw(t.pid), t.start_raw) {
            return Some(Err(e));
        }
        Some(pidfd_send_signal(&fd, sig).map_err(|e| match e {
            Errno::PERM => ActionError::PermissionDenied,
            Errno::SRCH => ActionError::NotFound,
            other => ActionError::Refused(format!("signal failed: {other}")),
        }))
    }
}

enum Opened {
    Pinned(OwnedFd),
    /// Only a kernel without pidfd (ENOSYS) or a seccomp filter (EPERM) allows the kill fallback.
    Fallback,
    Fail(ActionError),
}

fn classify_open(r: Result<OwnedFd, Errno>) -> Opened {
    match r {
        Ok(fd) => Opened::Pinned(fd),
        Err(Errno::NOSYS | Errno::PERM) => Opened::Fallback,
        Err(Errno::SRCH) => Opened::Fail(ActionError::NotFound),
        Err(e) => Opened::Fail(ActionError::Refused(format!("pidfd_open failed: {e}"))),
    }
}

/// The answer of a pidfd group send. `None` only where the kernel lacks the flag (EINVAL) or
/// the syscall (ENOSYS): then the caller checks the group again and uses killpg.
fn classify_group_send(r: Result<(), Errno>) -> Option<Result<(), ActionError>> {
    match r {
        Ok(()) => Some(Ok(())),
        Err(Errno::INVAL | Errno::NOSYS) => None,
        Err(Errno::PERM) => Some(Err(ActionError::PermissionDenied)),
        Err(Errno::SRCH) => Some(Err(ActionError::NotFound)),
        Err(other) => Some(Err(ActionError::Refused(format!(
            "group signal failed: {other}"
        )))),
    }
}

fn check_identity(now: Option<u64>, expected: u64) -> Result<(), ActionError> {
    match now {
        None => Err(ActionError::NotFound),
        Some(s) if s != expected => Err(ActionError::IdentityChanged),
        Some(_) => Ok(()),
    }
}

pub(crate) type OsActuator = UnixActuator<ProcIdentity>;

pub(crate) fn new() -> OsActuator {
    UnixActuator::new(ProcIdentity)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_only_for_enosys_and_eperm() {
        assert!(matches!(classify_open(Err(Errno::NOSYS)), Opened::Fallback));
        assert!(matches!(classify_open(Err(Errno::PERM)), Opened::Fallback));
        for e in [Errno::MFILE, Errno::NFILE, Errno::NOMEM, Errno::INVAL] {
            assert!(matches!(
                classify_open(Err(e)),
                Opened::Fail(ActionError::Refused(_))
            ));
        }
        assert!(matches!(
            classify_open(Err(Errno::SRCH)),
            Opened::Fail(ActionError::NotFound)
        ));
    }

    #[test]
    fn stop_group_send_falls_back_to_killpg_only_on_einval_or_enosys() {
        assert_eq!(classify_group_send(Ok(())), Some(Ok(())));
        assert_eq!(classify_group_send(Err(Errno::INVAL)), None);
        assert_eq!(classify_group_send(Err(Errno::NOSYS)), None);
        assert_eq!(
            classify_group_send(Err(Errno::PERM)),
            Some(Err(ActionError::PermissionDenied))
        );
        assert_eq!(
            classify_group_send(Err(Errno::SRCH)),
            Some(Err(ActionError::NotFound))
        );
        for e in [Errno::BADF, Errno::NOMEM, Errno::FAULT] {
            assert!(matches!(
                classify_group_send(Err(e)),
                Some(Err(ActionError::Refused(_)))
            ));
        }
    }

    #[test]
    fn identity_mismatch_is_not_a_fallback() {
        assert_eq!(
            check_identity(Some(5), 6),
            Err(ActionError::IdentityChanged)
        );
        assert_eq!(check_identity(None, 6), Err(ActionError::NotFound));
        assert_eq!(check_identity(Some(6), 6), Ok(()));
    }
}
