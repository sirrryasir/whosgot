//! Process reader for macOS and Windows, on `sysinfo` (spec 3.4: it saves the PEB read and
//! `KERN_PROCARGS2` parsing). `start_raw` is the process start in seconds since the epoch.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use devports_core::model::{Field, RestrictCause};
use devports_core::raw::RawProcess;
use sysinfo::{Pid, Process, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

use crate::VALUE_ALLOWLIST;
use crate::listeners_probe::Procs;

pub(crate) struct SysinfoProcs {
    sys: Option<System>,
    /// This user, to tell a refusal by another user from a protected process of this user.
    me_uid: Option<u32>,
    me_user: Option<String>,
}

impl SysinfoProcs {
    pub fn new() -> Self {
        Self {
            sys: System::new().ok(),
            me_uid: crate::os::uid(),
            me_user: crate::os::user(),
        }
    }
}

/// The start stamp the actuator compares: microseconds on macOS (libproc), 100 ns FILETIME
/// ticks on Windows (GetProcessTimes). Falls back to sysinfo's seconds scaled to the same
/// unit, which only happens for a process the OS will not let us open (the actuator cannot
/// signal it either). macOS also gives the process group from the same call; Windows has none.
fn stamp(pid: u32, secs: u64) -> (u64, SystemTime, Option<u32>) {
    #[cfg(target_os = "macos")]
    {
        let bsd = crate::macos::bsd(pid);
        let micros = bsd.as_ref().map_or(secs * 1_000_000, |b| b.start_micros);
        let pgid = bsd.map(|b| b.pgid).filter(|g| *g > 0);
        (micros, UNIX_EPOCH + Duration::from_micros(micros), pgid)
    }
    #[cfg(windows)]
    {
        let ticks = crate::windows::start_ticks_alive(pid)
            .unwrap_or((secs + crate::windows::EPOCH_GAP_SECS) * 10_000_000);
        let since_epoch = ticks.saturating_sub(crate::windows::EPOCH_GAP_SECS * 10_000_000);
        (
            ticks,
            UNIX_EPOCH + Duration::from_nanos(since_epoch * 100),
            None,
        )
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = pid;
        (secs, UNIX_EPOCH + Duration::from_secs(secs), None)
    }
}

fn basic(pid: &Pid, p: &Process) -> RawProcess {
    let (start_raw, started_at, pgid) = stamp(pid.as_u32(), p.start_time());
    RawProcess {
        pid: pid.as_u32(),
        ppid: p.parent().map(Pid::as_u32),
        start_raw,
        started_at: Some(started_at),
        name: p.name().to_string_lossy().into_owned(),
        title: None,
        exe: None,
        exe_deleted: false,
        cmdline: None,
        cwd: None,
        cwd_deleted: false,
        user: None,
        uid: None,
        pgid,
        sid: None,
        tty: None,
        env_markers: Vec::new(),
        cgroup: None,
        cpu_time: None,
        rss_bytes: None,
        restricted: Default::default(),
    }
}

/// One process refreshed in `sys`, which the caller keeps between calls.
#[cfg(windows)]
fn one(sys: &mut System, pid: u32) -> Option<&Process> {
    let id = Pid::from_u32(pid);
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[id]),
        true,
        ProcessRefreshKind::nothing(),
    );
    sys.process(id)
}

/// Whether a process with this pid exists, whether or not it can be queried. `None` when the
/// process table cannot be read at all (unknown, never "gone").
#[cfg(windows)]
pub(crate) fn exists(sys: Option<&mut System>, pid: u32) -> Option<bool> {
    Some(one(sys?, pid).is_some())
}

#[cfg(windows)]
pub(crate) fn ppid(sys: Option<&mut System>, pid: u32) -> Option<u32> {
    one(sys?, pid)?.parent().map(Pid::as_u32)
}

