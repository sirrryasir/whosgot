//! The stop question (spec 4.5), asked in the panel: the core's stop plan as text. The text is built
//! once when the plan arrives and then frozen, so a refresh cannot change what `y` confirms.

use std::collections::BTreeSet;

use whosgot_core::model::{ListenerId, ProcKey, ServiceManager, ServiceUnit, Snapshot};
use whosgot_core::schema::{redact, sanitize};
use whosgot_core::stop::{Refusal, RefusalCode, StopOptions, StopPlan, StopUnit};

use crate::state::{RowMap, app_label, duration, plural, starter_name};
use crate::theme::{Role, Theme};
use crate::views::panel::{Content, Line, flow, line, seg, wrap};
use crate::views::{fit, width};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Waiting for the engine thread's plan.
    Planning,
    Ready,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DLine {
    pub text: String,
    pub role: Role,
    /// Right-aligned note, such as `holds 3210`.
    pub right: Option<String>,
    /// Says what will be stopped, or a warning about it: `y` waits until it was on screen.
    pub names: bool,
}

impl DLine {
    fn new(text: impl Into<String>, role: Role) -> Self {
        Self {
            text: text.into(),
            role,
            right: None,
            names: false,
        }
    }

    fn names(text: impl Into<String>, role: Role) -> Self {
        Self {
            names: true,
            ..Self::new(text, role)
        }
    }
}

#[derive(Debug, Clone)]
pub struct StopDialog {
    /// Frozen when the dialog opens; never follows the cursor or a refresh.
    pub targets: Vec<ListenerId>,
    pub opts: StopOptions,
    pub phase: Phase,
    pub plan: Option<StopPlan>,
    pub title: String,
    pub lines: Vec<DLine>,
    pub keys: Vec<(&'static str, String)>,
    pub all_refused: bool,
    pub has_compose: bool,
    pub can_elevate: bool,
    /// The command that stops a service-managed target, for `y` in a refusal.
    pub copy_cmd: Option<String>,
    /// Which plan request this dialog waits for; older answers are ignored.
    pub seq: u64,
    /// The target changed since the dialog was shown; the user must confirm again.
    pub changed: bool,
    pub scroll: usize,
    /// How many lines of the text were on screen, counted from the first without a hole.
    pub seen: usize,
    /// Lines that say what will be stopped were not on screen yet: `y` shows them.
    pub unread: bool,
    /// The last `y` since one that only scrolled: while it is held down it must not confirm.
    pub y_at: Option<std::time::Instant>,
}

impl StopDialog {
    pub fn new(targets: Vec<ListenerId>, opts: StopOptions, seq: u64) -> Self {
        Self {
            targets,
            opts,
            phase: Phase::Planning,
            plan: None,
            title: "Stop?".into(),
            lines: vec![DLine::new("Checking what a stop would do...", Role::Normal)],
            keys: vec![("esc", "cancel".into())],
            all_refused: false,
            has_compose: false,
            can_elevate: false,
            copy_cmd: None,
            seq,
            changed: false,
            scroll: 0,
            seen: 0,
            unread: true,
            y_at: None,
        }
    }

    /// The keys as they act now. The two labels of `y` are equally wide, so that what fits on
    /// the screen does not depend on what was read.
    pub fn keys_now(&self) -> Vec<(&'static str, String)> {
        let mut keys = self.keys.clone();
        if let Some(k) = keys.first_mut().filter(|_| self.must_read()) {
            let more = if k.1 == "stop it" {
                "read on"
            } else {
                "read more"
            };
            k.1 = more.into();
        }
        keys
    }

    pub fn must_read(&self) -> bool {
        self.unread && !self.all_refused && self.plan.is_some()
    }
}

pub struct Ctx<'a> {
    pub snap: &'a Snapshot,
    pub rows: &'a RowMap,
    pub redact: bool,
    pub container_grace: std::time::Duration,
    pub theme: Theme,
}

fn proc_text(snap: &Snapshot, key: &ProcKey, do_redact: bool) -> String {
    let Some(p) = snap.processes.iter().find(|p| p.key == *key) else {
        return format!("process {}", key.pid);
    };
    match &p.cmdline {
        Some(c) if !c.is_empty() => {
            let c = if do_redact {
                redact::command_line(c)
            } else {
                c.clone()
            };
            sanitize::text(&c.join(" "))
        }
        _ => sanitize::text(&p.name),
    }
}

