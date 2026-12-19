//! The details pane (spec 4.4): facts about the row under the cursor, or a project summary
//! when the cursor is on a group header. Lines that do not apply are left out.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use whosgot_core::schema::{ListenerDoc, ReasonDoc};

use crate::app::{App, Focus, Probe};
use crate::state::{Row, app_label, duration, plural, short_path};
use crate::theme::{Role, Theme};
use crate::views::{fit, hline, put};

pub struct Line {
    pub label: &'static str,
    pub text: String,
    pub role: Role,
}

fn line(label: &'static str, text: impl Into<String>) -> Line {
    Line {
        label,
        text: text.into(),
        role: Role::Normal,
    }
}

fn warn(label: &'static str, text: impl Into<String>, role: Role) -> Line {
    Line {
        label,
        text: text.into(),
        role,
    }
}

/// What `x` would do for this row (spec 6 `listener.stop`).
fn stop_line(h: &whosgot_core::schema::StopHintDoc) -> Line {
    if let Some(r) = &h.refusal {
        return warn("Stop", format!("refused: {}", r.message), Role::Warn);
    }
    let n = h.pids.len();
    let what = match h.method.as_str() {
        "container" => format!(
            "the container{}",
            h.container
                .as_ref()
                .map_or(String::new(), |c| format!(" {c}"))
        ),
        "process-group" => format!("its process group, {}", plural(n, "process", "processes")),
        "process-tree" => format!("its process tree, {}", plural(n, "process", "processes")),
        "process" => "the process".to_string(),
        _ => return line("Stop", "nothing to stop"),
    };
    line("Stop", format!("x stops {what}"))
}

fn reason(r: &ReasonDoc) -> String {
    let span = r
        .detail
        .as_deref()
        .and_then(|s| humantime::parse_duration(s).ok())
        .map(|d| duration(d.as_secs()));
    match (r.code.as_str(), span) {
        ("no-connections", Some(s)) => format!("no connections for {s}"),
        ("no-connections", None) => "no connections".into(),
        ("no-cpu", Some(s)) => format!("no CPU use for {s}"),
        ("no-cpu", None) => "no CPU use".into(),
        ("orphaned", _) => "starter session ended".into(),
        ("cwd-deleted", _) => "working directory deleted".into(),
        ("worktree-gone", _) => "worktree gone".into(),
        ("exe-deleted", _) => "executable deleted".into(),
        ("low-lifetime-cpu", _) => "almost no CPU in its lifetime".into(),
        (c, _) => c.replace('-', " "),
    }
}

fn host_port(addr: &str, port: u16) -> String {
    if addr.contains(':') {
        format!("[{addr}]:{port}")
    } else {
        format!("{addr}:{port}")
    }
}

fn bytes(n: u64) -> String {
    if n >= 1 << 30 {
        format!("{:.1} GB", n as f64 / f64::from(1u32 << 30))
    } else {
        format!("{} MB", n >> 20)
    }
}

