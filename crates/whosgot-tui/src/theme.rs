//! Semantic roles and glyphs (spec 4.8, 4.9). The default theme uses only the terminal's 16
//! ANSI colours plus bold, dim, underline and reverse; with colour off only the modifiers stay.

use ratatui::style::{Color, Modifier, Style};

use crate::state::State;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Normal,
    /// Rules and quiet dots only: grey text is too faint to read on many terminals.
    Muted,
    /// Names that head a block, and the answer in the panel.
    Strong,
    Port,
    /// Open to other devices.
    Network,
    Selected,
    Marked,
    Warn,
    Alert,
    Stale,
    Ok,
    New,
    Gone,
    Accent,
    /// The key of a key hint.
    Key,
    /// Characters a filter word matched (spec 4.6).
    Match,
}

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub color: bool,
    pub ascii: bool,
}

/// The colour rules of spec 4.9, one implementation for the CLI and the TUI. `flag` is
/// `--color` (`None` for auto). `--color always|never` decide alone. Otherwise `NO_COLOR` (any
/// value, even empty) turns colour off, then `CLICOLOR_FORCE` (set, not empty, not `0`) turns
/// it on even off a terminal or with `TERM=dumb`, and else colour follows the terminal:
/// on for a terminal unless `TERM=dumb`.
pub fn color_enabled(
    flag: Option<bool>,
    tty: bool,
    no_color: Option<&str>,
    term: Option<&str>,
    clicolor_force: Option<&str>,
) -> bool {
    match flag {
        Some(on) => on,
        None if no_color.is_some() => false,
        None if clicolor_force.is_some_and(|v| !v.is_empty() && v != "0") => true,
        None => tty && term != Some("dumb"),
    }
}

/// `color_enabled` with `NO_COLOR`, `TERM` and `CLICOLOR_FORCE` read from the environment.
pub fn color_from_env(flag: Option<bool>, tty: bool) -> bool {
    let env = |k: &str| std::env::var_os(k).map(|v| v.to_string_lossy().into_owned());
    color_enabled(
        flag,
        tty,
        env("NO_COLOR").as_deref(),
        env("TERM").as_deref(),
        env("CLICOLOR_FORCE").as_deref(),
    )
}

impl Theme {
    pub fn style(&self, role: Role) -> Style {
        let plain = Style::default();
        let c = |color: Color| if self.color { plain.fg(color) } else { plain };
        match role {
            Role::Normal => plain,
            Role::Muted if self.color => plain.fg(Color::DarkGray),
            Role::Muted => plain.add_modifier(Modifier::DIM),
            Role::Strong => plain.add_modifier(Modifier::BOLD),
            Role::Port => c(Color::Blue),
            Role::Network => c(Color::Red),
            // Reversed: the accent is the bar, and the text takes the terminal's own background.
            Role::Selected => c(Color::Blue).add_modifier(Modifier::BOLD.union(Modifier::REVERSED)),
            Role::Marked => plain.add_modifier(Modifier::BOLD),
            Role::Warn => c(Color::Yellow),
            Role::Alert => c(Color::Red).add_modifier(Modifier::BOLD),
            Role::Stale => c(Color::Yellow),
            Role::Ok => c(Color::Green),
            Role::New => plain.add_modifier(Modifier::BOLD),
            Role::Gone => plain.add_modifier(Modifier::CROSSED_OUT),
            Role::Accent => c(Color::Cyan),
            Role::Key => c(Color::Blue).add_modifier(Modifier::BOLD),
            Role::Match => c(Color::Cyan).add_modifier(Modifier::UNDERLINED),
        }
    }

    /// Filled when there is something to see; a quiet row has another shape, not only a colour.
    pub fn dot(&self, s: State) -> &'static str {
        match (s == State::Quiet, self.ascii) {
            (false, false) => "\u{25cf}",
            (true, false) => "\u{25cb}",
            (false, true) => "o",
            (true, true) => ".",
        }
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

    pub fn vline(&self) -> &'static str {
        if self.ascii { "|" } else { "\u{2502}" }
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
        // Auto: a terminal gets colour, a pipe does not.
        assert!(color_enabled(None, true, None, Some("xterm"), None));
        assert!(!color_enabled(None, false, None, Some("xterm"), None));
        // NO_COLOR with any value, even empty, and TERM=dumb turn it off.
        assert!(!color_enabled(None, true, Some(""), Some("xterm"), None));
        assert!(!color_enabled(None, true, Some("1"), Some("xterm"), None));
        assert!(!color_enabled(None, true, None, Some("dumb"), None));
        // CLICOLOR_FORCE forces it on, off a terminal and with TERM=dumb, but not over NO_COLOR.
        assert!(color_enabled(None, false, None, None, Some("1")));
        assert!(color_enabled(None, true, None, Some("dumb"), Some("1")));
        assert!(!color_enabled(None, false, None, None, Some("0")));
        assert!(!color_enabled(None, false, None, None, Some("")));
        assert!(!color_enabled(None, true, Some("1"), None, Some("1")));
        // --color always and never decide alone.
        assert!(color_enabled(
            Some(true),
            false,
            Some("1"),
            Some("dumb"),
            None
        ));
        assert!(!color_enabled(Some(false), true, None, None, Some("1")));
    }
}
