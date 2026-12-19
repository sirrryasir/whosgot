//! Drawing. Every function reads the app and writes cells; none changes state.

pub mod copy_menu;
pub mod details;
pub mod elevate;
pub mod empty;
pub mod filter_bar;
pub mod grouped;
pub mod help;
pub mod sort_menu;
pub mod stop_dialog;
pub mod table;

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::{App, Modal};
use crate::theme::{Role, Theme};

pub const MIN_WIDTH: u16 = 40;
pub const MIN_HEIGHT: u16 = 8;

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

pub fn hline(buf: &mut Buffer, y: u16, x0: u16, x1: u16, theme: Theme) {
    let line = theme
        .hline()
        .to_string()
        .repeat(x1.saturating_sub(x0) as usize);
    put(buf, x0, y, &line, theme.style(Role::Muted), x1);
}

/// A framed, cleared box with a title in the top edge. Returns the inside.
pub fn boxed(buf: &mut Buffer, r: Rect, title: &str, theme: Theme) -> Rect {
    fill(buf, r, Style::default());
    let [tl, tr, bl, br, h, v] = theme.frame();
    let style = Style::default();
    let w = r.width as usize;
    let title = fit(title, w.saturating_sub(6), theme.ellipsis());
    let top = format!(
        "{tl}{h} {title} {}{tr}",
        h.to_string().repeat(w.saturating_sub(width(&title) + 5))
    );
    put(buf, r.x, r.y, &top, style, r.right());
    for y in r.y + 1..r.bottom().saturating_sub(1) {
        put(buf, r.x, y, &v.to_string(), style, r.right());
        put(buf, r.right() - 1, y, &v.to_string(), style, r.right());
    }
    let bottom = format!("{bl}{}{br}", h.to_string().repeat(w.saturating_sub(2)));
    put(buf, r.x, r.bottom() - 1, &bottom, style, r.right());
    // Title in the accent role.
    put(
        buf,
        r.x + 3,
        r.y,
        &title,
        theme.style(Role::Accent),
        r.right(),
    );
    Rect::new(
        r.x + 1,
        r.y + 1,
        r.width.saturating_sub(2),
        r.height.saturating_sub(2),
    )
}

/// Where the open popup sits, for mouse hit tests.
pub fn modal_rect(app: &App) -> Option<Rect> {
    let a = app.area();
    match &app.modal {
        Modal::None => None,
        Modal::Stop(d) => Some(stop_dialog::size(d, a)),
        Modal::Help(_) => Some(help::size(a)),
        Modal::Sort => Some(sort_menu::size(a)),
        Modal::Quick => Some(filter_bar::quick_size(a)),
        Modal::Copy => Some(copy_menu::size(a)),
        Modal::Elevate => Some(elevate::size(a)),
    }
}

pub fn render(app: &App, frame: &mut Frame) {
    let area = frame.area();
    draw(app, area, frame.buffer_mut());
}

pub fn draw(app: &App, area: Rect, buf: &mut Buffer) {
    let t = app.theme;
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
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
    let lay = table::layout(
        (area.width, area.height),
        app.details_open && !app.items.is_empty(),
    );
    filter_bar::header(app, buf, area);
    hline(buf, 1, 0, area.width, t);
    if app.items.is_empty() {
        empty::render(app, lay.body, buf);
    } else {
        table::render(app, &lay, buf);
        if let Some(d) = lay.details {
            details::render(app, d, buf);
        }
    }
    hline(buf, area.height - 2, 0, area.width, t);
    filter_bar::footer(app, buf, area);
    match &app.modal {
        Modal::None => {}
        Modal::Stop(d) => stop_dialog::render(d, area, buf, t),
        Modal::Help(scroll) => help::render(app, *scroll, area, buf),
        Modal::Sort => sort_menu::render(app, area, buf),
        Modal::Quick => filter_bar::render_quick(app, area, buf),
        Modal::Copy => copy_menu::render(app, area, buf),
        Modal::Elevate => elevate::render(app, area, buf),
    }
}
