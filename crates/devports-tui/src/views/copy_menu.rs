//! Copy menu (spec 4.10): what to put on the clipboard for the row under the cursor.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::App;
use crate::views::sort_menu::{menu_size, render_menu};

const LINES: [(char, &str); 6] = [
    ('u', "URL"),
    ('p', "port"),
    ('i', "PID"),
    ('c', "command line"),
    ('d', "project path"),
    ('k', "devports free command"),
];

pub fn size(area: Rect) -> Rect {
    menu_size(area, LINES.len(), 34)
}

pub fn render(app: &App, area: Rect, buf: &mut Buffer) {
    let lines: Vec<(char, String)> = LINES.iter().map(|(k, s)| (*k, (*s).to_string())).collect();
    render_menu(app, size(area), "Copy", &lines, buf);
}
