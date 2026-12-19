#![allow(dead_code)]
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, UNIX_EPOCH};

use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use whosgot_core::config::Config;
use whosgot_core::engine::{Caller, CallerKind, Depth, Engine};
use whosgot_core::model::{
    Listener, ListenerId, Project, ProjectId, ProjectSource, Snapshot, SnapshotDelta, Vcs, VcsKind,
};
use whosgot_core::stop::StopOptions;
use whosgot_core::testing::{FakeActuator, FakeClock, FakeProbe};
use whosgot_tui::{App, Command, Event, Role, Theme, TuiOptions};

pub fn scenario(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../fixtures/scenarios/{name}.toml"))
}

pub fn engine(name: &str) -> Engine {
    engine_with(name, Config::default())
}

pub fn engine_with(name: &str, config: Config) -> Engine {
    let dir = std::env::temp_dir().join(format!("whosgot-tui-test-{}-{name}", std::process::id()));
    // 2026-12-08T14:16:40Z, the scenario's own time.
    let clock = FakeClock::new(UNIX_EPOCH + Duration::from_secs(1_796_739_400));
    Engine::new(
        Box::new(FakeProbe::from_scenario(scenario(name)).expect("scenario")),
        Box::new(FakeActuator::default()),
        config,
        Arc::new(clock),
    )
    .with_paths(dir)
}

pub fn snapshot(name: &str) -> (Engine, Arc<Snapshot>, SnapshotDelta) {
    let mut e = engine(name);
    let (s, d) = e.refresh(Depth::Full).expect("refresh");
    (e, s, d)
}

pub fn tui_caller() -> Caller {
    Caller {
        kind: CallerKind::Tui,
        elevated: false,
        force: false,
    }
}

fn project(
    name: &str,
    root: &str,
    branch: &str,
    worktree: Option<&str>,
    main_root: Option<&str>,
) -> Project {
    Project {
        id: ProjectId(root.to_string()),
        name: name.into(),
        root: root.into(),
        package_path: None,
        markers: vec![".git".into()],
        vcs: Some(Vcs {
            kind: VcsKind::Git,
            branch: Some(branch.into()),
            worktree: worktree.map(Into::into),
            main_root: main_root.map(PathBuf::from),
        }),
        source: ProjectSource::Cwd,
    }
}

/// The scenario has no project directories on disk, so give the rows the projects of the
/// spec mockups (4.3): shop with its containers, shop-web with a worktree, docs-site, shop-ml.
pub fn with_projects(snap: &Snapshot) -> Arc<Snapshot> {
    let mut s = snap.clone();
    let projects = [
        (
            "shop",
            project("shop", "/home/dev/Dev/shop", "main", None, None),
        ),
        (
            "web",
            project("shop-web", "/home/dev/Dev/shop/web", "main", None, None),
        ),
        (
            "fix",
            project(
                "shop-web",
                "/home/dev/Dev/shop/.worktrees/fix-cart/web",
                "fix/cart-total",
                Some("fix-cart"),
                Some("/home/dev/Dev/shop/web"),
            ),
        ),
        (
            "docs",
            project("docs-site", "/home/dev/Dev/docs-site", "main", None, None),
        ),
        (
            "ml",
            project("shop-ml", "/home/dev/Dev/shop/ml", "main", None, None),
        ),
    ];
    let pick = |port: u16| match port {
        3000 | 3001 | 5433 | 9000 | 9001 => Some("shop"),
        3210 => Some("web"),
        3212 => Some("fix"),
        3100 => Some("docs"),
        3211 => Some("ml"),
        _ => None,
    };
    for l in &mut s.listeners {
        if let Some(k) = pick(l.port) {
            let p = &projects.iter().find(|(n, _)| *n == k).expect("project").1;
            l.project = Some(p.id.clone());
        }
    }
    s.projects = projects.into_iter().map(|(_, p)| p).collect();
    Arc::new(s)
}

pub fn opts() -> TuiOptions {
    TuiOptions {
        home: Some("/home/dev".into()),
        version: "0.1.0".into(),
        ..TuiOptions::default()
    }
}

pub fn key(code: KeyCode) -> Event {
    Event::Key(KeyEvent {
        code,
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Press,
        state: KeyEventState::NONE,
    })
}

pub fn click(x: u16, y: u16) -> Event {
    Event::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: x,
        row: y,
        modifiers: KeyModifiers::NONE,
    })
}

pub struct H {
    pub engine: Engine,
    pub app: App,
    pub snap: Arc<Snapshot>,
    pub now: Instant,
}

