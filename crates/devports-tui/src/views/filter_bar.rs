//! The header line, the footer (hints, status or the filter line) and the quick-filter menu.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::{App, Focus};
use crate::state::ViewMode;
use crate::theme::Role;
use crate::views::sort_menu::{menu_size, render_menu};
use crate::views::{fit, put, width};

const QUICK: [(char, &str); 6] = [
    ('s', "stale"),
    ('e', "exposed"),
    ('o', "orphaned"),
    ('c', "containers"),
    ('m', "mine"),
    ('0', "clear"),
];

pub fn quick_size(area: Rect) -> Rect {
    menu_size(area, QUICK.len(), 26)
}

pub fn render_quick(app: &App, area: Rect, buf: &mut Buffer) {
    let lines: Vec<(char, String)> = QUICK.iter().map(|(k, s)| (*k, (*s).to_string())).collect();
    render_menu(app, quick_size(area), "Quick filter", &lines, buf);
}

fn every(app: &App) -> String {
    if app.paused {
        "paused".into()
    } else {
        let d = app.opts.refresh;
        if d.as_secs() == 0 {
            format!("every {}ms", d.as_millis())
        } else {
            format!("every {}s", d.as_secs())
        }
    }
}

pub fn header(app: &App, buf: &mut Buffer, area: Rect) {
    let t = app.theme;
    let c = &app.counts;
    // Parts in priority order; the last ones are dropped first when the line is narrow.
    let mut parts: Vec<String> = Vec::new();
    if !app.loaded {
        parts.push("scanning...".into());
    } else if app.filter.query.is_some() {
        parts.push(format!("{} of {} listeners", c.shown, c.base));
        parts.push(format!("filter: {}", app.filter.text));
    } else {
        parts.push(crate::state::plural(c.shown, "listener", "listeners"));
        parts.push(if app.show_all {
            "showing all".into()
        } else {
            format!("{} hidden", c.hidden)
        });
        parts.push(format!("{} stale", c.stale));
        parts.push(format!("{} exposed", c.exposed));
    }
    let mut right = app.host.name.clone();
    if let Some(v) = app.host.wsl {
        right.push_str(&format!("   WSL{v}"));
    }
    let every = every(app);
    let right_w = width(&right) + 3 + width(&every) + 1 + if app.host.elevated { 11 } else { 0 };
    let room = (area.width as usize).saturating_sub(right_w + 1);
    let join = |p: &[String]| format!(" devports   {}", p.join("   "));
    while parts.len() > 1 && width(&join(&parts)) > room {
        parts.pop();
    }
    let left = join(&parts);
    put(
        buf,
        0,
        0,
        &fit(&left, room, t.ellipsis()),
        t.style(Role::Normal),
        area.right(),
    );
    let x = area.width.saturating_sub(right_w as u16);
    let mut x = put(buf, x, 0, &right, t.style(Role::Normal), area.right());
    if app.host.elevated {
        x = put(
            buf,
            x + 3,
            0,
            "elevated",
            t.style(Role::Alert),
            area.right(),
        ) - 3;
    }
    put(buf, x + 3, 0, &every, t.style(Role::Muted), area.right());
}

/// The hint list that fits `w`: lower-priority hints (before `? help`) go first.
fn fit_hints(hints: &[&str], w: usize) -> String {
    let mut v: Vec<&str> = hints.to_vec();
    let line = |v: &[&str]| format!(" {}", v.join("   "));
    while v.len() > 3 && width(&line(&v)) > w {
        v.remove(v.len() - 3);
    }
    line(&v)
}

fn main_hints(app: &App) -> Vec<&'static str> {
    vec![
        "/ filter",
        "x stop",
        "enter details",
        if app.view == ViewMode::Flat {
            "o open"
        } else {
            "h/l fold"
        },
        "v view",
        "s sort",
        "a show all",
        "? help",
        "q quit",
    ]
}

fn hints(app: &App, w: usize) -> String {
    if app.items.is_empty() {
        return fit_hints(&["a show all", "? help", "q quit"], w);
    }
    if app.details_open && app.focus == Focus::Details {
        return fit_hints(
            &[
                "j k scroll",
                "y copy",
                "tab table",
                "esc back",
                "? help",
                "q quit",
            ],
            w,
        );
    }
    format!(" {}", main_hints(app).join("   "))
}

pub fn footer(app: &App, buf: &mut Buffer, area: Rect) {
    let t = app.theme;
    let y = area.height - 1;
    let w = area.width as usize;
    if app.filter.editing {
        let text = format!(" /{}{}", app.filter.text, t.cursor_block());
        put(
            buf,
            0,
            y,
            &fit(&text, w, t.ellipsis()),
            t.style(Role::Normal),
            area.right(),
        );
        let right = match &app.filter.error {
            Some(e) => (e.clone(), Role::Alert),
            None => (
                "enter keep   esc clear   tab complete   ctrl-u wipe".into(),
                Role::Muted,
            ),
        };
        let rw = width(&right.0);
        if rw + width(&text) + 2 <= w {
            put(
                buf,
                (w - rw - 1) as u16,
                y,
                &right.0,
                t.style(right.1),
                area.right(),
            );
        }
        return;
    }
    let msg = if let Some((m, role, _)) = &app.status {
        Some((format!(" {m}"), *role))
    } else if let Some((id, (since, grace))) = app
        .rows
        .iter()
        .find_map(|(id, r)| r.stopping.map(|s| (id, s)))
    {
        let left = grace
            .saturating_sub(app.now.duration_since(since))
            .as_secs();
        let port = app.rows[id].doc.port;
        Some((
            format!(" Stopping port {port}. Forced in {left}s if it is still running."),
            Role::Warn,
        ))
    } else if let Some(e) = app.error.as_ref().filter(|_| !app.rows.is_empty()) {
        Some((
            format!(" Could not refresh: {e}. Showing the last data."),
            Role::Alert,
        ))
    } else if app.counts.restricted > 0 {
        Some((
            format!(
                " {} {} details hidden by the OS.  e restart elevated   enter what is missing",
                crate::state::plural(app.counts.restricted, "listener", "listeners"),
                if app.counts.restricted == 1 {
                    "has"
                } else {
                    "have"
                }
            ),
            Role::Normal,
        ))
    } else {
        None
    };
    if msg.is_none()
        && app.warnings > 0
        && !app.items.is_empty()
        && !(app.details_open && app.focus == Focus::Details)
    {
        // Spec 9.5: a count of warn-level diagnostics.
        let note = format!(
            "{} (devports doctor)",
            crate::state::plural(app.warnings, "warning", "warnings")
        );
        let room = w.saturating_sub(width(&note) + 3);
        let text = fit_hints(&main_hints(app), room);
        put(
            buf,
            0,
            y,
            &fit(&text, room, t.ellipsis()),
            t.style(Role::Normal),
            area.right(),
        );
        put(
            buf,
            (w - width(&note) - 1) as u16,
            y,
            &note,
            t.style(Role::Warn),
            area.right(),
        );
        return;
    }
    let (text, role) = msg.unwrap_or_else(|| (hints(app, w), Role::Normal));
    put(
        buf,
        0,
        y,
        &fit(&text, w, t.ellipsis()),
        t.style(role),
        area.right(),
    );
}
