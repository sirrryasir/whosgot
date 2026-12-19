//! What the panel says about the row or group under the cursor (spec 4.4): the answer first,
//! then the facts, then the keys. Facts that do not apply are left out.

use whosgot_core::schema::{ListenerDoc, ProjectDoc};

use crate::app::{App, Focus, Probe};
use crate::state::{GroupInfo, Row, State, app_label, duration, framework_label, notes, plural};
use crate::state::{short_path, starter_name, up_label};
use crate::theme::Role;
use crate::views::panel::{Content, Line, flow, line, seg, wrap};
use crate::views::{fit, width};

/// Width of a fact's label with the space after it.
const LABEL: usize = 9;
/// Longer lines are hard to read, so wide panels wrap here.
const READ: usize = 76;
/// A longer command line ends in an ellipsis; `y` copies all of it.
const COMMAND_LINES: usize = 4;

/// The panel for the row or group under the cursor. `small` is the height of one below the
/// list: blank lines and keys are left out there, and a very low one gets to the answer at once.
pub fn content(app: &App, w: usize, small: Option<u16>) -> Option<Content> {
    let w = w.min(READ);
    let mut c = if let Some(r) = app.cursor_row() {
        row_content(app, r, w)
    } else {
        group_content(app, app.cursor_group()?, w)
    };
    if let Some(h) = small {
        c.head.truncate(if h < 4 { 1 } else { 9 });
        c.text.retain(|l| !l.is_empty());
        c.keys.clear();
        c.quiet = true;
    }
    c.scroll = if app.focus == Focus::Details {
        app.details_scroll
    } else {
        0
    };
    Some(c)
}

fn in_project(p: &ProjectDoc) -> String {
    match p.vcs.as_ref().and_then(|v| v.branch.as_ref()) {
        Some(b) => format!("{}, branch {b}", p.display_name),
        None => p.display_name.clone(),
    }
}

fn row_content(app: &App, r: &Row, w: usize) -> Content {
    let d = &r.doc;
    if app.staging {
        return Content {
            head: vec![line(d.port.to_string(), Role::Key)],
            text: vec![Vec::new(), line("Reading the details...", Role::Normal)],
            ..Content::default()
        };
    }
    let mut port = d.port.to_string();
    if d.protocol == "udp" {
        port.push_str(" udp");
    }
    let mut head = vec![vec![
        seg(format!("{port}  "), Role::Key),
        seg(app_label(d), Role::Strong),
    ]];
    head.push(match &d.project {
        Some(p) => line(in_project(p), Role::Normal),
        None => line("(no project)", Role::Normal),
    });
    let state = State::of(r);
    let mut text: Vec<Line> = vec![Vec::new()];
    for (i, s) in answer(app, r).iter().enumerate() {
        for (j, part) in wrap(s, w.saturating_sub(2)).into_iter().enumerate() {
            let first = i == 0 && j == 0;
            text.push(vec![
                if first && !r.is_gone() {
                    seg(format!("{} ", app.theme.dot(state)), state.role())
                } else {
                    seg("  ", Role::Normal)
                },
                seg(part, if i == 0 { Role::Strong } else { Role::Normal }),
            ]);
        }
    }
    text.push(Vec::new());
    for (label, value) in facts(app, r) {
        fact(&mut text, label, &value, w, app);
    }
    let mut keys = vec![("x", stop_label(app, "stop"))];
    if d.url.is_some() {
        keys.push(("o", "open".into()));
    }
    keys.push(("y", "copy".into()));
    keys.push(("enter", "more".into()));
    Content {
        head,
        text,
        keys: if r.is_gone() {
            Vec::new()
        } else {
            flow(&keys, w)
        },
        ..Content::default()
    }
}

