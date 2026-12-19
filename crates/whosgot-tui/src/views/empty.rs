//! Empty states (spec 4.8): one centred block with different text.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::App;
use crate::state::plural;
use crate::theme::Role;
use crate::views::panel::wrap;
use crate::views::{fit, put};

const SHOW: &str = "Press a to show them.";
const WAITING: &str = "Waiting for new listeners. They appear here as they start.";

pub fn text(app: &App) -> Vec<String> {
    if let Some(e) = &app.error
        && app.rows.is_empty()
    {
        return vec![format!(
            "Could not read the socket table: {e}. Run `whosgot doctor`."
        )];
    }
    if !app.loaded {
        return vec!["Reading the socket table...".into()];
    }
    if app.filter.query.is_some() {
        return no_match(app);
    }
    let mut v = vec!["No dev servers are listening.".to_string(), String::new()];
    if app.counts.hidden > 0 {
        v.push(hidden_why(app));
        v.push(SHOW.into());
        v.push(String::new());
    }
    v.push(WAITING.into());
    v
}

/// The filter left nothing on screen. A hidden row that matches is not "no match".
fn no_match(app: &App) -> Vec<String> {
    let text = &app.filter.text;
    let n = app.counts.hidden_matches;
    if n == 0 {
        return vec![format!(
            "No listeners match `{text}`. esc clears the filter."
        )];
    }
    let (verb, it) = if n == 1 {
        ("matches", "it")
    } else {
        ("match", "them")
    };
    // While the filter is being typed, `a` is a letter of it.
    let press = if app.filter.editing {
        "Press enter, then a,"
    } else {
        "Press a"
    };
    vec![
        format!(
            "{} {verb} `{text}`.",
            plural(n, "hidden listener", "hidden listeners")
        ),
        format!("{press} to show {it}."),
    ]
}

/// How many rows are hidden, and by what: the built-in rules (spec 3.12) or the user's config.
fn hidden_why(app: &App) -> String {
    let (mut system, mut udp, mut config) = (0, 0, 0);
    for r in app.rows.values() {
        if r.is_gone() || !r.doc.hidden_by_default {
            continue;
        }
        match r.doc.category.as_str() {
            "system" | "tool-internal" => system += 1,
            "unknown" if r.doc.protocol == "udp" => udp += 1,
            _ => config += 1,
        }
    }
    let why: Vec<String> = [
        (system, "system or tool-internal"),
        (udp, "unknown UDP"),
        (config, "by your config"),
    ]
    .iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, what)| format!("{n} {what}"))
    .collect();
    format!(
        "{} hidden: {}.",
        plural(app.counts.hidden, "listener is", "listeners are"),
        why.join(", ")
    )
}

pub fn render(app: &App, body: Rect, buf: &mut Buffer) {
    let room = body.width.saturating_sub(2) as usize;
    let high = body.height as usize;
    let wrapped = |v: &[String]| -> Vec<String> { v.iter().flat_map(|l| wrap(l, room)).collect() };
    let mut v = text(app);
    let mut lines = wrapped(&v);
    if lines.len() > high {
        v.retain(|l| !l.is_empty() && l != WAITING);
        lines = wrapped(&v);
        // What to press is the last line, and the one to keep.
        if v.last().is_some_and(|l| l == SHOW) {
            lines.drain(..lines.len().saturating_sub(high));
        }
        lines.truncate(high);
    }
    let top = body.y + body.height.saturating_sub(lines.len() as u16) / 2;
    for (i, l) in lines.iter().enumerate() {
        let l = fit(l, room, app.theme.ellipsis());
        let w = crate::views::width(&l) as u16;
        let x = body.x + body.width.saturating_sub(w) / 2;
        put(
            buf,
            x,
            top + i as u16,
            &l,
            app.theme.style(Role::Normal),
            body.right(),
        );
    }
}