impl H {
    pub fn new(name: &str, size: (u16, u16)) -> Self {
        Self::with(name, size, opts(), false)
    }

    pub fn with(name: &str, size: (u16, u16), opts: TuiOptions, projects: bool) -> Self {
        let (engine, snap, delta) = snapshot(name);
        let snap = if projects { with_projects(&snap) } else { snap };
        let mut app = App::new(opts);
        app.handle(Event::Resize(size.0, size.1));
        app.apply_snapshot(snap.clone(), delta);
        let now = Instant::now();
        app.set_now(now);
        Self {
            engine,
            app,
            snap,
            now,
        }
    }

    pub fn key(&mut self, c: char) -> Vec<Command> {
        self.code(KeyCode::Char(c))
    }

    /// A key, pressed on the screen as it was drawn.
    pub fn code(&mut self, c: KeyCode) -> Vec<Command> {
        self.app.take_dirty();
        let cmds = self.app.handle(key(c));
        self.draw_question();
        cmds
    }

    /// The loop draws after every event; what a question has shown decides what `y` does.
    fn draw_question(&mut self) {
        if self.app.dialog_open() {
            self.app.take_dirty();
        }
    }

    pub fn keys(&mut self, s: &str) -> Vec<Command> {
        s.chars().flat_map(|c| self.key(c)).collect()
    }

    /// Applies a new snapshot with a computed delta, as the engine thread would.
    pub fn apply(&mut self, new: Snapshot) -> Vec<Command> {
        let new = Arc::new(new);
        let old: Vec<&ListenerId> = self.snap.listeners.iter().map(|l| &l.id).collect();
        let cur: Vec<&ListenerId> = new.listeners.iter().map(|l| &l.id).collect();
        let delta = SnapshotDelta {
            added: cur
                .iter()
                .filter(|i| !old.contains(i))
                .map(|i| (*i).clone())
                .collect(),
            removed: old
                .iter()
                .filter(|i| !cur.contains(i))
                .map(|i| (*i).clone())
                .collect(),
            changed: Vec::new(),
        };
        self.snap = new.clone();
        self.app.apply_snapshot(new, delta)
    }

    pub fn tick(&mut self, after: Duration) {
        self.now += after;
        self.app.handle(Event::Tick(self.now));
    }

    /// Answers a `PlanStop` the way the engine thread does.
    pub fn plan(&mut self, ids: &[ListenerId], opts: &StopOptions) -> Vec<Command> {
        self.plan_as(ids, opts, &tui_caller())
    }

    pub fn plan_as(
        &mut self,
        ids: &[ListenerId],
        opts: &StopOptions,
        caller: &Caller,
    ) -> Vec<Command> {
        let plan = self.engine.plan_stop(&self.snap, ids, opts, caller);
        let seq = self.app.plan_seq();
        let cmds = self
            .app
            .handle(Event::Planned(seq, plan, self.snap.clone()));
        self.draw_question();
        cmds
    }

    /// Runs `x` and answers the plan request.
    pub fn open_stop(&mut self, key: char) -> Vec<Command> {
        let cmds = self.key(key);
        let Some(Command::PlanStop(_, ids, o)) = cmds.into_iter().next() else {
            panic!("no plan request");
        };
        self.plan(&ids, &o)
    }

    pub fn go_to(&mut self, port: u16) {
        let target = self
            .app
            .visible_ids()
            .into_iter()
            .find(|id| id.split(':').nth(1) == Some(&port.to_string()));
        let target = target.expect("port is on screen");
        self.key('g');
        for _ in 0..200 {
            if self.app.cursor_id() == Some(target.as_str()) {
                return;
            }
            self.key('j');
        }
        panic!("cursor never reached {port}");
    }

    pub fn id_of(&self, port: u16) -> String {
        self.snap
            .listeners
            .iter()
            .find(|l| l.port == port)
            .map(|l| l.id.0.clone())
            .expect("listener")
    }

    pub fn listener(&self, port: u16) -> Listener {
        self.snap
            .listeners
            .iter()
            .find(|l| l.port == port)
            .cloned()
            .expect("listener")
    }

    pub fn text(&self) -> String {
        let (w, h) = self.app.size();
        text(&self.app, w, h)
    }
}

pub fn render_buf(app: &App, w: u16, h: u16) -> Buffer {
    let mut t = Terminal::new(TestBackend::new(w, h)).expect("terminal");
    t.draw(|f| whosgot_tui::render(app, f)).expect("draw");
    t.backend().buffer().clone()
}

