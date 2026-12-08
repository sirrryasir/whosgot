//! `devports wait <port>...` (spec 5.3): block until ports listen (or are free), for scripts.

use std::time::{Duration, Instant};

use devports_core::engine::{CancelToken, WaitOutcome, WaitRequest};
use devports_core::model::Protocol;
use devports_core::schema::{HttpWaitDoc, ListenerDoc, WaitDoc, WaitResultDoc};

use super::{Ctx, Outcome};
use crate::cli::WaitArgs;
use crate::error::{CliError, INTERRUPTED, TIMEOUT, UNEXPECTED};
use crate::http_probe::{self, Accept};
use crate::output::human::{self, elapsed};
use crate::output::json;

pub fn run(ctx: &Ctx, args: &WaitArgs) -> Outcome {
    if args.https && args.http.is_none() {
        return Err(CliError::usage("--https needs --http."));
    }
    if args.status.is_some() && args.http.is_none() {
        return Err(CliError::usage("--status needs --http."));
    }
    let accept = Accept::parse(args.status.as_deref()).map_err(CliError::usage)?;
    if let Some(p) = &args.http
        && !http_probe::valid_path(p)
    {
        return Err(CliError::usage(format!(
            "--http path {p:?} must start with / and have no spaces"
        )));
    }
    let addrs: Vec<Vec<std::net::SocketAddr>> = if args.http.is_some() {
        args.ports
            .iter()
            .map(|p| http_probe::addresses(args.host.as_deref(), *p).map_err(CliError::usage))
            .collect::<Result<_, _>>()?
    } else {
        Vec::new()
    };
    let config = ctx.config_lenient();
    let doc_opts = ctx.doc_opts(&config);
    let mut engine = ctx.engine(config)?;
    let started = Instant::now();
    // ctrl-c ends the wait with 130 (spec 5.2); the watcher turns the flag into a cancel.
    let _ctrl_c = crate::interrupt::install();
    let cancel = CancelToken::default();
    let watch = cancel.clone();
    std::thread::spawn(move || {
        while !watch.is_cancelled() {
            if crate::interrupt::hit() {
                watch.cancel();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    let report = engine.wait(
        &WaitRequest {
            ports: args.ports.clone(),
            free: args.free,
            timeout: args.timeout,
            interval: args.interval,
            pid: args.pid,
        },
        &cancel,
    );
    // Ends the watcher; the wait is over either way.
    cancel.cancel();
    let mut state = "listening";
    let mut code = 0;
    match &report.outcome {
        WaitOutcome::Ready => {
            if args.free {
                state = "free";
            }
        }
        WaitOutcome::TimedOut => {
            state = "timed-out";
            code = TIMEOUT;
        }
        WaitOutcome::ProcessExited => {
            return Err(CliError::new(
                UNEXPECTED,
                format!(
                    "process {} exited while waiting for the port.",
                    args.pid.unwrap_or(0)
                ),
            ));
        }
        WaitOutcome::Cancelled => return Err(CliError::new(INTERRUPTED, "Interrupted.")),
        WaitOutcome::ProbeFailed(m) => {
            return Err(CliError::new(
                UNEXPECTED,
                format!("cannot read the socket table: {m}"),
            ));
        }
    }
    let waited = |t: Instant| t.elapsed().as_millis() as u64;
    let snap = engine.snapshot();
    // The listening check passed; now each HTTP check, within what is left of the timeout.
    let mut https: Vec<Option<(u16, u64)>> = vec![None; args.ports.len()];
    if code == 0
        && let Some(path) = &args.http
    {
        for (i, a) in addrs.iter().enumerate() {
            let deadline = started + args.timeout;
            loop {
                if crate::interrupt::hit() {
                    return Err(CliError::new(INTERRUPTED, "Interrupted."));
                }
                if let Ok(r) = http_probe::get(a, path, args.https)
                    && accept.accepts(r.status)
                {
                    https[i] = Some((r.status, waited(started)));
                    break;
                }
                if Instant::now() + args.interval >= deadline {
                    break;
                }
                std::thread::sleep(args.interval);
            }
            if https[i].is_none() {
                state = "timed-out";
                code = TIMEOUT;
                break;
            }
        }
    }
    let total = started.elapsed();
    let docs: Vec<Option<ListenerDoc>> = args
        .ports
        .iter()
        .map(|p| {
            snap.listeners
                .iter()
                .find(|l| l.port == *p && l.protocol == Protocol::Tcp)
                .map(|l| ListenerDoc::from_listener(&snap, l, &doc_opts))
        })
        .collect();
    if ctx.g.json {
        json::print(&WaitDoc {
            header: json::header(),
            results: args
                .ports
                .iter()
                .enumerate()
                .map(|(i, p)| WaitResultDoc {
                    port: *p,
                    state: state.into(),
                    waited_ms: total.as_millis() as u64,
                    http: https[i].map(|(status, waited_ms)| HttpWaitDoc { status, waited_ms }),
                })
                .collect(),
            timed_out: code == TIMEOUT,
        });
        return Ok(code);
    }
    if code == TIMEOUT {
        let what = if args.free { "to be free" } else { "to listen" };
        let http = args
            .http
            .as_ref()
            .map_or(String::new(), |p| format!(" and answer GET {p}"));
        let ports: Vec<String> = args.ports.iter().map(u16::to_string).collect();
        eprintln!(
            "devports: Timed out after {} waiting for {} {what}{http}.",
            elapsed(args.timeout),
            if ports.len() == 1 {
                format!("port {}", ports[0])
            } else {
                format!("ports {}", ports.join(", "))
            }
        );
        return Ok(code);
    }
    for (i, p) in args.ports.iter().enumerate() {
        let mut line = if args.free {
            format!("{p} is free after {}", elapsed(total))
        } else {
            let who = docs[i].as_ref().map_or(String::new(), |d| {
                let pid = d
                    .process
                    .as_ref()
                    .map_or(String::new(), |x| format!(", pid {}", x.pid));
                format!(" ({}{pid})", human::app(d))
            });
            format!("{p} is listening{who} after {}", elapsed(total))
        };
        line.push('.');
        if let (Some(path), Some((status, ms))) = (&args.http, https[i]) {
            line.push_str(&format!(
                " GET {path} returned {status} after {}.",
                elapsed(Duration::from_millis(ms))
            ));
        }
        println!("{line}");
    }
    Ok(0)
}
