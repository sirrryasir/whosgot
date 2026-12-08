//! Signalling shared by Linux and macOS (spec 9.6). Identity is checked before every signal
//! and the actuator refuses pid 0, pid 1, itself and its ancestors whatever the plan says.

use std::time::{Duration, Instant};

use devports_core::error::ActionError;
use devports_core::model::{ProcKey, Protocol};
use devports_core::probe::{Actuator, ContainerRef, Signal};
use rustix::io::Errno;
use rustix::process::{Pid, Signal as Sig, getpgid, kill_process, kill_process_group};

/// What an OS must tell the actuator.
pub(crate) trait Identity: Send {
    /// Start stamp of a live process; `None` when it is gone (a zombie counts as gone).
    fn start_raw(&self, pid: u32) -> Option<u64>;
    fn ppid(&self, pid: u32) -> Option<u32>;
    /// Signal through a handle that cannot hit a reused pid, after verifying `expect`.
    /// `None` when the OS has no such call; the caller then re-checks and uses `kill`.
    fn handle_signal(&self, _t: &ProcKey, _sig: Sig) -> Option<Result<(), ActionError>> {
        None
    }
    /// Pins a process (pidfd) so its pid cannot be reused while the returned fd is open.
    /// `Ok(None)`: the OS has no such call. `Err`: the call exists but failed; never fall back.
    /// Signals the whole process group of the pinned process through the pidfd, so the group
    /// is resolved by the kernel from the pinned process. `None`: not supported here (the
    /// caller falls back to `killpg`).
    fn signal_pinned_group(
        &self,
        _pin: &rustix::fd::OwnedFd,
        _sig: Sig,
    ) -> Option<Result<(), ActionError>> {
        None
    }
    fn pin(&self, _pid: u32) -> Result<Option<rustix::fd::OwnedFd>, ActionError> {
        Ok(None)
    }
}

pub(crate) struct UnixActuator<I: Identity> {
    id: I,
}

fn map_errno(e: Errno) -> ActionError {
    match e {
        Errno::SRCH => ActionError::NotFound,
        Errno::PERM => ActionError::PermissionDenied,
        other => ActionError::Refused(format!("signal failed: {other}")),
    }
}

fn sig(s: Signal) -> Sig {
    match s {
        Signal::Term => Sig::TERM,
        Signal::Kill => Sig::KILL,
        Signal::Int => Sig::INT,
        Signal::Hup => Sig::HUP,
    }
}

impl<I: Identity> UnixActuator<I> {
    pub fn new(id: I) -> Self {
        Self { id }
    }

    /// This process and its ancestors, nearest first.
    fn protected_pids(&self) -> Vec<u32> {
        let mut v = vec![std::process::id()];
        while let Some(p) = v.last().and_then(|p| self.id.ppid(*p)) {
            if p <= 1 || v.contains(&p) || v.len() > 64 {
                break;
            }
            v.push(p);
        }
        v
    }

    fn refuse_pid(&self, pid: u32) -> Result<(), ActionError> {
        if pid <= 1 {
            return Err(ActionError::Refused(format!(
                "pid {pid} is never signalled"
            )));
        }
        if self.protected_pids().contains(&pid) {
            return Err(ActionError::Refused(
                "devports and its ancestors are never signalled".into(),
            ));
        }
        Ok(())
    }

    fn verify(&self, t: &ProcKey) -> Result<(), ActionError> {
        match self.id.start_raw(t.pid) {
            None => Err(ActionError::NotFound),
            Some(s) if s != t.start_raw => Err(ActionError::IdentityChanged),
            Some(_) => Ok(()),
        }
    }
}

impl<I: Identity> Actuator for UnixActuator<I> {
    fn signal(&mut self, target: &ProcKey, s: Signal) -> Result<(), ActionError> {
        self.refuse_pid(target.pid)?;
        if let Some(r) = self.id.handle_signal(target, sig(s)) {
            return r;
        }
        self.verify(target)?;
        let pid = i32::try_from(target.pid)
            .ok()
            .and_then(Pid::from_raw)
            .ok_or(ActionError::NotFound)?;
        kill_process(pid, sig(s)).map_err(map_errno)
    }

    fn signal_group(&mut self, pgid: u32, leader: &ProcKey, s: Signal) -> Result<(), ActionError> {
        self.refuse_pid(pgid)?;
        // Refuse the group of devports and of every ancestor (the shell job devports runs in).
        let mine = self.protected_pids();
        let group_of = |pid: u32| {
            i32::try_from(pid)
                .ok()
                .and_then(Pid::from_raw)
                .and_then(|p| getpgid(Some(p)).ok())
                .map(Pid::as_raw_nonzero)
                .map(|n| n.get() as u32)
        };
        if mine.iter().any(|p| group_of(*p) == Some(pgid)) {
            return Err(ActionError::Refused(
                "the process group of devports or an ancestor is never signalled".into(),
            ));
        }
        // Pin the leader, then verify start time and group while holding it. A pidfd does not
        // stop the pid from being recycled once the leader is reaped, so on kernels with
        // PIDFD_SIGNAL_PROCESS_GROUP (6.9+) the signal goes through the pidfd and the kernel
        // resolves the group from the pinned process.
        let pin = self.id.pin(leader.pid)?;
        self.verify(leader)?;
        if group_of(leader.pid) != Some(pgid) {
            return Err(ActionError::IdentityChanged);
        }
        if let Some(r) = pin
            .as_ref()
            .and_then(|fd| self.id.signal_pinned_group(fd, sig(s)))
        {
            return r;
        }
        // shortcut: older kernels and macOS only have killpg, which takes a bare group number.
        // If the leader exits and its pid and group are recycled between the checks above and
        // this call, the new group is signalled. Upgrade when kernels before 6.9 are dropped.
        let g = i32::try_from(pgid)
            .ok()
            .and_then(Pid::from_raw)
            .ok_or(ActionError::NotFound)?;
        kill_process_group(g, sig(s)).map_err(map_errno)
    }

    fn close_gracefully(&mut self, target: &ProcKey) -> Result<(), ActionError> {
        self.signal(target, Signal::Term)
    }

    // shortcut: polls every 10 ms instead of pidfd poll or kqueue, fine at the 100 ms scale.
    fn wait_exit(&mut self, targets: &[ProcKey], timeout: Duration) -> Vec<ProcKey> {
        let end = Instant::now() + timeout;
        loop {
            let alive: Vec<ProcKey> = targets
                .iter()
                .copied()
                .filter(|t| self.id.start_raw(t.pid) == Some(t.start_raw))
                .collect();
            if alive.is_empty() || Instant::now() >= end {
                return alive;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn container_stop(
        &mut self,
        _c: &ContainerRef,
        _timeout: Duration,
        _kill: bool,
    ) -> Result<(), ActionError> {
        Err(ActionError::Unsupported(
            "containers are stopped through the engine".into(),
        ))
    }

    fn container_restart(
        &mut self,
        _c: &ContainerRef,
        _timeout: Duration,
    ) -> Result<(), ActionError> {
        Err(ActionError::Unsupported(
            "containers are restarted through the engine".into(),
        ))
    }

    fn can_bind(&mut self, proto: Protocol, port: u16) -> bool {
        crate::can_bind(proto, port)
    }
}
