//! ctrl-c for `wait` and the stop flow (spec 5.2: exit 130). The first ctrl-c sets a flag the
//! command checks at a safe point: `wait` stops waiting, a stop finishes the unit it is running
//! and writes the actions log. A second ctrl-c ends the process at once.

use std::sync::atomic::{AtomicBool, Ordering};

static HIT: AtomicBool = AtomicBool::new(false);

/// ctrl-c was pressed since the guard was installed.
pub fn hit() -> bool {
    HIT.load(Ordering::SeqCst)
}

/// What the handler does on a ctrl-c: the first one only records it.
fn on_interrupt() -> bool {
    !HIT.swap(true, Ordering::SeqCst)
}

#[cfg(unix)]
mod imp {
    pub struct Guard {
        old: Option<libc::sigaction>,
    }

    extern "C" fn on_sigint(_: libc::c_int) {
        if !super::on_interrupt() {
            // SAFETY: `_exit` is async-signal-safe.
            unsafe { libc::_exit(crate::error::INTERRUPTED) }
        }
    }

    pub fn install() -> Guard {
        // SAFETY: `act` and `prev` are plain structs owned here; the handler only touches an
        // atomic and calls `_exit`, both async-signal-safe.
        unsafe {
            let mut act: libc::sigaction = std::mem::zeroed();
            act.sa_sigaction = on_sigint as extern "C" fn(libc::c_int) as libc::sighandler_t;
            act.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&raw mut act.sa_mask);
            let mut prev: libc::sigaction = std::mem::zeroed();
            let ok = libc::sigaction(libc::SIGINT, &raw const act, &raw mut prev) == 0;
            Guard {
                old: ok.then_some(prev),
            }
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            if let Some(prev) = &self.old {
                // SAFETY: `prev` is what the kernel gave back for SIGINT.
                unsafe {
                    libc::sigaction(libc::SIGINT, prev, std::ptr::null_mut());
                }
            }
        }
    }
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::System::Console::{
        CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler,
    };
    use windows_sys::core::BOOL;

    pub struct Guard;

    unsafe extern "system" fn on_ctrl(kind: u32) -> BOOL {
        // The second ctrl-c falls through to the default handler, which ends the process.
        BOOL::from((kind == CTRL_C_EVENT || kind == CTRL_BREAK_EVENT) && super::on_interrupt())
    }

    pub fn install() -> Guard {
        // SAFETY: `on_ctrl` matches the handler signature and lives for the whole process.
        unsafe {
            SetConsoleCtrlHandler(Some(on_ctrl), 1);
        }
        Guard
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            // SAFETY: removes the handler added in `install`.
            unsafe {
                SetConsoleCtrlHandler(Some(on_ctrl), 0);
            }
        }
    }
}

/// Catches ctrl-c until the returned guard is dropped.
pub use imp::install;
