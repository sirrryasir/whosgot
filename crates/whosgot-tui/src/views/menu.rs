//! The lists that open in the panel: what to do with a row, sort, quick filters and copy.
//! Arrows and enter pick a line; its letter runs it at once.

use crate::app::App;
use crate::state::SortKey;
use crate::theme::Role;
use crate::views::panel::{Content, flow, line, seg};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Menu {
    Actions,
    Sort,
    Quick,
    Copy,
}

const SORT: [(char, SortKey); 8] = [
    ('n', SortKey::Project),
    ('p', SortKey::Port),
    ('a', SortKey::App),
    ('o', SortKey::Origin),
    ('u', SortKey::Uptime),
    ('c', SortKey::Conn),
    ('t', SortKey::State),
    ('e', SortKey::Exposure),
];

pub fn sort_key(c: char) -> Option<SortKey> {
    SORT.iter().find(|(k, _)| *k == c).map(|(_, s)| *s)
}

/// What can be done with the row or group under the cursor. The letters are the main keys.
fn actions(app: &App) -> Vec<(char, String)> {
    let mut v: Vec<(char, String)> = Vec::new();
    // Marked rows are what `x` takes, wherever the cursor is.
    let what = |else_: &str| match app.marks_shown().len() {
        0 => else_.to_string(),
        n => format!("the {n} marked"),
    };
    let Some(r) = app.cursor_row().filter(|r| !r.is_gone()) else {
        if let Some(g) = app.cursor_group() {
            v.push(('x', format!("stop {} (asks first)", what("all of them"))));
            v.push(if g.folded {
                ('l', "show its rows".into())
            } else {
                ('h', "fold its rows".into())
            });
        }
        return v;
    };
    let d = &r.doc;
    v.push(('x', format!("stop {} (asks first)", what("it"))));
    v.push((
        'X',
        match app.marks_shown().len() {
            0 => "force it to stop (asks first)".into(),
            n => format!("force the {n} marked (asks first)"),
        },
    ));
    if let Some(u) = &d.url {
        v.push(('o', format!("open {u}")));
    }
    v.push(('y', "copy its address, port, command...".into()));
    if app.opts.http_probe.is_some() && d.protocol != "udp" {
        v.push(('p', "ask it for a web page once".into()));
    }
    v.push((
        ' ',
        if app.marks.contains(&d.id) {
            "take its mark off".into()
        } else {
            "mark it, to stop several".into()
        },
    ));
    if r.merged > 0 {
        v.push(('l', "show its other ports".into()));
    }
    if r.restricted() && !app.host.elevated {
        v.push(('e', "restart whosgot elevated".into()));
    }
    v
}

pub fn entries(app: &App, m: Menu) -> Vec<(char, String)> {
    let fixed = |v: &[(char, &str)]| v.iter().map(|(c, s)| (*c, (*s).to_string())).collect();
    match m {
        Menu::Actions => actions(app),
        Menu::Sort => SORT
            .iter()
            .map(|(c, s)| {
                let now = match app.sort {
                    (k, false) if k == *s => " (now, again to reverse)",
                    (k, true) if k == *s => " (now, reversed)",
                    _ => "",
                };
                (*c, format!("{}{now}", s.name()))
            })
            .collect(),
        Menu::Quick => fixed(&[
            ('s', "stale"),
            ('e', "open to the network"),
            ('o', "orphaned: what started it has ended"),
            ('c', "containers"),
            ('m', "mine"),
            ('0', "no filter"),
        ]),
        Menu::Copy => fixed(&[
            ('u', "URL"),
            ('p', "port"),
            ('i', "process id"),
            ('c', "command line"),
            ('d', "project folder"),
            ('k', "whosgot stop command"),
        ]),
    }
}

fn title(app: &App, m: Menu) -> String {
    match m {
        Menu::Actions => match (app.cursor_row(), app.cursor_group()) {
            (Some(r), _) => format!("What to do with {}", r.doc.port),
            (_, Some(g)) => format!("What to do with {}", g.name),
            _ => "Nothing to do here".into(),
        },
        Menu::Sort => "Sort by".into(),
        Menu::Quick => "Show only".into(),
        Menu::Copy => match app.cursor_row() {
            Some(r) => format!("Copy from {}", r.doc.port),
            None => "Copy".into(),
        },
    }
}

pub fn content(app: &App, m: Menu, at: usize, w: usize) -> Content {
    let list = entries(app, m);
    let keys = [("enter", "choose".to_string()), ("esc", "close".into())];
    Content {
        head: vec![line(title(app, m), Role::Key), Vec::new()],
        at: (!list.is_empty()).then(|| at.min(list.len() - 1)),
        text: list
            .into_iter()
            .map(|(c, what)| {
                let key = if c == ' ' {
                    "space".into()
                } else {
                    c.to_string()
                };
                vec![
                    seg(format!(" {key:<7}"), Role::Key),
                    seg(what, Role::Normal),
                ]
            })
            .collect(),
        keys: flow(&keys, w),
        ..Content::default()
    }
}
