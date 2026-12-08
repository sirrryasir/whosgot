//! `devports schema [--version 1]`.

use super::Outcome;
use crate::error::CliError;

pub fn run(version: u32) -> Outcome {
    if version != 1 {
        return Err(CliError::usage(format!(
            "schema version {version} does not exist; only 1 does."
        )));
    }
    print!("{}", devports_core::schema::schema_json());
    Ok(0)
}
