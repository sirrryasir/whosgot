//! The interactive port manager (spec section 4). `App` is a pure state machine; `run` wires it
//! to the terminal, an input thread and the engine thread.

mod app;
mod input;
mod keymap;
mod signals;
mod state;
mod theme;
mod views;
mod worker;

use std::io::{Write, stdout};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use crossterm::event::{
    DisableFocusChange, DisableMouseCapture, EnableFocusChange, EnableMouseCapture,
};
use crossterm::terminal::{
    BeginSynchronizedUpdate, EndSynchronizedUpdate, EnterAlternateScreen, LeaveAlternateScreen,
    disable_raw_mode, enable_raw_mode,
};
use devports_core::engine::Engine;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

pub use app::{App, Command, Event, HttpProbe, ProbeReply, TuiOptions};
pub use state::ViewMode;
pub use theme::{Role, Theme, color_enabled};
pub use views::{MIN_HEIGHT, MIN_WIDTH, draw, render};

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

/// Clipboard through the terminal (OSC 52).
fn copy(text: &str) {
    let mut out = stdout();
    let _ = write!(out, "\x1b]52;c;{}\x07", base64(text.as_bytes()));
    let _ = out.flush();
}

/// Opens an http(s) URL in the default browser; anything else is ignored.
fn open_url(url: &str) {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return;
    }
    let mut cmd = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.args(["/c", "start", ""]);
        c
    } else {
        std::process::Command::new("xdg-open")
    };
    let _ = cmd
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// Why `run` returned. The terminal is already restored in every case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Quit,
    /// The user asked to restart elevated (spec 4.12): the caller runs devports again.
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

/// Runs the TUI until the user quits. The engine moves to its own thread.
pub fn run(engine: Engine, opts: TuiOptions) -> anyhow::Result<Exit> {
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore();
        hook(info);
    }));
    let _guard = Guard::enter(opts.mouse)?;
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
    let (req, worker) = worker::spawn(engine, refresh, probe, tx);
    let mut app = App::new(opts);
    let (w, h) = crossterm::terminal::size()?;
    app.handle(Event::Resize(w, h));
    let mut exit = Exit::Quit;
    let mut running = true;
    while running {
        if worker.is_finished() {
            return Err(worker_failure(worker));
        }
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
                Command::Suspend => {
                    suspend(&mut terminal, app.mouse)?;
                    let (w, h) = crossterm::terminal::size()?;
                    app.handle(Event::Resize(w, h));
                }
                Command::ExecuteStop(p) => drop(req.send(Request::ExecuteStop(p))),
                Command::Pause(p) => drop(req.send(Request::Pause(p))),
                Command::Slow(s) => drop(req.send(Request::Slow(s))),
                Command::Open(u) => open_url(&u),
                Command::Copy(t) => copy(&t),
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
    let _ = req.send(Request::Quit);
    let _ = worker.join();
    Ok(exit)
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
