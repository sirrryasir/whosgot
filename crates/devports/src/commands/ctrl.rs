//! `devports __ctrl <pid>` (hidden, spec 9.6): a short-lived helper that attaches to the
//! target's console and sends CTRL_BREAK, so the caller's own console is left alone.

use super::Outcome;

#[cfg(windows)]
pub fn run(pid: u32) -> Outcome {
    use crate::error::CliError;
    use windows_sys::Win32::System::Console::{
        AttachConsole, CTRL_BREAK_EVENT, FreeConsole, GenerateConsoleCtrlEvent,
        SetConsoleCtrlHandler,
    };
    // SAFETY: plain Win32 calls with value arguments. This process exists only to make
    // them: it detaches from its own console, attaches to the target's, ignores the event
    // itself and sends it to the console's process group.
    let sent = unsafe {
        FreeConsole();
        if AttachConsole(pid) == 0 {
            false
        } else {
            SetConsoleCtrlHandler(None, 1);
            let ok = GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, 0) != 0;
            FreeConsole();
            ok
        }
    };
    if sent {
        Ok(0)
    } else {
        Err(CliError::unexpected(format!(
            "cannot send CTRL_BREAK to the console of pid {pid}"
        )))
    }
}

#[cfg(not(windows))]
pub fn run(_pid: u32) -> Outcome {
    Err(crate::error::CliError::unexpected(
        "__ctrl is only used on Windows.",
    ))
}