impl Procs for SysinfoProcs {
    #[cfg(target_os = "macos")]
    fn established(&mut self, pids: &[u32]) -> Option<std::collections::HashMap<u16, u32>> {
        Some(crate::macos::established(pids))
    }

    /// `proc_pidinfo` may refuse another user's process, leaving its group unknown; the
    /// kernel's group listing does not.
    #[cfg(target_os = "macos")]
    fn group_members(&mut self, pgid: u32) -> crate::listeners_probe::GroupMembers {
        crate::macos::group_members(pgid).map_or(
            crate::listeners_probe::GroupMembers::Unknown,
            crate::listeners_probe::GroupMembers::Kernel,
        )
    }

    #[cfg(target_os = "macos")]
    fn read_one(&mut self, pid: u32) -> Option<RawProcess> {
        let sys = self.sys.as_mut()?;
        let id = Pid::from_u32(pid);
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[id]),
            true,
            ProcessRefreshKind::nothing(),
        );
        sys.process(id).map(|p| basic(&id, p))
    }

    fn list(&mut self) -> Vec<RawProcess> {
        let Some(sys) = self.sys.as_mut() else {
            return Vec::new();
        };
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing(),
        );
        sys.processes()
            .iter()
            .map(|(pid, p)| basic(pid, p))
            .collect()
    }

    fn detail(&mut self, r: &mut RawProcess, markers: &[String]) -> bool {
        let Some(sys) = self.sys.as_mut() else {
            return true;
        };
        let id = Pid::from_u32(r.pid);
        let kind = ProcessRefreshKind::nothing()
            .with_exe(UpdateKind::OnlyIfNotSet)
            .with_cmd(UpdateKind::OnlyIfNotSet)
            .with_cwd(UpdateKind::OnlyIfNotSet)
            .with_environ(UpdateKind::OnlyIfNotSet)
            .with_user(UpdateKind::OnlyIfNotSet)
            .with_memory()
            .with_cpu();
        sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[id]), true, kind);
        let Some(p) = sys.process(id) else {
            return false;
        };
        let mut missing = Vec::new();
        match p.exe() {
            Some(e) => r.exe = Some(PathBuf::from(e)),
            None => missing.push(Field::Exe),
        }
        let cmd: Vec<String> = p
            .cmd()
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        if cmd.is_empty() {
            missing.push(Field::Cmdline);
        } else {
            r.cmdline = Some(cmd);
        }
        match p.cwd() {
            Some(c) => r.cwd = Some(PathBuf::from(c)),
            None => missing.push(Field::Cwd),
        }
        if p.environ().is_empty() {
            missing.push(Field::EnvMarkers);
        }
        for e in p.environ() {
            let e = e.to_string_lossy();
            let Some((name, value)) = e.split_once('=') else {
                continue;
            };
            if markers.iter().any(|m| m == name) && !r.env_markers.iter().any(|(n, _)| n == name) {
                let keep = VALUE_ALLOWLIST.contains(&name).then(|| value.to_string());
                r.env_markers.push((name.to_string(), keep));
            }
        }
        let id = p.user_id().map(|u| u.to_string());
        r.uid = id.as_deref().and_then(|u| u.parse().ok());
        if r.uid.is_none() {
            // Windows: the SID string, the same form as `HostInfo::user`.
            r.user = id.as_deref().and_then(crate::sid::parse);
        }
        r.rss_bytes = Some(p.memory());
        r.cpu_time = Some(Duration::from_millis(p.accumulated_cpu_time()));
        if !missing.is_empty() {
            let mine = crate::sid::owner_is_me(
                r.uid,
                r.user.as_deref(),
                self.me_uid,
                self.me_user.as_deref(),
            );
            r.restricted.is_restricted = true;
            // Unknown owner: most likely another user's process, as before.
            r.restricted.cause = Some(crate::refusal_cause(mine, RestrictCause::OtherUser));
            r.restricted.missing.extend(missing);
        }
        true
    }
}
