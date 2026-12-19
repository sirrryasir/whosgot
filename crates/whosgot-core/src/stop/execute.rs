//! Execution (spec 9.6): observe again, graceful step, wait, force, verify, log.

use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use super::plan::Ctx;
use super::{
    Refusal, RefusalCode, StopEvent, StopPlan, StopReport, StopUnit, UnitKind, UnitOutcome,
};
use crate::engine::{Depth, Engine};
use crate::enrich::exposure::overlaps;
use crate::error::ActionError;
use crate::model::{Listener, ProcKey, Snapshot};
use crate::probe::Signal;

/// How long to wait for exit after a KILL.
const KILL_WAIT: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(100);
const LOG_LIMIT: u64 = 1024 * 1024;

fn needs_elevation(what: &str) -> UnitOutcome {
    UnitOutcome::Refused(Refusal {
        code: RefusalCode::NeedsElevation,
        message: format!("The system refused to signal {what}. Re-run with --elevate."),
    })
}

fn configured_signal(name: &str) -> Signal {
    match name.trim_start_matches("SIG").to_ascii_uppercase().as_str() {
        "INT" => Signal::Int,
        "HUP" => Signal::Hup,
        "KILL" => Signal::Kill,
        _ => Signal::Term,
    }
}

/// Outcome of one signal: keep going, or end the unit with this outcome.
fn checked(r: Result<(), ActionError>, what: &str) -> Result<(), UnitOutcome> {
    match r {
        Ok(()) | Err(ActionError::NotFound) => Ok(()),
        Err(ActionError::IdentityChanged) => Err(UnitOutcome::StalePlan),
        Err(ActionError::PermissionDenied) => Err(needs_elevation(what)),
        Err(e) => Err(UnitOutcome::Failed(e)),
    }
}

/// A socket this unit is about: same protocol and port, and an address that overlaps one the
/// listener had at plan time.
fn on_unit(u: &StopUnit, l: &Listener) -> bool {
    l.protocol == u.protocol
        && l.port == u.port
        && (u.binds.is_empty()
            || l.binds
                .iter()
                .any(|b| u.binds.iter().any(|a| overlaps(*a, b.address, b.v6_only))))
}

/// Step 1 for a process unit: every planned identity and the port's holder are unchanged.
/// Returns the planned processes still alive that no earlier unit already signalled.
fn revalidate(
    fresh: &Snapshot,
    ctx: &Ctx<'_>,
    u: &StopUnit,
    handled: &BTreeSet<ProcKey>,
) -> Result<Vec<ProcKey>, UnitOutcome> {
    let mut alive = Vec::new();
    for k in &u.processes {
        match ctx.by_pid(k.pid) {
            Some(p) if p.key != *k => return Err(UnitOutcome::StalePlan),
            Some(_) => alive.push(*k),
            None => {}
        }
    }
    // Planned processes still alive, kept for the case where an earlier unit signalled them all.
    let earlier: Vec<ProcKey> = alive
        .iter()
        .copied()
        .filter(|k| handled.contains(k))
        .collect();
    alive.retain(|k| !handled.contains(k));
    // Several sockets can share a port (IPv4 and IPv6): compare the one this unit is about.
    let on_port: Vec<_> = fresh.listeners.iter().filter(|l| on_unit(u, l)).collect();
    let now_holder = on_port
        .iter()
        .find(|l| l.process.is_some() && l.process == u.holder)
        .or(on_port.first())
        .and_then(|l| l.process);
    if now_holder != u.holder {
        return Err(if now_holder.is_none() && alive.is_empty() {
            UnitOutcome::AlreadyGone
        } else {
            UnitOutcome::StalePlan
        });
    }
    if alive.is_empty() {
        // The port is still held by the same holder: those processes survived the earlier unit.
        return Err(if earlier.is_empty() {
            UnitOutcome::AlreadyGone
        } else {
            UnitOutcome::Survived(earlier)
        });
    }
    // Defence in depth: whatever the plan says, never init or whosgot' own chain.
    if alive
        .iter()
        .filter_map(|k| ctx.process(k))
        .any(|p| ctx.init_like(p) || ctx.self_chain.contains(&p.key.pid))
    {
        return Err(UnitOutcome::StalePlan);
    }
    // A group signal reaches every member now in the group: newcomers must be harmless, and
    // the group must still be seen (a probe that cannot list its members reports no group).
    if let Some(g) = u.pgid
        && (group_has_newcomer(ctx, g)
            || !alive
                .iter()
                .any(|k| ctx.process(k).is_some_and(|p| p.pgid == Some(g))))
    {
        return Err(UnitOutcome::StalePlan);
    }
    Ok(alive)
}

