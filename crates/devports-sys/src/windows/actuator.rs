//! Windows actuator (spec 9.6): `WM_CLOSE` to visible top-level windows, the `__ctrl` console
//! helper, then `TerminateProcess`. Every step holds one process handle opened first and
//! verified against the planned creation time, so the pid cannot be reused meanwhile.

use std::time::{Duration, Instant};

use devports_core::error::ActionError;
use devports_core::model::{ProcKey, Protocol};
use devports_core::probe::{Actuator, ContainerRef, Signal};
use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, TRUE};
use windows_sys::Win32::System::Threading::{
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, TerminateProcess,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
};

use super::{Handle, creation_ticks, is_alive, open, start_ticks_alive};
use crate::sysinfo_procs::{exists, ppid};
use sysinfo::System;

const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_PARAMETER: u32 = 87;

/// Opens and verifies identity on the held handle.
fn open_verified(
    sys: Option<&mut System>,
    t: &ProcKey,
    access: u32,
) -> Result<Handle, ActionError> {
    match open(t.pid, access) {
        Ok(h) => {
            if !is_alive(&h) {
                return Err(ActionError::NotFound);
            }
            verify(&h, t)?;
            Ok(h)
        }
        // No process with this pid.
        Err(ERROR_INVALID_PARAMETER) => Err(ActionError::NotFound),
        // Denied: a protected process, or one that is exiting. Only a pid that no longer
        // exists is reported as gone; one that exists, or whose existence cannot be told, is
        // a permission issue.
        Err(ERROR_ACCESS_DENIED) if exists(sys, t.pid) == Some(false) => Err(ActionError::NotFound),
        Err(_) => Err(ActionError::PermissionDenied),
    }
}

fn verify(h: &Handle, t: &ProcKey) -> Result<(), ActionError> {
    match creation_ticks(h) {
        Some(c) if c == t.start_raw => Ok(()),
        Some(_) => Err(ActionError::IdentityChanged),
        None => Err(ActionError::NotFound),
    }
}

struct Post<'a> {
    pid: u32,
    handle: &'a Handle,
    key: ProcKey,
    posted: u32,
}

unsafe extern "system" fn post_close(hwnd: HWND, lparam: LPARAM) -> i32 {
    // SAFETY: lparam is the address of the `Post` that `close_windows` keeps alive for the call.
    let st = unsafe { &mut *(lparam as *mut Post) };
    let mut pid = 0u32;
    // SAFETY: hwnd is supplied by EnumWindows and `pid` is a valid out pointer.
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if pid != st.pid {
        return TRUE;
    }
    // Re-verify on the held handle right before posting.
    if !is_alive(st.handle) || verify(st.handle, &st.key).is_err() {
        return TRUE;
    }
    // SAFETY: plain calls on a window handle that may vanish; failure is harmless.
    if unsafe { IsWindowVisible(hwnd) } != 0 && unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) } != 0 {
        st.posted += 1;
    }
    TRUE
}

fn close_windows(handle: &Handle, key: ProcKey) -> u32 {
    let mut st = Post {
        pid: key.pid,
        handle,
        key,
        posted: 0,
    };
    // SAFETY: the callback only uses `st` through the pointer, and `st` outlives the call.
    unsafe { EnumWindows(Some(post_close), (&mut st as *mut Post) as LPARAM) };
    st.posted
}

pub(crate) struct OsActuator {
    /// Kept between calls: building a process table per check is slow.
    sys: Option<System>,
}

pub(crate) fn new() -> OsActuator {
    OsActuator {
        sys: System::new().ok(),
    }
}

impl OsActuator {
    fn refuse(&mut self, pid: u32) -> Result<(), ActionError> {
        let mut chain = vec![std::process::id()];
        while let Some(p) = chain.last().and_then(|p| ppid(self.sys.as_mut(), *p)) {
            if p == 0 || chain.contains(&p) || chain.len() > 64 {
                break;
            }
            chain.push(p);
        }
        if pid == 0 || pid == 4 || chain.contains(&pid) {
            return Err(ActionError::Refused(
                "System, devports and its ancestors are never signalled".into(),
            ));
        }
        Ok(())
    }
}

impl Actuator for OsActuator {
    fn signal(&mut self, target: &ProcKey, sig: Signal) -> Result<(), ActionError> {
        self.refuse(target.pid)?;
        if sig != Signal::Kill {
            // Without a plan the unit is the target alone: the narrowest console check.
            return self.close_gracefully(target, std::slice::from_ref(target));
        }
        let h = open_verified(
            self.sys.as_mut(),
            target,
            PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
        )?;
        // SAFETY: the handle is open with PROCESS_TERMINATE and identity was just verified.
        if unsafe { TerminateProcess(h.0, 1) } != 0 {
            return Ok(());
        }
        // SAFETY: reads the calling thread's last error.
        let err = unsafe { GetLastError() };
        if err == ERROR_ACCESS_DENIED && !is_alive(&h) {
            Err(ActionError::NotFound)
        } else if err == ERROR_ACCESS_DENIED {
            Err(ActionError::PermissionDenied)
        } else {
            Err(ActionError::Refused(format!(
                "TerminateProcess failed: {err}"
            )))
        }
    }

    fn signal_group(&mut self, _: u32, _: &ProcKey, _: Signal) -> Result<(), ActionError> {
        Err(ActionError::Unsupported(
            "Windows has no process groups to signal".into(),
        ))
    }

    fn close_gracefully(&mut self, target: &ProcKey, unit: &[ProcKey]) -> Result<(), ActionError> {
        self.refuse(target.pid)?;
        // Held until the end of this function, across the window post and the helper.
        let h = open_verified(self.sys.as_mut(), target, PROCESS_QUERY_LIMITED_INFORMATION)?;
        if close_windows(&h, *target) > 0 {
            return Ok(());
        }
        // No window: the binary's `__ctrl` helper sends CTRL_BREAK from a console of its own,
        // and only if every process on the target's console is part of this unit.
        verify(&h, target)?;
        let ok = std::env::current_exe()
            .ok()
            .and_then(|exe| {
                std::process::Command::new(exe)
                    .arg("__ctrl")
                    .arg(target.pid.to_string())
                    .args(unit.iter().map(|k| k.pid.to_string()))
                    // A refusal is expected and handled here; keep it off the user's screen.
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .ok()
            })
            .is_some_and(|s| s.success());
        if ok {
            Ok(())
        } else {
            Err(ActionError::Unsupported(
                "no window to close, and the console break was not sent".into(),
            ))
        }
    }

    fn wait_exit(&mut self, targets: &[ProcKey], timeout: Duration) -> Vec<ProcKey> {
        let end = Instant::now() + timeout;
        loop {
            let alive: Vec<ProcKey> = targets
                .iter()
                .copied()
                .filter(|t| start_ticks_alive(t.pid) == Some(t.start_raw))
                .collect();
            if alive.is_empty() || Instant::now() >= end {
                return alive;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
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