fn engine_name(e: &str) -> String {
    let mut c = e.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

fn managed_by(s: &ServiceUnit) -> String {
    let what = match s.manager {
        ServiceManager::Systemd => "systemd unit",
        ServiceManager::Launchd => "launchd job",
        ServiceManager::WindowsService => "Windows service",
    };
    format!("It is managed by {what} {}.", sanitize::text(&s.unit))
}

/// A refusal in the TUI's words: the core's text names CLI flags (`--force`, `--elevate`,
/// `--many`) that do not exist here.
pub fn tui_message(r: &Refusal, service: Option<&ServiceUnit>) -> String {
    match r.code {
        RefusalCode::OtherUser => {
            "The process belongs to another user. whosgot is not elevated.".to_string()
        }
        RefusalCode::NeedsElevation => {
            "The OS hides this process from whosgot. Restart whosgot elevated to stop it."
                .to_string()
        }
        RefusalCode::ServiceManaged => service.map_or_else(
            || sanitize::text(&r.message),
            |s| format!("{} Stop it through the service manager.", managed_by(s)),
        ),
        RefusalCode::TooMany => "Too many listeners selected at once. Narrow the selection.".into(),
        _ => sanitize::text(&r.message),
    }
}

/// The unit's processes as the real tree: each under its parent when the parent is in the unit,
/// depth first, with the depth of each. A process whose parent is outside is a root.
fn tree(procs: &[ProcKey], ppid: impl Fn(&ProcKey) -> Option<u32>) -> Vec<(usize, ProcKey)> {
    let inside = |pid: u32| procs.iter().any(|k| k.pid == pid);
    let parent = |k: &ProcKey| ppid(k).filter(|&pp| pp != k.pid && inside(pp));
    let mut stack: Vec<(usize, ProcKey)> = procs
        .iter()
        .rev()
        .filter(|k| parent(k).is_none())
        .map(|k| (0, *k))
        .collect();
    let mut out: Vec<(usize, ProcKey)> = Vec::with_capacity(procs.len());
    while let Some((depth, k)) = stack.pop() {
        if out.iter().any(|(_, x)| *x == k) {
            continue;
        }
        out.push((depth, k));
        stack.extend(
            procs
                .iter()
                .rev()
                .filter(|c| parent(c) == Some(k.pid))
                .map(|c| (depth + 1, *c)),
        );
    }
    // A parent loop in a damaged process table has no root: list what is left flat.
    for k in procs {
        if !out.iter().any(|(_, x)| x == k) {
            out.push((0, *k));
        }
    }
    out
}

fn unit_lines(u: &StopUnit, plan: &StopPlan, cx: &Ctx<'_>, multi: bool, out: &mut Vec<DLine>) {
    let row = cx.rows.get(&u.target.0);
    if multi {
        out.push(DLine::names(format!("Port {}", u.port), Role::Accent));
    }
    // The reason comes first: on a small terminal the rest is below the fold.
    if let Some(r) = &u.refusal {
        out.push(DLine::new(tui_message(r, u.service.as_ref()), Role::Alert));
        if let Some(s) = u
            .service
            .as_ref()
            .filter(|_| r.code != RefusalCode::ServiceManaged)
        {
            out.push(DLine::new(managed_by(s), Role::Normal));
        }
        if row.is_some() {
            out.push(DLine::new("", Role::Normal));
        }
    }
    if let Some(r) = row {
        let d = &r.doc;
        let proj = d
            .project
            .as_ref()
            .map_or(String::new(), |p| format!(" in {}", p.display_name));
        out.push(DLine::names(
            format!("{}{proj}", app_label(d)),
            Role::Strong,
        ));
        if let Some(b) = d.binds.first() {
            let at = crate::views::details::host_port(&b.address, u.port);
            out.push(DLine::new(format!("Listens on {at}."), Role::Normal));
        }
        let mut s = match (d.uptime_secs, starter_name(d)) {
            (Some(up), Some(who)) => format!("Started {} ago by {who}", duration(up)),
            (Some(up), None) => format!("Started {} ago", duration(up)),
            (None, Some(who)) => format!("Started by {who}"),
            (None, None) => String::new(),
        };
        if d.origin.session.as_ref().is_some_and(|x| !x.alive) {
            s.push_str(" (session ended)");
        }
        if !s.is_empty() {
            s.push('.');
        }
        if d.staleness.verdict == "stale" {
            s.push_str(" Stale.");
        }
        if !s.is_empty() {
            out.push(DLine::new(s.trim().to_string(), Role::Normal));
        }
    }
    if u.refusal.is_some() {
        return;
    }
    out.push(DLine::new("", Role::Normal));
    if let Some(c) = &u.container {
        let d = row.and_then(|r| r.doc.container.as_ref());
        let name = d.map_or(c.id.0.chars().take(12).collect(), |c| c.name.clone());
        let image = d.map_or(String::new(), |c| format!(" ({})", c.image));
        let engine = d.map_or("the container engine".into(), |c| engine_name(&c.engine));
        let name = sanitize::text(&name);
        out.push(DLine::names(
            if plan.options.force {
                format!("Kills container {name}{image} at once through {engine}.")
            } else {
                format!(
                    "Stops container {name}{image} through {engine}. It gets {}s to exit.",
                    cx.container_grace.as_secs()
                )
            },
            Role::Normal,
        ));
    } else {
        out.push(DLine::new(
            format!(
                "Ends {}:",
                plural(u.processes.len(), "process", "processes")
            ),
            Role::Normal,
        ));
        let ppid = |k: &ProcKey| {
            cx.snap
                .processes
                .iter()
                .find(|p| p.key == *k)
                .and_then(|p| p.ppid)
        };
        let last = u.processes.last().copied();
        for (depth, k) in tree(&u.processes, ppid) {
            let indent = if depth == 0 {
                String::new()
            } else {
                format!("{}{} ", "  ".repeat(depth - 1), cx.theme.branch())
            };
            let mut l = DLine::names(
                format!(
                    "  {:>6}  {indent}{}",
                    k.pid,
                    proc_text(cx.snap, &k, cx.redact)
                ),
                Role::Normal,
            );
            if u.holder == Some(k) || (u.holder.is_none() && last == Some(k)) {
                l.right = Some(format!("holds {}", u.port));
            }
            out.push(l);
        }
        out.push(DLine::new("", Role::Normal));
        let (it, does) = if u.processes.len() == 1 {
            ("it", "it does")
        } else {
            ("them", "they do")
        };
        let how = if plan.options.force {
            format!("Forces {it} to end at once (SIGKILL).")
        } else {
            let sig = match plan.options.signal {
                Some(whosgot_core::probe::Signal::Int) => " (SIGINT)",
                Some(whosgot_core::probe::Signal::Hup) => " (SIGHUP)",
                _ => "",
            };
            format!(
                "Asks {it} to exit first{sig}. Forces {it} only if {does} not react in {}s.",
                plan.options.grace.as_secs()
            )
        };
        out.push(DLine::new(how, Role::Normal));
    }
    for w in &u.warnings {
        out.push(DLine::names(sanitize::text(w), Role::Alert));
    }
}

pub struct Built {
    pub title: String,
    pub lines: Vec<DLine>,
    pub keys: Vec<(&'static str, String)>,
    pub all_refused: bool,
    pub has_compose: bool,
    pub can_elevate: bool,
    pub copy_cmd: Option<String>,
}

pub fn build(plan: &StopPlan, cx: &Ctx<'_>) -> Built {
    let multi = plan.units.len() > 1;
    let mut lines = Vec::new();
    for (i, u) in plan.units.iter().enumerate() {
        if i > 0 {
            lines.push(DLine::new("", Role::Normal));
        }
        unit_lines(u, plan, cx, multi, &mut lines);
    }
    let run: Vec<&StopUnit> = plan.units.iter().filter(|u| u.refusal.is_none()).collect();
    let all_refused = run.is_empty();
    let procs: usize = run.iter().map(|u| u.processes.len()).sum();
    let conts = run.iter().filter(|u| u.container.is_some()).count();
    let ports: BTreeSet<u16> = run.iter().flat_map(|u| u.ports.iter().copied()).collect();
    if !all_refused && (multi || ports.len() > 1) {
        let names: Vec<String> = ports.iter().map(u16::to_string).collect();
        let mut t = format!(
            "Stops {} ({})",
            plural(ports.len(), "port", "ports"),
            names.join(", ")
        );
        if procs > 0 {
            t.push_str(&format!(", {}", plural(procs, "process", "processes")));
        }
        if conts > 0 {
            t.push_str(&format!(", {}", plural(conts, "container", "containers")));
        }
        let refused = plan.units.len() - run.len();
        if refused > 0 {
            t.push_str(&format!(" ({refused} refused)"));
        }
        // First, so it is on screen however long the list is.
        let total = [DLine::names(t, Role::Accent), DLine::new("", Role::Normal)];
        lines.splice(0..0, total);
    }
    let has_compose = run.iter().any(|u| {
        u.container.is_some()
            && cx.rows.get(&u.target.0).is_some_and(|r| {
                r.doc
                    .container
                    .as_ref()
                    .is_some_and(|c| c.compose.is_some())
            })
    });
    let can_elevate =
        plan.units.iter().any(|u| {
            u.refusal.as_ref().is_some_and(|r| match r.code {
                RefusalCode::OtherUser | RefusalCode::NeedsElevation => true,
                // Elevated, whosgot may see the holder. Not when the listener itself is gone.
                RefusalCode::UnknownOwner => {
                    !cx.snap.host.elevated
                        && cx.snap.listeners.iter().any(|l| {
                            l.id == u.target && l.process.is_none() && l.container.is_none()
                        })
                }
                _ => false,
            })
        });
    let title = match (plan.units.as_slice(), all_refused) {
        ([u], true) => format!("Cannot stop {}", u.port),
        ([u], false) => format!("Stop {}?", u.port),
        (us, true) => format!("Cannot stop these {}", us.len()),
        (_, false) => format!("Stop {}?", plural(ports.len(), "port", "ports")),
    };
    let copy_cmd = plan
        .units
        .iter()
        .find_map(|u| u.service.as_ref().map(|s| (s, u.holder)))
        .map(|(s, holder)| {
            // The holder's owner is the user the unit belongs to, also in an elevated TUI.
            let uid = holder
                .and_then(|k| cx.snap.processes.iter().find(|p| p.key == k))
                .and_then(|p| p.uid.as_ref())
                .and_then(|u| u.0.parse().ok())
                .or(cx.snap.host.uid);
            sanitize::text(&whosgot_core::stop::stop_command(s, uid))
        });
    if let (true, Some(c)) = (all_refused, &copy_cmd) {
        lines.push(DLine::new(format!("Use: {c}"), Role::Normal));
    }
    let one = !multi && procs <= 1;
    let keys = if all_refused {
        let mut k = Vec::new();
        if can_elevate {
            k.push(("e", "restart whosgot elevated".to_string()));
        }
        if copy_cmd.is_some() {
            k.push(("y", "copy the command".into()));
        }
        k.push(("esc", "close".into()));
        k
    } else {
        let it = if one { "it" } else { "them" };
        let mut k = vec![("y", format!("stop {it}")), ("esc", format!("keep {it}"))];
        k.push(if plan.options.force {
            ("f", "ask first".into())
        } else {
            ("f", "force at once".into())
        });
        if plan.options.only_listener {
            k.push(("l", "end the whole group".into()));
        } else if procs > 1 || (multi && procs > 0) {
            k.push(("l", "end only what holds the port".into()));
        }
        if has_compose {
            k.push((
                "c",
                if plan.options.compose {
                    "only this container".into()
                } else {
                    "whole compose project".into()
                },
            ));
        }
        k
    };
    Built {
        title,
        lines,
        keys,
        all_refused,
        has_compose,
        can_elevate,
        copy_cmd,
    }
}

/// The question as panel text `w` wide. Lines that start with spaces (the process list) or
/// carry a right-hand note are cut, so each process keeps one line; other lines wrap.
pub fn content(d: &StopDialog, w: usize, t: Theme) -> Content {
    let mut text: Vec<Line> = vec![Vec::new()];
    let warn = "This changed since you were asked. Check it and confirm again.";
    if d.changed {
        text.extend(wrap(warn, w).into_iter().map(|s| line(s, Role::Warn)));
        text.push(Vec::new());
    }
    let mut must_see = 0;
    for l in &d.lines {
        if let Some(note) = &l.right {
            let room = w.saturating_sub(width(note) + 2);
            let s = fit(&l.text, room, t.ellipsis());
            let pad = room.saturating_sub(width(&s)) + 2;
            text.push(line(format!("{s}{}{note}", " ".repeat(pad)), l.role));
        } else if l.text.starts_with(' ') {
            text.push(line(l.text.clone(), l.role));
        } else {
            text.extend(wrap(&l.text, w).into_iter().map(|s| line(s, l.role)));
        }
        if l.names {
            must_see = text.len();
        }
    }
    let mut keys = flow(&d.keys_now(), w);
    // The key that stops has the colour of the question.
    if let Some(first) = keys.first_mut().and_then(|l| l.first_mut())
        && !d.all_refused
        && !d.must_read()
        && d.plan.is_some()
    {
        *first = seg(first.0.clone(), Role::Alert);
    }
    Content {
        head: vec![line(d.title.clone(), Role::Alert)],
        text,
        keys,
        scroll: d.scroll,
        must_see,
        ..Content::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_dialog_draws_siblings_under_their_parent() {
        let k = |pid| ProcKey { pid, start_raw: 1 };
        // npm (10) runs sh (11) and node (12); sh runs next (13). 99's parent is outside.
        let parents = [(10, 1), (11, 10), (12, 10), (13, 11), (99, 5)];
        let ppid = |key: &ProcKey| parents.iter().find(|p| p.0 == key.pid).map(|p| p.1);
        let got: Vec<(usize, u32)> = tree(&[k(10), k(11), k(12), k(13), k(99)], ppid)
            .into_iter()
            .map(|(d, key)| (d, key.pid))
            .collect();
        assert_eq!(got, [(0, 10), (1, 11), (2, 13), (1, 12), (0, 99)]);
        // A loop in the table still lists every process once.
        let looped = |key: &ProcKey| Some(if key.pid == 1 { 2 } else { 1 });
        assert_eq!(tree(&[k(1), k(2)], looped).len(), 2);
    }
}
