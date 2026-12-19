//! The stop flow `stop`, `kill` and `stale --kill` share: plan, show, confirm, execute, report
//! (spec 5.3, 9.6). Everything printed about a process goes through `sanitize` and `redact`.

use std::io::{BufRead, Write};
use std::time::{Duration, Instant};

use whosgot_core::config::Config;
use whosgot_core::engine::Engine;
use whosgot_core::error::ActionError;
use whosgot_core::model::{ListenerId, Snapshot};
use whosgot_core::probe::Signal;
use whosgot_core::schema::{
    PlanDoc, PlanProcessDoc, PlanUnitDoc, RefusalDoc, ReportDoc, ReportUnitDoc, StepDoc, StopDoc,
    redact, sanitize,
};
use whosgot_core::stop::{
    RefusalCode, StopEvent, StopOptions, StopPlan, StopUnit, UnitKind, UnitOutcome,
};

use super::{Ctx, Outcome, View, caller};
use crate::cli::{SignalArg, StopArgs};
use crate::error::{
    CliError, ENGINE, INTERRUPTED, PARTIAL, PERMISSION, REFUSED, TIMEOUT, UNEXPECTED,
};
use crate::output::human::{self, elapsed};
use crate::output::json;
use crate::wire::ENGINE_UNREACHABLE;

/// `--grace` and `--wait-free` change the config the engine is built from.
pub fn apply_overrides(config: &mut Config, a: &StopArgs) {
    if let Some(g) = a.grace {
        config.stop.grace = g;
        config.stop.container_grace = g;
    }
    if let Some(w) = a.wait_free {
        config.stop.wait_free = w;
    }
}

fn signal_name(s: Signal) -> &'static str {
    match s {
        Signal::Term => "TERM",
        Signal::Kill => "KILL",
        Signal::Int => "INT",
        Signal::Hup => "HUP",
    }
}

fn first_signal(opts: &StopOptions, config: &Config) -> Signal {
    opts.signal.unwrap_or(
        match config
            .stop
            .signal
            .trim_start_matches("SIG")
            .to_ascii_uppercase()
            .as_str()
        {
            "INT" => Signal::Int,
            "HUP" => Signal::Hup,
            _ => Signal::Term,
        },
    )
}

fn cmdline(args: &[String], redact_on: bool) -> Vec<String> {
    let clean: Vec<String> = args.iter().map(|a| sanitize::text(a)).collect();
    if redact_on {
        redact::command_line(&clean)
    } else {
        clean
    }
}

/// The plan as the schema's document. Command lines are sanitised and, unless asked
/// otherwise, redacted.
pub fn plan_doc(snap: &Snapshot, plan: &StopPlan, config: &Config, redact_on: bool) -> PlanDoc {
    let first = signal_name(first_signal(&plan.options, config));
    let units = plan
        .units
        .iter()
        .map(|u| {
            let processes = u
                .processes
                .iter()
                .map(|k| {
                    let p = snap.processes.iter().find(|p| p.key == *k);
                    PlanProcessDoc {
                        pid: k.pid,
                        name: p.map_or_else(String::new, |p| sanitize::text(&p.name)),
                        cmdline: p
                            .and_then(|p| p.cmdline.as_deref())
                            .map(|c| cmdline(c, redact_on)),
                        role: if Some(*k) == u.holder {
                            "listener"
                        } else {
                            "launcher"
                        }
                        .into(),
                    }
                })
                .collect();
            let container = u.container.as_ref().map(|c| {
                snap.containers
                    .iter()
                    .find(|x| x.id == c.id)
                    .map_or_else(|| c.id.0.clone(), |x| sanitize::text(&x.name))
            });
            let steps = match u.kind {
                UnitKind::Container => vec![StepDoc {
                    action: "signal".into(),
                    signal: Some(
                        if plan.options.force {
                            "container-kill"
                        } else {
                            "container-stop"
                        }
                        .into(),
                    ),
                    secs: Some(config.stop.container_grace.as_secs()),
                }],
                _ if plan.options.force => vec![step("signal", Some("KILL"), None)],
                _ => vec![
                    step("signal", Some(first), None),
                    step("wait", None, Some(plan.options.grace.as_secs())),
                    step("signal", Some("KILL"), None),
                ],
            };
            PlanUnitDoc {
                listener_ids: vec![u.target.0.clone()],
                ports: u.ports.clone(),
                method: method(u).into(),
                processes,
                container,
                steps: if u.refusal.is_some() {
                    Vec::new()
                } else {
                    steps
                },
                warnings: u.warnings.iter().map(|w| sanitize::text(w)).collect(),
                refusal: u.refusal.as_ref().map(|r| RefusalDoc {
                    code: r.code.as_str().into(),
                    message: sanitize::text(&r.message),
                }),
            }
        })
        .collect();
    PlanDoc {
        id: plan.id.clone(),
        expires_at: humantime::format_rfc3339_seconds(plan.expires_at).to_string(),
        units,
    }
}

