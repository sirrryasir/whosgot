//! `--fields`: plain tab-separated values, no header, for `awk` and `cut` (spec 5.1).

use devports_core::schema::ListenerDoc;

use super::human;
use crate::error::CliError;

pub const NAMES: [&str; 17] = [
    "port",
    "proto",
    "id",
    "pid",
    "project",
    "app",
    "origin",
    "state",
    "conn",
    "up",
    "idle",
    "bind",
    "exposure",
    "category",
    "container",
    "url",
    "reason",
];

pub fn parse(list: &str) -> Result<Vec<&'static str>, CliError> {
    list.split(',')
        .map(|f| {
            let f = f.trim();
            NAMES.iter().copied().find(|n| *n == f).ok_or_else(|| {
                CliError::usage(format!("unknown field {f:?} in --fields"))
                    .hint(format!("Fields: {}.", NAMES.join(", ")))
            })
        })
        .collect()
}

/// Tabs and newlines inside a value would break the format.
fn flat(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn value(d: &ListenerDoc, field: &str) -> Option<String> {
    Some(match field {
        "port" => d.port.to_string(),
        "proto" => d.protocol.clone(),
        "id" => d.id.clone(),
        "pid" => d.process.as_ref()?.pid.to_string(),
        "project" => d.project.as_ref()?.display_name.clone(),
        "app" => human::app(d),
        "origin" => d.origin.id.clone().unwrap_or_else(|| d.origin.kind.clone()),
        "state" => d.staleness.verdict.clone(),
        "conn" => d.activity.connections?.to_string(),
        "up" => d.uptime_secs?.to_string(),
        "idle" => d.staleness.idle_secs?.to_string(),
        "bind" => human::bind(d).to_string(),
        "exposure" => d.exposure.level.clone(),
        "category" => d.category.clone(),
        "container" => d.container.as_ref()?.name.clone(),
        "url" => d.url.clone()?,
        "reason" => human::reasons(d),
        _ => return None,
    })
}

/// One line. Unknown values are `-`.
pub fn row(d: &ListenerDoc, fields: &[&str]) -> String {
    fields
        .iter()
        .map(|f| value(d, f).map_or_else(|| "-".into(), |v| flat(&v)))
        .collect::<Vec<_>>()
        .join("\t")
}
