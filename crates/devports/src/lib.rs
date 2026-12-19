//! The devports command line: every command, output format and exit code of spec section 5.
//! `main.rs` only calls [`run`]; the code lives here so `cargo test` can build the
//! scenario flag in through a self dev-dependency.

mod cli;
mod commands;
mod elevate;
mod error;
mod http_probe;
mod interrupt;
mod output;
mod wire;

use std::ffi::OsString;
use std::io::IsTerminal;

use clap::Parser;

use cli::{Cli, Command, FilterArgs, LsArgs, ShapeArgs};
use commands::{Ctx, Outcome};
use error::CliError;

/// Parses the process arguments, runs the command and returns the exit code (spec 5.2).
pub fn run() -> i32 {
    let args: Vec<OsString> = std::env::args_os().collect();
    let json = args.iter().any(|a| a == "--json");
    let cli = match Cli::try_parse_from(&args) {
        Ok(c) => c,
        Err(e) if !e.use_stderr() => {
            // --help and --version.
            let _ = e.print();
            return 0;
        }
        Err(e) => {
            let _ = e.print();
            if json {
                let first = e.to_string();
                let msg = first
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .trim_start_matches("error: ")
                    .to_string();
                output::json::print(&output::json::error_doc(&CliError::usage(msg)));
            }
            return error::USAGE;
        }
    };
    match dispatch(cli, &args) {
        Ok(code) => code,
        Err(e) => report(&e, json),
    }
}

fn report(e: &CliError, json: bool) -> i32 {
    eprintln!("devports: {}", e.message);
    if let Some(h) = &e.hint {
        eprintln!("  {h}");
    }
    if json {
        output::json::print(&output::json::error_doc(e));
    }
    e.exit
}

fn dispatch(cli: Cli, args: &[OsString]) -> Outcome {
    #[cfg(feature = "fake-probe")]
    let scripted = cli.global.scenario.is_some();
    #[cfg(not(feature = "fake-probe"))]
    let scripted = false;
    if cli.global.elevate && !scripted && !elevate::already_elevated() {
        let config = elevate::invoking_config(cli.global.config.as_deref());
        let state = cli
            .global
            .state_dir
            .clone()
            .or_else(devports_core::config::Config::default_state_dir);
        return elevate::rerun(
            args,
            &elevate::Invoker {
                uid: devports_sys::host_info().uid,
                config: config.as_deref(),
                state_dir: state.as_deref(),
            },
        );
    }
    // An elevated run in the invoking user's state directory hands its files back at the end.
    let ctx = Ctx::new(cli.global);
    let code = run_command(&ctx, cli.command);
    // Also a plain `sudo devports ...`, which has no --state-dir but writes the user's own default.
    if let Some(d) = elevate::give_back_dir(ctx.state_dir(), scripted, elevate::already_elevated())
    {
        elevate::give_back(&d);
    }
    code
}

fn run_command(ctx: &Ctx, command: Option<Command>) -> Outcome {
    match command {
        None if ctx.out_tty && std::io::stdin().is_terminal() && !ctx.g.json => {
            commands::tui::run(ctx)
        }
        None => commands::ls::run(
            ctx,
            &LsArgs {
                filter: FilterArgs::default(),
                shape: ShapeArgs::default(),
            },
        ),
        Some(Command::Ls(a)) => commands::ls::run(ctx, &a),
        Some(Command::Who(a)) => commands::who::run(ctx, &a),
        Some(Command::Free(a)) => commands::free::run(ctx, &a),
        Some(Command::Kill(a)) => commands::kill::run(ctx, &a),
        Some(Command::Stale(a)) => commands::stale::run(ctx, &a),
        Some(Command::Wait(a)) => commands::wait::run(ctx, &a),
        Some(Command::FindFree(a)) => commands::find_free::run(ctx, &a),
        Some(Command::Leases { cmd }) => commands::leases::run(ctx, cmd.as_ref()),
        Some(Command::Open(a)) => commands::open::run(ctx, &a),
        Some(Command::Doctor(a)) => commands::doctor::run(ctx, &a),
        Some(Command::Mcp(a)) => commands::mcp::run(ctx, &a),
        Some(Command::Config { cmd }) => commands::config::run(ctx, &cmd),
        Some(Command::Completions { shell }) => commands::completions::run(shell),
        Some(Command::Schema { version }) => commands::schema::run(version),
        Some(Command::Man) => commands::man::run(),
        Some(Command::Log) => commands::log::run(ctx),
        Some(Command::Version) => commands::version::run(ctx),
        Some(Command::Ctrl { pid, unit }) => commands::ctrl::run(pid, &unit),
    }
}
