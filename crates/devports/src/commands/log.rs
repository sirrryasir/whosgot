//! `devports log`: every stop devports performed (spec 5.3, 9.5).

use devports_core::config::Config;
use serde_json::Value;

use super::{Ctx, Outcome};
use crate::error::CliError;
use crate::output::json;

pub fn run(ctx: &Ctx) -> Outcome {
    let Some(dir) = Config::default_state_dir() else {
        return Err(CliError::unexpected("no state directory on this system"));
    };
    let path = dir.join("actions.log");
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => {
            return Err(CliError::unexpected(format!(
                "cannot read {}: {e}",
                path.display()
            )));
        }
    };
    let entries: Vec<Value> = text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    if ctx.g.json {
        json::print(&json::with_header(
            serde_json::json!({ "entries": entries }),
        ));
        return Ok(0);
    }
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("-").to_string();
    for e in &entries {
        let units = e
            .get("units")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for u in units {
            let port = u.get("port").and_then(Value::as_u64).unwrap_or(0);
            println!(
                "{}  {}  {}/{}  {}  {}",
                s(e, "time"),
                s(e, "caller"),
                port,
                s(&u, "protocol"),
                s(&u, "kind"),
                s(&u, "outcome"),
            );
        }
    }
    Ok(0)
}
