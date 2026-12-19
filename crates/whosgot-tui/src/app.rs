//! The state machine: events in, commands out. No terminal and no engine in here (spec 9.4).

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use whosgot_core::filter::{self, Query};
use whosgot_core::model::{ListenerId, Snapshot, SnapshotDelta};
use whosgot_core::schema::{DocOptions, SnapshotDoc, sanitize};
use whosgot_core::stop::{StopOptions, StopPlan, StopReport, UnitOutcome};

use crate::input;
use crate::keymap::{self, Action};
use crate::state::{
    Cursor, EPHEMERAL_FROM, Frozen, GONE_FOR, GroupInfo, Item, NEW_FOR, RESORT_EVERY, Row, RowMap,
    SortKey, StopKind, Stopping, ViewMode, app_label, exposure_rank, group_detail, group_of,
    plural, starter_name, state_rank, worst,
};
use crate::theme::{Role, Theme};
use crate::views::help;
use crate::views::menu::{self, Menu};
use crate::views::panel::Content;
use crate::views::stop_dialog::{self, Phase, StopDialog};
use crate::views::table::{Hit, hit};

/// What the HTTP probe found (spec 3.8). Text comes from the other end: sanitize before showing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeReply {
    pub status: u16,
    pub server: Option<String>,
    pub title: Option<String>,
}

type ProbeFn = dyn Fn(u16) -> Result<ProbeReply, String> + Send + Sync;

/// The binary's HTTP probe, handed in so this crate does not carry a TLS stack.
#[derive(Clone)]
pub struct HttpProbe(pub Arc<ProbeFn>);

impl HttpProbe {
    pub fn new(f: impl Fn(u16) -> Result<ProbeReply, String> + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }
}

impl fmt::Debug for HttpProbe {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HttpProbe")
    }
}

#[derive(Debug, Clone)]
pub struct TuiOptions {
    pub ascii: bool,
    pub color: bool,
    pub mouse: bool,
    pub redact: bool,
    pub show_hidden: bool,
    pub view: ViewMode,
    pub refresh: Duration,
    pub grace: Duration,
    pub container_grace: Duration,
    pub home: Option<String>,
    pub config_path: String,
    pub version: String,
    pub http_probe: Option<HttpProbe>,
    /// Why the config file could not be used. Defaults are in use and stops are refused.
    pub config_error: Option<String>,
    /// `tui.log` in the state directory: a panic is written here (spec 9.5).
    pub log_path: Option<std::path::PathBuf>,
}