/// Whether a group signal would now reach a process that is not ours to stop.
fn group_has_newcomer(ctx: &Ctx<'_>, g: u32) -> bool {
    ctx.group(g)
        .iter()
        .any(|p| !ctx.mine(p) || ctx.hard_stop(p))
}

/// The unit's ports with no listener at all in `snap`, on any address or protocol.
fn free_in(snap: &Snapshot, u: &StopUnit) -> Vec<u16> {
    let held = |p: &u16| snap.listeners.iter().any(|l| l.port == *p);
    u.ports.iter().copied().filter(|p| !held(p)).collect()
}

/// Step 5: wait up to `wait_free` for the port to have no listener. `free` gets `free_in`.
fn verify(engine: &mut Engine, u: &StopUnit, free: &mut Vec<u16>) -> UnitOutcome {
    let wait_free = engine.config.stop.wait_free;
    let deadline = engine.clock.now() + wait_free;
    let polls = (wait_free.as_millis() / POLL.as_millis()).max(1);
    let mut last = None;
    for i in 0..polls {
        if let Ok((snap, _)) = engine.refresh(Depth::Fast) {
            match snap.listeners.iter().find(|l| on_unit(u, l)) {
                None => {
                    *free = free_in(&snap, u);
                    return UnitOutcome::Stopped;
                }
                Some(l) => {
                    let holder = l.process;
                    let parent = holder
                        .and_then(|k| snap.processes.iter().find(|p| p.key == k))
                        .and_then(|p| p.ppid)
                        .and_then(|pp| snap.processes.iter().find(|p| p.key.pid == pp))
                        .map(|p| p.key);
                    last = Some((holder, parent));
                }
            }
        }
        if i + 1 == polls || engine.clock.now() >= deadline {
            break;
        }
        std::thread::sleep(POLL);
    }
    match last {
        Some((holder, parent)) => UnitOutcome::Respawned { holder, parent },
        // Every observation failed: the port could not be checked.
        None => UnitOutcome::Unknown,
    }
}

fn run_container(
    engine: &mut Engine,
    fresh: &Snapshot,
    plan: &StopPlan,
    i: usize,
    on_event: &mut dyn FnMut(StopEvent),
    free: &mut Vec<u16>,
) -> UnitOutcome {
    let u = &plan.units[i];
    let Some(c) = &u.container else {
        return UnitOutcome::Failed(ActionError::NotFound);
    };
    if !fresh.containers.iter().any(|x| x.id == c.id) {
        *free = free_in(fresh, u);
        return UnitOutcome::AlreadyGone;
    }
    let kill = plan.options.force;
    on_event(StopEvent::ContainerStopping { unit: i, kill });
    let timeout = engine.config.stop.container_grace;
    match engine.actuator.container_stop(c, timeout, kill) {
        Ok(()) => verify(engine, u, free),
        // `fresh` still had it, so it is too old to tell whether the port is free.
        Err(ActionError::NotFound) => match engine.refresh(Depth::Fast) {
            Ok((snap, _)) => {
                *free = free_in(&snap, u);
                UnitOutcome::AlreadyGone
            }
            Err(_) => UnitOutcome::Unknown,
        },
        Err(ActionError::PermissionDenied) => needs_elevation("the container engine"),
        Err(e) => UnitOutcome::Failed(e),
    }
}

