//! The question before restarting elevated (spec 4.12).

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::App;
use crate::theme::Role;
use crate::views::stop_dialog::centred;
use crate::views::{boxed, fit, put};

fn lines() -> [&'static str; 2] {
    if cfg!(windows) {
        [
            "Restart devports as administrator?",
            "Other users' listeners become readable and stoppable.",
        ]
    } else {
        [
            "Restart devports with sudo?",
            "Other users' listeners become readable and stoppable.",
        ]
    }
}

pub fn size(area: Rect) -> Rect {
    centred(area, 62, 8)
}

pub fn render(app: &App, area: Rect, buf: &mut Buffer) {
    let t = app.theme;
    let inner = boxed(buf, size(area), "Restart elevated", t);
    let w = inner.width.saturating_sub(4) as usize;
    for (i, l) in lines().iter().enumerate() {
        put(
            buf,
            inner.x + 2,
            inner.y + 1 + i as u16,
            &fit(l, w, t.ellipsis()),
            t.style(Role::Normal),
            inner.right(),
        );
    }
    put(
        buf,
        inner.x + 2,
        inner.bottom().saturating_sub(2),
        "y  restart    n  cancel",
        t.style(Role::Accent),
        inner.right(),
    );
}
