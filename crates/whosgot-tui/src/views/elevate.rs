//! The question before restarting elevated (spec 4.12).

use crate::theme::Role;
use crate::views::panel::{Content, flow, line, wrap};

pub fn content(w: usize) -> Content {
    let title = if cfg!(windows) {
        "Restart whosgot as administrator?"
    } else {
        "Restart whosgot with sudo?"
    };
    let why = "You can then see and stop what belongs to other users.";
    let mut text = vec![Vec::new()];
    text.extend(wrap(why, w).into_iter().map(|s| line(s, Role::Normal)));
    Content {
        head: vec![line(title, Role::Key)],
        text,
        keys: flow(&[("y", "restart".into()), ("esc", "cancel".into())], w),
        ..Content::default()
    }
}
