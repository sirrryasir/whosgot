//! macOS: sockets from `listeners`, processes from `sysinfo`, signals through `kill` after a
//! start-time re-check (spec 3.3, 3.4).

pub(crate) mod actuator;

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

/// BSD info through `proc_pidinfo(PROC_PIDTBSDINFO)`: microsecond start time, parent, zombie flag.
pub(crate) struct Bsd {
    pub start_micros: u64,
    pub ppid: u32,
    pub zombie: bool,
}

pub(crate) fn bsd(pid: u32) -> Option<Bsd> {
    use libproc::bsd_info::BSDInfo;
    use libproc::proc_pid::pidinfo;
    let i = pidinfo::<BSDInfo>(i32::try_from(pid).ok()?, 0).ok()?;
    Some(Bsd {
        start_micros: i.pbi_start_tvsec * 1_000_000 + i.pbi_start_tvusec,
        ppid: i.pbi_ppid,
        zombie: i.pbi_status == 5, // SZOMB
    })
}