fn fact(out: &mut Vec<Line>, label: &str, value: &str, w: usize, app: &App) {
    let room = w.saturating_sub(LABEL);
    let mut parts = wrap(value, room);
    if label == "command" && parts.len() > COMMAND_LINES {
        parts.truncate(COMMAND_LINES);
        if let Some(last) = parts.last_mut() {
            let ell = app.theme.ellipsis();
            *last = fit(last, room.saturating_sub(width(ell)), "") + ell;
        }
    }
    for (i, part) in parts.into_iter().enumerate() {
        let label = if i == 0 { label } else { "" };
        out.push(vec![
            seg(format!("{label:<LABEL$}"), Role::Accent),
            seg(part, Role::Normal),
        ]);
    }
}

/// What to know about the port, one sentence a line, the most important first.
fn answer(app: &App, r: &Row) -> Vec<String> {
    let d = &r.doc;
    if r.is_gone() {
        return vec!["Gone. Nothing listens here any more.".into()];
    }
    if r.stopping.is_some() {
        return vec!["Stopping.".into()];
    }
    let mut v = Vec::new();
    let reason = |code: &str| d.staleness.reasons.iter().find(|x| x.code == code);
    let unused = reason("no-connections")
        .and_then(|x| x.detail.as_deref())
        .and_then(|s| humantime::parse_duration(s).ok())
        .map(|x| duration(x.as_secs()));
    let nobody_sees = d.process.is_none() && d.container.is_none();
    if nobody_sees {
        v.push("The OS hides which process holds this port.".to_string());
    }
    match (d.staleness.verdict.as_str(), d.activity.connections, unused) {
        ("stale", _, Some(t)) => v.push(format!("Stale. Unused for {t}.")),
        ("stale", _, None) => v.push("Stale. Nothing uses it.".into()),
        (_, Some(n), _) if n > 0 => v.push(format!(
            "In use. {} open.",
            plural(n as usize, "connection", "connections")
        )),
        ("idle", _, Some(t)) => v.push(format!("Running, unused for {t}.")),
        (_, Some(_), _) => v.push("Running, nobody connected.".into()),
        (_, None, _) if nobody_sees => {}
        (_, None, _) => v.push("Running.".into()),
    }
    if d.origin.orphaned || d.origin.session.as_ref().is_some_and(|s| !s.alive) {
        v.push(match starter_name(d) {
            Some(n) => format!("{n} started it and that session has ended."),
            None => "The session that started it has ended.".into(),
        });
    }
    for (code, say) in [
        ("cwd-deleted", "Its folder was deleted."),
        ("worktree-gone", "Its git worktree is gone."),
        ("exe-deleted", "Its program file was deleted."),
    ] {
        if reason(code).is_some() {
            v.push(say.into());
        }
    }
    match d.exposure.level.as_str() {
        "lan" => v.push("Other devices on your network can reach it.".into()),
        "vpn" => v.push("Other devices on your VPN can reach it.".into()),
        "public" => v.push("It listens on a public address: the internet may reach it.".into()),
        _ => {}
    }
    if let Some(s) = &d.service {
        v.push(format!(
            "{} unit {} ({}) runs it and may restart it.",
            s.manager, s.unit, s.scope
        ));
    }
    if let Some(p) = d.process.as_ref().filter(|p| p.restricted.is_restricted) {
        v.push(format!(
            "The OS hides its {}.",
            hidden(&p.restricted.missing)
        ));
    }
    if r.restricted() && !app.host.elevated {
        v.push("e restarts whosgot elevated to see it.".into());
    }
    v
}

fn hidden(missing: &[String]) -> String {
    let words: Vec<String> = missing
        .iter()
        .map(|m| match m.as_str() {
            "cwd" => "folder".into(),
            "cmdline" => "command line".into(),
            "exe" => "program file".into(),
            "env-markers" => "starter".into(),
            m => m.replace(['_', '-'], " "),
        })
        .collect();
    match words.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        Some((last, _)) => last.clone(),
        None => "details".into(),
    }
}

fn bytes(n: u64) -> String {
    if n >= 1 << 30 {
        format!("{:.1} GB", n as f64 / f64::from(1u32 << 30))
    } else {
        format!("{} MB", n >> 20)
    }
}

