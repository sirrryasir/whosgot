//! The stop confirmation (spec 4.5): the core's stop plan rendered as text. The text is built
//! once when the plan arrives and then frozen, so a refresh cannot change what `y` confirms.

use std::collections::BTreeSet;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use whosgot_core::model::{ListenerId, ProcKey, ServiceManager, ServiceUnit, Snapshot};
use whosgot_core::schema::{redact, sanitize};
use whosgot_core::stop::{Refusal, RefusalCode, StopOptions, StopPlan, StopUnit, UnitKind};

use crate::state::{RowMap, app_label, duration, plural};
use crate::theme::{Role, Theme};
use crate::views::{boxed, fit, put, width as width_of};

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
    /// Right-aligned note, such as `holds port 3210`.
    pub right: Option<String>,
}

impl DLine {
    fn new(text: impl Into<String>, role: Role) -> Self {
        Self {
            text: text.into(),
            role,
            right: None,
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
    pub keys: String,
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
}

impl StopDialog {
    pub fn new(targets: Vec<ListenerId>, opts: StopOptions, seq: u64) -> Self {
        let title = if targets.len() == 1 {
            "Stop".to_string()
        } else {
            format!("Stop {} listeners", targets.len())
        };
        Self {
            targets,
            opts,
            phase: Phase::Planning,
            plan: None,
            title,
            lines: vec![DLine::new("Checking what a stop would do...", Role::Normal)],
            keys: "n  cancel".into(),
            all_refused: false,
            has_compose: false,
            can_elevate: false,
            copy_cmd: None,
            seq,
            changed: false,
            scroll: 0,
        }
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
        out.push(DLine::new(format!("Port {}", u.port), Role::Accent));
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
        let bind = d.binds.first().map_or_else(
            || u.port.to_string(),
            |b| format!("{}:{}", b.address, u.port),
        );
        let proj = d
            .project
            .as_ref()
            .map_or(String::new(), |p| format!("   {}", p.display_name));
        out.push(DLine::new(
            format!("{}{proj}   {bind}", app_label(d)),
            Role::Normal,
        ));
        let who = d
            .origin
            .name
            .clone()
            .or_else(|| d.origin.id.clone())
            .unwrap_or_else(|| d.origin.kind.clone());
        let known = d.origin.id.is_some() || d.origin.name.is_some();
        let mut s = match (d.uptime_secs, known) {
            (Some(up), true) => format!("Started {} ago by {who}", duration(up)),
            (Some(up), false) => format!("Started {} ago", duration(up)),
            (None, true) => format!("Started by {who}"),
            (None, false) => String::new(),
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
        out.push(DLine::new(
            format!(
                "This stops container {}{image} through {engine}, timeout {}s.",
                sanitize::text(&name),
                cx.container_grace.as_secs()
            ),
            Role::Normal,
        ));
    } else {
        out.push(DLine::new(
            format!(
                "This signals {}:",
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
            let mut l = DLine::new(
                format!(
                    "  {:>6}  {indent}{}",
                    k.pid,
                    proc_text(cx.snap, &k, cx.redact)
                ),
                Role::Normal,
            );
            if u.holder == Some(k) || (u.holder.is_none() && last == Some(k)) {
                l.right = Some(format!("holds port {}", u.port));
            }
            out.push(l);
        }
        out.push(DLine::new("", Role::Normal));
        let how = if plan.options.force {
            "SIGKILL now.".to_string()
        } else {
            let sig = match plan.options.signal {
                Some(whosgot_core::probe::Signal::Int) => "SIGINT",
                Some(whosgot_core::probe::Signal::Hup) => "SIGHUP",
                _ => "SIGTERM",
            };
            format!(
                "{sig} now. SIGKILL after {}s for any that remain.",
                plan.options.grace.as_secs()
            )
        };
        out.push(DLine::new(how, Role::Normal));
    }
    for w in &u.warnings {
        out.push(DLine::new(sanitize::text(w), Role::Alert));
    }
}

pub struct Built {
    pub title: String,
    pub lines: Vec<DLine>,
    pub keys: String,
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
        let total = [DLine::new(t, Role::Accent), DLine::new("", Role::Normal)];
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
        ([u], true) => format!("Cannot stop port {}", u.port),
        ([u], false) => format!("Stop port {}", u.port),
        (us, true) => format!("Cannot stop {} listeners", us.len()),
        (us, false) => format!("Stop {} listeners", us.len()),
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
    let keys = if all_refused {
        let mut k = Vec::new();
        if can_elevate {
            k.push("e  restart whosgot elevated".to_string());
        }
        if let Some(c) = &copy_cmd {
            k.push(format!("y  copy:  {c}"));
        }
        k.push("n  close".to_string());
        k.join("\n")
    } else {
        let mut k = String::from("y stop    f force now");
        if plan.units.iter().any(|u| u.kind != UnitKind::Container) {
            k.push_str("    l listener only");
        }
        if has_compose {
            k.push_str("    c compose project");
        }
        k.push_str("    n cancel");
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

fn dialog_width(area: Rect) -> u16 {
    area.width.saturating_sub(4).clamp(36, 80).min(area.width)
}

/// Text lines wrapped to what fits at this dialog width. Lines that start with spaces (the
/// process list) or carry a right-hand note are cut, not wrapped.
pub fn wrap(s: &str, w: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for word in s.split(' ') {
        if !cur.is_empty() && width_of(&cur) + 1 + width_of(word) > w {
            out.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(word);
    }
    out.push(cur);
    out
}

fn visual(d: &StopDialog, text_w: usize) -> Vec<DLine> {
    let mut out = Vec::new();
    for l in &d.lines {
        if l.right.is_some() || l.text.starts_with(' ') || width_of(&l.text) <= text_w {
            out.push(l.clone());
        } else {
            out.extend(
                wrap(&l.text, text_w)
                    .into_iter()
                    .map(|t| DLine::new(t, l.role)),
            );
        }
    }
    out
}

pub fn size(d: &StopDialog, area: Rect) -> Rect {
    let w = dialog_width(area);
    let n = visual(d, w.saturating_sub(6) as usize).len() as u16;
    let k = d.keys.lines().count().max(1) as u16;
    let body = (n + 5 + k).min(area.height.saturating_sub(2).max(5));
    centred(area, w, body)
}

pub fn centred(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width);
    let h = h.min(area.height);
    Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height - h) / 2,
        w,
        h,
    )
}

pub fn render(d: &StopDialog, area: Rect, buf: &mut Buffer, theme: Theme) {
    let r = size(d, area);
    let inner = boxed(buf, r, &d.title, theme);
    let width = inner.width as usize;
    let top = inner.y + 1;
    let key_lines: Vec<&str> = d.keys.lines().collect();
    let room = inner
        .height
        .saturating_sub(3 + key_lines.len().max(1) as u16) as usize;
    if d.changed {
        put(
            buf,
            inner.x + 2,
            inner.y,
            &fit(
                "The target changed. Check this and confirm again.",
                width.saturating_sub(2),
                theme.ellipsis(),
            ),
            theme.style(Role::Warn),
            inner.right(),
        );
    }
    let lines = visual(d, width.saturating_sub(4));
    for (y, l) in (top..).zip(lines.iter().skip(d.scroll).take(room)) {
        let right_w = l.right.as_ref().map_or(0, |s| width_of(s) + 2);
        let text = fit(&l.text, width.saturating_sub(4 + right_w), theme.ellipsis());
        put(
            buf,
            inner.x + 2,
            y,
            &text,
            theme.style(l.role),
            inner.right(),
        );
        if let Some(rt) = &l.right {
            let x = inner.right().saturating_sub(width_of(rt) as u16 + 2);
            put(buf, x, y, rt, theme.style(Role::Normal), inner.right());
        }
    }
    if lines.len() > room + d.scroll {
        put(
            buf,
            inner.right().saturating_sub(12),
            inner
                .bottom()
                .saturating_sub(2 + key_lines.len().max(1) as u16),
            "j k scroll",
            theme.style(Role::Normal),
            inner.right(),
        );
    }
    let first_key_y = inner
        .bottom()
        .saturating_sub(1 + key_lines.len().max(1) as u16);
    for (y, k) in (first_key_y..).zip(&key_lines) {
        put(
            buf,
            inner.x + 2,
            y,
            &fit(k, width.saturating_sub(2), theme.ellipsis()),
            theme.style(Role::Normal),
            inner.right(),
        );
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