/// The screen line of the row or header under the cursor.
pub fn cursor_line(h: &H) -> u16 {
    let (w, height) = h.app.size();
    let buf = render_buf(&h.app, w, height);
    (0..height)
        .find(|y| buf[(0, *y)].modifier.contains(Modifier::REVERSED))
        .expect("a selected row")
}

pub fn buf_text(buf: &Buffer) -> String {
    let mut out = String::new();
    for y in 0..buf.area.height {
        let mut line = String::new();
        for x in 0..buf.area.width {
            line.push_str(buf[(x, y)].symbol());
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

pub fn text(app: &App, w: u16, h: u16) -> String {
    buf_text(&render_buf(app, w, h))
}

/// The theme roles that make up a cell's style (spec 10.3): `warn|stale` when two roles share a
/// style, `selected warn|stale` for a selected warning. A role whose style is part of a bigger
/// matching one (bold inside alert's bold red) is left out. Anything no role explains is shown raw.
/// A role's style as the foreground it sets and the modifiers it adds.
type Look = (Option<Color>, Modifier);

fn role_names(theme: Theme, fg: Color, modifier: Modifier) -> String {
    const ALL: [(Role, &str); 16] = [
        (Role::Normal, "normal"),
        (Role::Muted, "muted"),
        (Role::Strong, "strong"),
        (Role::Port, "port"),
        (Role::Network, "network"),
        (Role::Selected, "selected"),
        (Role::Marked, "marked"),
        (Role::Warn, "warn"),
        (Role::Alert, "alert"),
        (Role::Stale, "stale"),
        (Role::Ok, "ok"),
        (Role::New, "new"),
        (Role::Gone, "gone"),
        (Role::Accent, "accent"),
        (Role::Key, "key"),
        (Role::Match, "match"),
    ];
    let parts = |r: Role| {
        let s = theme.style(r);
        (s.fg.filter(|c| *c != Color::Reset), s.add_modifier)
    };
    let inside = |(f, m): Look| {
        f.is_none_or(|f| f == fg) && modifier.contains(m) && (f.is_some() || !m.is_empty())
    };
    // Roles grouped by identical style, keeping those found in the cell.
    let mut groups: Vec<(Look, Vec<&str>)> = Vec::new();
    for (r, name) in ALL {
        let p = parts(r);
        if !inside(p) {
            continue;
        }
        match groups.iter_mut().find(|g| g.0 == p) {
            Some(g) => g.1.push(name),
            None => groups.push((p, vec![name])),
        }
    }
    let bigger = |a: Look, b: Look| a != b && b.1.contains(a.1) && (a.0.is_none() || a.0 == b.0);
    let keep: Vec<_> = groups
        .iter()
        .filter(|a| !groups.iter().any(|b| bigger(a.0, b.0)))
        .collect();
    let mut covered_fg = None;
    let mut covered = Modifier::empty();
    let mut names: Vec<String> = Vec::new();
    for g in &keep {
        covered_fg = covered_fg.or(g.0.0);
        covered |= g.0.1;
        names.push(g.1.join("|"));
    }
    let left = modifier - covered;
    if (fg != Color::Reset && covered_fg != Some(fg)) || !left.is_empty() {
        names.push(format!("raw({:?} {:?})", fg, left).to_lowercase());
    }
    names.join(" ")
}

/// Style runs, one line each: `row  x0..x1  roles`. Cells with the default style are left out.
pub fn style_dump(buf: &Buffer, theme: Theme) -> String {
    let mut out = String::new();
    for y in 0..buf.area.height {
        let mut x = 0;
        while x < buf.area.width {
            let c = &buf[(x, y)];
            let key = (c.fg, c.bg, c.modifier);
            let plain = c.fg == Color::Reset && c.bg == Color::Reset && c.modifier.is_empty();
            let mut e = x + 1;
            while e < buf.area.width && {
                let n = &buf[(e, y)];
                (n.fg, n.bg, n.modifier) == key
            } {
                e += 1;
            }
            if !plain {
                let roles = role_names(theme, c.fg, c.modifier);
                out.push_str(&format!("{y:>2} {x:>3}..{e:<3} {roles}\n"));
            }
            x = e;
        }
    }
    out
}

pub fn has_colour(buf: &Buffer) -> bool {
    use ratatui::style::Color;
    (0..buf.area.height)
        .flat_map(|y| (0..buf.area.width).map(move |x| (x, y)))
        .any(|p| buf[p].fg != Color::Reset || buf[p].bg != Color::Reset)
}
