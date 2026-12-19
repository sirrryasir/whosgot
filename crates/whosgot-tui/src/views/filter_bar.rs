//! The header line and the footer (hints, status or the filter line).

use crossterm::event::KeyCode;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use whosgot_core::schema::sanitize;

use crate::app::{App, Focus, Modal};
use crate::state::{ViewMode, plural};
use crate::theme::Role;
use crate::views::panel::{Line, draw_line, line_width, seg};
use crate::views::{fit, put, width};

const LEAD: &str = "  ";

fn count(n: usize, what: &str, role: Role) -> Option<(String, Role)> {
    (n > 0).then(|| seg(format!("{n} {what}"), role))
}

/// The marks that `x` takes, and the ones it leaves because they are not on screen.
fn marked(app: &App) -> impl Iterator<Item = (String, Role)> {
    let (taken, live) = (app.marks_shown().len(), app.marks_live());
    count(taken, "marked", Role::Strong)
        .into_iter()
        .chain(count(live - taken, "marked not shown", Role::Strong))
}

/// The totals, the last one the last to leave when the line is too narrow.
fn totals(app: &App) -> Vec<(String, Role)> {
    let c = &app.counts;
    let mut v = Vec::new();
    if !app.loaded {
        v.push(seg("reading ports...", Role::Normal));
    } else if app.filter.query.is_some() {
        v.push(seg(
            format!("{} of {} ports", c.shown, c.base),
            Role::Strong,
        ));
        v.extend(marked(app));
        v.push(seg(format!("filter: {}", app.filter.text), Role::Normal));
        if c.hidden_matches > 0 {
            let n = plural(c.hidden_matches, "hidden match", "hidden matches");
            v.push(seg(n, Role::Normal));
        }
    } else {
        v.push(seg(plural(c.shown, "port", "ports"), Role::Strong));
        v.extend(marked(app));
        v.extend(count(c.stale, "stale", Role::Stale));
        v.extend(count(c.exposed, "open to network", Role::Network));
        if app.show_all {
            v.push(seg("showing all", Role::Normal));
        } else {
            v.extend(count(c.hidden, "hidden", Role::Normal));
        }
    }
    v
}

/// What is unusual about this session: usually nothing.
fn session(app: &App) -> Line {
    let mut v: Line = Vec::new();
    if let Some(label) = &app.host.wsl {
        v.push(seg(format!("{label}  "), Role::Normal));
    }
    if app.paused {
        v.push(seg("paused  ", Role::Warn));
    }
    if app.host.elevated {
        v.push(seg("elevated  ", Role::Alert));
    }
    v
}

pub fn header(app: &App, buf: &mut Buffer, area: Rect) {
    let t = app.theme;
    let right = session(app);
    let room = (area.width as usize).saturating_sub(line_width(&right) + 1);
    let mut parts = totals(app);
    let whole = |p: &[(String, Role)]| {
        let mut l: Line = vec![seg(format!("{LEAD}whosgot"), Role::Key)];
        for (s, role) in p {
            l.push(seg("   ", Role::Normal));
            l.push(seg(s.clone(), *role));
        }
        l
    };
    if app.loaded && app.filter.query.is_none() {
        // What others can reach is a safety fact, so it is the last count to go.
        let is_net = |p: &(String, Role)| p.1 == Role::Network;
        if line_width(&whole(&parts)) > room {
            parts.retain(|p| p.1 != Role::Normal);
        }
        if line_width(&whole(&parts)) > room
            && let Some(p) = parts.iter_mut().find(|p| is_net(p))
        {
            p.0 = format!("{} on network", app.counts.exposed);
        }
        while parts.len() > 1 && line_width(&whole(&parts)) > room {
            let at = parts.iter().rposition(|p| !is_net(p)).unwrap_or(0);
            parts.remove(at);
        }
    }
    draw_line(buf, 0, 0, &whole(&parts), room as u16, t);
    let x = area.width.saturating_sub(line_width(&right) as u16);
    draw_line(buf, x, 0, &right, area.right(), t);
}

