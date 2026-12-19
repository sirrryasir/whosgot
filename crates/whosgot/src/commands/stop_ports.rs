//! `whosgot stop <port>...`, alias `free` (spec 5.3): stop whatever holds these ports.

use whosgot_core::engine::Depth;
use whosgot_core::model::{ListenerId, Protocol};

use super::{Ctx, Outcome, observe_view, stop};
use crate::cli::{ProtoArg, StopPortsArgs};

pub fn run(ctx: &Ctx, args: &StopPortsArgs) -> Outcome {
    let mut config = ctx.config_strict()?;
    stop::apply_overrides(&mut config, &args.stop);
    let mut engine = ctx.engine(config.clone())?;
    let v = observe_view(ctx, &mut engine, Depth::Full, &config, false)?;
    let protos: Vec<Protocol> = match args.proto {
        Some(ProtoArg::Tcp) => vec![Protocol::Tcp],
        Some(ProtoArg::Udp) => vec![Protocol::Udp],
        None => vec![Protocol::Tcp, Protocol::Udp],
    };
    let mut targets: Vec<ListenerId> = Vec::new();
    let mut seen = Vec::new();
    for &port in &args.ports {
        if seen.contains(&port) {
            continue;
        }
        seen.push(port);
        let ids: Vec<ListenerId> = v
            .snap
            .listeners
            .iter()
            .filter(|l| l.port == port && protos.contains(&l.protocol))
            .map(|l| l.id.clone())
            .collect();
        if ids.is_empty() && !ctx.g.json {
            println!("Port {port} is already free.");
        }
        targets.extend(ids);
    }
    if targets.is_empty() && !ctx.g.json {
        return Ok(0);
    }
    stop::run(ctx, &mut engine, &v, &config, targets, &args.stop)
}
