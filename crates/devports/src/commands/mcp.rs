//! `devports mcp`: replaced by the MCP server when Task 11 lands.

use super::Outcome;
use crate::error::CliError;

pub fn run() -> Outcome {
    Err(CliError::unexpected("the MCP server is not built yet."))
}
