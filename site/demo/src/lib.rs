//! whosgot in the browser: the real `App`, `render`, engine and stop rules. Only the computer
//! behind them is a sample, held in memory, so a stop ends a sample server and nothing else.

mod computer;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::{Buffer, Cell};
use ratatui::style::{Color, Modifier};
use serde_json::{Value, json};
use whosgot_core::config::Config;
use whosgot_core::engine::{Caller, CallerKind, Depth, Engine};
use whosgot_core::model::SnapshotDelta;
use whosgot_core::stop::StopPlan;
use whosgot_tui::{App, Command, Event, ProbeReply, TuiOptions, stop_hint};

use computer::{Computer, SampleClock, projects};

const REFRESH: Duration = Duration::from_secs(2);
/// A real stop takes a moment. This keeps the "stopping" state on screen long enough to read.
const STOP_TAKES: Duration = Duration::from_millis(900);

struct Demo {
    app: App,
    engine: Engine,
    refreshed: Instant,
    stopping: Vec<(Instant, StopPlan)>,
    /// What the page has to know: a text to copy, ports that are free now, or that whosgot quit.
    page: Vec<Value>,
}

thread_local! {
    static DEMO: RefCell<Option<Demo>> = const { RefCell::new(None) };
    static OUT: RefCell<String> = const { RefCell::new(String::new()) };
}

fn caller(force: bool) -> Caller {
    Caller {
        kind: CallerKind::Tui,
        elevated: false,
        force,
    }
}

impl Demo {
    fn new(w: u16, h: u16) -> Result<Self, String> {
        let computer = Computer::sample()?;
        let engine = Engine::new(
            Box::new(computer.clone()),
            Box::new(computer),
            Config::default(),
            Arc::new(SampleClock::default()),
        );
        let app = App::new(TuiOptions {
            home: Some("/home/dev".into()),
            ..TuiOptions::default()
        });
        let mut demo = Self {
            app,
            engine,
            refreshed: Instant::now(),
            stopping: Vec::new(),
            page: Vec::new(),
        };
        demo.send(Event::Resize(w, h));
        demo.refresh();
        Ok(demo)
    }

    fn refresh(&mut self) {
        self.refreshed = Instant::now();
        match self.engine.refresh(Depth::Full) {
            Ok((snap, delta)) => self.show(projects(&snap), delta),
            Err(e) => self.send(Event::EngineError(e.to_string())),
        }
    }

    fn show(&mut self, snap: Arc<whosgot_core::model::Snapshot>, delta: SnapshotDelta) {
        let hints: BTreeMap<_, _> = snap
            .listeners
            .iter()
            .map(|l| {
                let hint = stop_hint(&self.engine, &snap, l, &caller(false), &caller(true));
                (l.id.clone(), hint)
            })
            .collect();
        self.send(Event::Snapshot(snap, delta));
        self.send(Event::StopHints(hints));
    }

    fn send(&mut self, ev: Event) {
        self.app.set_now(Instant::now());
        let mut todo = self.app.handle(ev);
        todo.extend(self.app.handle(Event::Tick(Instant::now())));
        for c in todo {
            self.run(c);
        }
    }

    fn run(&mut self, c: Command) {
        match c {
            Command::Refresh => self.refresh(),
            Command::PlanStop(seq, ids, opts) => {
                let snap = projects(&self.engine.snapshot());
                let plan = self.engine.plan_stop(&snap, &ids, &opts, &caller(false));
                self.send(Event::Planned(seq, plan, snap));
            }
            Command::ExecuteStop(plan) => self.stopping.push((Instant::now() + STOP_TAKES, plan)),
            Command::Probe(id, _) => {
                let reply = ProbeReply {
                    status: 200,
                    server: None,
                    title: Some("Sample page".into()),
                };
                self.send(Event::Probed(id, Ok(reply)));
            }
            Command::Copy(t) => self.page.push(json!(["copy", t])),
            Command::Open(_) => self
                .app
                .warn("This is a sample server, so there is no page to open."),
            Command::Elevate => self.app.warn("The demo cannot ask for admin rights."),
            Command::Quit => {
                let bye = self.app.farewell().unwrap_or_default();
                self.page.push(json!(["quit", bye]));
            }
            Command::Suspend | Command::Pause(_) | Command::Slow(_) | Command::Mouse(_) => {}
        }
    }

    fn tick(&mut self) {
        let now = Instant::now();
        while let Some(i) = self.stopping.iter().position(|(at, _)| *at <= now) {
            let (_, plan) = self.stopping.remove(i);
            let report = self.engine.execute_stop(&plan, &mut |_| {});
            let free: Vec<u16> = report.free.iter().flatten().copied().collect();
            if !free.is_empty() {
                self.page.push(json!(["free", free]));
            }
            self.send(Event::StopFinished(plan, report));
            self.refresh();
        }
        if now.duration_since(self.refreshed) >= REFRESH {
            self.refresh();
        }
        self.send(Event::Tick(now));
    }

