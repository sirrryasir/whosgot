//! `whosgot stale` (spec 5.3): idle and stale listeners with reasons, and `--kill`.

use whosgot_core::engine::Depth;

use super::ls::{Mode, print_listing};
use super::{Ctx, Outcome, Selection, leave_out_tool_rows, observe, observe_view, select, stop};
use crate::cli::StaleArgs;
use crate::error::NOTHING;

pub fn run(ctx: &Ctx, args: &StaleArgs) -> Outcome {
    let mut config = if args.kill {
        ctx.config_strict()?
    } else {
        ctx.config_lenient()
    };
    stop::apply_overrides(&mut config, &args.stop);
    let mut sel = Selection::parse(&args.filter, &[])?;
    sel.require_states(if args.idle {
        &["stale", "idle"]
    } else {
        &["stale"]
    });
    let include_hidden = ctx.include_hidden(&config, &sel);
    let mut engine = ctx.engine(config.clone())?;
    if let Some(gap) = args.sample {
        // Two samples feed the ledger before the verdict is read.
        observe(&mut engine, Depth::Fast)?;
        std::thread::sleep(gap);
    }
    let v = observe_view(
        ctx,
        &mut engine,
        Depth::Full,
        &config,
        ctx.g.json && !args.kill,
    )?;
    let mut idx = select(&v, &sel, include_hidden, &args.shape);
    if let Some(min) = args.older_than {
        idx.retain(|&i| {
            v.doc.listeners[i]
                .staleness
                .idle_secs
                .is_some_and(|s| s >= min.as_secs())
        });
    }
    if args.kill {
        let left_out = leave_out_tool_rows(ctx, &v, &mut idx);
        if idx.is_empty() && !ctx.g.json {
            println!(
                "No {}stale listeners.",
                if left_out > 0 { "other " } else { "" }
            );
            return Ok(0);
        }
        let targets = idx
            .iter()
            .map(|&i| v.snap.listeners[i].id.clone())
            .collect();
        return stop::run(ctx, &mut engine, &v, &config, targets, &args.stop);
    }
    print_listing(
        ctx,
        &v,
        &sel,
        &idx,
        &args.shape,
        include_hidden,
        Mode::Stale,
    )?;
    Ok(if args.exit_code && idx.is_empty() {
        NOTHING
    } else {
        0
    })
}
