//! Empty states (spec 4.8): one centred block with different text.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::App;
use crate::theme::Role;
use crate::views::{fit, put};

pub fn text(app: &App) -> Vec<String> {
    if let Some(e) = &app.error
        && app.rows.is_empty()
    {
        return vec![format!(
            "Could not read the socket table: {e}. Run `devports doctor`."
        )];
    }
    if !app.loaded {
        return vec!["Reading the socket table...".into()];
    }
    if app.filter.query.is_some() && app.counts.base > 0 {
        return vec![format!(
            "No listeners match `{}`. esc clears the filter.",
            app.filter.text
        )];
    }
    let mut v = vec!["No dev servers are listening.".to_string(), String::new()];
    if app.counts.hidden > 0 {
        v.push(format!(
            "{} system and tool-internal listeners are hidden.",
            app.counts.hidden
        ));
        v.push("Press a to show them.".into());
        v.push(String::new());
    }
    v.push("Waiting for new listeners. They appear here as they start.".into());
    v
}

pub fn render(app: &App, body: Rect, buf: &mut Buffer) {
    let lines = text(app);
    let top = body.y + body.height.saturating_sub(lines.len() as u16) / 2;
    for (i, l) in lines.iter().enumerate() {
        let l = fit(
            l,
            body.width.saturating_sub(2) as usize,
            app.theme.ellipsis(),
        );
        let w = crate::views::width(&l) as u16;
        let x = body.x + body.width.saturating_sub(w) / 2;
        put(
            buf,
            x,
            top + i as u16,
            &l,
            app.theme.style(Role::Normal),
            body.right(),
        );
    }
}
