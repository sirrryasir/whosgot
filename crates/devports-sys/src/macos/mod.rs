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

/// Running as x86_64 under Rosetta on an Apple silicon Mac (`sysctl.proc_translated`).
pub(crate) fn translated() -> bool {
    let mut v: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>();
    // SAFETY: the name is a NUL-terminated literal, `v` and `len` are valid for writes and
    // `len` holds the size of `v`; no new value is set.
    let r = unsafe {
        libc::sysctlbyname(
            c"sysctl.proc_translated".as_ptr(),
            (&raw mut v).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    r == 0 && v == 1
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
