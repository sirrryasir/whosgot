//! `devports leases [release <port>]` (spec 5.3): the advisory leases `find-free --reserve` records.

use devports_core::schema::{LeaseEntryDoc, LeaseReleaseDoc, LeasesDoc};

use super::{Ctx, Outcome};
use crate::cli::LeasesCmd;
use crate::error::{CliError, NOTHING};
use crate::output::json;

fn expiry(t: std::time::SystemTime) -> String {
    humantime::format_rfc3339_seconds(t).to_string()
}

pub fn run(ctx: &Ctx, cmd: Option<&LeasesCmd>) -> Outcome {
    let mut engine = ctx.engine(ctx.config_lenient())?;
    match cmd {
        None => {
            let leases = engine.leases().map_err(CliError::unexpected)?;
            if ctx.g.json {
                json::print(&LeasesDoc {
                    header: json::header(),
                    leases: leases
                        .iter()
                        .map(|(port, l)| LeaseEntryDoc {
                            port: *port,
                            holder: l.holder.clone(),
                            label: l.purpose.clone(),
                            expires_at: expiry(l.expires_at),
                        })
                        .collect(),
                });
            } else if leases.is_empty() {
                ctx.note("No leases.");
            } else {
                println!("{:<6} {:<12} {:<22} LABEL", "PORT", "HOLDER", "EXPIRES");
                for (port, l) in &leases {
                    println!(
                        "{:<6} {:<12} {:<22} {}",
                        port,
                        l.holder,
                        expiry(l.expires_at),
                        l.purpose.as_deref().unwrap_or("")
                    );
                }
            }
            Ok(0)
        }
        Some(LeasesCmd::Release { port }) => {
            if !engine.release_lease(*port).map_err(CliError::unexpected)? {
                return Err(CliError::new(NOTHING, format!("No lease on port {port}.")));
            }
            if ctx.g.json {
                json::print(&LeaseReleaseDoc {
                    header: json::header(),
                    port: *port,
                    released: true,
                });
            } else {
                ctx.note(&format!("Released the lease on port {port}."));
            }
            Ok(0)
        }
    }
}
