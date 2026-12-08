//! Semantic roles and glyphs (spec 4.8, 4.9). The default theme uses only the terminal's 16
//! ANSI colours plus bold, dim, underline and reverse; with colour off only the modifiers stay.

use ratatui::style::{Color, Modifier, Style};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Normal,
    Muted,
    Selected,
    Marked,
    Warn,
    Alert,
    Stale,
    Ok,
    New,
    Gone,
    Restricted,
    Accent,
}

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub color: bool,
    pub ascii: bool,
}

/// Colour rules shared with the CLI (spec 4.9): `NO_COLOR` (any value) and `TERM=dumb` turn it
/// off, `--color always` and `CLICOLOR_FORCE` force it on, `--color never` forces it off.
pub fn color_enabled(
    flag: Option<bool>,
    no_color: Option<&str>,
    term: Option<&str>,
    clicolor_force: Option<&str>,
) -> bool {
    match flag {
        Some(on) => on,
        None => {
            if no_color.is_some() || term == Some("dumb") {
                clicolor_force.is_some_and(|v| !v.is_empty() && v != "0") && no_color.is_none()
            } else {
                true
            }
        }
    }
}

impl Theme {
    pub fn style(&self, role: Role) -> Style {
        let plain = Style::default();
        let c = |color: Color| if self.color { plain.fg(color) } else { plain };
        match role {
            Role::Normal => plain,
            Role::Muted => plain.add_modifier(Modifier::DIM),
            Role::Selected => plain.add_modifier(Modifier::REVERSED),
            Role::Marked => plain.add_modifier(Modifier::BOLD),
            Role::Warn => c(Color::Yellow),
            Role::Alert => c(Color::Red).add_modifier(Modifier::BOLD),
            Role::Stale => c(Color::Yellow),
            Role::Ok => c(Color::Green),
            Role::New => plain.add_modifier(Modifier::BOLD),
            Role::Gone => plain
                .add_modifier(Modifier::DIM)
                .add_modifier(Modifier::CROSSED_OUT),
            Role::Restricted => plain.add_modifier(Modifier::DIM),
            Role::Accent => c(Color::Cyan),
        }
    }

    pub fn orphan(&self) -> &'static str {
        if self.ascii { "~" } else { "\u{2020}" }
    }

    pub fn restricted(&self) -> &'static str {
        if self.ascii { "#" } else { "\u{2298}" }
    }

    pub fn fold(&self, open: bool) -> &'static str {
        match (self.ascii, open) {
            (true, true) => "-",
            (true, false) => "+",
            (false, true) => "\u{25be}",
            (false, false) => "\u{25b8}",
        }
    }

    pub fn branch(&self) -> &'static str {
        if self.ascii { "`" } else { "\u{2514}" }
    }

    pub fn chain(&self) -> &'static str {
        if self.ascii { ">" } else { "\u{203a}" }
    }

    pub fn ellipsis(&self) -> &'static str {
        if self.ascii { "~" } else { "\u{2026}" }
    }

    /// A cell that has not been read yet (spec 4.11).
    pub fn loading(&self) -> &'static str {
        if self.ascii { "." } else { "\u{2026}" }
    }

    pub fn hline(&self) -> char {
        if self.ascii { '-' } else { '\u{2500}' }
    }

    /// Top-left, top-right, bottom-left, bottom-right, horizontal, vertical.
    pub fn frame(&self) -> [char; 6] {
        if self.ascii {
            ['+', '+', '+', '+', '-', '|']
        } else {
            [
                '\u{250c}', '\u{2510}', '\u{2514}', '\u{2518}', '\u{2500}', '\u{2502}',
            ]
        }
    }

    pub fn cursor_block(&self) -> &'static str {
        if self.ascii { "_" } else { "\u{2588}" }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_rules() {
        assert!(color_enabled(None, None, Some("xterm"), None));
        assert!(!color_enabled(None, Some(""), Some("xterm"), None));
        assert!(!color_enabled(None, None, Some("dumb"), None));
        assert!(color_enabled(Some(true), Some("1"), None, None));
        assert!(!color_enabled(Some(false), None, None, None));
        assert!(!color_enabled(None, Some("1"), None, Some("1")));
    }
}
