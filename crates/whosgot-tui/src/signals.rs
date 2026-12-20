//! Termination signals reach the UI loop as events, so the terminal is put back before the
//! process ends (spec 4.11), and ctrl-z stops the process (spec 4.10).

use std::sync::mpsc::Sender;

use crate::app::Event;

/// A Windows console event as the Unix signal number the exit code is built from (128 + n):
/// ctrl-c and ctrl-break are SIGINT (exit 130), closing the console, logoff and shutdown are
/// SIGHUP (exit 129).
#[cfg_attr(not(windows), allow(dead_code))]
fn console_signal(kind: u32) -> i32 {
    match kind {
        0 | 1 => 2,
        _ => 1,
    }
}

#[cfg(unix)]
mod imp {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
    use std::thread::JoinHandle;
    use std::time::Duration;

    use super::{Event, Sender};

    static PENDING: AtomicI32 = AtomicI32::new(0);
    const SIGNALS: [libc::c_int; 3] = [libc::SIGTERM, libc::SIGINT, libc::SIGHUP];

    extern "C" fn on_signal(sig: libc::c_int) {
        PENDING.store(sig, Ordering::SeqCst);
    }

    /// Keeps the handlers installed and the forwarding thread alive; dropping it puts the old
    /// handlers back.
    pub struct Watch {
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
        old: Vec<(libc::c_int, libc::sigaction)>,
    }

    pub fn watch(tx: Sender<Event>) -> Watch {
        let mut old = Vec::new();
        for sig in SIGNALS {
            // SAFETY: `act` and `prev` are plain structs owned here; the handler only stores
            // into an atomic, which is async-signal-safe.
            unsafe {
                let mut act: libc::sigaction = std::mem::zeroed();
                act.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
                act.sa_flags = libc::SA_RESTART;
                libc::sigemptyset(&raw mut act.sa_mask);
                let mut prev: libc::sigaction = std::mem::zeroed();
                if libc::sigaction(sig, &raw const act, &raw mut prev) == 0 {
                    old.push((sig, prev));
                }
            }
        }
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            while !flag.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(100));
                let sig = PENDING.swap(0, Ordering::SeqCst);
                if sig != 0 && tx.send(Event::Signal(sig)).is_err() {
                    break;
                }
            }
        });
        Watch {
            stop,
            thread: Some(thread),
            old,
        }
    }

    impl Drop for Watch {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
            for (sig, prev) in &self.old {
                // SAFETY: `prev` is what the kernel gave back for this signal.
                unsafe {
                    libc::sigaction(*sig, prev, std::ptr::null_mut());
                }
            }
        }
    }

    /// ctrl-z: stop this process until the shell continues it.
    pub fn suspend() {
        // SAFETY: raising a signal on ourselves has no memory effects.
        unsafe {
            libc::raise(libc::SIGTSTP);
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::sync::Mutex;

    use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
    use windows_sys::core::BOOL;

    use super::{Event, Sender};

    static TX: Mutex<Option<Sender<Event>>> = Mutex::new(None);

    unsafe extern "system" fn on_ctrl(kind: u32) -> BOOL {
        if let Ok(g) = TX.lock()
            && let Some(tx) = g.as_ref()
        {
            let _ = tx.send(Event::Signal(super::console_signal(kind)));
        }
        1
    }

    pub struct Watch;

    pub fn watch(tx: Sender<Event>) -> Watch {
        if let Ok(mut g) = TX.lock() {
            *g = Some(tx);
        }
        // SAFETY: `on_ctrl` matches the handler signature and lives for the whole process.
        unsafe {
            SetConsoleCtrlHandler(Some(on_ctrl), 1);
        }
        Watch
    }

    impl Drop for Watch {
        fn drop(&mut self) {
            // SAFETY: removes the handler added in `watch`.
            unsafe {
                SetConsoleCtrlHandler(Some(on_ctrl), 0);
            }
            if let Ok(mut g) = TX.lock() {
                *g = None;
            }
        }
    }

    /// Windows has no job control: ctrl-z does nothing.
    pub fn suspend() {}
}

/// The browser demo of the docs site (site/demo): no signals and no job control.
#[cfg(not(any(unix, windows)))]
mod imp {
    use super::{Event, Sender};

    pub fn watch(_: Sender<Event>) {}

    pub fn suspend() {}
}

pub use imp::{suspend, watch};

#[cfg(test)]
mod tests {
    #[test]
    fn console_events_exit_like_their_unix_signals() {
        // CTRL_C_EVENT, CTRL_BREAK_EVENT, CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT
        let codes: Vec<i32> = [0, 1, 2, 5, 6]
            .into_iter()
            .map(|k| 128 + super::console_signal(k))
            .collect();
        assert_eq!(codes, [130, 130, 129, 129, 129]);
    }
}
