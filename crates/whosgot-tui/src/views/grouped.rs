//! Group header lines of the project and origin views (spec 4.3).

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::App;
use crate::state::{GroupInfo, plural};
use crate::theme::Role;
use crate::views::{fill, fit, put, width};

pub fn render_header(
    app: &App,
    g: &GroupInfo,
    y: u16,
    area: Rect,
    at_cursor: bool,
    buf: &mut Buffer,
) {
    let t = app.theme;
    let line = if at_cursor {
        t.style(Role::Selected)
    } else {
        ratatui::style::Style::default()
    };
    fill(buf, Rect::new(area.x, y, area.width, 1), line);
    let right = area.right();
    put(buf, 1, y, t.fold(!g.folded), line, right);
    let name_style = if at_cursor {
        line
    } else {
        t.style(Role::Accent)
    };
    let x = put(buf, 3, y, &g.name, name_style, right);
    let mut count = plural(g.count, "listener", "listeners");
    if let Some(w) = g.worst {
        count.push_str(&format!(", {w}"));
    }
    let cw = width(&count) as u16;
    let room = right.saturating_sub(x + 3 + cw + 1) as usize;
    if !g.detail.is_empty() {
        put(
            buf,
            x + 3,
            y,
            &fit(&g.detail, room, t.ellipsis()),
            line,
            right,
        );
    }
    put(buf, right.saturating_sub(cw + 1), y, &count, line, right);
}
