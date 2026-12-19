//! View model: rows keyed by listener id, sorting, grouping and the text of every cell.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use whosgot_core::schema::ListenerDoc;

use crate::theme::Role;

pub const NEW_FOR: Duration = Duration::from_secs(3);
pub const GONE_FOR: Duration = Duration::from_secs(2);
pub const RESORT_EVERY: Duration = Duration::from_secs(10);
/// From here up a port is ephemeral and never leads a row (spec 3.12).
pub const EPHEMERAL_FROM: u16 = 32768;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Flat,
    Project,
    Origin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Port,
    Uptime,
    Project,
    App,
    Origin,
    Conn,
    State,
    Exposure,
}

impl SortKey {
    pub fn name(self) -> &'static str {
        match self {
            SortKey::Port => "port",
            SortKey::Uptime => "up",
            SortKey::Project => "project",
            SortKey::App => "app",
            SortKey::Origin => "started by",
            SortKey::Conn => "connections",
            SortKey::State => "state",
            SortKey::Exposure => "who can reach it",
        }
    }
}

/// Values that change every tick. Sorting uses these copies, refreshed on a user action or
/// every 10 s, so rows do not jump under the cursor (spec 4.11).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Frozen {
    pub conn: Option<u32>,
    pub state: u8,
}

/// How a running stop ends, for the footer countdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopKind {
    /// A signal now, SIGKILL after the grace period.
    Signal,
    /// SIGKILL at once (force).
    Kill,
    /// The container engine stops it, killing it after the container grace period.
    Container,
    /// The container engine kills it at once (force).
    ContainerKill,
}

/// A stop the user confirmed, from the moment `y` was pressed.
#[derive(Debug, Clone, Copy)]
pub struct Stopping {
    pub since: Instant,
    /// Until the forced step; zero when the stop is forced from the start.
    pub grace: Duration,
    pub kind: StopKind,
}

#[derive(Debug, Clone)]
pub struct Row {
    pub doc: ListenerDoc,
    /// Passes the filter and the hidden-row rule. A gone row keeps the value it had.
    pub shown: bool,
    pub new_until: Option<Instant>,
    pub gone_at: Option<Instant>,
    pub stopping: Option<Stopping>,
    pub frozen: Frozen,
    /// Other ports held by the same process.
    pub others: usize,
    /// On the main row of a process with several ports: how many others fold into it.
    pub merged: usize,
}

impl Row {
    pub fn is_gone(&self) -> bool {
        self.gone_at.is_some()
    }

    pub fn restricted(&self) -> bool {
        match (&self.doc.process, &self.doc.container) {
            (Some(p), _) => p.restricted.is_restricted,
            (None, Some(_)) => false,
            (None, None) => true,
        }
    }

    pub fn exposed(&self) -> bool {
        matches!(self.doc.exposure.level.as_str(), "lan" | "vpn" | "public")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupInfo {
    pub key: String,
    pub name: String,
    pub detail: String,
    pub count: usize,
    pub folded: bool,
    pub worst: Option<&'static str>,
    pub hidden: usize,
    pub ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Group(GroupInfo),
    Row(String),
    /// The blank line between two blocks; the cursor skips it.
    Gap,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Cursor {
    #[default]
    None,
    Row(String),
    Group(String),
}

pub fn state_rank(verdict: &str) -> u8 {
    match verdict {
        "active" => 0,
        "idle" => 1,
        "stale" => 2,
        _ => 3,
    }
}

pub fn exposure_rank(level: &str) -> u8 {
    match level {
        "loopback" => 0,
        "host" => 1,
        "lan" => 2,
        "vpn" => 3,
        _ => 4,
    }
}

/// `41m`, `5h 12m`, `3d 2h`: two units at most.
pub fn duration(secs: u64) -> String {
    let (d, h, m) = (secs / 86400, secs % 86400 / 3600, secs % 3600 / 60);
    let part = |a: u64, au: &str, b: u64, bu: &str| {
        if b == 0 {
            format!("{a}{au}")
        } else {
            format!("{a}{au} {b}{bu}")
        }
    };
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{m}m"),
        3600..=86399 => part(h, "h", m, "m"),
        _ => part(d, "d", h, "h"),
    }
}

/// What the dot of a row says. The note column says the two bad ones in words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Network,
    Stale,
    InUse,
    Quiet,
}

impl State {
    pub fn of(r: &Row) -> Self {
        let d = &r.doc;
        let used = match d.activity.connections {
            Some(n) => n > 0,
            None => d.staleness.verdict == "active",
        };
        if r.exposed() {
            State::Network
        } else if d.staleness.verdict == "stale" {
            State::Stale
        } else if used {
            State::InUse
        } else {
            State::Quiet
        }
    }