pub fn host_port(addr: &str, port: u16) -> String {
    if addr.contains(':') {
        format!("[{addr}]:{port}")
    } else {
        format!("{addr}:{port}")
    }
}

fn reach(d: &ListenerDoc) -> String {
    let who = match d.exposure.level.as_str() {
        "loopback" => "this machine only",
        "host" => "this machine, its virtual machines and containers",
        "lan" => "your network",
        "vpn" => "your VPN",
        "public" => "the internet",
        x => x,
    };
    let binds = || d.binds.iter().map(|b| b.address.clone()).collect();
    let mut at: Vec<String> = if d.exposure.level == "loopback" {
        binds()
    } else {
        d.exposure.reachable.clone()
    };
    if at.is_empty() {
        at = binds();
    }
    let mut s = who.to_string();
    for a in at {
        s.push_str(&format!(", {a}"));
    }
    if d.exposure.wildcard {
        s.push_str(" (listens on every address)");
    }
    s
}

fn facts(app: &App, r: &Row) -> Vec<(&'static str, String)> {
    let d = &r.doc;
    let home = app.opts.home.as_deref();
    let mut v: Vec<(&'static str, String)> = Vec::new();
    if let Some(u) = &d.url {
        v.push(("open", u.clone()));
    }
    match app.probes.get(&d.id) {
        Some(Probe::Running) => v.push(("http", "asking...".into())),
        Some(Probe::Done(p)) => {
            let mut s = p.status.to_string();
            if let Some(x) = &p.server {
                s.push_str(&format!(", {x}"));
            }
            if let Some(x) = &p.title {
                s.push_str(&format!(", \"{x}\""));
            }
            v.push(("http", s));
        }
        Some(Probe::Failed(e)) => v.push(("http", format!("no answer ({e})"))),
        None => {}
    }
    v.push(("reach", reach(d)));
    for n in &d.exposure.notes {
        v.push(("", n.clone()));
    }
    let by = match (starter_name(d), d.origin.confidence == "low") {
        (Some(n), true) => Some(format!("probably {n}")),
        (Some(n), false) => Some(n),
        (None, _) => None,
    };
    let ago = d.uptime_secs.map(|s| format!("{} ago", duration(s)));
    let by: Vec<String> = [by, ago].into_iter().flatten().collect();
    if !by.is_empty() {
        v.push(("by", by.join(", ")));
    }
    if let Some(p) = &d.process {
        v.push(("process", format!("{} {}", p.name, p.pid)));
        let mut s = Vec::new();
        if let Some(m) = p.rss_bytes {
            s.push(bytes(m));
        }
        if let Some(c) = p.cpu_percent {
            s.push(format!("CPU {c:.1}%"));
        }
        if let Some(u) = p
            .user
            .as_ref()
            .filter(|u| app.host.user.as_ref() != Some(u))
        {
            s.push(format!("user {u}"));
        }
        if !s.is_empty() {
            v.push(("", s.join(", ")));
        }
    } else if let Some(u) = d.owner.as_ref().map(|o| o.user.as_ref().unwrap_or(&o.uid)) {
        v.push(("user", u.clone()));
    }
    if let Some(c) = &d.container {
        let mut s = format!("{}, {}, {}", c.name, c.image, c.state);
        if let Some(k) = &c.compose {
            s.push_str(&format!(", {} in compose project {}", k.service, k.project));
        }
        v.push(("runs in", format!("{s} ({})", c.engine)));
    }
    if !d.origin.chain.is_empty() {
        let sep = format!(" {} ", app.theme.chain());
        // Root first.
        let chain: Vec<String> = d
            .origin
            .chain
            .iter()
            .rev()
            .map(|c| format!("{} {}", c.name.as_deref().unwrap_or("?"), c.pid))
            .collect();
        v.push(("parents", chain.join(&sep)));
    }
    if let Some(p) = &d.project {
        let mut s = short_path(&p.root, home);
        if let Some(m) = p.vcs.as_ref().and_then(|v| v.main_root.as_ref()) {
            s.push_str(&format!(", worktree of {}", short_path(m, home)));
        }
        v.push(("folder", s));
    } else if let Some(c) = d.process.as_ref().and_then(|p| p.cwd.as_ref()) {
        v.push(("folder", short_path(c, home)));
    }
    if let Some(p) = &d.process {
        if let Some(c) = &p.cmdline {
            v.push(("command", c.join(" ")));
        } else if let Some(title) = &p.title {
            v.push(("command", title.clone()));
        }
    }
    if let Some(ver) = d.framework.as_ref().and_then(|f| f.version.as_ref())
        && ver.contains('.')
    {
        v.push(("version", ver.clone()));
    }
    if let (true, Some(p)) = (r.others > 0, &d.process) {
        let same = |o: &&Row| {
            !o.is_gone()
                && o.doc.id != d.id
                && o.doc.process.as_ref().is_some_and(|x| x.pid == p.pid)
        };
        let ports: Vec<String> = app
            .rows
            .values()
            .filter(same)
            .map(|o| o.doc.port.to_string())
            .collect();
        v.push(("also on", ports.join(", ")));
    }
    if let Some(l) = &d.lease {
        let purpose = l
            .purpose
            .as_ref()
            .map_or(String::new(), |p| format!(", {p}"));
        v.push(("reserved", format!("by {}{purpose}", l.holder)));
    }
    if let Some(h) = app.stop_hints.get(&d.id).filter(|_| !r.is_gone()) {
        v.push((
            "stop",
            match app.marks_shown().len() {
                0 => stop_text(h),
                n => format!("x stops the {n} marked"),
            },
        ));
    }
    v
}

/// What `x` would do for this row (spec 6 `listener.stop`).
fn stop_text(h: &whosgot_core::schema::StopHintDoc) -> String {
    if let Some(r) = &h.refusal {
        return format!("refused: {}", r.message);
    }
    let n = plural(h.pids.len(), "process", "processes");
    match h.method.as_str() {
        "container" => match &h.container {
            Some(c) => format!("x stops the container {c}"),
            None => "x stops the container".into(),
        },
        _ if h.pids.len() == 1 => "x stops the process".into(),
        "process-group" => format!("x stops its process group, {n}"),
        "process-tree" => format!("x stops its process tree, {n}"),
        _ => "nothing to stop".into(),
    }
}

/// What `x` does, with the footer's rule: marked rows come first.
pub fn stop_label(app: &App, unmarked: &str) -> String {
    match app.marks_shown().len() {
        0 => unmarked.to_string(),
        n => format!("stop {n} marked"),
    }
}

fn group_content(app: &App, g: &GroupInfo, w: usize) -> Content {
    let rows: Vec<&Row> = g.ids.iter().filter_map(|i| app.rows.get(i)).collect();
    let mut head = vec![vec![seg(g.name.clone(), Role::Strong)]];
    if !g.detail.is_empty() {
        head.extend(
            wrap(&g.detail, w)
                .into_iter()
                .map(|s| line(s, Role::Normal)),
        );
    }
    let mut text = vec![Vec::new()];
    for r in rows {
        let d = &r.doc;
        let app = match &d.container {
            Some(_) if d.framework.is_some() => framework_label(d),
            _ => app_label(d),
        };
        let mut l = vec![
            seg(format!("{:>5}  ", d.port), Role::Port),
            seg(format!("{app}, up {}", up_label(d)), Role::Normal),
        ];
        for (word, role) in notes(r) {
            l.push(seg(", ", Role::Normal));
            l.push(seg(word, role));
        }
        text.push(l);
    }
    let fold = if g.folded { "unfold" } else { "fold" };
    let keys = [
        ("x", stop_label(app, "stop all")),
        (if g.folded { "l" } else { "h" }, fold.into()),
        ("enter", "more".into()),
    ];
    Content {
        head,
        text,
        keys: flow(&keys, w),
        ..Content::default()
    }
}
