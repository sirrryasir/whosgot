//! `devports __ctrl <pid> [unit pids...]` (hidden, spec 9.6): a short-lived helper that
//! attaches to the target's console and sends CTRL_BREAK, so the caller's own console is left
//! alone. The break reaches every process on that console, so it is sent only when all of them
//! belong to the unit being stopped; otherwise the helper fails and the caller falls back to
//! TerminateProcess after the grace period.
//!
//! The limit, which cannot be closed from outside: Windows has no way to send the break to a
//! list of processes, only to everything on the console at that moment. The list is read right
//! before the break, so a process that attaches in the microseconds between the two still
//! receives it. In practice that needs a program starting on a console that holds nothing but
//! the dev server; a console with a shell or anything else outside the stop never gets a break.

use super::Outcome;

/// True when every process attached to the console, other than this helper, is the target or
/// another process of the unit. An empty or unreadable list never allows a break.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn break_allowed(attached: &[u32], target: u32, unit: &[u32], helper: u32) -> bool {
    let mut others = attached.iter().copied().filter(|p| *p != helper).peekable();
    others.peek().is_some()
        && attached.contains(&target)
        && others.all(|p| p == target || unit.contains(&p))
}

#[cfg(windows)]
pub fn run(pid: u32, unit: &[u32]) -> Outcome {
    use crate::error::CliError;
    use windows_sys::Win32::System::Console::{
        AttachConsole, CTRL_BREAK_EVENT, FreeConsole, GenerateConsoleCtrlEvent,
        GetConsoleProcessList, SetConsoleCtrlHandler,
    };
    const MAX: u32 = 1024;
    let mut buf = [0u32; MAX as usize];
    // SAFETY: plain Win32 calls with value arguments and one out buffer of MAX entries. This
    // process exists only to make them: it detaches from its own console, attaches to the
    // target's, ignores the event itself and sends it to the console's process group.
    let sent = unsafe {
        FreeConsole();
        if AttachConsole(pid) == 0 {
            false
        } else {
            SetConsoleCtrlHandler(None, 1);
            let n = GetConsoleProcessList(buf.as_mut_ptr(), MAX);
            // shortcut: a process attaching between this list and the event still gets the
            // break (see the module notes); upgrade if the unit is ever put in a job object.
            let ok = n > 0
                && n <= MAX
                && break_allowed(&buf[..n as usize], pid, unit, std::process::id())
                && GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, 0) != 0;
            FreeConsole();
            ok
        }
    };
    if sent {
        Ok(0)
    } else {
        Err(CliError::unexpected(format!(
            "not sending CTRL_BREAK to the console of pid {pid}: it is shared with processes outside the stop, or cannot be read"
        )))
    }
}

#[cfg(not(windows))]
pub fn run(_pid: u32, _unit: &[u32]) -> Outcome {
    Err(crate::error::CliError::unexpected(
        "__ctrl is only used on Windows.",
    ))
}

#[cfg(test)]
mod tests {
    use super::break_allowed;

    const HELPER: u32 = 9;

    #[test]
    fn stop_ctrl_break_sent_when_console_holds_only_the_unit() {
        assert!(break_allowed(&[301, 303, HELPER], 301, &[301, 303], HELPER));
        assert!(break_allowed(&[301, HELPER], 301, &[301], HELPER));
    }

    #[test]
    fn stop_ctrl_break_refused_when_console_is_shared() {
        // The user's shell (100) and another dev server (400) share the terminal.
        assert!(!break_allowed(&[100, 301, HELPER], 301, &[301], HELPER));
        assert!(!break_allowed(&[301, 400, HELPER], 301, &[301], HELPER));
    }

    #[test]
    fn stop_ctrl_break_refused_on_empty_or_foreign_list() {
        assert!(!break_allowed(&[], 301, &[301], HELPER));
        assert!(!break_allowed(&[HELPER], 301, &[301], HELPER));
        // The target is not on this console at all.
        assert!(!break_allowed(&[303, HELPER], 301, &[301, 303], HELPER));
    }
}
