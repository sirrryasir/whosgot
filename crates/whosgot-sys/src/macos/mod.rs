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

/// BSD info through `proc_pidinfo(PROC_PIDTBSDINFO)`: microsecond start time, parent, process
/// group, zombie flag.
pub(crate) struct Bsd {
    pub start_micros: u64,
    pub ppid: u32,
    pub pgid: u32,
    pub zombie: bool,
}

pub(crate) fn bsd(pid: u32) -> Option<Bsd> {
    use libproc::bsd_info::BSDInfo;
    use libproc::proc_pid::pidinfo;
    let i = pidinfo::<BSDInfo>(i32::try_from(pid).ok()?, 0).ok()?;
    Some(Bsd {
        start_micros: i.pbi_start_tvsec * 1_000_000 + i.pbi_start_tvusec,
        ppid: i.pbi_ppid,
        pgid: i.pbi_pgid,
        zombie: i.pbi_status == 5, // SZOMB
    })
}

// The macOS `kinfo_proc` is 648 bytes on arm64 and x86_64; a different mirror would misread
// the kernel's array, so the build stops instead.
const _: () = assert!(std::mem::size_of::<libproc::kinfo::KinfoProc>() == 648);

/// Every member of process group `pgid`, from the kernel (`sysctl` `KERN_PROC_PGRP`). It
/// answers for every user's processes, where `proc_pidinfo` may refuse. `None`: unreadable.
pub(crate) fn group_members(pgid: u32) -> Option<Vec<u32>> {
    use libproc::kinfo::KinfoProc;
    let entry = std::mem::size_of::<KinfoProc>();
    let mut mib = [
        libc::CTL_KERN,
        libc::KERN_PROC,
        libc::KERN_PROC_PGRP,
        libc::c_int::try_from(pgid).ok()?,
    ];
    // The group can grow between the size query and the read: retry a few times on ENOMEM.
    for _ in 0..4 {
        let mut size = 0usize;
        // SAFETY: a null buffer asks only for the size, written to `size`.
        let r = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                4,
                std::ptr::null_mut(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if r != 0 {
            return None;
        }
        let cap = size / entry + 8;
        // SAFETY: `KinfoProc` is plain repr(C) data (integers and raw pointers never
        // dereferenced); all zeroes is a valid value.
        let mut buf: Vec<KinfoProc> = vec![unsafe { std::mem::zeroed() }; cap];
        let mut len = cap * entry;
        // SAFETY: `buf` holds `len` writable bytes; the kernel writes at most that many and
        // reports how many in `len`.
        let r = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                4,
                buf.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if r != 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOMEM) {
                continue;
            }
            return None;
        }
        buf.truncate(len / entry);
        return live_members(
            buf.iter()
                .map(|k| (k.kp_proc.p_pid, k.kp_eproc.e_pgid, k.kp_proc.p_stat)),
            pgid,
        );
    }
    None
}

/// `SZOMB` in `kp_proc.p_stat`.
const SZOMB: i8 = 5;

/// The live members among the kernel's (pid, pgid, state) entries for group `pgid`. Every
/// entry must be in that group; anything else means a misread and rejects the listing.
/// Zombies are left out whatever group they report: XNU may report `e_pgid` 0 for one that
/// already left its group, and a zombie has exited, so a group signal cannot reach it and a
/// stop plan has nothing to judge (its pid stays taken until reaped, so it cannot be reused
/// by a live process meanwhile).
fn live_members(entries: impl Iterator<Item = (i32, i32, i8)>, pgid: u32) -> Option<Vec<u32>> {
    entries
        .filter(|(_, _, stat)| *stat != SZOMB)
        .map(|(pid, g, _)| {
            (u32::try_from(g).ok() == Some(pgid))
                .then(|| u32::try_from(pid).ok())
                .flatten()
        })
        .collect()
}

/// Established TCP connections by local port, one per connection. The `listeners` crate
/// returns a set, so two connections to one port held by one process would count once.
pub(crate) fn established(pids: &[u32]) -> std::collections::HashMap<u16, u32> {
    use libproc::bsd_info::BSDInfo;
    use libproc::file_info::{ListFDs, ProcFDType, pidfdinfo};
    use libproc::net_info::{SocketFDInfo, SocketInfoKind, TcpSIState};
    use libproc::proc_pid::{listpidinfo, pidinfo};
    // (local port, foreign port, local address, foreign address): a socket that several
    // processes share (inherited across fork) is one connection.
    let mut seen = std::collections::HashSet::new();
    for &pid in pids {
        let Ok(p) = i32::try_from(pid) else { continue };
        let Ok(info) = pidinfo::<BSDInfo>(p, 0) else {
            continue;
        };
        let Ok(fds) = listpidinfo::<ListFDs>(p, info.pbi_nfiles as usize) else {
            continue;
        };
        for fd in fds {
            if !matches!(ProcFDType::from(fd.proc_fdtype), ProcFDType::Socket) {
                continue;
            }
            let Ok(s) = pidfdinfo::<SocketFDInfo>(p, fd.proc_fd) else {
                continue;
            };
            if !matches!(SocketInfoKind::from(s.psi.soi_kind), SocketInfoKind::Tcp) {
                continue;
            }
            // SAFETY: `soi_kind` is TCP, so the kernel filled the `pri_tcp` member; both
            // address members are 16 plain bytes, valid for either family.
            let (tcp, laddr, faddr) = unsafe {
                let t = s.psi.soi_proto.pri_tcp;
                (
                    t,
                    t.tcpsi_ini.insi_laddr.ina_6.s6_addr,
                    t.tcpsi_ini.insi_faddr.ina_6.s6_addr,
                )
            };
            if tcp.tcpsi_state != TcpSIState::Established as i32 {
                continue;
            }
            // Ports are in network order in the low 16 bits.
            let port = |v: i32| u16::from_be(v as u16);
            let ini = tcp.tcpsi_ini;
            seen.insert((port(ini.insi_lport), port(ini.insi_fport), laddr, faddr));
        }
    }
    let mut out = std::collections::HashMap::new();
    for (lport, ..) in seen {
        *out.entry(lport).or_insert(0) += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_group_listing_skips_zombies_and_rejects_strangers() {
        let run = 2;
        // A zombie reporting group 0 does not poison the listing and is not a member.
        let e = [
            (10, 10, run),
            (11, 10, run),
            (12, 0, SZOMB),
            (13, 10, SZOMB),
        ];
        assert_eq!(live_members(e.into_iter(), 10), Some(vec![10, 11]));
        // A live entry in another group (or group 0) means a misread: unknown.
        assert_eq!(
            live_members([(10, 10, run), (11, 0, run)].into_iter(), 10),
            None
        );
        assert_eq!(
            live_members([(10, 10, run), (11, 7, run)].into_iter(), 10),
            None
        );
    }
}