fn run_processes(
    engine: &mut Engine,
    fresh: &Snapshot,
    plan: &StopPlan,
    i: usize,
    on_event: &mut dyn FnMut(StopEvent),
    handled: &mut BTreeSet<ProcKey>,
    free: &mut Vec<u16>,
) -> Result<UnitOutcome, UnitOutcome> {
    let u = &plan.units[i];
    let opts = &plan.options;
    let ctx = Ctx::new(fresh, &engine.config, engine.self_pid, engine.acting_for);
    let alive = revalidate(fresh, &ctx, u, handled)?;
    let windows = ctx.windows;
    // A group signal would reach a member an earlier unit already signalled: go one by one.
    let group = u
        .pgid
        .filter(|g| !ctx.group(*g).iter().any(|p| handled.contains(&p.key)));
    // A group signal reaches every member, including ones the plan did not list.
    if let Some(g) = group {
        handled.extend(ctx.group(g).iter().map(|p| p.key));
    }
    drop(ctx);
    handled.extend(alive.iter().copied());

    let first = if opts.force {
        Signal::Kill
    } else {
        opts.signal
            .unwrap_or_else(|| configured_signal(&engine.config.stop.signal))
    };
    let send = |engine: &mut Engine,
                on_event: &mut dyn FnMut(StopEvent),
                group: Option<u32>,
                sig: Signal,
                targets: &[ProcKey]|
     -> Result<bool, UnitOutcome> {
        if let Some(g) = group {
            // The leader must be alive and in the group: the group leader if it is still
            // there, else any remaining member (the leader may have exited on TERM).
            let Some(leader) = targets
                .iter()
                .copied()
                .find(|k| k.pid == g)
                .or_else(|| targets.first().copied())
            else {
                return Ok(false);
            };
            on_event(StopEvent::Signalled {
                unit: i,
                target: leader,
                signal: sig,
                group: true,
            });
            checked(
                engine.actuator.signal_group(g, &leader, sig),
                "the process group",
            )?;
            return Ok(false);
        }
        let mut skipped = 0;
        for k in targets {
            on_event(StopEvent::Signalled {
                unit: i,
                target: *k,
                signal: sig,
                group: false,
            });
            let r = if windows && sig != Signal::Kill {
                match engine.actuator.close_gracefully(k, &alive) {
                    Err(ActionError::Unsupported(_)) => {
                        on_event(StopEvent::GracefulSkipped {
                            unit: i,
                            target: *k,
                        });
                        skipped += 1;
                        Ok(())
                    }
                    r => r,
                }
            } else {
                engine.actuator.signal(k, sig)
            };
            checked(r, &format!("pid {}", k.pid))?;
        }
        Ok(skipped > 0 && skipped == targets.len())
    };

    let nothing_sent = send(engine, on_event, group, first, &alive)?;
    // Nothing asked politely (Windows, no console to reach): waiting the grace would only delay.
    let mut survivors = if nothing_sent {
        alive.clone()
    } else {
        let wait = if opts.force { KILL_WAIT } else { opts.grace };
        on_event(StopEvent::Waiting {
            unit: i,
            grace: wait,
        });
        engine.actuator.wait_exit(&alive, wait)
    };
    if !survivors.is_empty() && !opts.force {
        on_event(StopEvent::Forcing {
            unit: i,
            survivors: survivors.clone(),
        });
        // The group may have gained members during the grace wait: judge it again, and on any
        // doubt kill the planned survivors one by one.
        let group = group.filter(|g| match engine.refresh(Depth::Fast) {
            Ok((snap, _)) => {
                let ctx = Ctx::new(&snap, &engine.config, engine.self_pid, engine.acting_for);
                !group_has_newcomer(&ctx, *g)
            }
            Err(_) => false,
        });
        send(engine, on_event, group, Signal::Kill, &survivors)?;
        survivors = engine.actuator.wait_exit(&survivors, KILL_WAIT);
    }
    if !survivors.is_empty() {
        return Ok(UnitOutcome::Survived(survivors));
    }
    Ok(verify(engine, u, free))
}

fn kind_str(k: UnitKind) -> &'static str {
    match k {
        UnitKind::Container => "container",
        UnitKind::ProcessGroup => "process-group",
        UnitKind::ProcessChain => "process-chain",
        UnitKind::ServiceManaged => "service-managed",
    }
}

