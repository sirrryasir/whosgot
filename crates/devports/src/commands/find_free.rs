//! `devports find-free [range]` (spec 5.3).

use devports_core::engine::{Caller, CallerKind};
use devports_core::error::PortError;
use devports_core::model::Protocol;
use devports_core::ports::{FreePortRequest, MAX_LEASE};
use devports_core::schema::{FindFreeDoc, FindFreeLease, RangeDoc};

use super::Ctx;
use super::Outcome;
use crate::cli::{FindFreeArgs, ProtoBoth};
use crate::error::{CliError, NO_FREE_PORT};
use crate::output::json;

fn range(s: &str, default_to: u16) -> Result<(u16, u16), CliError> {
    let bad = || {
        CliError::usage(format!(
            "bad range {s:?}; use 3000-3999 or a start port like 3000"
        ))
    };
    let (a, b) = match s.split_once('-') {
        Some((a, b)) => (
            a.trim().parse().map_err(|_| bad())?,
            b.trim().parse().map_err(|_| bad())?,
        ),
        None => (s.trim().parse().map_err(|_| bad())?, default_to),
    };
    if a == 0 || a > b {
        return Err(bad());
    }
    Ok((a, b))
}

pub fn run(ctx: &Ctx, args: &FindFreeArgs) -> Outcome {
    let config = ctx.config_lenient();
    let (cfg_from, cfg_to) = range(&config.find_free.range, 9999).unwrap_or((3000, 9999));
    let (from, to) = match &args.range {
        Some(r) => range(r, cfg_to)?,
        None => (cfg_from, cfg_to),
    };
    let reserve = match args.reserve.as_deref() {
        None => None,
        Some("") => Some(config.find_free.lease),
        Some(d) => Some(crate::cli::duration(d).map_err(CliError::usage)?),
    };
    if reserve.is_some_and(|d| d > MAX_LEASE) {
        return Err(CliError::usage("--reserve is at most 1h."));
    }
    let req = FreePortRequest {
        from,
        to,
        near: args.near,
        count: usize::from(args.count),
        contiguous: args.contiguous,
        random: args.random,
        proto: match args.proto {
            ProtoBoth::Tcp => Some(Protocol::Tcp),
            ProtoBoth::Udp => Some(Protocol::Udp),
            ProtoBoth::Both => None,
        },
        reserve,
        label: args.label.clone(),
        ..FreePortRequest::default()
    };
    let who = Caller {
        kind: CallerKind::Cli,
        elevated: false,
        force: false,
    };
    let mut engine = ctx.engine(config)?;
    let found = engine.find_free(&req, &who).map_err(|e| match e {
        PortError::NoFreePort { from, to } => {
            CliError::new(NO_FREE_PORT, format!("No free port in {from}-{to}."))
        }
        PortError::BadRange { .. } => CliError::usage(e.to_string()),
        PortError::Leases(_) => CliError::unexpected(e),
    })?;
    if ctx.g.json {
        json::print(&FindFreeDoc {
            header: json::header(),
            ports: found.ports,
            range: RangeDoc { from, to },
            lease: found.lease.map(|l| FindFreeLease {
                expires_at: humantime::format_rfc3339_seconds(l.expires_at).to_string(),
                label: l.purpose,
            }),
        });
    } else {
        for p in &found.ports {
            println!("{p}");
        }
        if found.lease.is_some() {
            ctx.note("Leased. The lease is advisory and stops no process from binding.");
        }
    }
    Ok(0)
}
