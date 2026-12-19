//! `whosgot kill [selector flags]` (spec 5.3): stop listeners chosen by filter or pid.

use whosgot_core::engine::Depth;

use super::{Ctx, Outcome, Selection, leave_out_tool_rows, observe_view, select, stop};
use crate::cli::{KillArgs, ShapeArgs};
use crate::error::{CliError, NOTHING};

pub fn run(ctx: &Ctx, args: &KillArgs) -> Outcome {
    let mut config = ctx.config_strict()?;
    stop::apply_overrides(&mut config, &args.stop);
    let sel = Selection::parse(&args.filter, &args.pid)?;
    if !sel.any {
        return Err(CliError::usage("kill needs a selector, for example --project, --origin, --state, --container or --pid.")
            .hint("To stop what holds one port, use `whosgot stop <port>`."));
    }
    let mut engine = ctx.engine(config.clone())?;
    let v = observe_view(ctx, &mut engine, Depth::Full, &config, false)?;
    let include_hidden = ctx.include_hidden(&config, &sel) || !args.pid.is_empty();
    let mut idx = select(&v, &sel, include_hidden, &ShapeArgs::default());
    if args.pid.is_empty() {
        leave_out_tool_rows(ctx, &v, &mut idx);
    }
    if idx.is_empty() {
        return Err(CliError::new(
            NOTHING,
            "No listener to stop matches that selector.",
        ));
    }
    let targets = idx
        .iter()
        .map(|&i| v.snap.listeners[i].id.clone())
        .collect();
    stop::run(ctx, &mut engine, &v, &config, targets, &args.stop)
}