pub fn row_lines(app: &App, r: &Row, t: Theme) -> Vec<Line> {
    let d: &ListenerDoc = &r.doc;
    let home = app.opts.home.as_deref();
    let mut v = Vec::new();
    if let Some(u) = &d.url {
        v.push(line("URL", u.clone()));
    }
    match app.probes.get(&d.id) {
        Some(Probe::Running) => v.push(line("HTTP", "probing...")),
        Some(Probe::Done(p)) => {
            let mut s = p.status.to_string();
            if let Some(x) = &p.server {
                s.push_str(&format!("   {x}"));
            }
            if let Some(x) = &p.title {
                s.push_str(&format!("   \"{x}\""));
            }
            v.push(line("HTTP", s));
        }
        Some(Probe::Failed(e)) => v.push(warn("HTTP", format!("no answer ({e})"), Role::Warn)),
        None => {}
    }
    if let Some(c) = &d.container {
        let mut s = format!("{}   {}   {}", c.name, c.image, c.engine);
        if let Some(k) = &c.compose {
            s.push_str(&format!("   compose {} / {}", k.project, k.service));
        }
        s.push_str(&format!("   {}", c.state));
        v.push(line("Container", s));
    }
    if !d.binds.is_empty() {
        let b: Vec<String> = d
            .binds
            .iter()
            .map(|b| host_port(&b.address, d.port))
            .collect();
        let note = if d.exposure.level == "loopback" {
            "loopback only".to_string()
        } else {
            d.exposure.level.clone()
        };
        v.push(line("Bind", format!("{}   {note}", b.join(", "))));
    }
    if d.exposure.level != "loopback" {
        let reach: Vec<String> = d
            .exposure
            .reachable
            .iter()
            .map(|a| host_port(a, d.port))
            .collect();
        let mut s = format!("{}: reachable at {}", d.exposure.level, reach.join(", "));
        if d.exposure.wildcard {
            s.push_str("   bound to a wildcard address");
        }
        s.push_str(&format!("   firewall: {}", d.exposure.firewall));
        v.push(warn("Exposure", s, Role::Warn));
        for n in &d.exposure.notes {
            v.push(line("", n.clone()));
        }
    }
    if let Some(p) = &d.process {
        let mut s = format!("{} {}", p.pid, p.name);
        if let Some(u) = &p.user {
            s.push_str(&format!("   user {u}"));
        }
        if let Some(up) = d.uptime_secs {
            s.push_str(&format!("   up {}", duration(up)));
        }
        v.push(line("Process", s));
        if let Some(c) = &p.cmdline {
            v.push(line("Command", c.join(" ")));
        } else if let Some(title) = &p.title {
            v.push(line("Command", title.clone()));
        }
    }
    if !d.origin.chain.is_empty() {
        let sep = format!(" {} ", t.chain());
        // Root first, the process itself last.
        let mut chain: Vec<String> = d
            .origin
            .chain
            .iter()
            .rev()
            .map(|c| format!("{} {}", c.name.as_deref().unwrap_or("?"), c.pid))
            .collect();
        if let Some(p) = &d.process {
            chain.push(format!("{} {}", p.name, p.pid));
        }
        v.push(line("Tree", chain.join(&sep)));
    }
    if let Some(p) = &d.project {
        let mut s = short_path(&p.root, home);
        if let Some(b) = p.vcs.as_ref().and_then(|v| v.branch.as_ref()) {
            s.push_str(&format!("   branch {b}"));
        }
        if let Some(m) = p.vcs.as_ref().and_then(|v| v.main_root.as_ref()) {
            s.push_str(&format!("   worktree of {}", short_path(m, home)));
        }
        v.push(line("Project", s));
    }
    if let Some(f) = &d.framework {
        let mut s = f.name.clone();
        if let Some(ver) = &f.version {
            s.push_str(&format!(" {ver}"));
        }
        if !f.evidence.is_empty() {
            s.push_str(&format!("   from: {}", f.evidence.join(", ")));
        }
        v.push(line("Framework", s));
    }
    {
        let o = &d.origin;
        let mut s = o
            .name
            .clone()
            .or_else(|| o.id.clone())
            .unwrap_or_else(|| o.kind.clone());
        match &o.session {
            Some(x) if x.alive => s.push_str(", session alive"),
            Some(_) => s.push_str(", session ended"),
            None => {}
        }
        if !o.evidence.is_empty() {
            let e: Vec<String> = o.evidence.iter().map(|e| e.detail.clone()).collect();
            s.push_str(&format!("   from: {}", e.join(", ")));
        }
        s.push_str(&format!("   {}", o.confidence));
        v.push(line("Origin", s));
    }
    {
        let mut s = Vec::new();
        if let Some(c) = d.activity.connections {
            s.push(plural(c as usize, "connection", "connections"));
        }
        if let Some(p) = d.process.as_ref().and_then(|p| p.cpu_percent) {
            s.push(format!("CPU {p:.1}%"));
        }
        if let Some(m) = d.process.as_ref().and_then(|p| p.rss_bytes) {
            s.push(format!("memory {}", bytes(m)));
        }
        if !s.is_empty() {
            v.push(line("Activity", s.join("   ")));
        }
    }
    if matches!(d.staleness.verdict.as_str(), "idle" | "stale") {
        for (i, r) in d.staleness.reasons.iter().enumerate() {
            let label = if i == 0 { "Stale" } else { "" };
            v.push(warn(label, reason(r), Role::Stale));
        }
    }
    if let Some(h) = app.stop_hints.get(&d.id) {
        v.push(stop_line(h));
    }
    if let Some(s) = &d.service {
        v.push(warn(
            "Service",
            format!(
                "{} unit {} ({}); it may restart this process",
                s.manager, s.unit, s.scope
            ),
            Role::Warn,
        ));
    }
    if let Some(p) = &d.process
        && p.restricted.is_restricted
    {
        let mut s = format!("missing: {}", p.restricted.missing.join(", "));
        if let Some(c) = &p.restricted.cause {
            s.push_str(&format!(" ({})", c.replace('_', " ")));
        }
        s.push_str("   e restarts whosgot elevated");
        v.push(warn("Restricted", s, Role::Warn));
    }
    if d.process.is_none() && d.container.is_none() {
        let mut s = "the OS hides which process holds this port".to_string();
        if !app.host.elevated {
            s.push_str("   e restarts whosgot elevated");
        }
        v.push(warn("Restricted", s, Role::Warn));
    }
    if let Some(l) = &d.lease {
        let mut s = l.holder.clone();
        if let Some(p) = &l.purpose {
            s.push_str(&format!(", {p}"));
        }
        v.push(line("Lease", s));
    }
    if r.others > 0
        && let Some(p) = &d.process
    {
        let ports: Vec<String> = app
            .rows
            .values()
            .filter(|o| {
                !o.is_gone()
                    && o.doc.id != d.id
                    && o.doc.process.as_ref().is_some_and(|x| x.pid == p.pid)
            })
            .map(|o| o.doc.port.to_string())
            .collect();
        v.push(line("Other ports", ports.join(", ")));
    }
    v
}