/// A key (or keys) and what it does.
type Hint = (&'static str, String);

const GAP: usize = 3;

fn hint_w((key, label): &Hint) -> usize {
    width(key) + 1 + width(label)
}

/// The hints that fit `w`: the ones just before `? all keys` go first, that one never. In a
/// question the last ones go first, `y` and `esc` never.
fn fit_hints(mut v: Vec<Hint>, w: usize, question: bool) -> Vec<Hint> {
    let all = |v: &[Hint]| LEAD.len() + v.iter().map(|h| hint_w(h) + GAP).sum::<usize>() - GAP;
    while v.len() > 1 && all(&v) > w {
        let at = if question {
            v.iter().rposition(|h| !["y", "esc"].contains(&h.0))
        } else {
            Some(v.len() - 2)
        };
        let Some(at) = at else { break };
        v.remove(at);
    }
    v
}

fn main_hints(app: &App) -> Vec<Hint> {
    let hints = |v: &[(&'static str, &str)]| -> Vec<Hint> {
        v.iter().map(|(k, s)| (*k, (*s).to_string())).collect()
    };
    match &app.modal {
        Modal::None => {}
        // The question's own keys, in its order.
        Modal::Stop(d) => return d.keys_now(),
        Modal::Elevate => return hints(&[("y", "restart"), ("esc", "cancel")]),
        Modal::Help { .. } => return hints(&[("enter", "run it"), ("esc", "close")]),
        Modal::Menu(..) => return hints(&[("enter", "choose"), ("esc", "close")]),
    }
    if app.items.is_empty() {
        return hints(&[
            ("/", "find"),
            ("a", "hidden"),
            ("q", "quit"),
            ("?", "all keys"),
        ]);
    }
    if app.focus == Focus::Details {
        return hints(&[
            ("j k", "scroll"),
            ("tab", "back to the list"),
            ("y", "copy"),
            ("?", "all keys"),
        ]);
    }
    let stop = crate::views::details::stop_label(app, "stop");
    vec![
        ("/", "find".into()),
        ("x", stop),
        if app.view == ViewMode::Flat {
            ("o", "open".into())
        } else {
            ("h l", "fold".into())
        },
        ("s", "sort".into()),
        ("a", "hidden".into()),
        ("?", "all keys".into()),
    ]
}

/// What the right end of the footer says next to the hints.
fn note(app: &App) -> Option<(String, Role)> {
    if app.items.is_empty() || app.focus == Focus::Details || !matches!(app.modal, Modal::None) {
        None
    } else if app.warnings > 0 {
        // Spec 9.5: a count of warn-level diagnostics.
        let n = plural(app.warnings, "warning", "warnings");
        Some((format!("{n} (whosgot doctor)"), Role::Warn))
    } else if app.counts.restricted > 0 && !app.host.elevated {
        let n = app.counts.restricted;
        Some((format!("{n} partly hidden by the OS (e)"), Role::Normal))
    } else {
        None
    }
}

/// The hints and the note of a footer `w` cells wide. The note gives way when only the
/// first hints would be left beside it.
fn hint_line(app: &App, w: usize) -> (Vec<Hint>, Option<(String, Role)>) {
    let question = matches!(app.modal, Modal::Stop(_) | Modal::Elevate);
    if let Some(n) = note(app) {
        let room = w.saturating_sub(width(&n.0) + GAP);
        let v = fit_hints(main_hints(app), room, question);
        if v.len() >= 4 {
            return (v, Some(n));
        }
    }
    (fit_hints(main_hints(app), w, question), None)
}

pub fn footer(app: &App, buf: &mut Buffer, area: Rect) {
    let t = app.theme;
    let y = area.height - 1;
    let w = area.width as usize;
    if app.filter.editing {
        let text = format!("{LEAD}/{}{}", app.filter.text, t.cursor_block());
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
            None => ("enter keep   esc clear   tab complete".into(), Role::Normal),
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
    if let Some((text, role)) = footer_msg(app) {
        put(
            buf,
            0,
            y,
            &fit(&text, w, t.ellipsis()),
            t.style(role),
            area.right(),
        );
        return;
    }
    let (hints, note) = hint_line(app, w);
    let mut x = LEAD.len() as u16;
    for (key, label) in hints {
        x = put(buf, x, y, key, t.style(Role::Key), area.right());
        x = put(buf, x + 1, y, &label, t.style(Role::Normal), area.right()) + GAP as u16;
    }
    if let Some((text, role)) = note {
        let x = (w - width(&text) - 1) as u16;
        put(buf, x, y, &text, t.style(role), area.right());
    }
}

/// The key of the footer hint at column `x`, for a click (spec 4.10).
pub fn hint_key_at(app: &App, x: u16) -> Option<KeyCode> {
    if app.filter.editing || footer_msg(app).is_some() {
        return None;
    }
    let mut col = LEAD.len();
    for h in hint_line(app, app.size.0 as usize).0 {
        let end = col + hint_w(&h);
        if (col..end).contains(&(x as usize)) {
            return match h.0 {
                "enter" => Some(KeyCode::Enter),
                "tab" => Some(KeyCode::Tab),
                "esc" => Some(KeyCode::Esc),
                k if k.chars().count() == 1 => k.chars().next().map(KeyCode::Char),
                // `h/l`, `j k`: two keys, no single action to run.
                _ => None,
            };
        }
        col = end + GAP;
    }
    None
}

fn footer_msg(app: &App) -> Option<(String, Role)> {
    if let Some((m, role, _)) = &app.status {
        Some((format!("{LEAD}{m}"), *role))
    } else if let Some((id, s)) = app
        .rows
        .iter()
        .find_map(|(id, r)| r.stopping.map(|s| (id, s)))
    {
        let port = app.rows[id].doc.port;
        Some((
            format!("{LEAD}{}", stopping_text(port, &s, app.now)),
            Role::Warn,
        ))
    } else if let Some(e) = app.error.as_ref().filter(|_| !app.rows.is_empty()) {
        Some((
            format!("{LEAD}Could not refresh: {e}. Showing the last data."),
            Role::Alert,
        ))
    } else {
        app.opts.config_error.as_ref().map(|e| {
            (
                format!(
                    "{LEAD}Config not used: {}. Defaults in use; stops are refused until it is fixed.",
                    sanitize::text(e)
                ),
                Role::Alert,
            )
        })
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
