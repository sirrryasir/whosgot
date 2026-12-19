//! The interactive port manager (spec section 4). `App` is a pure state machine; `run` wires it
//! to the terminal, an input thread and the engine thread.

mod app;
mod input;
mod keymap;
mod launch;
mod signals;
mod state;
mod theme;
mod views;
mod worker;

use std::io::{Write, stdout};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use crossterm::event::{
    DisableFocusChange, DisableMouseCapture, EnableFocusChange, EnableMouseCapture,
};
use crossterm::terminal::{
    BeginSynchronizedUpdate, EndSynchronizedUpdate, EnterAlternateScreen, LeaveAlternateScreen,
    disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use whosgot_core::engine::Engine;

pub use app::{App, Command, Event, HttpProbe, ProbeReply, TuiOptions};
pub use launch::open_browser;
pub use state::{ViewMode, exposure_rank, state_rank};
pub use theme::{Role, Theme, color_enabled, color_from_env};
pub use views::{MIN_HEIGHT, MIN_WIDTH, draw, render};
pub use worker::stop_hint;

use worker::Request;

/// Puts the terminal back: raw mode off, main screen, mouse and focus reporting off, cursor shown.
fn restore() {
    let _ = disable_raw_mode();
    let _ = crossterm::execute!(
        stdout(),
        DisableMouseCapture,
        DisableFocusChange,
        LeaveAlternateScreen,
        crossterm::cursor::Show
    );
}

struct Guard;

impl Guard {
    fn enter(mouse: bool) -> anyhow::Result<Self> {
        enable_raw_mode()?;
        let guard = Self;
        crossterm::execute!(stdout(), EnterAlternateScreen, EnableFocusChange)?;
        if mouse {
            crossterm::execute!(stdout(), EnableMouseCapture)?;
        }
        Ok(guard)
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        restore();
    }
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Clipboard through the terminal (OSC 52), and the platform tool for terminals that ignore it.
fn copy(text: &str, wsl: bool) {
    let mut out = stdout();
    let _ = write!(out, "\x1b]52;c;{}\x07", base64(text.as_bytes()));
    let _ = out.flush();
    launch::copy_with_tool(text, wsl);
}

type Hook = Box<dyn Fn(&std::panic::PanicHookInfo<'_>) + Sync + Send + 'static>;

/// Our panic hook for the life of `run` (spec 9.5): restore the terminal, write the panic and a
/// backtrace to the log file, print one line naming it. Dropping it puts the previous hook back.
struct PanicHook {
    prev: Arc<Hook>,
}

impl PanicHook {
    fn install(log: Option<PathBuf>) -> Self {
        let prev: Arc<Hook> = Arc::new(std::panic::take_hook());
        let chained = Arc::clone(&prev);
        std::panic::set_hook(Box::new(move |info| {
            restore();
            match log.as_deref().filter(|p| write_panic(p, info).is_ok()) {
                Some(p) => eprintln!(
                    "whosgot stopped on an internal error. Details are in {}",
                    p.display()
                ),
                None => chained(info),
            }
        }));
        Self { prev }
    }
}

impl Drop for PanicHook {
    fn drop(&mut self) {
        // The hook cannot change while this thread panics; the process is ending then anyway.
        if std::thread::panicking() {
            return;
        }
        drop(std::panic::take_hook());
        let prev = Arc::clone(&self.prev);
        std::panic::set_hook(Box::new(move |info| prev(info)));
    }
}

fn write_panic(path: &Path, info: &std::panic::PanicHookInfo<'_>) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    let when = humantime::format_rfc3339_seconds(std::time::SystemTime::now());
    writeln!(
        f,
        "{when} panic: {info}\n{}",
        std::backtrace::Backtrace::force_capture()
    )
}

/// Why `run` returned. The terminal is already restored in every case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Quit,
    /// The user asked to restart elevated (spec 4.12): the caller runs whosgot again.
    Elevate,
    /// A termination signal arrived; the caller exits as that signal would.
    Signal(i32),
}

/// ctrl-z: give the terminal back, stop until the shell continues us, take it again.
fn suspend(
    terminal: &mut Terminal<CrosstermBackend<std::io::Stdout>>,
    mouse: bool,
) -> anyhow::Result<()> {
    restore();
    signals::suspend();
    enable_raw_mode()?;
    crossterm::execute!(stdout(), EnterAlternateScreen, EnableFocusChange)?;
    if mouse {
        crossterm::execute!(stdout(), EnableMouseCapture)?;
    }
    // A new terminal has empty buffers, so the next draw writes every cell. (`Terminal::clear`
    // asks the terminal for the cursor position, which some do not answer.)
    crossterm::execute!(
        stdout(),
        crossterm::terminal::Clear(crossterm::terminal::ClearType::All)
    )?;
    *terminal = Terminal::new(CrosstermBackend::new(stdout()))?;
    Ok(())
}

fn worker_failure(worker: std::thread::JoinHandle<()>) -> anyhow::Error {
    match worker.join() {
        Ok(()) => anyhow::anyhow!("the engine thread stopped, so the list can no longer refresh"),
        Err(p) => {
            let msg = p
                .downcast_ref::<&str>()
                .map(|s| (*s).to_string())
                .or_else(|| p.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown error".into());
            anyhow::anyhow!("the engine thread failed: {msg}")
        }
    }
}

/// Runs the TUI until the user quits. `engine` moves to the refresh thread and `stopper`, a
/// second engine on the same config, to the stop thread.
pub fn run(engine: Engine, stopper: Engine, opts: TuiOptions) -> anyhow::Result<Exit> {
    let _hook = PanicHook::install(opts.log_path.clone());
    let guard = Guard::enter(opts.mouse)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout()))?;
    let (tx, rx) = channel::<Event>();
    let _signals = signals::watch(tx.clone());
    let input_tx = tx.clone();
    std::thread::spawn(move || {
        while let Ok(e) = crossterm::event::read() {
            if let Some(ev) = input::from_terminal(e)
                && input_tx.send(ev).is_err()
            {
                break;
            }
        }
    });
    let refresh = opts.refresh;
    let probe = opts.http_probe.clone();
    let (req, worker, stops) = worker::spawn(engine, stopper, refresh, probe, tx);
    let mut app = App::new(opts);
    let (w, h) = crossterm::terminal::size()?;
    app.handle(Event::Resize(w, h));
    let mut exit = Exit::Quit;
    let mut running = true;
    while running {
        if worker.is_finished() {
            // A stop that is running ends its unit and is logged before the process exits.
            drop(guard);
            let err = worker_failure(worker);
            stops.end(&req);
            return Err(err);
        }
        // Nothing is drawn while the terminal is unfocused; the next focus catches up (4.11).
        if app.take_dirty() {
            crossterm::execute!(stdout(), BeginSynchronizedUpdate)?;
            terminal.draw(|f| render(&app, f))?;
            crossterm::execute!(stdout(), EndSynchronizedUpdate)?;
        }
        let wait = if app.animating() {
            Duration::from_millis(250)
        } else {
            Duration::from_secs(1)
        };
        let ev = match rx.recv_timeout(wait) {
            Ok(e) => e,
            Err(RecvTimeoutError::Timeout) => Event::Tick(Instant::now()),
            Err(RecvTimeoutError::Disconnected) => break,
        };
        if let Event::Signal(sig) = ev {
            exit = Exit::Signal(sig);
            break;
        }
        // The time of this event, not of the one before it.
        app.set_now(Instant::now());
        let mut cmds = app.handle(ev);
        cmds.extend(app.handle(Event::Tick(Instant::now())));
        for c in cmds {
            match c {
                Command::Quit => running = false,
                Command::Refresh => drop(req.send(Request::Refresh)),
                Command::PlanStop(seq, ids, o) => drop(req.send(Request::PlanStop(seq, ids, o))),
                Command::Probe(id, port) => drop(req.send(Request::Probe(id, port))),
                Command::Elevate => {
                    exit = Exit::Elevate;
                    running = false;
                }
                // Windows has no job control: leaving and re-entering the screen would only flicker.
                Command::Suspend if cfg!(windows) => {}
                Command::Suspend => {
                    suspend(&mut terminal, app.mouse)?;
                    let (w, h) = crossterm::terminal::size()?;
                    app.handle(Event::Resize(w, h));
                }
                Command::ExecuteStop(p) => drop(req.send(Request::ExecuteStop(p))),
                Command::Pause(p) => drop(req.send(Request::Pause(p))),
                Command::Slow(s) => drop(req.send(Request::Slow(s))),
                Command::Open(u) => {
                    if let Err(e) = open_browser(&u, app.host.wsl.is_some()) {
                        app.warn(format!("{e} Open {u} yourself."));
                    }
                }
                Command::Copy(t) => copy(&t, app.host.wsl.is_some()),
                Command::Mouse(on) => {
                    if on {
                        crossterm::execute!(stdout(), EnableMouseCapture)?;
                    } else {
                        crossterm::execute!(stdout(), DisableMouseCapture)?;
                    }
                }
            }
        }
    }
    // The terminal goes back first, so nothing below can leave it in raw mode.
    drop(guard);
    stops.interrupt.store(true, Ordering::SeqCst);
    let _ = req.send(Request::Quit);
    if stops.busy.load(Ordering::SeqCst) {
        eprintln!("Finishing the stop that is running. Press ctrl-c again to leave now.");
    }
    let exit = shutdown(&mut app, &rx, [worker, stops.handle]).unwrap_or(exit);
    if let Some(s) = app.farewell() {
        // The terminal may be gone already; then there is nobody to tell.
        let _ = writeln!(stdout(), "{s}");
    }
    Ok(exit)
}

/// Waits for the threads to end. A second termination signal ends the wait at once: its exit
/// is returned, and the threads die with the process. `app` hears how the last stop ended.
fn shutdown(
    app: &mut App,
    rx: &Receiver<Event>,
    threads: [std::thread::JoinHandle<()>; 2],
) -> Option<Exit> {
    while threads.iter().any(|t| !t.is_finished()) {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Event::Signal(sig)) => return Some(Exit::Signal(sig)),
            Ok(e @ Event::StopFinished(..)) => drop(app.handle(e)),
            _ => {}
        }
    }
    for e in rx
        .try_iter()
        .filter(|e| matches!(e, Event::StopFinished(..)))
    {
        app.handle(e);
    }
    for t in threads {
        let _ = t.join();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::base64;

    #[test]
    fn base64_matches_the_rfc_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }
}