fn step(action: &str, signal: Option<&str>, secs: Option<u64>) -> StepDoc {
    StepDoc {
        action: action.into(),
        signal: signal.map(Into::into),
        secs,
    }
}

fn method(u: &StopUnit) -> &'static str {
    match (u.kind, u.processes.len()) {
        (UnitKind::Container, _) => "container",
        (UnitKind::ProcessGroup, _) => "process-group",
        (UnitKind::ProcessChain, n) if n > 1 => "process-tree",
        (UnitKind::ProcessChain, _) => "process",
        (UnitKind::ServiceManaged, _) => "none",
    }
}

fn result_name(o: &UnitOutcome) -> &'static str {
    match o {
        UnitOutcome::Stopped => "stopped",
        UnitOutcome::AlreadyGone => "already-gone",
        UnitOutcome::Refused(_) => "refused",
        UnitOutcome::Respawned { .. } => "respawned",
        UnitOutcome::Unknown => "unknown",
        UnitOutcome::StalePlan | UnitOutcome::Survived(_) | UnitOutcome::Failed(_) => "failed",
    }
}

fn message(o: &UnitOutcome, container: bool) -> Option<String> {
    Some(match o {
        UnitOutcome::Refused(r) => sanitize::text(&r.message),
        UnitOutcome::Respawned { holder, parent } => format!(
            "The port was taken again by {}{}. whosgot does not chase it.",
            holder.map_or_else(|| "another process".into(), |k| format!("pid {}", k.pid)),
            parent.map_or_else(String::new, |k| format!(" (parent pid {})", k.pid))
        ),
        UnitOutcome::Survived(ks) => format!(
            "Still running after the forced stop: {}.",
            ks.iter().map(|k| k.pid.to_string()).collect::<Vec<_>>().join(", ")
        ),
        UnitOutcome::StalePlan => {
            "The process or the port's holder changed since the plan was made; nothing more was signalled.".into()
        }
        UnitOutcome::Failed(e) => sanitize::text(&e.to_string()),
        UnitOutcome::Unknown if container => {
            "The container is gone, but the port could not be checked.".into()
        }
        UnitOutcome::Unknown => {
            "The processes exited, but the port could not be checked afterwards.".into()
        }
        _ => return None,
    })
}

/// The exit code for one outcome (spec 5.2).
fn exit_for(o: &UnitOutcome) -> i32 {
    match o {
        UnitOutcome::Stopped | UnitOutcome::AlreadyGone => 0,
        UnitOutcome::Refused(r) if r.code == RefusalCode::NeedsElevation => PERMISSION,
        UnitOutcome::Refused(_) => REFUSED,
        UnitOutcome::Survived(_) | UnitOutcome::StalePlan | UnitOutcome::Respawned { .. } => {
            TIMEOUT
        }
        UnitOutcome::Failed(ActionError::PermissionDenied) => PERMISSION,
        UnitOutcome::Failed(ActionError::Engine(m)) if m.contains(ENGINE_UNREACHABLE) => ENGINE,
        UnitOutcome::Failed(_) | UnitOutcome::Unknown => UNEXPECTED,
    }
}

/// Some succeeded and some did not: 7. Otherwise the shared code.
pub fn combine(outcomes: &[UnitOutcome]) -> i32 {
    let codes: Vec<i32> = outcomes.iter().map(exit_for).collect();
    let bad: Vec<i32> = codes.iter().copied().filter(|c| *c != 0).collect();
    match (bad.first(), bad.len() == codes.len()) {
        (None, _) => 0,
        (Some(_), false) => PARTIAL,
        (Some(c), true) if bad.iter().all(|x| x == c) => *c,
        (Some(_), true) => PARTIAL,
    }
}

fn confirm(prompt: &str) -> bool {
    eprint!("{prompt} ");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).is_ok()
        && matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn list(ports: &[u16]) -> String {
    let mut v = ports.to_vec();
    v.sort_unstable();
    v.iter().map(u16::to_string).collect::<Vec<_>>().join(", ")
}

