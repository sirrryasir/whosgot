//! The whosgot command line: every command, output format and exit code of spec section 5.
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

use clap::{CommandFactory, Parser};

use cli::{Cli, Command, FilterArgs, LsArgs, ShapeArgs};
use commands::{Ctx, Outcome};
use error::CliError;

/// Parses the process arguments, runs the command and returns the exit code (spec 5.2).
pub fn run() -> i32 {
    quiet_on_closed_pipe();
    let args = bare_port_is_who(std::env::args_os().collect());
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

/// `whosgot ls | head` closes our stdout early, and `println!` then panics. End quietly instead.
/// SIGPIPE keeps its Rust default (ignored): it could otherwise end whosgot in the middle of a stop.
fn quiet_on_closed_pipe() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let closed = info.payload().downcast_ref::<String>().is_some_and(|m| {
            m.starts_with("failed printing to stdout")
                // EPIPE; ERROR_BROKEN_PIPE and ERROR_NO_DATA on Windows.
                && ["(os error 32)", "(os error 109)", "(os error 232)"]
                    .iter()
                    .any(|e| m.ends_with(e))
        });
        if closed {
            std::process::exit(0);
        }
        prev(info);
    }));
}

/// `whosgot 3000` is `whosgot who 3000`: when the first word that is not a global flag is a
/// number, `who` goes in front of it. Any other word is left for clap to accept or refuse.
fn bare_port_is_who(mut args: Vec<OsString>) -> Vec<OsString> {
    let cmd = Cli::command();
    let takes_value = |flag: &str| {
        cmd.get_arguments()
            .any(|a| a.get_long() == Some(flag) && a.get_action().takes_values())
    };
    let mut i = 1;
    while let Some(a) = args.get(i).map(|a| a.to_string_lossy()) {
        match a.strip_prefix("--") {
            Some(flag) => i += if takes_value(flag) { 2 } else { 1 },
            None if a.starts_with('-') => i += 1,
            None => {
                let digits = a.strip_prefix('+').unwrap_or(&a);
                if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                    args.insert(i, "who".into());
                }
                break;
            }
        }
    }
    args
}

fn report(e: &CliError, json: bool) -> i32 {
    eprintln!("whosgot: {}", e.message);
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
            .or_else(whosgot_core::config::Config::default_state_dir);
        return elevate::rerun(
            args,
            &elevate::Invoker {
                uid: whosgot_sys::host_info().uid,
                config: config.as_deref(),
                state_dir: state.as_deref(),
            },
        );
    }
    // An elevated run in the invoking user's state directory hands its files back at the end.
    let ctx = Ctx::new(cli.global);
    let code = run_command(&ctx, cli.command);
    // Also a plain `sudo whosgot ...`, which has no --state-dir but writes the user's own default.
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
        Some(Command::Stop(a)) => commands::stop_ports::run(ctx, &a),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn rewritten(args: &[&str]) -> Vec<OsString> {
        bare_port_is_who(args.iter().map(OsString::from).collect())
    }

    #[test]
    fn a_bare_port_never_reaches_a_stop_command() {
        // Whatever surrounds it, a leading number parses to `who` or to a usage error.
        let before: [&[&str]; 4] = [&[], &["--json"], &["-aq"], &["--config", "3000"]];
        let after: [&[&str]; 9] = [
            &[],
            &["--json"],
            &["5173"],
            &["stop"],
            &["free", "3000"],
            &["kill"],
            &["--yes"],
            &["--now", "-y"],
            &["--force"],
        ];
        for b in before {
            for port in ["3000", "0", "70000", "+3000"] {
                for a in after {
                    let args = rewritten(&[&["whosgot"], b, &[port], a].concat());
                    match Cli::try_parse_from(&args) {
                        Ok(c) => assert!(matches!(c.command, Some(Command::Who(_))), "{args:?}"),
                        Err(e) => assert!(e.use_stderr(), "{args:?}"),
                    }
                }
            }
        }
    }

    #[test]
    fn only_a_leading_number_is_rewritten() {
        for args in [
            &["whosgot"][..],
            &["whosgot", "foo"],
            &["whosgot", "stop", "3000"],
            &["whosgot", "--json", "free", "3000"],
            &["whosgot", "--config", "3000", "ls"],
            &["whosgot", "3000x"],
        ] {
            assert_eq!(rewritten(args), args, "{args:?}");
        }
    }
}
