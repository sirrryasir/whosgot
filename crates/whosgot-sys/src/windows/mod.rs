//! Windows: sockets from `listeners`, processes from `sysinfo`, stop through `WM_CLOSE`, the
//! console helper and `TerminateProcess` (spec 3.3, 3.4, 9.6).
//!
//! `start_raw` is the full FILETIME creation time (100 ns ticks since 1601) read with
//! `GetProcessTimes`, by the probe and the actuator alike.

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, GetProcessTimes, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION,
};

pub(crate) mod actuator;

pub(crate) use crate::sysinfo_procs::SysinfoProcs as OsProcs;

/// Seconds between 1601-01-01 and 1970-01-01.
pub(crate) const EPOCH_GAP_SECS: u64 = 11_644_473_600;

/// An open process handle, closed on drop. While it is open the pid cannot be reused.
pub(crate) struct Handle(pub HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle came from OpenProcess and is closed exactly once.
        unsafe { CloseHandle(self.0) };
    }
}

/// Opens with the given access. `Err` carries `GetLastError`.
pub(crate) fn open(pid: u32, access: u32) -> Result<Handle, u32> {
    // SAFETY: plain call; a null result is handled.
    let h = unsafe { OpenProcess(access, 0, pid) };
    if h.is_null() {
        // SAFETY: reads the calling thread's last error.
        Err(unsafe { windows_sys::Win32::Foundation::GetLastError() })
    } else {
        Ok(Handle(h))
    }
}

/// Creation time in FILETIME ticks.
pub(crate) fn creation_ticks(h: &Handle) -> Option<u64> {
    let z = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut c, mut e, mut k, mut u) = (z, z, z, z);
    // SAFETY: all four out pointers are valid FILETIMEs and the handle is open.
    if unsafe { GetProcessTimes(h.0, &mut c, &mut e, &mut k, &mut u) } == 0 {
        return None;
    }
    Some((u64::from(c.dwHighDateTime) << 32) | u64::from(c.dwLowDateTime))
}

/// False once the process has exited, even while a handle to it is still open.
pub(crate) fn is_alive(h: &Handle) -> bool {
    const STILL_ACTIVE: u32 = 259;
    let mut code = 0u32;
    // SAFETY: `code` is a valid out pointer and the handle is open.
    unsafe { GetExitCodeProcess(h.0, &mut code) != 0 && code == STILL_ACTIVE }
}

/// Creation ticks of a live process, `None` when it is gone or cannot be opened.
pub(crate) fn start_ticks_alive(pid: u32) -> Option<u64> {
    let h = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    if is_alive(&h) {
        creation_ticks(&h)
    } else {
        None
    }
}

pub(crate) fn elevated() -> bool {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: `token` is a valid out pointer and the pseudo handle needs no cleanup.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return false;
    }
    let mut e = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut len = 0u32;
    // SAFETY: the buffer is a TOKEN_ELEVATION of the size passed, `token` is open and closed below.
    let ok = unsafe {
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            (&mut e as *mut TOKEN_ELEVATION).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        );
        CloseHandle(token);
        ok
    };
    ok != 0 && e.TokenIsElevated != 0
}

/// Windows has no uid; identity is the SID, which the probe leaves to `user`.
pub(crate) fn uid() -> Option<u32> {
    None
}

/// The current user's SID string, the same form the process probe puts in
/// `RawProcess::user`, so stop planning can compare ownership. `None` (no process of this
/// user counts as mine) when it cannot be read or is not a SID.
pub(crate) fn user() -> Option<String> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let pid = Pid::from_u32(std::process::id());
    let mut sys = System::new().ok()?;
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing().with_user(UpdateKind::Always),
    );
    crate::sid::parse(&sys.process(pid)?.user_id()?.to_string())
}