/// What became of a stopped unit's `ports`: `free` are the ones seen without a listener.
fn now_free(ports: &[u16], free: &[u16]) -> String {
    let kept: Vec<u16> = ports
        .iter()
        .copied()
        .filter(|p| !free.contains(p))
        .collect();
    let say = |v: &[u16], one: &str, many: &str| match v {
        [] => None,
        [p] => Some(format!("Port {p} {one}.")),
        _ => Some(format!("Ports {} {many}.", list(v))),
    };
    [
        say(free, "is free", "are free"),
        say(
            &kept,
            "still has another listener",
            "still have other listeners",
        ),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ")
}

/// The plan in words, one block per unit.
fn print_plan(v: &View, plan: &StopPlan, doc: &PlanDoc, config: &Config) {
    for (u, ud) in plan.units.iter().zip(&doc.units) {
        let mut head = format!("Port {}", u.port);
        if let Some((_, d)) = v.listener_doc(&u.target) {
            head.push_str(&format!(": {}", human::app(d)));
            if let Some(p) = &d.project {
                head.push_str(&format!(", project {}", p.display_name));
            }
            if let Some(s) = d.uptime_secs {
                head.push_str(&format!(", started {} ago", human::duration(s)));
            }
            let who = d.origin.name.clone().or_else(|| d.origin.id.clone());
            if let Some(w) = who {
                head.push_str(&format!(" by {w}"));
                if d.origin.session.as_ref().is_some_and(|s| !s.alive) {
                    head.push_str(" (session ended)");
                }
            }
        }
        println!("{head}.");
        if let Some(r) = &ud.refusal {
            println!("Refused ({}): {}", r.code, r.message);
            continue;
        }
        if let Some(name) = &ud.container {
            let image = v
                .snap
                .containers
                .iter()
                .find(|c| Some(&c.id) == u.container.as_ref().map(|c| &c.id))
                .map(|c| (sanitize::text(&c.image), format!("{:?}", c.engine)));
            let (image, engine) = image.unwrap_or_default();
            let how = if plan.options.force { "Kills" } else { "Stops" };
            println!(
                "{how} container {name} ({image}) through {engine}, timeout {}s.",
                config.stop.container_grace.as_secs()
            );
        } else {
            println!(
                "This signals {}:",
                plural(ud.processes.len(), "process", "processes")
            );
            let w = ud
                .processes
                .iter()
                .map(|p| p.pid.to_string().len())
                .max()
                .unwrap_or(1);
            for p in &ud.processes {
                let text = p
                    .cmdline
                    .as_ref()
                    .map_or_else(|| p.name.clone(), |c| c.join(" "));
                let holds = if p.role == "listener" {
                    format!("   holds port {}", u.port)
                } else {
                    String::new()
                };
                println!("  {:>w$}  {text}{holds}", p.pid);
            }
            let first = ud
                .steps
                .first()
                .and_then(|s| s.signal.clone())
                .unwrap_or_default();
            if plan.options.force {
                println!("SIGKILL now.");
            } else {
                println!(
                    "SIG{first} now, SIGKILL after {}s for any that remain.",
                    plan.options.grace.as_secs()
                );
            }
        }
        if let [_, others @ ..] = u.ports.as_slice()
            && !others.is_empty()
        {
            let s = if others.len() == 1 { "" } else { "s" };
            println!("This also frees port{s} {}.", list(others));
        }
        for w in &ud.warnings {
            println!("Note: {w}");
        }
    }
}

fn build_report(
    plan: &StopPlan,
    outcomes: &[UnitOutcome],
    free: &[Vec<u16>],
    forced: &[bool],
    took: Duration,
) -> ReportDoc {
    let units: Vec<ReportUnitDoc> = plan
        .units
        .iter()
        .zip(outcomes)
        .enumerate()
        .map(|(i, (u, o))| ReportUnitDoc {
            ports: u.ports.clone(),
            result: result_name(o).into(),
            forced: forced.get(i).copied().unwrap_or(false) || plan.options.force,
            port_free: free.get(i).is_some_and(|f| f.contains(&u.port)),
            free_ports: free.get(i).cloned().unwrap_or_default(),
            survivors: match o {
                UnitOutcome::Survived(ks) => ks.iter().map(|k| k.pid).collect(),
                _ => Vec::new(),
            },
            message: message(o, u.container.is_some()),
        })
        .collect();
    ReportDoc {
        ok: outcomes.iter().all(|o| exit_for(o) == 0),
        duration_ms: took.as_millis() as u64,
        units,
    }
}

/// Plan, show, confirm, execute and report. `already_free` ports were announced by the caller.
pub fn run(
    ctx: &Ctx,
    engine: &mut Engine,
    v: &View,
    config: &Config,
    targets: Vec<ListenerId>,
    args: &StopArgs,
) -> Outcome {
    let opts = StopOptions {
        grace: config.stop.grace,
        force: args.now,
        only_listener: args.only_listener,
        compose: args.compose_project,
        many: args.many,
        signal: args.signal.map(|s| match s {
            SignalArg::Term => Signal::Term,
            SignalArg::Int => Signal::Int,
            SignalArg::Hup => Signal::Hup,
        }),
    };
    let plan = engine.plan_stop(&v.snap, &targets, &opts, &caller(&v.snap, args.force));
    let redact_on = !ctx.g.no_redact && config.general.redact;
    let doc = plan_doc(&v.snap, &plan, config, redact_on);
    if !ctx.g.json {
        print_plan(v, &plan, &doc, config);
    }
    let finish = |report: Option<ReportDoc>, code: i32| {
        if ctx.g.json {
            json::print(&StopDoc {
                header: json::header(),
                plan: doc.clone(),
                report,
            });
        }
        Ok(code)
    };
    if args.dry_run {
        return finish(None, 0);
    }
    let runnable: Vec<&StopUnit> = plan.units.iter().filter(|u| u.refusal.is_none()).collect();
    let mut forced = vec![false; plan.units.len()];
    let begun = Instant::now();
    let (outcomes, free): (Vec<UnitOutcome>, Vec<Vec<u16>>) = if runnable.is_empty() {
        let refused = plan.units.iter().filter_map(|u| u.refusal.clone());
        (refused.map(UnitOutcome::Refused).collect(), Vec::new())
    } else {
        if !args.yes {
            if !ctx.in_tty {
                return Err(CliError::usage(format!(
                    "this stops {} and needs --yes when stdin is not a terminal.",
                    plural(runnable.len(), "listener", "listeners")
                ))
                .hint("Add --yes, or --dry-run to see the plan only."));
            }
            let procs: usize = runnable.iter().map(|u| u.processes.len()).sum();
            let cont = runnable.iter().filter(|u| u.container.is_some()).count();
            let q = if runnable.len() == 1 {
                if cont == 1 || procs == 1 {
                    "Stop it?"
                } else {
                    "Stop them?"
                }
                .to_string()
            } else {
                format!(
                    "Stop {} ({}{})?",
                    plural(runnable.len(), "listener", "listeners"),
                    plural(procs, "process", "processes"),
                    if cont > 0 {
                        format!(", {}", plural(cont, "container", "containers"))
                    } else {
                        String::new()
                    }
                )
            };
            if !confirm(&format!("{q} [y/N]")) {
                ctx.note("Nothing was stopped.");
                return finish(None, 0);
            }
        }
        // `critical` targets need the port typed back, even with --yes.
        for u in runnable
            .iter()
            .filter(|u| u.overridden.contains(&RefusalCode::Critical))
        {
            let typed = ctx.in_tty && {
                eprint!("Port {} is critical. Type {} to confirm: ", u.port, u.port);
                let _ = std::io::stderr().flush();
                let mut l = String::new();
                std::io::stdin().lock().read_line(&mut l).is_ok() && l.trim() == u.port.to_string()
            };
            if !typed {
                return Err(CliError::new(
                    REFUSED,
                    format!(
                        "port {} is critical and needs its number typed back on a terminal.",
                        u.port
                    ),
                ));
            }
        }
        // From here a ctrl-c lets the running unit finish and the log be written (spec 9.6),
        // then the command exits 130; units not started yet are left alone.
        let _ctrl_c = crate::interrupt::install();
        let report = engine.execute_stop_until(
            &plan,
            &mut |e| {
                if let StopEvent::Forcing { unit, .. } = e
                    && let Some(f) = forced.get_mut(unit)
                {
                    *f = true;
                }
            },
            &crate::interrupt::hit,
        );
        if let Some(e) = &report.log_error {
            ctx.note(&format!("whosgot: warning: {e}"));
        }
        (report.units, free_at_the_end(&plan, &report.free))
    };
    let took = begun.elapsed();
    let report = build_report(&plan, &outcomes, &free, &forced, took);
    if !ctx.g.json {
        print_outcomes(&plan, &outcomes, &free, took);
    }
    let interrupted = crate::interrupt::hit();
    if interrupted {
        ctx.note("Interrupted: the stop that was running finished; the rest were not started.");
    }
    finish(Some(report), final_code(&outcomes, interrupted))
}

/// Per unit, the ports it or a later unit saw free: units that share a port stop one by one, so
/// the earlier one still sees the later one's listener.
fn free_at_the_end(plan: &StopPlan, seen: &[Vec<u16>]) -> Vec<Vec<u16>> {
    let later = |i: usize, p: &u16| seen.iter().skip(i).any(|f| f.contains(p));
    plan.units
        .iter()
        .enumerate()
        .map(|(i, u)| u.ports.iter().copied().filter(|p| later(i, p)).collect())
        .collect()
}

/// 130 when ctrl-c cut the run short (spec 5.2), else the outcomes' code.
fn final_code(outcomes: &[UnitOutcome], interrupted: bool) -> i32 {
    if interrupted {
        INTERRUPTED
    } else {
        combine(outcomes)
    }
}

fn print_outcomes(plan: &StopPlan, outcomes: &[UnitOutcome], free: &[Vec<u16>], took: Duration) {
    let single = plan.units.len() == 1;
    for (i, (u, o)) in plan.units.iter().zip(outcomes).enumerate() {
        let port = u.port;
        let free = free.get(i).map_or(&[][..], Vec::as_slice);
        match o {
            UnitOutcome::Stopped if u.container.is_some() => {
                println!("Stopped. {}", now_free(&u.ports, free));
            }
            UnitOutcome::Stopped => {
                let n = plural(u.processes.len(), "process", "processes");
                let t = if single {
                    format!(" in {}", elapsed(took))
                } else {
                    String::new()
                };
                println!("Stopped {n}{t}. {}", now_free(&u.ports, free));
            }
            UnitOutcome::AlreadyGone if free.contains(&port) => {
                println!("Port {port} was already free.");
            }
            UnitOutcome::AlreadyGone => {
                println!("It was already gone. {}", now_free(&[port], free));
            }
            UnitOutcome::Refused(r) => {
                eprintln!("whosgot: port {port}: refused by safety rule {}.", r.code);
                if r.code == RefusalCode::NeedsElevation {
                    eprintln!("  Re-run with --elevate.");
                } else if r.code.overridable_by(&caller_cli(true), true) {
                    eprintln!("  --force overrides this rule.");
                }
            }
            other => {
                if let Some(m) = message(other, u.container.is_some()) {
                    eprintln!("whosgot: port {port}: {m}");
                }
            }
        }
    }
}

fn caller_cli(force: bool) -> whosgot_core::engine::Caller {
    whosgot_core::engine::Caller {
        kind: whosgot_core::engine::CallerKind::Cli,
        elevated: false,
        force,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_result_calls_only_checked_ports_free() {
        assert_eq!(now_free(&[3000], &[3000]), "Port 3000 is free.");
        assert_eq!(
            now_free(&[3000, 43117], &[43117, 3000]),
            "Ports 3000, 43117 are free."
        );
        assert_eq!(
            now_free(&[3000, 43117], &[3000]),
            "Port 3000 is free. Port 43117 still has another listener."
        );
        assert_eq!(
            now_free(&[3000], &[]),
            "Port 3000 still has another listener."
        );
    }

    #[test]
    fn stop_with_an_unchecked_port_says_what_ended() {
        let said = |container| message(&UnitOutcome::Unknown, container).unwrap();
        assert_eq!(
            said(true),
            "The container is gone, but the port could not be checked."
        );
        assert!(said(false).starts_with("The processes exited, but the port"));
    }

    #[test]
    fn stop_interrupted_run_exits_130_whatever_the_outcomes() {
        let ok = [UnitOutcome::Stopped];
        assert_eq!(final_code(&ok, false), 0);
        assert_eq!(final_code(&ok, true), INTERRUPTED);
        let skipped = [
            UnitOutcome::Stopped,
            UnitOutcome::Failed(ActionError::Refused("interrupted".into())),
        ];
        assert_eq!(final_code(&skipped, true), INTERRUPTED);
        assert_eq!(final_code(&skipped, false), PARTIAL);
    }
}
