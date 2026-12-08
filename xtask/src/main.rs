//! `cargo xtask schema` writes schema/devports.v1.schema.json from the Rust types.

use std::process::ExitCode;

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        Some("schema") => {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../schema/devports.v1.schema.json");
            match std::fs::write(&path, devports_core::schema::schema_json()) {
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
        _ => {
            eprintln!("usage: cargo xtask schema");
            ExitCode::FAILURE
        }
    }
}
