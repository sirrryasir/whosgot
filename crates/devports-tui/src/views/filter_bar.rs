//! The header line, the footer (hints, status or the filter line) and the quick-filter menu.

use crossterm::event::KeyCode;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use devports_core::schema::sanitize;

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
    if let Some(label) = &app.host.wsl {
        right.push_str(&format!("   {label}"));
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
    let msg = footer_msg(app);
    if msg.is_none() && warnings_note(app) {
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

fn warnings_note(app: &App) -> bool {
    app.warnings > 0 && !app.items.is_empty() && !(app.details_open && app.focus == Focus::Details)
}

/// The hint line the footer shows now, or `None` when it shows a message instead.
fn hint_line(app: &App) -> Option<String> {
    if app.filter.editing || footer_msg(app).is_some() {
        return None;
    }
    let w = app.size.0 as usize;
    Some(if warnings_note(app) {
        let note = format!(
            "{} (devports doctor)",
            crate::state::plural(app.warnings, "warning", "warnings")
        );
        fit_hints(&main_hints(app), w.saturating_sub(width(&note) + 3))
    } else {
        hints(app, w)
    })
}

/// The key of the footer hint at column `x`, for a click (spec 4.10).
pub fn hint_key_at(app: &App, x: u16) -> Option<KeyCode> {
    let line = hint_line(app)?;
    let mut col = 0usize;
    for part in line.split("   ") {
        let lead = part.len() - part.trim_start().len();
        let (start, end) = (col + lead, col + width(part));
        col = end + 3;
        if (start..end).contains(&(x as usize)) {
            return match part.trim().split(' ').next()? {
                "enter" => Some(KeyCode::Enter),
                "tab" => Some(KeyCode::Tab),
                "esc" => Some(KeyCode::Esc),
                k if k.chars().count() == 1 => k.chars().next().map(KeyCode::Char),
                // `h/l`, `j k`: two keys, no single action to run.
                _ => None,
            };
        }
    }
    None
}

fn footer_msg(app: &App) -> Option<(String, Role)> {
    if let Some((m, role, _)) = &app.status {
        Some((format!(" {m}"), *role))
    } else if let Some((id, s)) = app
        .rows
        .iter()
        .find_map(|(id, r)| r.stopping.map(|s| (id, s)))
    {
        let port = app.rows[id].doc.port;
        Some((format!(" {}", stopping_text(port, &s, app.now)), Role::Warn))
    } else if let Some(e) = app.error.as_ref().filter(|_| !app.rows.is_empty()) {
        Some((
            format!(" Could not refresh: {e}. Showing the last data."),
            Role::Alert,
        ))
    } else if let Some(e) = &app.opts.config_error {
        Some((
            format!(
                " Config not used: {}. Defaults in use; stops are refused until it is fixed.",
                sanitize::text(e)
            ),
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
    }
}

/// The footer while a stop runs: what happens next and when.
fn stopping_text(port: u16, s: &crate::state::Stopping, now: std::time::Instant) -> String {
    use crate::state::StopKind;
    let left = s
        .grace
        .saturating_sub(now.duration_since(s.since))
        .as_secs();
    match s.kind {
        StopKind::Signal => {
            format!("Stopping port {port}. Forced in {left}s if it is still running.")
        }
        StopKind::Kill => format!("Stopping port {port} with SIGKILL."),
        StopKind::Container => format!(
            "Stopping the container on port {port}. Killed in {left}s if it is still running."
        ),
        StopKind::ContainerKill => format!("Killing the container on port {port}."),
    }
}

#[cfg(test)]
mod stopping_tests {
    use std::time::{Duration, Instant};

    use super::stopping_text;
    use crate::state::{StopKind, Stopping};

    #[test]
    fn stop_countdown_matches_how_the_stop_ends() {
        let since = Instant::now();
        let now = since + Duration::from_secs(3);
        let text = |kind, grace| {
            stopping_text(
                3000,
                &Stopping {
                    since,
                    grace: Duration::from_secs(grace),
                    kind,
                },
                now,
            )
        };
        assert!(text(StopKind::Signal, 5).contains("Forced in 2s"));
        assert_eq!(text(StopKind::Kill, 0), "Stopping port 3000 with SIGKILL.");
        assert!(text(StopKind::Container, 10).contains("container on port 3000. Killed in 7s"));
        assert_eq!(
            text(StopKind::ContainerKill, 0),
            "Killing the container on port 3000."
        );
    }
}
