//! `devports man`: the man page as roff.

use clap::CommandFactory;

use super::Outcome;
use crate::cli::Cli;
use crate::error::CliError;

pub fn run() -> Outcome {
    clap_mangen::Man::new(Cli::command())
        .render(&mut std::io::stdout())
        .map_err(CliError::unexpected)?;
    Ok(0)
}
