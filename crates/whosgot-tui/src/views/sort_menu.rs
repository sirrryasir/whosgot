//! One-key menus: sort here, copy and quick filters reuse the drawing.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::App;
use crate::state::SortKey;
use crate::theme::Role;
use crate::views::stop_dialog::centred;
use crate::views::{boxed, fit, put};

const KEYS: [(char, SortKey); 8] = [
    ('p', SortKey::Port),
    ('u', SortKey::Uptime),
    ('n', SortKey::Project),
    ('a', SortKey::App),
    ('o', SortKey::Origin),
    ('c', SortKey::Conn),
    ('t', SortKey::State),
    ('e', SortKey::Exposure),
];

pub fn menu_size(area: Rect, lines: usize, w: u16) -> Rect {
    centred(area, w, lines as u16 + 4)
}

pub fn size(area: Rect) -> Rect {
    menu_size(area, KEYS.len(), 30)
}

/// Draws `lines` (key, text) in a titled box and a closing hint.
pub fn render_menu(app: &App, r: Rect, title: &str, lines: &[(char, String)], buf: &mut Buffer) {
    let t = app.theme;
    let inner = boxed(buf, r, title, t);
    for (i, (k, text)) in lines.iter().enumerate() {
        let y = inner.y + 1 + i as u16;
        put(
            buf,
            inner.x + 2,
            y,
            &k.to_string(),
            t.style(Role::Accent),
            inner.right(),
        );
        put(
            buf,
            inner.x + 5,
            y,
            &fit(text, inner.width.saturating_sub(6) as usize, t.ellipsis()),
            t.style(Role::Normal),
            inner.right(),
        );
    }
    put(
        buf,
        inner.x + 2,
        inner.bottom().saturating_sub(1),
        "esc  close",
        t.style(Role::Normal),
        inner.right(),
    );
}

pub fn render(app: &App, area: Rect, buf: &mut Buffer) {
    let lines: Vec<(char, String)> = KEYS
        .iter()
        .map(|(k, s)| {
            let cur = if *s == app.sort.0 {
                if app.sort.1 {
                    "  (reversed)"
                } else {
                    "  (current)"
                }
            } else {
                ""
            };
            (*k, format!("{}{cur}", s.name()))
        })
        .collect();
    render_menu(app, size(area), "Sort by", &lines, buf);
}