pub fn group_lines(app: &App, ids: &[String], t: Theme) -> Vec<Line> {
    let rows: Vec<&Row> = ids.iter().filter_map(|i| app.rows.get(i)).collect();
    let home = app.opts.home.as_deref();
    let mut v = Vec::new();
    if let Some(p) = rows.iter().find_map(|r| r.doc.project.as_ref()) {
        v.push(line("Root", short_path(&p.root, home)));
        if let Some(b) = p.vcs.as_ref().and_then(|v| v.branch.as_ref()) {
            v.push(line("Branch", b.clone()));
        }
        let trees: std::collections::BTreeSet<String> = rows
            .iter()
            .filter_map(|r| r.doc.project.as_ref()?.vcs.as_ref()?.worktree.clone())
            .collect();
        if !trees.is_empty() {
            v.push(line(
                "Worktrees",
                trees.into_iter().collect::<Vec<_>>().join(", "),
            ));
        }
    }
    let files: std::collections::BTreeSet<String> = rows
        .iter()
        .filter_map(|r| {
            r.doc
                .container
                .as_ref()?
                .compose
                .as_ref()?
                .working_dir
                .clone()
        })
        .collect();
    if !files.is_empty() {
        v.push(line(
            "Compose",
            files
                .into_iter()
                .map(|f| short_path(&f, home))
                .collect::<Vec<_>>()
                .join(", "),
        ));
    }
    for r in rows {
        v.push(line(
            "Listener",
            format!(
                "{}   {}   {}",
                r.doc.port,
                app_label(&r.doc),
                r.doc.staleness.verdict
            ),
        ));
    }
    let _ = t;
    v
}

pub fn render(app: &App, r: Rect, buf: &mut Buffer) {
    let t = app.theme;
    let wide = r.x > 0;
    let x0 = if wide { r.x + 1 } else { r.x };
    if wide {
        for y in r.y..r.bottom() {
            put(
                buf,
                r.x,
                y,
                &t.frame()[5].to_string(),
                t.style(Role::Muted),
                r.right(),
            );
        }
    } else {
        hline(buf, r.y, r.x, r.right(), t);
    }
    let focus = app.focus == Focus::Details;
    let body_y = if wide { r.y } else { r.y + 1 };
    let (title, right, lines): (String, Option<String>, Vec<Line>) =
        if let Some(row) = app.cursor_row() {
            let d = &row.doc;
            let mut s = format!("{}/{}", d.port, d.protocol);
            s.push_str(&format!("   {}", app_label(d)));
            if let Some(p) = &d.project {
                s.push_str(&format!("   {}", p.display_name));
            }
            (s, Some(d.staleness.verdict.clone()), row_lines(app, row, t))
        } else if let Some(g) = app.cursor_group() {
            (g.name.clone(), None, group_lines(app, &g.ids, t))
        } else {
            return;
        };
    let w = (r.right() - x0) as usize;
    put(
        buf,
        x0 + 1,
        body_y,
        &fit(&title, w.saturating_sub(2), t.ellipsis()),
        t.style(if focus { Role::Accent } else { Role::Normal }),
        r.right(),
    );
    if let Some(s) = right {
        let sw = s.chars().count() as u16;
        put(
            buf,
            r.right().saturating_sub(sw + 1),
            body_y,
            &s,
            t.style(Role::Normal),
            r.right(),
        );
    }
    let room = r.bottom().saturating_sub(body_y + 1) as usize;
    let max_scroll = lines.len().saturating_sub(room);
    let scroll = app.details_scroll.min(max_scroll);
    for (i, l) in lines.iter().skip(scroll).take(room).enumerate() {
        let y = body_y + 1 + i as u16;
        put(buf, x0 + 1, y, l.label, t.style(Role::Normal), r.right());
        put(
            buf,
            x0 + 12,
            y,
            &fit(&l.text, w.saturating_sub(12), t.ellipsis()),
            t.style(l.role),
            r.right(),
        );
    }
}
