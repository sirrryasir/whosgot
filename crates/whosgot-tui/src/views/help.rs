//! All keys (spec 4.7): a list to filter by typing and to run from.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::App;
use crate::theme::Role;
use crate::views::panel::{Content, flow, seg};

/// A key as shown, what it does, and the key press that runs it.
pub struct Entry {
    pub key: &'static str,
    pub what: String,
    pub run: Option<KeyEvent>,
}

const KEYS: [(&str, &str, Option<char>); 27] = [
    ("x", "stop (asks first)", Some('x')),
    ("X", "stop by force (asks first)", Some('X')),
    ("o", "open in the browser", Some('o')),
    ("enter", "what to do with this row", Some('\n')),
    ("/", "find by port, name or project", Some('/')),
    ("s", "sort", Some('s')),
    ("a", "show or hide the hidden rows", Some('a')),
    ("y", "copy its address, port, command", Some('y')),
    ("space", "mark; x then stops the marked", Some(' ')),
    ("*", "mark all, again to clear", Some('*')),
    ("f", "quick filters", Some('f')),
    ("1", "list by project, then port", Some('1')),
    ("2", "group by project", Some('2')),
    ("3", "group by what started it", Some('3')),
    ("v", "next view", Some('v')),
    ("h l", "fold, unfold a group or its ports", None),
    ("H L", "fold, unfold all groups", None),
    ("j k", "down, up", None),
    ("g G", "first, last", None),
    ("ctrl-d", "half a page down, ctrl-u up", None),
    ("tab", "scroll the details", Some('\t')),
    ("p", "ask for a web page once", Some('p')),
    ("R", "refresh now", Some('R')),
    ("P", "pause or go on refreshing", Some('P')),
    ("e", "restart whosgot elevated", Some('e')),
    ("m", "mouse on or off", Some('m')),
    ("q", "quit", Some('q')),
];

/// What the signs and words on screen mean, and where the config is.
fn notes(app: &App) -> Vec<(&'static str, String)> {
    vec![
        ("*", "marked row".into()),
        ("+", "new row".into()),
        ("stale", "nothing has used it for a long time".into()),
        ("network", "other devices can reach it".into()),
        ("orphan", "what started it has ended".into()),
        ("limited", "the OS hides some of its details".into()),
        ("", format!("Config: {}", app.opts.config_path)),
        ("", format!("Version {}", app.opts.version)),
    ]
}

pub fn entries(app: &App, query: &str) -> Vec<Entry> {
    let all = KEYS.iter().map(|(key, what, run)| Entry {
        key,
        what: (*what).to_string(),
        run: run.map(|c| {
            let code = match c {
                '\n' => KeyCode::Enter,
                '\t' => KeyCode::Tab,
                c => KeyCode::Char(c),
            };
            KeyEvent::new(code, KeyModifiers::NONE)
        }),
    });
    let notes = notes(app).into_iter().map(|(key, what)| Entry {
        key,
        what,
        run: None,
    });
    let words: Vec<String> = query
        .to_lowercase()
        .split_whitespace()
        .map(Into::into)
        .collect();
    all.chain(notes)
        .filter(|e| {
            let text = e.what.to_lowercase();
            words.iter().all(|w| text.contains(w) || e.key == w)
        })
        .collect()
}

pub fn content(app: &App, query: &str, at: usize, w: usize) -> Content {
    let list = entries(app, query);
    let keys = [
        ("enter", "run it".to_string()),
        ("up down", "move".into()),
        ("esc", "close".into()),
    ];
    let mut c = Content {
        head: vec![
            vec![
                seg("Find a key: ", Role::Key),
                seg(format!("{query}{}", app.theme.cursor_block()), Role::Normal),
            ],
            Vec::new(),
        ],
        at: (!list.is_empty()).then(|| at.min(list.len() - 1)),
        text: list
            .into_iter()
            .map(|e| {
                vec![
                    seg(format!(" {:<8}", e.key), Role::Key),
                    seg(e.what, Role::Normal),
                ]
            })
            .collect(),
        keys: flow(&keys, w),
        ..Content::default()
    };
    if c.text.is_empty() {
        c.text.push(vec![seg(
            "Nothing matches. Backspace widens it.",
            Role::Normal,
        )]);
    }
    c
}