fn detail(o: &UnitOutcome) -> Value {
    match o {
        UnitOutcome::Refused(r) => json!({ "code": r.code.as_str(), "message": r.message }),
        UnitOutcome::Survived(ks) => json!(ks),
        UnitOutcome::Respawned { holder, parent } => json!({ "holder": holder, "parent": parent }),
        UnitOutcome::Failed(e) => json!(e.to_string()),
        _ => Value::Null,
    }
}

/// One JSON line per executed plan. Process names and command lines are not written.
fn append_log(
    dir: &Path,
    plan: &StopPlan,
    outcomes: &[UnitOutcome],
    at: std::time::SystemTime,
) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let path = dir.join("actions.log");
    if fs::metadata(&path).is_ok_and(|m| m.len() >= LOG_LIMIT) {
        fs::rename(&path, dir.join("actions.log.1"))?;
    }
    let units: Vec<Value> = plan
        .units
        .iter()
        .zip(outcomes)
        .map(|(u, o)| {
            json!({
                "target": u.target,
                "kind": kind_str(u.kind),
                "protocol": u.protocol,
                "port": u.port,
                "processes": u.processes,
                "container": u.container.as_ref().map(|c| &c.id),
                "overridden": u.overridden.iter().map(|c| c.as_str()).collect::<Vec<_>>(),
                "outcome": o.as_str(),
                "detail": detail(o),
            })
        })
        .collect();
    let line = json!({
        "time": humantime::format_rfc3339_millis(at).to_string(),
        "plan_id": plan.id,
        "caller": plan.caller,
        "units": units,
    });
    let mut f = OpenOptions::new().create(true).append(true).open(&path)?;
    writeln!(f, "{line}")
}

pub(crate) fn execute(
    engine: &mut Engine,
    plan: &StopPlan,
    on_event: &mut dyn FnMut(StopEvent),
    interrupted: &dyn Fn() -> bool,
) -> StopReport {
    let expired = engine.clock.now() > plan.expires_at;
    // A plan this engine did not make, or one changed since, is not trusted at all.
    let forged = plan.seal == 0 || plan.seal != engine.seal(plan);
    let mut handled = BTreeSet::new();
    let mut outcomes = Vec::with_capacity(plan.units.len());
    let mut free = Vec::with_capacity(plan.units.len());
    for (i, u) in plan.units.iter().enumerate() {
        on_event(StopEvent::UnitStarted { unit: i });
        let mut free_now = Vec::new();
        let outcome = if forged {
            UnitOutcome::StalePlan
        } else if let Some(r) = &u.refusal {
            UnitOutcome::Refused(r.clone())
        } else if interrupted() {
            UnitOutcome::Failed(ActionError::Refused(
                "interrupted before this unit started; nothing was signalled".into(),
            ))
        } else if expired {
            UnitOutcome::StalePlan
        } else {
            // Observe again before every unit: an earlier unit may have changed the machine.
            match engine.refresh(Depth::Fast) {
                Err(e) => {
                    UnitOutcome::Failed(ActionError::Refused(format!("cannot observe again: {e}")))
                }
                Ok((snap, _)) => {
                    if u.kind == UnitKind::Container {
                        run_container(engine, &snap, plan, i, on_event, &mut free_now)
                    } else {
                        let handled = &mut handled;
                        let outcome =
                            run_processes(engine, &snap, plan, i, on_event, handled, &mut free_now)
                                .unwrap_or_else(|o| o);
                        if outcome == UnitOutcome::AlreadyGone {
                            free_now = free_in(&snap, u);
                        }
                        outcome
                    }
                }
            }
        };
        on_event(StopEvent::UnitFinished {
            unit: i,
            outcome: outcome.clone(),
        });
        outcomes.push(outcome);
        free.push(free_now);
    }
    let log_error = engine.state_dir.clone().and_then(|dir| {
        append_log(&dir, plan, &outcomes, engine.clock.now())
            .err()
            .map(|e| format!("cannot write {}: {e}", dir.join("actions.log").display()))
    });
    StopReport {
        units: outcomes,
        free,
        log_error,
    }
}
