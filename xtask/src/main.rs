//! `cargo xtask schema` writes schema/whosgot.v1.schema.json from the Rust types.
//! `cargo xtask notices` prints the third-party licences that ship with the binaries.

mod notices;

use std::process::ExitCode;

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        Some("schema") => {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../schema/whosgot.v1.schema.json");
            match std::fs::write(&path, whosgot_core::schema::schema_json()) {
                Ok(()) => {
                    println!("wrote {}", path.display());
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("cannot write {}: {e}", path.display());
                    ExitCode::FAILURE
                }
            }
        }
        Some("notices") => match notices::notices() {
            Ok(text) => {
                print!("{text}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("cannot collect the licences: {e}");
                ExitCode::FAILURE
            }
        },
        _ => {
            eprintln!("usage: cargo xtask schema|notices");
            ExitCode::FAILURE
        }
    }
}
