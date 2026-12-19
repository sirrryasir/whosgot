//! Drawing. Every function reads the app and writes cells; none changes state.

pub mod details;
pub mod elevate;
pub mod empty;
pub mod filter_bar;
pub mod grouped;
pub mod help;
pub mod menu;
pub mod panel;
pub mod stop_dialog;
pub mod table;

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::{App, Focus, Modal};
use crate::theme::Role;

pub const MIN_WIDTH: u16 = 40;
pub const MIN_HEIGHT: u16 = 8;

/// Only a line saying so is drawn.
pub fn too_small(w: u16, h: u16) -> bool {
    w < MIN_WIDTH || h < MIN_HEIGHT
}

/// Display width of `s`.
pub fn width(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}

/// `s` cut to `w` cells, ending in `ell` when it was cut.
pub fn fit(s: &str, w: usize, ell: &str) -> String {
    if width(s) <= w {
        return s.to_string();
    }
    let keep = w.saturating_sub(width(ell));
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let cw = UnicodeWidthChar::width(c).unwrap_or(0);
        if used + cw > keep {
            break;
        }
        used += cw;
        out.push(c);
    }
    if w > 0 {
        out.push_str(ell);
    }
    out
}

/// Writes `s` at (x, y), never past `limit` (exclusive). Returns the column after the text.
pub fn put(buf: &mut Buffer, x: u16, y: u16, s: &str, style: Style, limit: u16) -> u16 {
    let area = buf.area;
    if y < area.y || y >= area.bottom() {
        return x;
    }
    let limit = limit.min(area.right());
    let mut x = x;
    for c in s.chars() {
        let cw = UnicodeWidthChar::width(c).unwrap_or(0) as u16;
        if cw == 0 {
            continue;
        }
        if x + cw > limit {
            break;
        }
        if x >= area.x
            && let Some(cell) = buf.cell_mut((x, y))
        {
            cell.set_char(c);
            cell.set_style(style);
        }
        for extra in 1..cw {
            if let Some(cell) = buf.cell_mut((x + extra, y)) {
                cell.set_symbol("");
            }
        }
        x += cw;
    }
    x
}

pub fn fill(buf: &mut Buffer, r: Rect, style: Style) {
    let r = r.intersection(buf.area);
    for y in r.y..r.bottom() {
        for x in r.x..r.right() {
            if let Some(cell) = buf.cell_mut((x, y)) {
                cell.reset();
                cell.set_style(style);
            }
        }
    }
}

/// The open question or menu as panel text `w` cells wide, for a panel `h` high.
pub fn modal_content(app: &App, w: usize, h: usize) -> Option<panel::Content> {
    Some(match &app.modal {
        Modal::None => return None,
        Modal::Stop(d) => stop_dialog::content(d, w, app.theme).tighten(h),
        Modal::Menu(m, at) => menu::content(app, *m, *at, w),
        Modal::Help { query, at } => help::content(app, query, *at, w),
        Modal::Elevate => elevate::content(w).tighten(h),
    })
}

/// What the panel shows now, and its height.
pub fn panel_content(app: &App) -> Option<(panel::Content, usize)> {
    let r = table::layout_of(app).panel?;
    let (w, h) = (r.width as usize, r.height as usize);
    modal_content(app, w, h)
        .or_else(|| details::content(app, w, (r.x <= 1).then_some(r.height)))
        .map(|c| (c, h))
}

/// How far the open question or the details can scroll on this screen.
pub fn max_scroll(app: &App) -> usize {
    panel_content(app).map_or(0, |(c, h)| c.max_scroll(h))
}

pub fn render(app: &App, frame: &mut Frame) {
    let area = frame.area();
    draw(app, area, frame.buffer_mut());
}

pub fn draw(app: &App, area: Rect, buf: &mut Buffer) {
    let t = app.theme;
    if too_small(area.width, area.height) {
        put(
            buf,
            area.x,
            area.y,
            &fit(
                &format!("Terminal too small (need {MIN_WIDTH}x{MIN_HEIGHT})"),
                area.width as usize,
                t.ellipsis(),
            ),
            Style::default(),
            area.right(),
        );
        return;
    }
    let lay = table::layout_of(app);
    filter_bar::header(app, buf, area);
    if app.items.is_empty() {
        if lay.panel.is_none() {
            empty::render(app, lay.body, buf);
        }
    } else {
        table::render(app, &lay, buf);
    }
    if let Some(r) = lay.panel {
        render_panel(app, r, lay.rule, buf);
    }
    filter_bar::footer(app, buf, area);
}

fn render_panel(app: &App, r: Rect, rule: Option<Rect>, buf: &mut Buffer) {
    let t = app.theme;
    let (w, h) = (r.width as usize, r.height as usize);
    let modal = modal_content(app, w, h);
    // The line is bright while the keys act on the panel.
    let active = modal.is_some() || app.focus == Focus::Details;
    let role = if active { Role::Accent } else { Role::Muted };
    let beside = r.x > 1;
    if let Some(l) = rule {
        let c = if beside {
            t.vline().to_string()
        } else {
            t.hline().to_string()
        };
        for p in l.positions() {
            put(buf, p.x, p.y, &c, t.style(role), l.right());
        }
    }
    let asked = modal.is_some();
    let Some(c) = modal.or_else(|| details::content(app, w, (!beside).then_some(r.height))) else {
        return;
    };
    let more = if matches!(app.modal, Modal::Help { .. }) {
        // Letters are typed there.
        "up down"
    } else if asked || app.focus == Focus::Details {
        "j k"
    } else {
        "tab, then j k"
    };
    c.render(r, more, buf, t);
    // A small panel has no line to spare for the count, so it goes on the rule.
    if let (true, Some(l)) = (c.quiet && c.max_scroll(h) > 0, rule) {
        let s = match c.below(h) {
            0 => " the end ".to_string(),
            n => format!(" {n} more: {more} "),
        };
        let x = l.right().saturating_sub(width(&s) as u16 + 2);
        put(buf, x, l.y, &s, t.style(Role::Accent), l.right());
    }
}
