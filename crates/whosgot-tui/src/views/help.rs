//! Help overlay (spec 4.7).

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::App;
use crate::theme::Role;
use crate::views::stop_dialog::centred;
use crate::views::{boxed, fit, put};

const LEFT: [(&str, &str); 21] = [
    ("Move", ""),
    ("  j k", "down, up"),
    ("  g G", "first, last"),
    ("  ctrl-d ctrl-u", "half page"),
    ("  h l", "fold, unfold group"),
    ("  tab", "table or details"),
    ("", ""),
    ("View", ""),
    ("  1 2 3", "flat, project, origin"),
    ("  v", "next view"),
    ("  a", "show hidden rows"),
    ("  s", "sort"),
    ("  /", "filter"),
    ("  f", "quick filters"),
    ("  esc", "clear filter, close"),
    ("", ""),
    ("Markers", ""),
    ("  !", "open to the network"),
    ("  DAGGER", "starter is gone (orphaned)"),
    ("  ?", "low-confidence label"),
    ("  RESTRICTED", "details hidden by the OS"),
];

const RIGHT: [(&str, &str); 21] = [
    ("Act on the row", ""),
    ("  enter", "details pane"),
    ("  x", "stop (asks first)"),
    ("  X", "stop, force preselected"),
    ("  o", "open in browser"),
    ("  y", "copy menu"),
    ("  p", "check HTTP once"),
    ("  space", "mark; x acts on marked"),
    ("  *", "mark all, again to clear"),
    ("", ""),
    ("Other", ""),
    ("  R", "refresh now"),
    ("  P", "pause or resume refresh"),
    ("  e", "restart elevated"),
    ("  m", "mouse on or off"),
    ("  ? q", "help, quit"),
    ("", ""),
    ("Mouse", ""),
    ("  click", "select; a heading sorts"),
    ("  double-click", "details pane"),
    ("  wheel", "move"),
];

/// Two columns from this terminal width; under it they go one below the other.
const TWO_COLUMNS: u16 = 100;
/// The text column starts this far after its key.
const KEY_W: u16 = 18;

type Entry = (&'static str, &'static str);

/// Screen lines of the key list: one entry, or two side by side.
fn rows(area: Rect) -> Vec<[Option<Entry>; 2]> {
    if area.width >= TWO_COLUMNS {
        (0..LEFT.len().max(RIGHT.len()))
            .map(|i| [LEFT.get(i).copied(), RIGHT.get(i).copied()])
            .collect()
    } else {
        // What acts on a row comes first: it is what a new user looks for.
        RIGHT
            .iter()
            .chain([&("", "")])
            .chain(&LEFT)
            .map(|e| [Some(*e), None])
            .collect()
    }
}

/// Blank line, config path, version.
const TAIL: u16 = 3;

pub fn size(area: Rect) -> Rect {
    let w = if area.width >= TWO_COLUMNS { 94 } else { 56 };
    // The frame and one blank line at the top and at the bottom.
    centred(area, w, rows(area).len() as u16 + TAIL + 4)
}

/// Lines that fit between the blank lines of the box.
fn room(area: Rect) -> usize {
    size(area).height.saturating_sub(4) as usize
}

pub fn max_scroll(area: Rect) -> usize {
    (rows(area).len() + TAIL as usize).saturating_sub(room(area))
}

pub fn render(app: &App, scroll: usize, area: Rect, buf: &mut Buffer) {
    let t = app.theme;
    let inner = boxed(buf, size(area), "Keys", t);
    let (x0, right) = (inner.x + 2, inner.right().saturating_sub(1));
    let rows = rows(area);
    let max = max_scroll(area);
    let scroll = scroll.min(max);
    let sub = |s: &str| {
        s.replace("DAGGER", t.orphan())
            .replace("RESTRICTED", t.restricted())
    };
    let tail = [
        String::new(),
        format!("Config: {}", app.opts.config_path),
        format!("Version {}", app.opts.version),
    ];
    for (y, i) in (inner.y + 1..).zip(scroll..).take(room(area)) {
        let Some(row) = rows.get(i) else {
            if let Some(s) = tail.get(i - rows.len()) {
                let s = fit(s, right.saturating_sub(x0) as usize, t.ellipsis());
                put(buf, x0, y, &s, t.style(Role::Normal), right);
            }
            continue;
        };
        let half = inner.width / 2;
        for (x, limit, entry) in [
            (
                x0,
                if row[1].is_some() {
                    inner.x + half
                } else {
                    right
                },
                row[0],
            ),
            (inner.x + half, right, row[1]),
        ] {
            let Some((key, what)) = entry else { continue };
            let head = what.is_empty();
            let role = if head { Role::Accent } else { Role::Normal };
            put(buf, x, y, &sub(key), t.style(role), limit);
            let room = limit.saturating_sub(x + KEY_W) as usize;
            let what = fit(what, room, t.ellipsis());
            put(buf, x + KEY_W, y, &what, t.style(Role::Normal), limit);
        }
    }
    if max > 0 {
        let hint = "j k scroll";
        let x = right.saturating_sub(hint.len() as u16 + 1);
        let y = inner.bottom().saturating_sub(1);
        put(buf, x, y, hint, t.style(Role::Normal), right);
    }
}