impl Default for TuiOptions {
    fn default() -> Self {
        Self {
            ascii: false,
            color: true,
            mouse: true,
            redact: true,
            show_hidden: false,
            view: ViewMode::Flat,
            refresh: Duration::from_secs(2),
            grace: Duration::from_secs(5),
            container_grace: Duration::from_secs(10),
            home: std::env::var("HOME").ok(),
            config_path: "~/.config/whosgot/config.toml".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            http_probe: None,
            config_error: None,
            log_path: None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Event {
    Key(KeyEvent),
    Mouse(MouseEvent),
    Resize(u16, u16),
    Tick(Instant),
    Focus(bool),
    Snapshot(Arc<Snapshot>, SnapshotDelta),
    /// The answer to the `PlanStop` request with this number.
    Planned(u64, StopPlan, Arc<Snapshot>),
    StopFinished(StopPlan, StopReport),
    EngineError(String),
    /// A termination signal (SIGTERM, SIGINT, SIGHUP, or a console close).
    Signal(i32),
    /// The first paint is staged: cells not read yet show `...` while this is true.
    Staging(bool),
    Probed(String, Result<ProbeReply, String>),
    /// What a stop of each listener would do now, for the details pane.
    StopHints(BTreeMap<ListenerId, whosgot_core::schema::StopHintDoc>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Refresh,
    /// Numbered so a late answer to an older request is ignored.
    PlanStop(u64, Vec<ListenerId>, StopOptions),
    ExecuteStop(StopPlan),
    /// HTTP probe of this listener id on this port.
    Probe(String, u16),
    /// Leave the terminal and run whosgot again with elevated rights (spec 4.12).
    Elevate,
    /// ctrl-z: restore the terminal, stop, and enter again on resume.
    Suspend,
    Open(String),
    Copy(String),
    Pause(bool),
    /// Terminal lost or regained focus: refresh slowly while it is away.
    Slow(bool),
    Mouse(bool),
    Quit,
}

#[derive(Debug, Clone)]
pub enum Modal {
    None,
    /// The key list: what was typed to filter it, and the chosen line.
    Help {
        query: String,
        at: usize,
    },
    /// A list to choose from, and the chosen line.
    Menu(Menu, usize),
    Elevate,
    Stop(Box<StopDialog>),
}

#[derive(Debug, Clone)]
pub enum Probe {
    Running,
    Done(ProbeReply),
    Failed(String),
}

/// A stop that has had no answer this long after its grace period is not shown as running.
const STOP_PATIENCE: Duration = Duration::from_secs(15);

/// A `y` this soon after one that scrolled is the same key held down. Keyboards wait up to
/// 660 ms before they repeat a key.
const Y_HELD: Duration = Duration::from_millis(800);

fn left_out_note(n: usize) -> String {
    format!(
        "Left out {} a tool started.",
        plural(n, "listener", "listeners")
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Table,
    Details,
}

#[derive(Debug, Clone, Default)]
pub struct FilterState {
    pub text: String,
    pub query: Option<Query>,
    pub error: Option<String>,
    pub editing: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Host {
    pub elevated: bool,
    /// Header label, `WSL2 (Ubuntu)`.
    pub wsl: Option<String>,
    pub user: Option<String>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Counts {
    /// Rows shown with the filter applied.
    pub shown: usize,
    /// Rows shown if there were no filter.
    pub base: usize,
    pub hidden: usize,
    /// Hidden rows the filter matches: they exist, but the list does not show them.
    pub hidden_matches: usize,
    pub stale: usize,
    pub exposed: usize,
    pub restricted: usize,
}

pub struct App {
    pub opts: TuiOptions,
    pub theme: Theme,
    pub(crate) snap: Option<Arc<Snapshot>>,
    pub(crate) rows: RowMap,
    pub(crate) items: Vec<Item>,
    pub(crate) cursor: Cursor,
    pub(crate) cursor_idx: usize,
    pub(crate) scroll: usize,
    pub(crate) marks: BTreeSet<String>,
    pub(crate) view: ViewMode,
    pub(crate) sort: (SortKey, bool),
    pub(crate) show_all: bool,
    pub(crate) folded: BTreeSet<String>,
    pub(crate) filter: FilterState,
    pub(crate) modal: Modal,
    pub(crate) focus: Focus,
    pub(crate) details_scroll: usize,
    pub(crate) status: Option<(String, Role, Instant)>,
    pub(crate) size: (u16, u16),
    pub(crate) now: Instant,
    pub(crate) paused: bool,
    pub(crate) mouse: bool,
    pub(crate) host: Host,
    pub(crate) counts: Counts,
    pub(crate) loaded: bool,
    pub(crate) staging: bool,
    pub(crate) error: Option<String>,
    /// Diagnostics at warn level in the last snapshot.
    pub(crate) warnings: usize,
    pub(crate) probes: BTreeMap<String, Probe>,
    pub(crate) stop_hints: BTreeMap<String, whosgot_core::schema::StopHintDoc>,
    /// Processes whose extra ports are shown under the main row.
    pub(crate) expanded: BTreeSet<u32>,
    plan_seq: u64,
    last_ups: Vec<String>,
    last_resort: Instant,
    last_click: Option<(Instant, usize)>,
    dirty: bool,
    /// What the details panel last said, to redraw when that changes.
    last_panel: Option<Content>,
    /// A key or the mouse was used: until then the cursor stays on the first row.
    touched: bool,
    /// Stops that worked, for the line printed after quitting: ports and app.
    stopped: Vec<(Vec<u16>, String)>,
    /// False after the terminal reported losing focus: nothing is drawn until it is back.
    focused: bool,
}

impl App {
    pub fn new(opts: TuiOptions) -> Self {
        let theme = Theme {
            color: opts.color,
            ascii: opts.ascii,
        };
        let now = Instant::now();
        Self {
            theme,
            view: opts.view,
            show_all: opts.show_hidden,
            mouse: opts.mouse,
            opts,
            snap: None,
            rows: BTreeMap::new(),
            items: Vec::new(),
            cursor: Cursor::None,
            cursor_idx: 0,
            scroll: 0,
            marks: BTreeSet::new(),
            sort: (SortKey::Project, false),
            folded: BTreeSet::new(),
            filter: FilterState::default(),
            modal: Modal::None,
            focus: Focus::Table,
            details_scroll: 0,
            status: None,
            size: (100, 30),
            now,
            paused: false,
            host: Host::default(),
            counts: Counts::default(),
            loaded: false,
            staging: false,
            error: None,
            warnings: 0,
            probes: BTreeMap::new(),
            stop_hints: BTreeMap::new(),
            expanded: BTreeSet::new(),
            plan_seq: 0,
            last_ups: Vec::new(),
            last_resort: now,
            last_click: None,
            dirty: true,
            last_panel: None,
            touched: false,
            stopped: Vec::new(),
            focused: true,
        }
    }

    // ------------------------------------------------------------ queries for views and tests

    /// True once since the last call if anything on screen may have changed. Always false
    /// while the terminal is unfocused (spec 4.11); the changes wait for the focus to return.
    pub fn take_dirty(&mut self) -> bool {
        let draw = self.focused && std::mem::take(&mut self.dirty);
        if draw {
            self.note_seen();
        }
        draw
    }

    fn too_small(&self) -> bool {
        crate::views::too_small(self.size.0, self.size.1)
    }

    /// The screen is about to be drawn: remembers which lines of a stop question it shows.
    fn note_seen(&mut self) {
        if !matches!(self.modal, Modal::Stop(_)) || self.too_small() {
            return;
        }
        let Some((c, h)) = crate::views::panel_content(self) else {
            return;
        };
        let (top, end) = c.window(h);
        if let Modal::Stop(d) = &mut self.modal {
            if top <= d.seen {
                d.seen = d.seen.max(end);
            }
            d.unread = d.seen < c.must_see;
        }
    }

    /// A message on the status line, for things that failed outside the state machine.
    pub fn warn(&mut self, msg: impl Into<String>) {
        self.set_status(msg, Role::Warn);
    }

    /// The number of the latest plan request.
    pub fn plan_seq(&self) -> u64 {
        self.plan_seq
    }

    pub fn cursor_id(&self) -> Option<&str> {
        match &self.cursor {
            Cursor::Row(id) => Some(id),
            _ => None,
        }
    }

    pub fn marked(&self) -> Vec<String> {
        self.marks.iter().cloned().collect()
    }

    /// Listener ids in screen order.
    pub fn visible_ids(&self) -> Vec<String> {
        self.items
            .iter()
            .filter_map(|i| match i {
                Item::Row(id) => Some(id.clone()),
                Item::Group(_) | Item::Gap => None,
            })
            .collect()
    }

    pub fn dialog_targets(&self) -> Option<Vec<ListenerId>> {
        match &self.modal {
            Modal::Stop(d) => Some(d.targets.clone()),
            _ => None,
        }
    }

    pub fn dialog_open(&self) -> bool {
        matches!(self.modal, Modal::Stop(_))
    }

    pub fn dialog_changed(&self) -> bool {
        matches!(&self.modal, Modal::Stop(d) if d.changed)
    }

    pub fn status_text(&self) -> Option<&str> {
        self.status.as_ref().map(|s| s.0.as_str())
    }

    pub fn filter_text(&self) -> &str {
        &self.filter.text
    }

    pub fn size(&self) -> (u16, u16) {
        self.size
    }

    pub fn set_now(&mut self, now: Instant) {
        self.now = now;
    }

    /// Something on screen changes with time (a new or gone row, a stop countdown, a message).
    pub fn animating(&self) -> bool {
        self.status.is_some()
            || self
                .rows
                .values()
                .any(|r| r.new_until.is_some() || r.gone_at.is_some() || r.stopping.is_some())
    }

    /// The flat list in project order: blocks with the project named once.
    pub(crate) fn ledger(&self) -> bool {
        self.view == ViewMode::Flat && self.sort.0 == SortKey::Project
    }

    /// One plain line about what was stopped, for after the screen is gone.
    pub fn farewell(&self) -> Option<String> {
        let each: Vec<String> = self
            .stopped
            .iter()
            .map(|(ports, app)| {
                let ports: Vec<String> = ports.iter().map(u16::to_string).collect();
                let ports = ports.join(" and ");
                let app = app.strip_suffix(" (container)").unwrap_or(app);
                if app.is_empty() {
                    ports
                } else {
                    format!("{ports} ({app})")
                }
            })
            .collect();
        (!each.is_empty()).then(|| format!("Stopped {}.", each.join(", ")))
    }

    /// Whether the details panel says something else than at the last call.
    fn panel_changed(&mut self) -> bool {
        // Wide enough that no change hides behind a cut.
        let now = crate::views::details::content(self, 200, None);
        let changed = now != self.last_panel;
        self.last_panel = now;
        changed
    }

    fn set_status(&mut self, msg: impl Into<String>, role: Role) {
        self.status = Some((msg.into(), role, self.now));
        self.dirty = true;
    }

    pub(crate) fn cursor_row(&self) -> Option<&Row> {
        match &self.cursor {
            Cursor::Row(id) => self.rows.get(id),
            _ => None,
        }
    }

    pub(crate) fn cursor_group(&self) -> Option<&GroupInfo> {
        self.items.iter().find_map(|i| match (i, &self.cursor) {
            (Item::Group(g), Cursor::Group(k)) if &g.key == k => Some(g),
            _ => None,
        })
    }

    /// The group the cursor is in or on.
    fn group_key_at_cursor(&self) -> Option<String> {
        match &self.cursor {
            Cursor::Group(k) => Some(k.clone()),
            Cursor::Row(_) => self.items
                [..=self.cursor_idx.min(self.items.len().saturating_sub(1))]
                .iter()
                .rev()
                .find_map(|i| match i {
                    Item::Group(g) => Some(g.key.clone()),
                    Item::Row(_) | Item::Gap => None,
                }),
            Cursor::None => None,
        }
    }

    // ------------------------------------------------------------ snapshots

    pub fn apply_snapshot(&mut self, snap: Arc<Snapshot>, delta: SnapshotDelta) -> Vec<Command> {
        let opts = DocOptions {
            redact: self.opts.redact,
            ..DocOptions::default()
        };
        let doc = SnapshotDoc::from_snapshot(&snap, &opts);
        self.host = Host {
            elevated: doc.host.elevated,
            wsl: doc.host.wsl.as_ref().map(|w| match &w.distro {
                Some(d) => format!("WSL{} ({d})", w.version),
                None => format!("WSL{}", w.version),
            }),
            user: doc.host.user.clone(),
        };
        self.warnings = doc.diagnostics.iter().filter(|d| d.level == "warn").count();
        let first = !self.loaded;
        let resort_due = self.now.duration_since(self.last_resort) >= RESORT_EVERY;
        if resort_due {
            self.last_resort = self.now;
        }
        let mut changed = first || !delta.added.is_empty() || !delta.removed.is_empty();
        changed |= !delta.changed.is_empty();
        let mut present = BTreeSet::new();
        for d in doc.listeners {
            let id = d.id.clone();
            present.insert(id.clone());
            let frozen = Frozen {
                conn: d.activity.connections,
                state: state_rank(&d.staleness.verdict),
            };
            match self.rows.get_mut(&id) {
                Some(r) => {
                    if r.gone_at.take().is_some() {
                        changed = true;
                    }
                    r.doc = d;
                    if resort_due {
                        r.frozen = frozen;
                    }
                }
                None => {
                    self.rows.insert(
                        id,
                        Row {
                            doc: d,
                            shown: true,
                            new_until: (!first).then_some(self.now + NEW_FOR),
                            gone_at: None,
                            stopping: None,
                            frozen,
                            others: 0,
                            merged: 0,
                        },
                    );
                    changed = true;
                }
            }
        }
        for (id, r) in &mut self.rows {
            if !present.contains(id) && r.gone_at.is_none() {
                r.gone_at = Some(self.now);
                r.stopping = None;
                changed = true;
            }
        }
        self.snap = Some(snap);
        self.loaded = true;
        self.error = None;
        let cmds = self.check_dialog();
        self.recompute();
        self.rebuild();
        let ups: Vec<String> = self
            .rows
            .values()
            .map(|r| crate::state::up_label(&r.doc))
            .collect();
        if ups != self.last_ups {
            changed = true;
            self.last_ups = ups;
        }
        changed |= self.panel_changed();
        self.dirty |= changed;
        cmds
    }

    /// If a stop dialog is open and its target changed, plan again and ask again (spec 4.11).
    fn check_dialog(&mut self) -> Vec<Command> {
        let (Modal::Stop(d), Some(snap)) = (&mut self.modal, &self.snap) else {
            return Vec::new();
        };
        if d.phase != Phase::Ready {
            return Vec::new();
        }
        let Some(plan) = &d.plan else {
            return Vec::new();
        };
        let moved = plan.units.iter().any(|u| {
            snap.listeners
                .iter()
                .find(|l| l.id == u.target)
                .is_none_or(|l| u.holder.is_some() && l.process != u.holder)
        });
        let expired = plan.expires_at <= snap.taken_at;
        if !(moved || expired) {
            return Vec::new();
        }
        d.changed = true;
        d.phase = Phase::Planning;
        d.plan = None;
        self.plan_seq += 1;
        d.seq = self.plan_seq;
        self.dirty = true;
        vec![Command::PlanStop(d.seq, d.targets.clone(), d.opts.clone())]
    }

    /// Visibility, held-port counts and header numbers from the current rows.
    fn recompute(&mut self) {
        let Some(snap) = self.snap.clone() else {
            return;
        };
        let include_hidden = self.show_all
            || self
                .filter
                .query
                .as_ref()
                .is_some_and(filter::Query::names_hidden);
        let by_id: BTreeMap<&str, &whosgot_core::model::Listener> = snap
            .listeners
            .iter()
            .map(|l| (l.id.0.as_str(), l))
            .collect();
        let mut per_pid: BTreeMap<u32, usize> = BTreeMap::new();
        for r in self.rows.values().filter(|r| !r.is_gone()) {
            if let Some(p) = &r.doc.process {
                *per_pid.entry(p.pid).or_default() += 1;
            }
        }
        let query = self.filter.query.clone();
        let mut hidden_matches = 0;
        for (id, r) in &mut self.rows {
            if r.is_gone() {
                continue;
            }
            let hidden_ok = include_hidden || !r.doc.hidden_by_default;
            let matched = match (&query, by_id.get(id.as_str())) {
                (Some(q), Some(l)) => q.matches(l, &snap),
                _ => true,
            };
            r.shown = hidden_ok && matched;
            hidden_matches += usize::from(query.is_some() && matched && !hidden_ok);
            r.others = r
                .doc
                .process
                .as_ref()
                .map_or(0, |p| per_pid.get(&p.pid).copied().unwrap_or(1) - 1);
        }
        let live = || self.rows.values().filter(|r| !r.is_gone());
        let shown: Vec<&Row> = live().filter(|r| r.shown).collect();
        self.counts = Counts {
            shown: shown.len(),
            base: live()
                .filter(|r| include_hidden || !r.doc.hidden_by_default)
                .count(),
            hidden: live()
                .filter(|r| r.doc.hidden_by_default && !include_hidden)
                .count(),
            hidden_matches,
            stale: shown
                .iter()
                .filter(|r| r.doc.staleness.verdict == "stale")
                .count(),
            exposed: shown.iter().filter(|r| r.exposed()).count(),
            restricted: shown.iter().filter(|r| r.restricted()).count(),
        };
    }

    fn cmp_rows(&self, a: &Row, b: &Row) -> Ordering {
        let low = |s: String| s.to_lowercase();
        let by = match self.sort.0 {
            SortKey::Port => Ordering::Equal,
            SortKey::Uptime => a.doc.uptime_secs.cmp(&b.doc.uptime_secs),
            SortKey::Project => {
                // By repository, the main tree before its worktrees; no project comes last.
                let k = |r: &Row| {
                    let tree = r.doc.project.as_ref().and_then(|p| p.vcs.as_ref());
                    let tree = tree.and_then(|v| v.worktree.clone());
                    match group_of(&r.doc, ViewMode::Project) {
                        Some((key, name)) => (false, low(name), key, tree),
                        None => (true, String::new(), String::new(), None),
                    }
                };
                k(a).cmp(&k(b))
            }
            SortKey::App => low(app_label(&a.doc)).cmp(&low(app_label(&b.doc))),
            SortKey::Origin => {
                let k = |r: &Row| {
                    let name = starter_name(&r.doc);
                    (name.is_none(), name.map(low))
                };
                k(a).cmp(&k(b))
            }
            SortKey::Conn => a.frozen.conn.cmp(&b.frozen.conn),
            SortKey::State => a.frozen.state.cmp(&b.frozen.state),
            SortKey::Exposure => {
                exposure_rank(&a.doc.exposure.level).cmp(&exposure_rank(&b.doc.exposure.level))
            }
        };
        by.then(a.doc.port.cmp(&b.doc.port))
            .then(a.doc.protocol.cmp(&b.doc.protocol))
            .then(a.doc.id.cmp(&b.doc.id))
    }

    /// Filter, sort and group the rows into screen items, then put the cursor back on its id.
    pub(crate) fn rebuild(&mut self) {
        let mut ids: Vec<String> = self
            .rows
            .iter()
            .filter(|(_, r)| r.shown)
            .map(|(id, _)| id.clone())
            .collect();
        ids.sort_by(|a, b| {
            let o = self.cmp_rows(&self.rows[a], &self.rows[b]);
            if self.sort.1 { o.reverse() } else { o }
        });
        let mut items = Vec::new();
        if self.view == ViewMode::Flat {
            let mut last = None;
            for id in self.merge_ports(ids) {
                let block = group_of(&self.rows[&id].doc, ViewMode::Project).map(|g| g.0);
                if self.ledger() && last.as_ref().is_some_and(|l| *l != block) {
                    items.push(Item::Gap);
                }
                last = Some(block);
                items.push(Item::Row(id));
            }
        } else {
            let mut groups: BTreeMap<(u8, String, String), (String, Vec<&String>)> =
                BTreeMap::new();
            for id in &ids {
                let (key, name, last) = match group_of(&self.rows[id].doc, self.view) {
                    Some((k, n)) => (k, n, 0u8),
                    None => ("none".to_string(), "(no project)".to_string(), 1u8),
                };
                groups
                    .entry((last, name.to_lowercase(), key))
                    .or_insert_with(|| (name, Vec::new()))
                    .1
                    .push(id);
            }
            let hidden_none = self
                .rows
                .values()
                .filter(|r| {
                    !r.is_gone()
                        && !r.shown
                        && r.doc.hidden_by_default
                        && group_of(&r.doc, self.view).is_none()
                })
                .count();
            if self.view == ViewMode::Project && hidden_none > 0 {
                groups
                    .entry((1, "(no project)".into(), "none".into()))
                    .or_insert_with(|| ("(no project)".into(), Vec::new()));
            }
            for ((last, _, key), (name, members)) in groups {
                let rows: Vec<&Row> = members.iter().map(|id| &self.rows[*id]).collect();
                let folded = self.folded.contains(&key);
                let detail = if last == 1 {
                    format!("{} shown, {} hidden", rows.len(), hidden_none)
                } else {
                    group_detail(&rows, self.view, self.opts.home.as_deref())
                };
                if matches!(items.last(), Some(Item::Row(_))) {
                    items.push(Item::Gap);
                }
                items.push(Item::Group(GroupInfo {
                    key,
                    name,
                    detail,
                    count: rows.len(),
                    folded,
                    worst: if folded { worst(&rows) } else { None },
                    hidden: hidden_none,
                    ids: members.iter().map(|s| (*s).clone()).collect(),
                }));
                if !folded {
                    items.extend(members.iter().map(|s| Item::Row((*s).clone())));
                }
            }
        }
        self.items = items;
        self.fix_cursor();
    }

    /// One row per process in the flat view: the extra ports of a process fold into its lowest
    /// non-ephemeral port as `+N`, and `l` shows them (spec 3.12). Containers never fold: one
    /// rootless engine process holds the ports of many containers.
    fn merge_ports(&mut self, ids: Vec<String>) -> Vec<String> {
        let mut groups: BTreeMap<u32, Vec<String>> = BTreeMap::new();
        for id in &ids {
            let r = &self.rows[id];
            if let (Some(p), None, false) = (&r.doc.process, &r.doc.container, r.is_gone()) {
                groups.entry(p.pid).or_default().push(id.clone());
            }
        }
        groups.retain(|_, m| m.len() > 1);
        for r in self.rows.values_mut() {
            r.merged = 0;
        }
        let mut main_of: BTreeMap<u32, String> = BTreeMap::new();
        for (pid, members) in &groups {
            let lead = members
                .iter()
                .min_by_key(|id| {
                    let port = self.rows[*id].doc.port;
                    (port >= EPHEMERAL_FROM, port)
                })
                .cloned();
            if let Some(lead) = lead {
                if let Some(r) = self.rows.get_mut(&lead) {
                    r.merged = members.len() - 1;
                }
                main_of.insert(*pid, lead);
            }
        }
        let pid_of: BTreeMap<&String, u32> = groups
            .iter()
            .flat_map(|(pid, m)| m.iter().map(move |id| (id, *pid)))
            .collect();
        let mut out = Vec::with_capacity(ids.len());
        for id in &ids {
            let Some(pid) = pid_of.get(id) else {
                out.push(id.clone());
                continue;
            };
            if main_of.get(pid) != Some(id) {
                continue;
            }
            out.push(id.clone());
            if self.expanded.contains(pid) {
                out.extend(groups[pid].iter().filter(|m| *m != id).cloned());
            }
        }
        out
    }

    /// `h` and `l` in the flat view: fold or show the extra ports of the cursor's process.
    fn fold_ports(&mut self, fold: bool) {
        let Some(pid) = self
            .cursor_row()
            .and_then(|r| r.doc.process.as_ref().map(|p| p.pid))
        else {
            return;
        };
        let lead = self
            .rows
            .iter()
            .find(|(_, r)| r.merged > 0 && r.doc.process.as_ref().is_some_and(|p| p.pid == pid))
            .map(|(id, _)| id.clone());
        let Some(lead) = lead else {
            return;
        };
        if fold {
            self.expanded.remove(&pid);
            self.cursor = Cursor::Row(lead);
        } else {
            self.expanded.insert(pid);
        }
        self.rebuild();
    }

    fn fix_cursor(&mut self) {
        let pos = match &self.cursor {
            Cursor::Row(id) => self
                .items
                .iter()
                .position(|i| matches!(i, Item::Row(r) if r == id)),
            Cursor::Group(k) => self
                .items
                .iter()
                .position(|i| matches!(i, Item::Group(g) if &g.key == k)),
            Cursor::None => None,
        };
        self.close_lost_menu(pos.is_none());
        // The first paint comes before the projects are known, and they order the list.
        let pos = if self.staging && !self.touched {
            Some(0)
        } else {
            pos
        };
        let idx = pos.unwrap_or_else(|| self.cursor_idx.min(self.items.len().saturating_sub(1)));
        self.set_cursor_idx(idx);
    }

    /// The lists about one row or group close when it goes: the cursor moves on to another.
    fn close_lost_menu(&mut self, not_listed: bool) {
        if !matches!(self.modal, Modal::Menu(Menu::Actions | Menu::Copy, _)) {
            return;
        }
        let row = self.cursor_row().map(|r| (r.doc.port, r.is_gone()));
        let text = match (&self.cursor, row) {
            (_, Some((port, true))) => format!("{port} is no longer listening."),
            _ if !not_listed => return,
            (_, Some((port, false))) => format!("{port} is no longer in the list."),
            (Cursor::Group(_), _) => "This group is no longer in the list.".into(),
            _ => "This row is no longer in the list.".into(),
        };
        self.modal = Modal::None;
        self.set_status(text, Role::Normal);
    }

    fn set_cursor_idx(&mut self, idx: usize) {
        // Never on a blank line: the row above it, where a row was that has gone.
        let gap = self.items.get(idx) == Some(&Item::Gap);
        let idx = idx.saturating_sub(usize::from(gap));
        match self.items.get(idx) {
            Some(Item::Row(id)) => self.cursor = Cursor::Row(id.clone()),
            Some(Item::Group(g)) => self.cursor = Cursor::Group(g.key.clone()),
            Some(Item::Gap) | None => {
                self.cursor = Cursor::None;
                self.scroll = 0;
                self.cursor_idx = 0;
                return;
            }
        }
        self.cursor_idx = idx;
        let height = crate::views::table::rows_height(self).max(1);
        if idx < self.scroll {
            self.scroll = idx;
        } else if idx >= self.scroll + height {
            self.scroll = idx + 1 - height;
        }
        self.scroll = self.scroll.min(self.items.len().saturating_sub(1));
    }

    fn move_cursor(&mut self, delta: isize) {
        if self.items.is_empty() {
            return;
        }
        let idx = (self.cursor_idx as isize + delta).clamp(0, self.items.len() as isize - 1);
        // A blank line lies between two rows, so one more step ends on a row.
        let gap = self.items.get(idx as usize) == Some(&Item::Gap);
        let idx = idx + if gap { delta.signum() } else { 0 };
        self.set_cursor_idx(idx as usize);
        self.details_scroll = 0;
    }

    // ------------------------------------------------------------ events

    pub fn handle(&mut self, ev: Event) -> Vec<Command> {
        // Input means the terminal has focus, whatever the focus reports said.
        if matches!(ev, Event::Key(_) | Event::Mouse(_)) {
            self.focused = true;
            self.touched = true;
        }
        match ev {
            Event::Key(k) => self.on_key(k),
            Event::Mouse(m) => self.on_mouse(m),
            Event::Resize(w, h) => {
                self.size = (w, h);
                self.dirty = true;
                if let Modal::Stop(d) = &mut self.modal {
                    // Lines wrap anew, so what was read is not known any more.
                    (d.seen, d.unread) = (0, true);
                }
                self.set_cursor_idx(self.cursor_idx);
                Vec::new()
            }
            Event::Tick(now) => {
                self.on_tick(now);
                Vec::new()
            }
            Event::Focus(on) => {
                self.focused = on;
                self.dirty |= on;
                let mut c = vec![Command::Slow(!on)];
                if on {
                    c.push(Command::Refresh);
                }
                c
            }
            Event::Snapshot(s, d) => self.apply_snapshot(s, d),
            Event::Planned(seq, plan, snap) => {
                self.on_planned(seq, plan, &snap);
                Vec::new()
            }
            Event::Signal(_) => vec![Command::Quit],
            Event::Staging(on) => {
                self.staging = on;
                self.dirty = true;
                Vec::new()
            }
            Event::Probed(id, res) => {
                self.on_probed(&id, res);
                Vec::new()
            }
            Event::StopFinished(plan, report) => self.on_stop_finished(&plan, &report),
            Event::StopHints(h) => {
                let hints: BTreeMap<String, _> = h.into_iter().map(|(k, v)| (k.0, v)).collect();
                self.stop_hints = hints;
                self.dirty |= self.panel_changed();
                Vec::new()
            }
            Event::EngineError(e) => {
                self.error = Some(sanitize::text(&e));
                self.dirty = true;
                Vec::new()
            }
        }
    }

    fn on_tick(&mut self, now: Instant) {
        self.now = now;
        let mut removed = false;
        self.rows.retain(|_, r| {
            let keep = r.gone_at.is_none_or(|g| now.duration_since(g) < GONE_FOR);
            removed |= !keep;
            keep
        });
        for r in self.rows.values_mut() {
            if r.new_until.is_some_and(|t| now >= t) {
                r.new_until = None;
                self.dirty = true;
            }
        }
        let stuck: Vec<String> = self
            .rows
            .iter()
            .filter(|(_, r)| {
                r.stopping
                    .is_some_and(|s| now.duration_since(s.since) > s.grace + STOP_PATIENCE)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in stuck {
            if let Some(r) = self.rows.get_mut(&id) {
                r.stopping = None;
                let port = r.doc.port;
                self.set_status(
                    format!("Port {port}: no answer to the stop yet. It may still be running. R refreshes."),
                    Role::Warn,
                );
            }
        }
        if self.rows.values().any(|r| r.stopping.is_some()) {
            self.dirty = true;
        }
        if self
            .status
            .as_ref()
            .is_some_and(|s| now.duration_since(s.2) >= Duration::from_secs(6))
        {
            self.status = None;
            self.dirty = true;
        }
        if removed {
            let live: BTreeSet<&String> = self.rows.keys().collect();
            self.marks.retain(|m| live.contains(m));
            self.dirty = true;
        }
        if now.duration_since(self.last_resort) >= RESORT_EVERY
            && matches!(self.sort.0, SortKey::Conn | SortKey::State)
        {
            self.resort();
            removed = true;
        }
        if removed {
            self.recompute();
            self.rebuild();
        }
    }

    /// Refresh the frozen sort values (a user action, or the 10 s timer).
    fn resort(&mut self) {
        self.last_resort = self.now;
        for r in self.rows.values_mut() {
            r.frozen = Frozen {
                conn: r.doc.activity.connections,
                state: state_rank(&r.doc.staleness.verdict),
            };
        }
        self.dirty = true;
    }

    fn on_key(&mut self, k: KeyEvent) -> Vec<Command> {
        if k.kind == crossterm::event::KeyEventKind::Release {
            return Vec::new();
        }
        self.dirty = true;
        if k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
            return vec![Command::Quit];
        }
        // Nothing can be seen, so nothing is done: only the ways out work.
        if self.too_small() && k.code != KeyCode::Esc {
            return if k.code == KeyCode::Char('q') {
                vec![Command::Quit]
            } else {
                Vec::new()
            };
        }
        if k.code == KeyCode::Char('z') && k.modifiers.contains(KeyModifiers::CONTROL) {
            return vec![Command::Suspend];
        }
        if self.filter.editing {
            return self.on_filter_key(k);
        }
        match self.modal {
            Modal::None => {}
            Modal::Stop(_) => return self.on_stop_key(k),
            _ => return self.on_menu_key(k),
        }
        let Some(a) = keymap::action(k) else {
            return Vec::new();
        };
        self.on_action(a)
    }

    fn on_action(&mut self, a: Action) -> Vec<Command> {
        let half = (crate::views::table::rows_height(self) / 2).max(1) as isize;
        let in_details = self.focus == Focus::Details;
        match a {
            Action::Down if in_details => self.scroll_details(1),
            Action::Up if in_details => self.scroll_details(-1),
            Action::Down => self.move_cursor(1),
            Action::Up => self.move_cursor(-1),
            Action::First if in_details => self.details_scroll = 0,
            Action::Last if in_details => self.scroll_details(isize::MAX),
            Action::First => self.move_cursor(-(self.items.len() as isize)),
            Action::Last => self.move_cursor(self.items.len() as isize),
            Action::HalfDown if in_details => self.scroll_details(half),
            Action::HalfUp if in_details => self.scroll_details(-half),
            Action::HalfDown => self.move_cursor(half),
            Action::HalfUp => self.move_cursor(-half),
            Action::Fold => self.fold(true),
            Action::Unfold => self.fold(false),
            Action::FoldAll | Action::UnfoldAll => {
                let fold = a == Action::FoldAll;
                let keys: Vec<String> = self
                    .items
                    .iter()
                    .filter_map(|i| match i {
                        Item::Group(g) => Some(g.key.clone()),
                        Item::Row(_) | Item::Gap => None,
                    })
                    .collect();
                for k in keys {
                    if fold {
                        self.folded.insert(k);
                    } else {
                        self.folded.remove(&k);
                    }
                }
                self.rebuild();
            }
            Action::SwitchFocus => {
                self.details_scroll = 0;
                self.focus = match self.focus {
                    Focus::Table if crate::views::table::layout_of(self).panel.is_some() => {
                        Focus::Details
                    }
                    _ => Focus::Table,
                };
            }
            Action::Enter => self.open_menu(Menu::Actions),
            Action::Mark => {
                if let Cursor::Row(id) = self.cursor.clone() {
                    if self.rows.get(&id).is_some_and(|r| !r.is_gone()) && !self.marks.remove(&id) {
                        self.marks.insert(id);
                    }
                    self.move_cursor(1);
                }
            }
            Action::MarkAll => {
                let mut live = self.visible_ids();
                live.retain(|id| self.rows.get(id).is_some_and(|r| !r.is_gone()));
                let left_out = self.leave_out_tools(&mut live);
                if left_out > 0 {
                    self.set_status(
                        format!(
                            "{} space marks one; a, then *, marks all.",
                            left_out_note(left_out)
                        ),
                        Role::Normal,
                    );
                }
                if live.iter().all(|id| self.marks.contains(id)) {
                    self.marks.clear();
                } else {
                    self.marks.extend(live);
                }
            }
            Action::Stop => return self.start_stop(false),
            Action::StopForce => return self.start_stop(true),
            Action::Open => return self.open(),
            Action::Copy => {
                if self.cursor_row().is_some() {
                    self.open_menu(Menu::Copy);
                }
            }
            Action::Probe => return self.probe(),
            Action::View(n) => self.set_view(match n {
                1 => ViewMode::Flat,
                2 => ViewMode::Project,
                _ => ViewMode::Origin,
            }),
            Action::NextView => self.set_view(match self.view {
                ViewMode::Flat => ViewMode::Project,
                ViewMode::Project => ViewMode::Origin,
                ViewMode::Origin => ViewMode::Flat,
            }),
            Action::SortMenu => self.open_menu(Menu::Sort),
            Action::Filter => self.filter.editing = true,
            Action::QuickFilter => self.open_menu(Menu::Quick),
            Action::ShowAll => {
                self.show_all = !self.show_all;
                self.recompute();
                self.rebuild();
            }
            Action::Refresh => return vec![Command::Refresh],
            Action::Pause => {
                self.paused = !self.paused;
                return vec![Command::Pause(self.paused)];
            }
            Action::Elevate => self.ask_elevate(),
            Action::Mouse => {
                self.mouse = !self.mouse;
                return vec![Command::Mouse(self.mouse)];
            }
            Action::Help => {
                self.modal = Modal::Help {
                    query: String::new(),
                    at: 0,
                }
            }
            Action::Escape => {
                if self.focus == Focus::Details {
                    self.focus = Focus::Table;
                } else if !self.filter.text.is_empty() {
                    self.set_filter("");
                } else {
                    self.marks.clear();
                }
            }
            Action::Quit => return vec![Command::Quit],
        }
        Vec::new()
    }

    fn ask_elevate(&mut self) {
        if self.host.elevated {
            self.set_status("whosgot is already elevated.", Role::Normal);
        } else {
            self.modal = Modal::Elevate;
        }
    }

    /// `p`: one HTTP request to the row's port, run on the engine side (spec 4.10).
    fn probe(&mut self) -> Vec<Command> {
        if self.opts.http_probe.is_none() {
            self.set_status("The HTTP probe is not available here.", Role::Normal);
            return Vec::new();
        }
        let target = self
            .cursor_row()
            .filter(|r| !r.is_gone())
            .map(|r| (r.doc.id.clone(), r.doc.port, r.doc.protocol.clone()));
        let Some((id, port, proto)) = target else {
            self.set_status("Nothing to probe here.", Role::Normal);
            return Vec::new();
        };
        if proto == "udp" {
            self.set_status("The HTTP probe works on TCP listeners only.", Role::Normal);
            return Vec::new();
        }
        self.probes.insert(id.clone(), Probe::Running);
        self.set_status(format!("Probing port {port}..."), Role::Normal);
        vec![Command::Probe(id, port)]
    }

    fn on_probed(&mut self, id: &str, res: Result<ProbeReply, String>) {
        let port = self.rows.get(id).map_or(0, |r| r.doc.port);
        let (state, msg, role) = match res {
            Ok(r) => {
                let r = ProbeReply {
                    status: r.status,
                    server: r.server.map(|s| sanitize::text(&s)),
                    title: r.title.map(|s| sanitize::text(&s)),
                };
                let mut m = format!("Port {port}: HTTP {}", r.status);
                if let Some(s) = &r.server {
                    m.push_str(&format!("   {s}"));
                }
                if let Some(t) = &r.title {
                    m.push_str(&format!("   \"{t}\""));
                }
                let role = if r.status < 500 { Role::Ok } else { Role::Warn };
                (Probe::Done(r), m, role)
            }
            Err(e) => {
                let e = sanitize::text(&e);
                (
                    Probe::Failed(e.clone()),
                    format!("Port {port}: no HTTP answer ({e})"),
                    Role::Warn,
                )
            }
        };
        self.probes.insert(id.to_string(), state);
        self.set_status(msg, role);
    }

    fn set_view(&mut self, v: ViewMode) {
        self.view = v;
        self.rebuild();
    }

    fn fold(&mut self, fold: bool) {
        if self.view == ViewMode::Flat {
            self.fold_ports(fold);
            return;
        }
        let Some(key) = self.group_key_at_cursor() else {
            return;
        };
        if fold {
            self.folded.insert(key.clone());
            self.cursor = Cursor::Group(key);
        } else {
            self.folded.remove(&key);
        }
        self.rebuild();
    }

    fn open(&mut self) -> Vec<Command> {
        match self.cursor_row().and_then(|r| r.doc.url.clone()) {
            Some(u) if self.cursor_row().is_some_and(|r| !r.is_gone()) => vec![Command::Open(u)],
            _ => {
                self.set_status("This row has no URL to open.", Role::Normal);
                Vec::new()
            }
        }
    }

    // ------------------------------------------------------------ filter

    pub(crate) fn set_filter(&mut self, text: &str) {
        self.filter.text = text.to_string();
        match filter::parse(text) {
            Ok(q) => {
                self.filter.query = (!q.is_empty()).then_some(q);
                self.filter.error = None;
            }
            Err(e) => self.filter.error = Some(e.to_string()),
        }
        self.recompute();
        self.rebuild();
    }

    fn known_values(&self, key: &str) -> Vec<String> {
        let mut v: BTreeSet<String> = BTreeSet::new();
        for r in self.rows.values() {
            let d = &r.doc;
            match key {
                "project" => v.extend(d.project.as_ref().map(|p| p.name.clone())),
                "app" => v.extend(d.framework.as_ref().map(|f| f.id.clone())),
                "origin" => {
                    v.insert(d.origin.id.clone().unwrap_or_else(|| d.origin.kind.clone()));
                }
                "user" => v.extend(d.owner.as_ref().and_then(|o| o.user.clone())),
                "container" => v.extend(d.container.as_ref().map(|c| c.name.clone())),
                "cat" => {
                    v.insert(d.category.clone());
                }
                "bind" => {
                    v.insert(d.exposure.level.clone());
                }
                _ => {}
            }
        }
        v.into_iter().collect()
    }

    fn on_filter_key(&mut self, k: KeyEvent) -> Vec<Command> {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let mut text = self.filter.text.clone();
        match k.code {
            KeyCode::Enter => {
                self.filter.editing = false;
                return Vec::new();
            }
            KeyCode::Esc => {
                self.filter.editing = false;
                self.set_filter("");
                return Vec::new();
            }
            KeyCode::Char('u') if ctrl => text.clear(),
            KeyCode::Backspace => {
                text.pop();
            }
            KeyCode::Tab => {
                let known = |k: &str| self.known_values(k);
                text = input::complete(&text, &known);
            }
            KeyCode::Char(c) if !ctrl => text.push(c),
            _ => return Vec::new(),
        }
        self.set_filter(&text);
        Vec::new()
    }

    // ------------------------------------------------------------ menus

    fn scroll_details(&mut self, delta: isize) {
        let max = crate::views::max_scroll(self);
        self.details_scroll = self
            .details_scroll
            .min(max)
            .saturating_add_signed(delta)
            .min(max);
    }

    fn open_menu(&mut self, m: Menu) {
        if !menu::entries(self, m).is_empty() {
            self.modal = Modal::Menu(m, 0);
        }
    }

    /// Moves the chosen line of an open list, or scrolls the stop question.
    fn step_modal(&mut self, delta: isize) {
        let max = crate::views::max_scroll(self);
        let lines = match &self.modal {
            Modal::Menu(m, _) => menu::entries(self, *m).len(),
            Modal::Help { query, .. } => help::entries(self, query).len(),
            _ => 0,
        };
        let (at, last) = match &mut self.modal {
            Modal::Menu(_, at) | Modal::Help { at, .. } => (at, lines.saturating_sub(1)),
            Modal::Stop(d) => (&mut d.scroll, max),
            Modal::None | Modal::Elevate => return,
        };
        // A resize or a filter can leave it past the end.
        *at = (*at).min(last).saturating_add_signed(delta).min(last);
    }

    /// Arrows and pages work in every list, also where letters are typed.
    fn step_of(&self, k: KeyEvent) -> Option<isize> {
        Some(match k.code {
            KeyCode::Down => 1,
            KeyCode::Up => -1,
            KeyCode::PageDown => 10,
            KeyCode::PageUp => -10,
            KeyCode::Home => -(i16::MAX as isize),
            KeyCode::End => i16::MAX as isize,
            _ => return None,
        })
    }

    fn on_menu_key(&mut self, k: KeyEvent) -> Vec<Command> {
        if let Some(d) = self.step_of(k) {
            self.step_modal(d);
            return Vec::new();
        }
        if k.code == KeyCode::Esc {
            self.modal = Modal::None;
            return Vec::new();
        }
        match std::mem::replace(&mut self.modal, Modal::None) {
            Modal::Help { query, at } => self.on_help_key(k, query, at),
            Modal::Menu(m, at) => self.on_choice(m, at, k),
            Modal::Elevate => {
                match k.code {
                    KeyCode::Char('y') => return vec![Command::Elevate],
                    KeyCode::Char('n' | 'q') | KeyCode::Enter => {}
                    _ => self.modal = Modal::Elevate,
                }
                Vec::new()
            }
            Modal::None | Modal::Stop(_) => Vec::new(),
        }
    }

    fn on_help_key(&mut self, k: KeyEvent, mut query: String, mut at: usize) -> Vec<Command> {
        match k.code {
            KeyCode::Enter => {
                let list = help::entries(self, &query);
                let chosen = list.get(at.min(list.len().saturating_sub(1)));
                if let Some(key) = chosen.and_then(|e| e.run) {
                    return self.on_key(key);
                }
            }
            KeyCode::Char('?') if query.is_empty() => return Vec::new(),
            KeyCode::Char('u') if k.modifiers.contains(KeyModifiers::CONTROL) => query.clear(),
            KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                query.push(c);
                at = 0;
            }
            KeyCode::Backspace => {
                query.pop();
                at = 0;
            }
            _ => {}
        }
        self.modal = Modal::Help { query, at };
        Vec::new()
    }

    /// A letter of the list, or enter on the chosen line.
    fn on_choice(&mut self, m: Menu, at: usize, k: KeyEvent) -> Vec<Command> {
        let list = menu::entries(self, m);
        let c = match k.code {
            KeyCode::Enter => list.get(at.min(list.len().saturating_sub(1))).map(|e| e.0),
            KeyCode::Char(c) => list.iter().map(|e| e.0).find(|e| *e == c),
            _ => None,
        };
        let Some(c) = c else {
            match k.code {
                KeyCode::Char('q') => {}
                KeyCode::Char(j @ ('j' | 'k')) => {
                    self.modal = Modal::Menu(m, at);
                    self.step_modal(if j == 'j' { 1 } else { -1 });
                }
                _ => self.modal = Modal::Menu(m, at),
            }
            return Vec::new();
        };
        match m {
            Menu::Actions => {
                let key = KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
                return self.on_key(key);
            }
            Menu::Sort => {
                if let Some(key) = menu::sort_key(c) {
                    self.sort_by(key);
                }
            }
            Menu::Quick => self.set_filter(match c {
                's' => "is:stale",
                'e' => "is:exposed",
                'o' => "is:orphaned",
                'c' => "is:container",
                'm' => "is:mine",
                _ => "",
            }),
            Menu::Copy => return self.copy(c),
        }
        Vec::new()
    }

    pub(crate) fn sort_by(&mut self, key: SortKey) {
        if self.sort.0 == key {
            self.sort.1 = !self.sort.1;
        } else {
            self.sort = (key, false);
        }
        self.resort();
        self.rebuild();
    }

    fn copy(&mut self, c: char) -> Vec<Command> {
        let Some(r) = self.cursor_row() else {
            return Vec::new();
        };
        let d = &r.doc;
        let (what, text) = match c {
            'u' => ("URL", d.url.clone()),
            'p' => ("port", Some(d.port.to_string())),
            'i' => ("PID", d.process.as_ref().map(|p| p.pid.to_string())),
            'c' => (
                "command line",
                d.process
                    .as_ref()
                    .and_then(|p| p.cmdline.as_ref().map(|c| c.join(" "))),
            ),
            'd' => ("project path", d.project.as_ref().map(|p| p.root.clone())),
            'k' => ("command", Some(format!("whosgot stop {}", d.port))),
            _ => return Vec::new(),
        };
        match text {
            Some(t) => {
                self.set_status(format!("Copied {what}."), Role::Ok);
                vec![Command::Copy(t)]
            }
            None => {
                self.set_status(
                    format!("Nothing to copy: no {what} for this row."),
                    Role::Normal,
                );
                Vec::new()
            }
        }
    }

    // ------------------------------------------------------------ stop

    /// Takes the rows an editor or agent started for itself out of a bulk action, unless all
    /// rows are shown. Returns how many went.
    fn leave_out_tools(&self, ids: &mut Vec<String>) -> usize {
        let before = ids.len();
        if let (Some(s), false) = (&self.snap, self.show_all) {
            ids.retain(|id| !s.listeners.iter().any(|l| l.skip_in_bulk && l.id.0 == *id));
        }
        before - ids.len()
    }

    /// The marked rows a stop takes: the ones on screen that still listen.
    pub(crate) fn marks_shown(&self) -> Vec<String> {
        let mut ids = self.visible_ids();
        ids.retain(|id| self.marks.contains(id) && !self.rows[id].is_gone());
        ids
    }

    /// How many marked rows still listen, also behind a filter or a fold.
    pub(crate) fn marks_live(&self) -> usize {
        let live = |id: &&String| self.rows.get(*id).is_some_and(|r| !r.is_gone());
        self.marks.iter().filter(live).count()
    }

    /// What `x` acts on, and how many rows of a group were left out (`leave_out_tools`).
    fn stop_targets(&self) -> (Vec<String>, usize) {
        let live = |id: &String| self.rows.get(id).is_some_and(|r| !r.is_gone());
        let marked = self.marks_shown();
        if !marked.is_empty() {
            return (marked, 0);
        }
        match &self.cursor {
            Cursor::Row(id) if live(id) => (vec![id.clone()], 0),
            Cursor::Group(_) => {
                let mut ids = self.cursor_group().map_or_else(Vec::new, |g| g.ids.clone());
                ids.retain(live);
                let left_out = self.leave_out_tools(&mut ids);
                (ids, left_out)
            }
            _ => (Vec::new(), 0),
        }
    }

    fn start_stop(&mut self, force: bool) -> Vec<Command> {
        let (ids, left_out) = self.stop_targets();
        let targets: Vec<ListenerId> = ids.into_iter().map(ListenerId).collect();
        if left_out > 0 {
            let how = if targets.is_empty() {
                "Nothing else is here; a, then x, stops all."
            } else {
                "a, then x, stops all."
            };
            self.set_status(format!("{} {how}", left_out_note(left_out)), Role::Normal);
        }
        if targets.is_empty() {
            if left_out == 0 {
                self.set_status("Nothing to stop here.", Role::Normal);
            }
            return Vec::new();
        }
        let opts = StopOptions {
            grace: self.opts.grace,
            force,
            many: targets.len() > 1,
            ..StopOptions::default()
        };
        self.plan_seq += 1;
        let seq = self.plan_seq;
        self.modal = Modal::Stop(Box::new(StopDialog::new(
            targets.clone(),
            opts.clone(),
            seq,
        )));
        vec![Command::PlanStop(seq, targets, opts)]
    }

    fn on_planned(&mut self, seq: u64, plan: StopPlan, snap: &Snapshot) {
        let Modal::Stop(d) = &mut self.modal else {
            return;
        };
        if d.phase != Phase::Planning || d.seq != seq {
            return;
        }
        if plan.units.is_empty() {
            d.lines = vec![stop_dialog::DLine {
                text: "Nothing listens on this port any more.".into(),
                role: Role::Normal,
                right: None,
                names: false,
            }];
            d.title = "Nothing to stop".into();
            d.keys = vec![("esc", "close".into())];
            d.all_refused = true;
            d.phase = Phase::Ready;
            self.dirty = true;
            return;
        }
        let built = stop_dialog::build(
            &plan,
            &stop_dialog::Ctx {
                snap,
                rows: &self.rows,
                redact: self.opts.redact,
                container_grace: self.opts.container_grace,
                theme: self.theme,
            },
        );
        d.title = built.title;
        d.lines = built.lines;
        d.keys = built.keys;
        d.all_refused = built.all_refused;
        d.has_compose = built.has_compose;
        d.can_elevate = built.can_elevate;
        d.copy_cmd = built.copy_cmd;
        d.plan = Some(plan);
        d.phase = Phase::Ready;
        d.scroll = 0;
        (d.seen, d.unread) = (0, true);
        self.dirty = true;
    }

    /// Lines of the open question on screen.
    fn page(&self) -> isize {
        let lines = crate::views::panel_content(self).map_or(1, |(c, h)| {
            let (top, end) = c.window(h);
            end - top
        });
        lines.max(1) as isize
    }

    fn on_stop_key(&mut self, k: KeyEvent) -> Vec<Command> {
        let close = matches!(
            k.code,
            KeyCode::Esc | KeyCode::Enter | KeyCode::Char('n' | 'q')
        );
        if close {
            self.modal = Modal::None;
            return Vec::new();
        }
        let step = match k.code {
            KeyCode::Char('j') => Some(1),
            KeyCode::Char('k') => Some(-1),
            // By what is on screen, so that no line is jumped over.
            KeyCode::PageDown => Some(self.page()),
            KeyCode::PageUp => Some(-self.page()),
            _ => self.step_of(k),
        };
        if let Some(step) = step {
            self.step_modal(step);
            return Vec::new();
        }
        let Modal::Stop(d) = &mut self.modal else {
            return Vec::new();
        };
        if d.phase != Phase::Ready {
            return Vec::new();
        }
        let now = self.now;
        let seq = self.plan_seq + 1;
        let replan = |d: &mut StopDialog| {
            d.phase = Phase::Planning;
            d.plan = None;
            d.changed = false;
            d.seq = seq;
            vec![Command::PlanStop(seq, d.targets.clone(), d.opts.clone())]
        };
        match k.code {
            KeyCode::Char('e') if d.all_refused && d.can_elevate => {
                self.modal = Modal::None;
                self.ask_elevate();
                Vec::new()
            }
            KeyCode::Char('y') if d.all_refused => {
                let Some(cmd) = d.copy_cmd.clone() else {
                    return Vec::new();
                };
                self.set_status("Copied the command.", Role::Ok);
                vec![Command::Copy(cmd)]
            }
            KeyCode::Char('y') if d.y_at.is_some_and(|t| now.duration_since(t) < Y_HELD) => {
                d.y_at = Some(now);
                Vec::new()
            }
            // Nothing is confirmed unseen: `y` goes to the first line that was not on screen.
            KeyCode::Char('y') if d.must_read() => {
                d.scroll = d.seen;
                d.y_at = Some(now);
                Vec::new()
            }
            KeyCode::Char('y') if !d.all_refused => {
                let Some(plan) = d.plan.take() else {
                    return Vec::new();
                };
                let force = plan.options.force;
                for u in plan.units.iter().filter(|u| u.refusal.is_none()) {
                    let (kind, grace) = match (u.container.is_some(), force) {
                        (false, false) => (StopKind::Signal, plan.options.grace),
                        (false, true) => (StopKind::Kill, Duration::ZERO),
                        (true, false) => (StopKind::Container, self.opts.container_grace),
                        (true, true) => (StopKind::ContainerKill, Duration::ZERO),
                    };
                    if let Some(r) = self.rows.get_mut(&u.target.0) {
                        r.stopping = Some(Stopping {
                            since: self.now,
                            grace,
                            kind,
                        });
                    }
                }
                self.modal = Modal::None;
                vec![Command::ExecuteStop(plan)]
            }
            KeyCode::Char('f') if !d.all_refused => {
                d.opts.force = !d.opts.force;
                self.plan_seq = seq;
                replan(d)
            }
            KeyCode::Char('l') if !d.all_refused => {
                d.opts.only_listener = !d.opts.only_listener;
                self.plan_seq = seq;
                replan(d)
            }
            KeyCode::Char('c') if d.has_compose => {
                d.opts.compose = !d.opts.compose;
                self.plan_seq = seq;
                replan(d)
            }
            _ => Vec::new(),
        }
    }

    fn on_stop_finished(&mut self, plan: &StopPlan, report: &StopReport) -> Vec<Command> {
        for u in &plan.units {
            if let Some(r) = self.rows.get_mut(&u.target.0) {
                r.stopping = None;
            }
        }
        let name = |k: &whosgot_core::model::ProcKey| {
            self.snap
                .as_ref()
                .and_then(|s| s.processes.iter().find(|p| p.key == *k))
                .map_or_else(
                    || format!("process {}", k.pid),
                    |p| {
                        format!(
                            "{} {}",
                            whosgot_core::schema::sanitize::text(&p.name),
                            k.pid
                        )
                    },
                )
        };
        let mut done = Vec::new();
        let mut stale = Vec::new();
        let mut bad = Vec::new();
        let mut free = BTreeSet::new();
        let mut kept = BTreeSet::new();
        for (i, (u, o)) in plan.units.iter().zip(&report.units).enumerate() {
            let p = u.port;
            match o {
                UnitOutcome::Stopped | UnitOutcome::AlreadyGone => {
                    free.extend(report.free.get(i).into_iter().flatten());
                    kept.extend(&u.ports);
                    if *o == UnitOutcome::Stopped {
                        let row = self.rows.get(&u.target.0);
                        done.push((
                            u.ports.clone(),
                            row.map_or_else(String::new, |r| app_label(&r.doc)),
                        ));
                    }
                }
                UnitOutcome::StalePlan => stale.push(u.target.clone()),
                UnitOutcome::Refused(r) => {
                    bad.push(format!(
                        "Port {p}: {}",
                        stop_dialog::tui_message(r, u.service.as_ref())
                    ));
                }
                UnitOutcome::Survived(ks) => bad.push(format!(
                    "{p} still held: {}",
                    ks.iter().map(&name).collect::<Vec<_>>().join(", ")
                )),
                UnitOutcome::Respawned { holder, parent } => bad.push(format!(
                    "{p} still held: {}{}",
                    holder.as_ref().map_or("a new process".into(), &name),
                    parent
                        .as_ref()
                        .map_or(String::new(), |k| format!(" respawned by {}", name(k)))
                )),
                UnitOutcome::Failed(e) => bad.push(format!("Port {p}: could not stop: {e}")),
                UnitOutcome::Unknown => {
                    let what = if u.container.is_some() {
                        "The container is gone"
                    } else {
                        "The processes exited"
                    };
                    bad.push(format!(
                        "Port {p}: {what}, but the port could not be checked."
                    ));
                }
            }
        }
        self.stopped.extend(done);
        if let Some(e) = &report.log_error {
            bad.push(format!("Actions log: {e}"));
        }
        if !bad.is_empty() {
            self.set_status(bad.join("; "), Role::Alert);
        } else if !kept.is_empty() {
            // A later unit may have freed a port an earlier one could not.
            kept.retain(|p| !free.contains(p));
            let list = |v: &BTreeSet<u16>| {
                let v: Vec<String> = v.iter().map(u16::to_string).collect();
                v.join(", ")
            };
            let mut m = match free.len() {
                0 => "Stopped.".to_string(),
                1 => format!("Stopped {}. The port is free.", list(&free)),
                _ => format!("Stopped {}. The ports are free.", list(&free)),
            };
            if !kept.is_empty() {
                let has = if kept.len() == 1 { "has" } else { "have" };
                m.push_str(&format!(" {} still {has} another listener.", list(&kept)));
            }
            self.set_status(m, Role::Ok);
        }
        self.dirty = true;
        if stale.is_empty() {
            return Vec::new();
        }
        let opts = plan.options.clone();
        self.plan_seq += 1;
        let seq = self.plan_seq;
        let mut d = StopDialog::new(stale.clone(), opts.clone(), seq);
        d.changed = true;
        self.modal = Modal::Stop(Box::new(d));
        vec![Command::PlanStop(seq, stale, opts)]
    }

    // ------------------------------------------------------------ mouse

    fn on_mouse(&mut self, m: MouseEvent) -> Vec<Command> {
        if self.too_small() {
            return Vec::new();
        }
        match m.kind {
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                let d: isize = if m.kind == MouseEventKind::ScrollDown {
                    3
                } else {
                    -3
                };
                if !matches!(self.modal, Modal::None) {
                    self.step_modal(d.signum());
                } else if matches!(hit(self, m.column, m.row), Hit::Panel) {
                    // The panel shows its scroll only while it has the keys.
                    self.focus = Focus::Details;
                    self.scroll_details(d);
                } else {
                    self.focus = Focus::Table;
                    self.move_cursor(d);
                }
                self.dirty = true;
            }
            MouseEventKind::Down(MouseButton::Left) => {
                // The mouse never answers a question: its keys can appear right under a pointer
                // that is still clicking.
                if matches!(self.modal, Modal::Stop(_) | Modal::Elevate) {
                    return Vec::new();
                }
                self.dirty = true;
                let hit = hit(self, m.column, m.row);
                if !matches!(self.modal, Modal::None) && !matches!(hit, Hit::Panel | Hit::Footer) {
                    self.modal = Modal::None;
                    return Vec::new();
                }
                match hit {
                    Hit::Head(key) => self.sort_by(key),
                    Hit::Item(i) => {
                        let double = self.last_click.is_some_and(|(t, j)| {
                            j == i && self.now.duration_since(t) < Duration::from_millis(400)
                        });
                        self.set_cursor_idx(i);
                        self.last_click = Some((self.now, i));
                        if let Some(Item::Group(g)) = self.items.get(i).cloned() {
                            if !double {
                                if !self.folded.remove(&g.key) {
                                    self.folded.insert(g.key);
                                }
                                self.rebuild();
                            }
                        } else if double {
                            self.open_menu(Menu::Actions);
                        }
                    }
                    Hit::Footer => {
                        // A footer hint runs its key (spec 4.10).
                        if let Some(code) = crate::views::filter_bar::hint_key_at(self, m.column) {
                            return self.on_key(KeyEvent::new(code, KeyModifiers::NONE));
                        }
                    }
                    Hit::Panel | Hit::None => {}
                }
            }
            _ => {}
        }
        Vec::new()
    }
}