    pub fn role(self) -> Role {
        match self {
            State::Network => Role::Network,
            State::Stale => Role::Stale,
            State::InUse => Role::Ok,
            State::Quiet => Role::Muted,
        }
    }
}

/// What is wrong with a row, the worst first. Nothing when all is well.
pub fn notes(r: &Row) -> Vec<(&'static str, Role)> {
    if r.is_gone() {
        return vec![("gone", Role::Normal)];
    }
    if r.stopping.is_some() {
        return vec![("stopping", Role::Warn)];
    }
    let mut v = Vec::new();
    let stale = r.doc.staleness.verdict == "stale";
    if r.exposed() {
        let public = r.doc.exposure.level == "public";
        v.push((if public { "public" } else { "network" }, Role::Network));
    }
    if stale {
        v.push(("stale", Role::Stale));
    } else if r.doc.origin.orphaned {
        v.push(("orphan", Role::Stale));
    }
    if r.restricted() {
        v.push(("limited", Role::Normal));
    }
    v
}

/// `Claude Code`, or nothing when it is not known.
pub fn starter_name(d: &ListenerDoc) -> Option<String> {
    let o = &d.origin;
    o.name.clone().or_else(|| o.id.clone())
}

/// The cell of the STARTED BY column. A `?` marks a guess.
pub fn starter(d: &ListenerDoc) -> String {
    let name = match d.origin.id.as_deref() {
        Some("compose") => "compose".into(),
        _ => starter_name(d).unwrap_or_else(|| "-".into()),
    };
    let guess = d.origin.confidence == "low" && name != "-";
    format!("{name}{}", if guess { "?" } else { "" })
}

/// `Next.js 16`; empty without a known framework.
pub fn framework_label(d: &ListenerDoc) -> String {
    let Some(f) = &d.framework else {
        return String::new();
    };
    let major = f.version.as_deref().and_then(|v| v.split('.').next());
    major.map_or_else(|| f.name.clone(), |m| format!("{} {m}", f.name))
}

/// `Next.js 16`, `api (container)`, or the process label.
pub fn app_label(d: &ListenerDoc) -> String {
    let base = d.framework.as_ref().map(|_| framework_label(d));
    match (&d.container, base) {
        (Some(_), Some(b)) => format!("{b} (container)"),
        (Some(c), None) => format!(
            "{} (container)",
            c.compose
                .as_ref()
                .map_or(c.name.as_str(), |k| k.service.as_str())
        ),
        (None, Some(b)) => b,
        (None, None) => match (&d.process, &d.owner) {
            (Some(p), _) => p.label(),
            (None, Some(o)) => format!("({})", o.user.as_deref().unwrap_or(&o.uid)),
            (None, None) => "-".into(),
        },
    }
}

pub fn up_label(d: &ListenerDoc) -> String {
    d.uptime_secs.map_or_else(|| "-".into(), duration)
}

/// Home shortened to `~`.
pub fn short_path(p: &str, home: Option<&str>) -> String {
    match home {
        Some(h) if !h.is_empty() && p == h => "~".into(),
        Some(h) if !h.is_empty() && p.starts_with(&format!("{h}/")) => {
            format!("~{}", &p[h.len()..])
        }
        _ => p.to_string(),
    }
}

/// Group key and display name of a row for a grouped view. `None` is the last group.
pub fn group_of(d: &ListenerDoc, mode: ViewMode) -> Option<(String, String)> {
    match mode {
        ViewMode::Flat => None,
        ViewMode::Project => d.project.as_ref().map(|p| {
            let root = p
                .vcs
                .as_ref()
                .and_then(|v| v.main_root.clone())
                .unwrap_or_else(|| p.root.clone());
            (format!("p:{root}"), p.name.clone())
        }),
        ViewMode::Origin => {
            let id = starter_name(d).unwrap_or_else(|| "(not known)".into());
            let name = match &d.origin.session {
                Some(s) if s.alive => format!("{id}, session {}", s.root_pid),
                Some(_) => format!("{id} (session ended)"),
                None => id,
            };
            Some((format!("o:{name}"), name))
        }
    }
}

pub fn worst(rows: &[&Row]) -> Option<&'static str> {
    if rows.iter().any(|r| r.exposed()) {
        Some("network")
    } else if rows.iter().any(|r| r.doc.staleness.verdict == "stale") {
        Some("stale")
    } else {
        None
    }
}

pub fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("{n} {one}")
    } else {
        format!("{n} {many}")
    }
}

/// Group header detail: root, then branch or compose summary (spec 4.3).
pub fn group_detail(rows: &[&Row], mode: ViewMode, home: Option<&str>) -> String {
    if mode != ViewMode::Project {
        return String::new();
    }
    let Some(p) = rows.iter().find_map(|r| r.doc.project.as_ref()) else {
        return String::new();
    };
    let root = p
        .vcs
        .as_ref()
        .and_then(|v| v.main_root.clone())
        .unwrap_or_else(|| p.root.clone());
    let mut s = short_path(&root, home);
    let containers: BTreeSet<&str> = rows
        .iter()
        .filter_map(|r| r.doc.container.as_ref().map(|c| c.id.as_str()))
        .collect();
    let trees: BTreeSet<&str> = rows
        .iter()
        .filter_map(|r| r.doc.project.as_ref()?.vcs.as_ref()?.worktree.as_deref())
        .collect();
    if !containers.is_empty() {
        s.push_str(&format!(
            "   compose project, {}",
            plural(containers.len(), "container", "containers")
        ));
    } else if let Some(b) = rows
        .iter()
        .filter_map(|r| r.doc.project.as_ref()?.vcs.as_ref())
        .find(|v| v.worktree.is_none())
        .or_else(|| {
            rows.iter()
                .find_map(|r| r.doc.project.as_ref()?.vcs.as_ref())
        })
        .and_then(|v| v.branch.clone())
    {
        s.push_str(&format!("   {b}"));
        if !trees.is_empty() {
            s.push_str(&format!(
                ", {}",
                plural(trees.len(), "worktree", "worktrees")
            ));
        }
    }
    s
}

pub type RowMap = BTreeMap<String, Row>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_are_coarse() {
        assert_eq!(duration(5), "5s");
        assert_eq!(duration(41 * 60), "41m");
        assert_eq!(duration(5 * 3600 + 12 * 60), "5h 12m");
        assert_eq!(duration(3 * 86400 + 2 * 3600 + 5), "3d 2h");
    }

    #[test]
    fn paths_shorten_home() {
        assert_eq!(short_path("/h/me/Dev/x", Some("/h/me")), "~/Dev/x");
        assert_eq!(short_path("/h/men/x", Some("/h/me")), "/h/men/x");
    }
}