    fn frame(&mut self) -> Result<String, String> {
        let lines = if self.app.take_dirty() {
            let (w, h) = self.app.size();
            let mut t = Terminal::new(TestBackend::new(w, h)).map_err(|e| e.to_string())?;
            t.draw(|f| whosgot_tui::render(&self.app, f))
                .map_err(|e| e.to_string())?;
            lines(t.backend().buffer())
        } else {
            Value::Null
        };
        let page = std::mem::take(&mut self.page);
        // Ids look like `tcp:3000:...`.
        let port = self.app.cursor_id().and_then(|id| id.split(':').nth(1));
        Ok(json!({ "lines": lines, "page": page, "port": port }).to_string())
    }
}

/// CSS classes of a cell: `fg-blue bold reversed`.
fn classes(c: &Cell) -> String {
    let mut out = Vec::new();
    if c.fg != Color::Reset {
        out.push(format!("fg-{}", format!("{:?}", c.fg).to_lowercase()));
    }
    for (m, name) in [
        (Modifier::BOLD, "bold"),
        (Modifier::REVERSED, "reversed"),
        (Modifier::UNDERLINED, "underlined"),
        (Modifier::DIM, "dim"),
        (Modifier::CROSSED_OUT, "crossed"),
    ] {
        if c.modifier.contains(m) {
            out.push(name.into());
        }
    }
    out.join(" ")
}

/// Each line as runs of `[text, classes]`.
fn lines(buf: &Buffer) -> Value {
    let row = |y| {
        let mut runs: Vec<(String, String)> = Vec::new();
        for x in 0..buf.area.width {
            let cell = &buf[(x, y)];
            let class = classes(cell);
            match runs.last_mut() {
                Some((text, c)) if *c == class => text.push_str(cell.symbol()),
                _ => runs.push((cell.symbol().into(), class)),
            }
        }
        json!(runs)
    };
    (0..buf.area.height).map(row).collect()
}

/// Runs `f` on the demo and leaves the next frame, as JSON, for `out_ptr` and `out_len`.
fn with(f: impl FnOnce(&mut Demo)) {
    let text = DEMO.with_borrow_mut(|d| {
        let Some(d) = d.as_mut() else {
            return json!({ "error": "not started" }).to_string();
        };
        f(d);
        d.frame()
            .unwrap_or_else(|e| json!({ "error": e }).to_string())
    });
    OUT.set(text);
}

fn size(w: u32, h: u32) -> (u16, u16) {
    (w.clamp(1, 300) as u16, h.clamp(1, 100) as u16)
}

#[unsafe(no_mangle)]
pub extern "C" fn start(w: u32, h: u32) {
    let (w, h) = size(w, h);
    match Demo::new(w, h) {
        Ok(d) => {
            DEMO.set(Some(d));
            with(|_| {});
        }
        Err(e) => OUT.set(json!({ "error": e }).to_string()),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn resize(w: u32, h: u32) {
    let (w, h) = size(w, h);
    with(|d| d.send(Event::Resize(w, h)));
}

#[unsafe(no_mangle)]
pub extern "C" fn tick() {
    with(Demo::tick);
}

/// `code` is a character, or from 0x110000 on a named key in the order of `NAMED`.
/// `mods`: 1 shift, 2 ctrl, 4 alt.
#[unsafe(no_mangle)]
pub extern "C" fn key(code: u32, mods: u32) {
    const NAMED: [KeyCode; 13] = [
        KeyCode::Enter,
        KeyCode::Esc,
        KeyCode::Backspace,
        KeyCode::Up,
        KeyCode::Down,
        KeyCode::Left,
        KeyCode::Right,
        KeyCode::Home,
        KeyCode::End,
        KeyCode::PageUp,
        KeyCode::PageDown,
        KeyCode::Delete,
        KeyCode::Tab,
    ];
    let named = code
        .checked_sub(0x11_0000)
        .and_then(|i| NAMED.get(i as usize));
    let Some(code) = named.copied().or(char::from_u32(code).map(KeyCode::Char)) else {
        return;
    };
    let mut m = KeyModifiers::NONE;
    m.set(KeyModifiers::SHIFT, mods & 1 != 0);
    m.set(KeyModifiers::CONTROL, mods & 2 != 0);
    m.set(KeyModifiers::ALT, mods & 4 != 0);
    with(|d| d.send(Event::Key(KeyEvent::new(code, m))));
}

#[unsafe(no_mangle)]
pub extern "C" fn click(x: u32, y: u32) {
    let (column, row) = (x.min(300) as u16, y.min(100) as u16);
    with(|d| {
        d.send(Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }));
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn out_ptr() -> *const u8 {
    OUT.with_borrow(|s| s.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn out_len() -> usize {
    OUT.with_borrow(String::len)
}
