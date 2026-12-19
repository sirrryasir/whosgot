//! The one error type commands return, carrying the exit code of spec 5.2.

use std::fmt;

pub const UNEXPECTED: i32 = 1;
pub const USAGE: i32 = 2;
pub const NOTHING: i32 = 3;
pub const REFUSED: i32 = 4;
pub const PERMISSION: i32 = 5;
pub const TIMEOUT: i32 = 6;
pub const PARTIAL: i32 = 7;
pub const ENGINE: i32 = 8;
pub const NO_FREE_PORT: i32 = 9;
pub const INTERRUPTED: i32 = 130;

/// The `error.code` string for an exit code.
pub fn code_name(exit: i32) -> &'static str {
    match exit {
        USAGE => "usage",
        NOTHING => "nothing-matched",
        REFUSED => "refused",
        PERMISSION => "permission-denied",
        TIMEOUT => "timed-out",
        PARTIAL => "partial",
        ENGINE => "engine-unreachable",
        NO_FREE_PORT => "no-free-port",
        INTERRUPTED => "interrupted",
        _ => "unexpected",
    }
}

#[derive(Debug)]
pub struct CliError {
    pub exit: i32,
    pub message: String,
    pub hint: Option<String>,
}

impl CliError {
    pub fn new(exit: i32, message: impl Into<String>) -> Self {
        Self {
            exit,
            message: message.into(),
            hint: None,
        }
    }

    pub fn usage(message: impl Into<String>) -> Self {
        Self::new(USAGE, message)
    }

    pub fn unexpected(message: impl fmt::Display) -> Self {
        Self::new(UNEXPECTED, message.to_string())
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CliError {}
