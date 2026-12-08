//! The devports command line: every command, output format and exit code of spec section 5.
//! `main.rs` only calls [`run`]; the code lives here so `cargo test` can build the
//! scenario flag in through a self dev-dependency.

mod cli;
mod commands;
mod elevate;
mod error;
mod http_probe;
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
        return elevate::rerun(args);
    }
    let ctx = Ctx::new(cli.global);
    match cli.command {
        None if ctx.out_tty && std::io::stdin().is_terminal() => {
            println!("TUI not built yet. Try `devports ls`, or `devports --help`.");
            Ok(0)
        }
        None => commands::ls::run(
            &ctx,
            &LsArgs {
                filter: FilterArgs::default(),
                shape: ShapeArgs::default(),
            },
        ),
        Some(Command::Ls(a)) => commands::ls::run(&ctx, &a),
        Some(Command::Who(a)) => commands::who::run(&ctx, &a),
        Some(Command::Free(a)) => commands::free::run(&ctx, &a),
        Some(Command::Kill(a)) => commands::kill::run(&ctx, &a),
        Some(Command::Stale(a)) => commands::stale::run(&ctx, &a),
        Some(Command::Wait(a)) => commands::wait::run(&ctx, &a),
        Some(Command::FindFree(a)) => commands::find_free::run(&ctx, &a),
        Some(Command::Leases { cmd }) => commands::leases::run(&ctx, cmd.as_ref()),
        Some(Command::Open(a)) => commands::open::run(&ctx, &a),
        Some(Command::Doctor(a)) => commands::doctor::run(&ctx, &a),
        Some(Command::Mcp { .. }) => commands::mcp::run(),
        Some(Command::Config { cmd }) => commands::config::run(&ctx, &cmd),
        Some(Command::Completions { shell }) => commands::completions::run(shell),
        Some(Command::Schema { version }) => commands::schema::run(version),
        Some(Command::Man) => commands::man::run(),
        Some(Command::Log) => commands::log::run(&ctx),
        Some(Command::Version) => commands::version::run(&ctx),
        Some(Command::Ctrl { pid }) => commands::ctrl::run(pid),
    }
}
