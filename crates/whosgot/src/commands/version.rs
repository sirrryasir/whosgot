//! `whosgot version [--json]`.

use super::{Ctx, Outcome};
use crate::output::json;

pub fn run(ctx: &Ctx) -> Outcome {
    let version = env!("CARGO_PKG_VERSION");
    let commit = option_env!("WHOSGOT_COMMIT").unwrap_or("unknown");
    let target = format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS);
    if ctx.g.json {
        json::print(&json::with_header(serde_json::json!({
            "version": version,
            "commit": commit,
            "target": target,
            "schema_version": whosgot_core::schema::SCHEMA_ID,
        })));
    } else {
        println!("whosgot {version}");
        println!("commit  {commit}");
        println!("target  {target}");
        println!("schema  {}", whosgot_core::schema::SCHEMA_ID);
    }
    Ok(0)
}
