mod common;
use std::fs;
use std::time::{Duration, UNIX_EPOCH};

use common::*;
use tempfile::TempDir;
use whosgot_core::engine::{Depth, Engine};
use whosgot_core::error::ActionError;
use whosgot_core::probe::{Clock, Signal};
use whosgot_core::raw::RawSnapshot;
use whosgot_core::stop::{RefusalCode, StopOptions, StopPlan, StopReport, UnitOutcome};
use whosgot_core::testing::{Call, FakeClock, SharedActuator};

fn clock() -> FakeClock {
    FakeClock::new(UNIX_EPOCH + Duration::from_secs(1000))
}

/// bash > npm > sh -c > node > next-server :3000, optionally in process group 200.
fn tree(pgid: bool) -> RawSnapshot {
    let g = pgid.then_some(200);
    raw(
        vec![socket("127.0.0.1:3000", &[203], 1000)],
        vec![
            login_shell(100, 1),
            sproc(200, 100, "npm", &["npm", "run", "dev"], g),
            sproc(201, 200, "sh", &["sh", "-c", "next dev"], g),
            sproc(202, 201, "node", &["node", "next", "dev"], g),
            sproc(203, 202, "next-server", &["next-server"], g),
        ],
    )
}

/// The same machine after the stop: the shell only.
fn gone() -> RawSnapshot {
    raw(vec![], vec![login_shell(100, 1)])
}

struct Run {
    plan: StopPlan,
    report: StopReport,
    calls: Vec<Call>,
    engine: Engine,
}

/// Plans from the first snapshot, executes against the rest.
fn run(
    snaps: Vec<RawSnapshot>,
    act: SharedActuator,
    c: &FakeClock,
    dir: &TempDir,
    opts: StopOptions,
) -> Run {
    let mut engine = stop_engine(snaps, c, dir.path(), act.clone());
    let (snap, _) = engine.refresh(Depth::Fast).unwrap();
    let plan = engine.plan_stop(&snap, &[lid(&snap, 3000)], &opts, &cli_caller(false, false));
    assert_eq!(plan.units[0].refusal, None);
    let report = engine.execute_stop(&plan, &mut |_| {});
    Run {
        plan,
        report,
        calls: act.calls(),
        engine,
    }
}

fn signals(calls: &[Call]) -> Vec<&Call> {
    calls
        .iter()
        .filter(|c| {
            matches!(
                c,
                Call::Signal(..) | Call::SignalGroup { .. } | Call::CloseGracefully(..)
            )
        })
        .collect()
}

#[test]
fn execute_aborts_on_pid_reuse() {
    let before = tree(false);
    let mut reused = before.clone();
    reused.processes[4].start_raw = 9999; // pid 203 now names another process
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let r = run(
        vec![before.clone(), reused],
        actuator_for(&before),
        &c,
        &dir,
        StopOptions::default(),
    );
    assert_eq!(r.report.units, [UnitOutcome::StalePlan]);
    assert!(signals(&r.calls).is_empty(), "{:?}", r.calls);
}

#[test]
fn execute_aborts_when_holder_changed() {
    let before = tree(false);
    let mut moved = before.clone();
    moved
        .processes
        .push(sproc(204, 202, "next-server", &["next-server"], None));
    moved.sockets[0].holders = vec![204];
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let r = run(
        vec![before.clone(), moved],
        actuator_for(&before),
        &c,
        &dir,
        StopOptions::default(),
    );
    assert_eq!(r.report.units, [UnitOutcome::StalePlan]);
    assert!(signals(&r.calls).is_empty());
}

#[test]
fn expired_plan_is_stale() {
    let before = tree(false);
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let act = actuator_for(&before);
    let mut engine = stop_engine(vec![before.clone()], &c, dir.path(), act.clone());
    let (snap, _) = engine.refresh(Depth::Fast).unwrap();
    let plan = engine.plan_stop(
        &snap,
        &[lid(&snap, 3000)],
        &StopOptions::default(),
        &cli_caller(false, false),
    );
    c.advance(Duration::from_secs(61));
    let report = engine.execute_stop(&plan, &mut |_| {});
    assert_eq!(report.units, [UnitOutcome::StalePlan]);
    assert!(signals(&act.calls()).is_empty());
}

#[test]
fn no_second_signal_after_exit() {
    // Chain: every process gets one TERM, root first, and nothing more.
    let before = tree(false);
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let r = run(
        vec![before.clone(), before.clone(), gone()],
        actuator_for(&before),
        &c,
        &dir,
        StopOptions::default(),
    );
    assert_eq!(r.report.units, [UnitOutcome::Stopped]);
    let sent: Vec<_> = signals(&r.calls).into_iter().cloned().collect();
    assert_eq!(
        sent,
        [200, 201, 202, 203].map(|p| Call::Signal(key(p), Signal::Term))
    );

    // Group: one group TERM, no KILL.
    let before = tree(true);
    let dir = TempDir::new().unwrap();
    let r = run(
        vec![before.clone(), before.clone(), gone()],
        actuator_for(&before),
        &c,
        &dir,
        StopOptions::default(),
    );
    assert_eq!(r.report.units, [UnitOutcome::Stopped]);
    let sent: Vec<_> = signals(&r.calls).into_iter().cloned().collect();
    assert_eq!(
        sent,
        [Call::SignalGroup {
            pgid: 200,
            leader: key(200),
            sig: Signal::Term
        }]
    );
}

#[test]
fn group_signal_leaves_foreign_processes_alone() {
    let before = tree(true);
    let mut fake = fake_for(&before);
    let stranger = key(900);
    fake.alive.insert(stranger);
    fake.pgids.insert(stranger, 900);
    let act = SharedActuator::new(fake);
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let r = run(
        vec![before.clone(), before.clone(), gone()],
        act.clone(),
        &c,
        &dir,
        StopOptions::default(),
    );
    assert_eq!(r.report.units, [UnitOutcome::Stopped]);
    assert!(act.lock().alive.contains(&stranger));
    assert!(act.lock().alive.contains(&key(100)), "the shell survives");
}

#[test]
fn permission_error_reports_not_escalates() {
    let before = tree(false);
    let mut fake = fake_for(&before);
    fake.results.push_back(Err(ActionError::PermissionDenied));
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let r = run(
        vec![before.clone(), before.clone()],
        SharedActuator::new(fake),
        &c,
        &dir,
        StopOptions::default(),
    );
    match &r.report.units[..] {
        [UnitOutcome::Refused(refusal)] => {
            assert_eq!(refusal.code, RefusalCode::NeedsElevation)
        }
        other => panic!("{other:?}"),
    }
    let sent = signals(&r.calls);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(!r.calls.iter().any(|c| matches!(
        c,
        Call::Signal(_, Signal::Kill)
            | Call::SignalGroup {
                sig: Signal::Kill,
                ..
            }
    )));
}

#[test]
fn survivor_gets_force_after_grace() {
    let before = tree(false);
    let c = clock();
    let start = c.now();
    let mut fake = fake_for(&before);
    fake.ignores_term.insert(key(203));
    fake.clock = Some(c.clone());
    let dir = TempDir::new().unwrap();
    let r = run(
        vec![before.clone(), before.clone(), gone()],
        SharedActuator::new(fake),
        &c,
        &dir,
        StopOptions::default(),
    );
    assert_eq!(r.report.units, [UnitOutcome::Stopped]);
    let kills: Vec<_> = r
        .calls
        .iter()
        .filter(|c| matches!(c, Call::Signal(_, Signal::Kill)))
        .collect();
    assert_eq!(kills, [&Call::Signal(key(203), Signal::Kill)]);
    // The KILL came after waiting the full grace.
    let kill_at = r
        .calls
        .iter()
        .position(|c| matches!(c, Call::Signal(_, Signal::Kill)))
        .unwrap();
    assert!(matches!(r.calls[kill_at - 1], Call::WaitExit(_)));
    assert!(c.now().duration_since(start).unwrap() >= Duration::from_secs(5));
}

#[test]
fn failed_kill_is_reported() {
    let before = tree(false);
    let mut fake = fake_for(&before);
    // Every signal to 203 "succeeds" but it never dies.
    fake.ignores_term.insert(key(203));
    let act = SharedActuator::new(fake);
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let mut engine = stop_engine(
        vec![before.clone(), before.clone()],
        &c,
        dir.path(),
        act.clone(),
    );
    let (snap, _) = engine.refresh(Depth::Fast).unwrap();
    let plan = engine.plan_stop(
        &snap,
        &[lid(&snap, 3000)],
        &StopOptions::default(),
        &cli_caller(false, false),
    );
    // Four TERMs succeed, then the KILL fails.
    {
        let mut a = act.lock();
        a.results.extend([Ok(()), Ok(()), Ok(()), Ok(())]);
        a.results
            .push_back(Err(ActionError::Refused("stuck".into())));
    }
    let report = engine.execute_stop(&plan, &mut |_| {});
    assert_eq!(
        report.units,
        [UnitOutcome::Failed(ActionError::Refused("stuck".into()))]
    );
}

#[test]
fn respawn_detected() {
    let before = tree(false);
    let mut after = raw(
        vec![socket("127.0.0.1:3000", &[210], 1000)],
        before.processes.clone(),
    );
    after.processes.retain(|p| p.pid != 203);
    after
        .processes
        .push(sproc(210, 202, "next-server", &["next-server"], None));
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let r = run(
        vec![before.clone(), before.clone(), after],
        actuator_for(&before),
        &c,
        &dir,
        StopOptions {
            only_listener: true,
            ..Default::default()
        },
    );
    assert_eq!(
        r.report.units,
        [UnitOutcome::Respawned {
            holder: Some(key(210)),
            parent: Some(key(202)),
        }]
    );
    assert_eq!(r.plan.units[0].processes, [key(203)]);
}

#[test]
fn now_skips_the_graceful_step() {
    let before = tree(false);
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let r = run(
        vec![before.clone(), before.clone(), gone()],
        actuator_for(&before),
        &c,
        &dir,
        StopOptions {
            force: true,
            ..Default::default()
        },
    );
    assert_eq!(r.report.units, [UnitOutcome::Stopped]);
    assert!(
        signals(&r.calls)
            .iter()
            .all(|c| matches!(c, Call::Signal(_, Signal::Kill)))
    );
}

#[test]
fn actions_log_is_appended_and_rotated() {
    let before = tree(false);
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let log = dir.path().join("actions.log");
    fs::write(&log, vec![b'x'; 1024 * 1024 + 1]).unwrap();
    let mut with_secret = before.clone();
    with_secret.processes[4].cmdline = Some(vec!["next-server".into(), "--token=hunter2".into()]);
    let r = run(
        vec![with_secret.clone(), with_secret, gone()],
        actuator_for(&before),
        &c,
        &dir,
        StopOptions::default(),
    );
    assert_eq!(r.report.log_error, None);
    assert!(dir.path().join("actions.log.1").exists());
    let text = fs::read_to_string(&log).unwrap();
    assert_eq!(text.lines().count(), 1);
    let line: serde_json::Value = serde_json::from_str(text.trim()).unwrap();
    assert_eq!(line["plan_id"], r.plan.id.as_str());
    assert_eq!(line["caller"], "cli");
    assert_eq!(line["units"][0]["outcome"], "stopped");
    assert_eq!(line["units"][0]["port"], 3000);
    assert!(!text.contains("hunter2"));
    drop(r.engine);
}

#[test]
fn group_kill_reaches_member_after_leader_exits() {
    let before = tree(true);
    let mut fake = fake_for(&before);
    fake.ignores_term.insert(key(203)); // the leader 200 exits on TERM, 203 does not
    let act = SharedActuator::new(fake);
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let r = run(
        vec![before.clone(), before.clone(), gone()],
        act.clone(),
        &c,
        &dir,
        StopOptions::default(),
    );
    assert_eq!(r.report.units, [UnitOutcome::Stopped]);
    let sent: Vec<_> = signals(&r.calls).into_iter().cloned().collect();
    assert_eq!(
        sent,
        [
            Call::SignalGroup {
                pgid: 200,
                leader: key(200),
                sig: Signal::Term
            },
            Call::SignalGroup {
                pgid: 200,
                leader: key(203),
                sig: Signal::Kill
            },
        ]
    );
    assert!(!act.lock().alive.contains(&key(203)));
}

#[test]
fn stop_force_step_rechecks_the_group() {
    let before = tree(true);
    let mut fake = fake_for(&before);
    fake.ignores_term.insert(key(203));
    let act = SharedActuator::new(fake);
    // During the grace wait a setuid helper of another user joined group 200.
    let mut late = before.clone();
    let mut helper = sproc(950, 200, "helper", &["helper"], Some(200));
    helper.uid = Some(2000);
    late.processes.push(helper);
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let r = run(
        vec![before.clone(), before.clone(), late, gone()],
        act.clone(),
        &c,
        &dir,
        StopOptions::default(),
    );
    assert!(
        !r.calls.iter().any(|c| matches!(
            c,
            Call::SignalGroup {
                sig: Signal::Kill,
                ..
            }
        )),
        "{:?}",
        r.calls
    );
    assert!(
        r.calls.contains(&Call::Signal(key(203), Signal::Kill)),
        "{:?}",
        r.calls
    );
    assert_eq!(r.report.units, [UnitOutcome::Stopped]);
}

fn windows_tree(listening: bool) -> RawSnapshot {
    let socks = if listening {
        vec![socket("127.0.0.1:3000", &[200], 0)]
    } else {
        vec![]
    };
    let procs = if listening {
        vec![
            win_proc(100, 1, "pwsh", &["pwsh"], ME_SID),
            win_proc(200, 100, "node", &["node", "a.js"], ME_SID),
        ]
    } else {
        vec![win_proc(100, 1, "pwsh", &["pwsh"], ME_SID)]
    };
    let mut r = raw(socks, procs);
    r.host = windows_host();
    for s in &mut r.sockets {
        s.uid = None;
    }
    r
}

#[test]
fn stop_windows_goes_straight_to_kill_when_graceful_was_skipped() {
    let before = windows_tree(true);
    let c = clock();
    let start = c.now();
    let mut fake = fake_for(&before);
    fake.clock = Some(c.clone());
    fake.results
        .push_back(Err(ActionError::Unsupported("no console".into())));
    let dir = TempDir::new().unwrap();
    let r = run(
        vec![before.clone(), before, windows_tree(false)],
        SharedActuator::new(fake),
        &c,
        &dir,
        StopOptions::default(),
    );
    assert_eq!(r.report.units, [UnitOutcome::Stopped]);
    assert!(
        matches!(r.calls[0], Call::CloseGracefully(..)),
        "{:?}",
        r.calls
    );
    assert_eq!(
        r.calls[1],
        Call::Signal(key(200), Signal::Kill),
        "{:?}",
        r.calls
    );
    assert!(c.now().duration_since(start).unwrap() < Duration::from_secs(5));
}

#[test]
fn survivor_of_kill_is_reported() {
    let before = tree(false);
    let mut fake = fake_for(&before);
    fake.ignores_kill.insert(key(203));
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let r = run(
        vec![before.clone(), before.clone()],
        SharedActuator::new(fake),
        &c,
        &dir,
        StopOptions::default(),
    );
    assert_eq!(r.report.units, [UnitOutcome::Survived(vec![key(203)])]);
    let kills = r
        .calls
        .iter()
        .filter(|c| matches!(c, Call::Signal(_, Signal::Kill)))
        .count();
    assert_eq!(kills, 1, "one KILL, no retry loop");
}

#[test]
fn overlapping_units_signal_each_pid_once() {
    // node 202 holds :3001 and has two children; next-server 203 holds :3000.
    let procs = vec![
        login_shell(100, 1),
        sproc(200, 100, "npm", &["npm", "run", "dev"], None),
        sproc(201, 200, "sh", &["sh", "-c", "next dev"], None),
        sproc(202, 201, "node", &["node", "next", "dev"], None),
        sproc(203, 202, "next-server", &["next-server"], None),
        sproc(204, 202, "node", &["node", "worker.js"], None),
    ];
    let before = raw(
        vec![
            socket("127.0.0.1:3000", &[203], 1000),
            socket("127.0.0.1:3001", &[202], 1000),
        ],
        procs.clone(),
    );
    let mut after_first = before.clone();
    after_first.sockets.remove(0);
    after_first.processes.retain(|p| p.pid != 203);
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let act = actuator_for(&before);
    let mut engine = stop_engine(
        vec![
            before.clone(),
            before.clone(),
            after_first.clone(),
            // unit 2 observes again and still sees 203 (a slow probe); it must not signal it
            before.clone(),
            gone(),
        ],
        &c,
        dir.path(),
        act.clone(),
    );
    let (snap, _) = engine.refresh(Depth::Fast).unwrap();
    let plan = engine.plan_stop(
        &snap,
        &[lid(&snap, 3000), lid(&snap, 3001)],
        &StopOptions::default(),
        &cli_caller(false, false),
    );
    assert_eq!(plan.units.len(), 2);
    assert_eq!(plan.units[0].processes, [key(203)]);
    assert!(plan.units[1].processes.contains(&key(203)));
    let report = engine.execute_stop(&plan, &mut |_| {});
    assert_eq!(report.units, [UnitOutcome::Stopped, UnitOutcome::Stopped]);
    let calls = act.calls();
    let to_203 = signals(&calls)
        .iter()
        .filter(|c| matches!(c, Call::Signal(k, _) if *k == key(203)))
        .count();
    assert_eq!(to_203, 1, "{calls:?}");
}

/// Plans the given ports in order, executes against `snaps`.
fn two_ports(
    ports: &[u16],
    snaps: Vec<RawSnapshot>,
    fake: whosgot_core::testing::FakeActuator,
) -> (StopPlan, StopReport, Vec<Call>) {
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let act = SharedActuator::new(fake);
    let mut engine = stop_engine(snaps, &c, dir.path(), act.clone());
    let (snap, _) = engine.refresh(Depth::Fast).unwrap();
    let targets: Vec<_> = ports.iter().map(|p| lid(&snap, *p)).collect();
    let plan = engine.plan_stop(
        &snap,
        &targets,
        &StopOptions::default(),
        &cli_caller(false, false),
    );
    let report = engine.execute_stop(&plan, &mut |_| {});
    (plan, report, act.calls())
}

#[test]
fn later_unit_of_a_survivor_is_not_already_gone() {
    // 202 holds :3001 with children 203 (holds :3000) and 204. Unit 1 (:3001) stops them all
    // but 203 ignores KILL. Unit 2 (:3000, only 203) was handled by unit 1 and the port is
    // still held: it must say Survived, not AlreadyGone.
    let before = overlap();
    let mut fake = fake_for(&before);
    fake.ignores_kill.insert(key(203));
    let (plan, report, _) = two_ports(&[3001, 3000], vec![before], fake);
    assert_eq!(plan.units[1].processes, [key(203)], "{plan:?}");
    assert_eq!(report.units[1], UnitOutcome::Survived(vec![key(203)]));
}

fn overlap() -> RawSnapshot {
    raw(
        vec![
            socket("127.0.0.1:3000", &[203], 1000),
            socket("127.0.0.1:3001", &[202], 1000),
        ],
        vec![
            login_shell(100, 1),
            sproc(200, 100, "npm", &["npm", "run", "dev"], None),
            sproc(201, 200, "sh", &["sh", "-c", "next dev"], None),
            sproc(202, 201, "node", &["node", "next", "dev"], None),
            sproc(203, 202, "next-server", &["next-server"], None),
            sproc(204, 202, "node", &["node", "worker.js"], None),
        ],
    )
}

#[test]
fn group_signal_marks_every_member_handled() {
    // Planned: 204 (holds :3000) is a loose child of the shell. By execution it has joined
    // group 200. Unit 1's group signal reaches it, so unit 2 must not signal it again.
    let mut before = overlap();
    before.sockets.remove(0);
    before.sockets.push(socket("127.0.0.1:3000", &[204], 1000));
    for p in &mut before.processes {
        p.pgid = (200..=203).contains(&p.pid).then_some(200);
        if p.pid == 204 {
            p.ppid = Some(100);
        }
    }
    let mut fresh = before.clone();
    fresh
        .processes
        .iter_mut()
        .find(|p| p.pid == 204)
        .unwrap()
        .pgid = Some(200);
    let (plan, _, calls) = two_ports(&[3001, 3000], vec![before, fresh.clone()], fake_for(&fresh));
    assert_eq!(plan.units[0].pgid, Some(200), "{plan:?}");
    assert_eq!(plan.units[1].processes, [key(204)], "{plan:?}");
    let to_204 = signals(&calls)
        .iter()
        .filter(|c| matches!(c, Call::Signal(k, _) if k.pid == 204))
        .count();
    assert_eq!(to_204, 0, "{calls:?}");
}
#[test]
fn stop_verify_ignores_a_socket_on_another_address() {
    // The planned listener was on 127.0.0.1; another process holds [::1]:3000 afterwards.
    let before = tree(false);
    let after = raw(
        vec![socket("[::1]:3000", &[300], 1000)],
        vec![
            login_shell(100, 1),
            sproc(300, 100, "python", &["python", "-m", "http.server"], None),
        ],
    );
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let r = run(
        vec![before.clone(), before.clone(), after],
        actuator_for(&before),
        &c,
        &dir,
        StopOptions::default(),
    );
    assert_eq!(
        r.plan.units[0].binds,
        ["127.0.0.1".parse::<std::net::IpAddr>().unwrap()]
    );
    assert_eq!(r.report.units, [UnitOutcome::Stopped]);
}

#[test]
fn stop_verify_still_sees_a_wildcard_respawn() {
    // 0.0.0.0 covers the planned 127.0.0.1: that is the port taken again.
    let before = tree(false);
    let after = raw(
        vec![socket("0.0.0.0:3000", &[300], 1000)],
        vec![
            login_shell(100, 1),
            sproc(300, 100, "next-server", &["next-server"], None),
        ],
    );
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let r = run(
        vec![before.clone(), before.clone(), after],
        actuator_for(&before),
        &c,
        &dir,
        StopOptions::default(),
    );
    assert!(
        matches!(r.report.units[..], [UnitOutcome::Respawned { holder: Some(k), .. }] if k.pid == 300),
        "{:?}",
        r.report.units
    );
}

/// Serves the snapshots in order, then fails every observation.
struct FailAfter {
    snaps: Vec<RawSnapshot>,
}

impl whosgot_core::probe::Probe for FailAfter {
    fn observe(
        &mut self,
        _want: &whosgot_core::probe::Want,
    ) -> Result<RawSnapshot, whosgot_core::error::ProbeError> {
        if self.snaps.is_empty() {
            return Err(whosgot_core::error::ProbeError::Unreadable("gone".into()));
        }
        Ok(self.snaps.remove(0))
    }
}

#[test]
fn stop_unknown_when_every_verification_probe_fails() {
    let before = tree(false);
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let act = actuator_for(&before);
    let mut cfg = whosgot_core::config::Config::default();
    cfg.stop.wait_free = Duration::from_millis(50);
    let mut engine = Engine::new(
        Box::new(FailAfter {
            snaps: vec![before.clone(), before.clone()],
        }),
        Box::new(act.clone()),
        cfg,
        std::sync::Arc::new(c.clone()),
    )
    .with_paths(dir.path().to_path_buf())
    .with_self_pid(NOT_IN_TREE);
    let (snap, _) = engine.refresh(Depth::Fast).unwrap();
    let plan = engine.plan_stop(
        &snap,
        &[lid(&snap, 3000)],
        &StopOptions::default(),
        &cli_caller(false, false),
    );
    let report = engine.execute_stop(&plan, &mut |_| {});
    assert!(
        !signals(&act.calls()).is_empty(),
        "the processes were signalled"
    );
    assert_eq!(report.units, [UnitOutcome::Unknown]);
    assert_eq!(report.units[0].as_str(), "unknown");
}

#[test]
fn stop_refuses_a_plan_changed_after_planning() {
    let before = tree(false);
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let act = actuator_for(&before);
    let mut engine = stop_engine(vec![before.clone(), gone()], &c, dir.path(), act.clone());
    let (snap, _) = engine.refresh(Depth::Fast).unwrap();
    let mut plan = engine.plan_stop(
        &snap,
        &[lid(&snap, 3000)],
        &StopOptions::default(),
        &cli_caller(false, false),
    );
    plan.options.force = true;
    let report = engine.execute_stop(&plan, &mut |_| {});
    assert_eq!(report.units, [UnitOutcome::StalePlan]);
    assert!(signals(&act.calls()).is_empty(), "{:?}", act.calls());
}

#[test]
fn stop_refuses_a_plan_from_another_engine() {
    let before = tree(false);
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let act = actuator_for(&before);
    let mut planner = stop_engine(vec![before.clone()], &c, dir.path(), act.clone());
    let (snap, _) = planner.refresh(Depth::Fast).unwrap();
    let plan = planner.plan_stop(
        &snap,
        &[lid(&snap, 3000)],
        &StopOptions::default(),
        &cli_caller(false, false),
    );
    let mut other = stop_engine(vec![before.clone(), gone()], &c, dir.path(), act.clone());
    let report = other.execute_stop(&plan, &mut |_| {});
    assert_eq!(report.units, [UnitOutcome::StalePlan]);
    assert!(signals(&act.calls()).is_empty(), "{:?}", act.calls());
    // The engine that made it still runs it.
    let report = planner.execute_stop(&plan, &mut |_| {});
    assert_ne!(report.units, [UnitOutcome::StalePlan]);
}

#[test]
fn stop_runs_a_plan_on_an_engine_sharing_the_planners_seal() {
    let before = tree(false);
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let act = actuator_for(&before);
    let mut planner = stop_engine(vec![before.clone()], &c, dir.path(), act.clone());
    let (snap, _) = planner.refresh(Depth::Fast).unwrap();
    let plan = planner.plan_stop(
        &snap,
        &[lid(&snap, 3000)],
        &StopOptions::default(),
        &cli_caller(false, false),
    );
    let mut stopper = stop_engine(vec![before.clone(), gone()], &c, dir.path(), act.clone())
        .with_seal_of(&planner);
    let report = stopper.execute_stop(&plan, &mut |_| {});
    assert_ne!(report.units, [UnitOutcome::StalePlan]);
    assert!(!signals(&act.calls()).is_empty(), "{:?}", act.calls());
}

#[test]
fn stop_interrupt_finishes_the_running_unit_skips_the_rest_and_logs() {
    // 3000: the npm tree; 3001: a lone vite under the same shell.
    let mut before = tree(false);
    before.sockets.push(socket("127.0.0.1:3001", &[300], 1000));
    before
        .processes
        .push(sproc(300, 100, "vite", &["vite"], None));
    let mut after = gone();
    after.sockets.push(socket("127.0.0.1:3001", &[300], 1000));
    after
        .processes
        .push(sproc(300, 100, "vite", &["vite"], None));
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let act = actuator_for(&before);
    let mut engine = stop_engine(
        vec![before.clone(), before.clone(), after],
        &c,
        dir.path(),
        act.clone(),
    );
    let (snap, _) = engine.refresh(Depth::Fast).unwrap();
    let opts = StopOptions {
        many: true,
        ..StopOptions::default()
    };
    let plan = engine.plan_stop(
        &snap,
        &[lid(&snap, 3000), lid(&snap, 3001)],
        &opts,
        &cli_caller(false, false),
    );
    assert_eq!(plan.units.len(), 2);
    // ctrl-c arrives while the first unit runs.
    let hit = std::cell::Cell::new(false);
    let report = engine.execute_stop_until(
        &plan,
        &mut |e| {
            if matches!(e, whosgot_core::stop::StopEvent::Signalled { .. }) {
                hit.set(true);
            }
        },
        &|| hit.get(),
    );
    assert_eq!(report.units[0], UnitOutcome::Stopped);
    assert!(
        matches!(&report.units[1], UnitOutcome::Failed(ActionError::Refused(m)) if m.contains("interrupted")),
        "{:?}",
        report.units[1]
    );
    assert!(
        !act.calls()
            .iter()
            .any(|c| matches!(c, Call::Signal(k, _) if k.pid == 300)),
        "the skipped unit was signalled: {:?}",
        act.calls()
    );
    let log = fs::read_to_string(dir.path().join("actions.log")).unwrap();
    assert_eq!(log.lines().count(), 1, "{log}");
    assert!(
        log.contains("\"port\":3001") && log.contains("\"failed\""),
        "{log}"
    );
}

/// WSL2: the holder's group lives outside the pid namespace, so the probe reports no group.
/// The stop takes the rule 4 chain and signals each process, never a group.
#[test]
fn stop_holder_with_no_group_takes_the_chain_not_a_group_stop() {
    let mut before = tree(true);
    for p in before.processes.iter_mut().filter(|p| p.pid >= 200) {
        p.pgid = None;
    }
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let r = run(
        vec![before.clone(), before.clone(), gone()],
        actuator_for(&before),
        &c,
        &dir,
        StopOptions::default(),
    );
    assert_eq!(
        r.plan.units[0].kind,
        whosgot_core::stop::UnitKind::ProcessChain
    );
    assert_eq!(r.plan.units[0].pgid, None);
    assert_eq!(r.report.units, [UnitOutcome::Stopped]);
    let sent: Vec<_> = signals(&r.calls).into_iter().cloned().collect();
    assert_eq!(
        sent,
        [200, 201, 202, 203].map(|p| Call::Signal(key(p), Signal::Term))
    );
}

/// The npm group plus helper 204, which the kernel lists in group 200 but whose details were
/// refused (macOS `proc_pidinfo` on another user's process): owner unknown.
fn tree_with_member(owner_known: bool) -> RawSnapshot {
    let mut r = tree(true);
    let mut helper = sproc(204, 1, "helper", &["helper"], Some(200));
    if !owner_known {
        helper.uid = None;
        helper.user = None;
        helper.cmdline = None;
    }
    r.processes.push(helper);
    r
}

fn plan_for(r: &RawSnapshot) -> StopPlan {
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let mut engine = stop_engine(vec![r.clone()], &c, dir.path(), actuator_for(r));
    let (snap, _) = engine.refresh(Depth::Fast).unwrap();
    engine.plan_stop(
        &snap,
        &[lid(&snap, 3000)],
        &StopOptions::default(),
        &cli_caller(false, false),
    )
}

/// A group member whose owner cannot be determined: rule 3 is refused and the plan takes the
/// rule 4 chain, which leaves the member alone.
#[test]
fn stop_group_with_an_unreadable_member_is_not_a_group_stop() {
    let plan = plan_for(&tree_with_member(false));
    let u = &plan.units[0];
    assert_eq!(u.refusal, None);
    assert_eq!(u.kind, whosgot_core::stop::UnitKind::ProcessChain);
    assert_eq!(u.pgid, None);
    let pids: Vec<u32> = u.processes.iter().map(|k| k.pid).collect();
    assert_eq!(pids, [200, 201, 202, 203]);
}

/// Every member known and mine: rule 3 still takes the whole group.
#[test]
fn stop_group_fully_known_still_uses_the_group() {
    let plan = plan_for(&tree_with_member(true));
    let u = &plan.units[0];
    assert_eq!(u.refusal, None);
    assert_eq!(u.kind, whosgot_core::stop::UnitKind::ProcessGroup);
    assert_eq!(u.pgid, Some(200));
    let mut pids: Vec<u32> = u.processes.iter().map(|k| k.pid).collect();
    pids.sort();
    assert_eq!(pids, [200, 201, 202, 203, 204]);
}

/// Planned as a group, but the fresh look cannot list the group (the probe then reports no
/// group): nothing is signalled.
#[test]
fn stop_group_unknown_at_execute_is_a_stale_plan() {
    let before = tree(true);
    let mut unknown = before.clone();
    for p in &mut unknown.processes {
        p.pgid = None;
    }
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let r = run(
        vec![before.clone(), unknown],
        actuator_for(&before),
        &c,
        &dir,
        StopOptions::default(),
    );
    assert_eq!(r.plan.units[0].pgid, Some(200));
    assert_eq!(r.report.units, [UnitOutcome::StalePlan]);
    assert!(signals(&r.calls).is_empty(), "{:?}", r.calls);
}

/// Process 200 on 127.0.0.1:3000 and 127.0.0.1:43117, and `other` sockets of process 300.
fn a_and_b(other: &[&str]) -> RawSnapshot {
    let mut sockets = vec![
        socket("127.0.0.1:3000", &[200], 1000),
        socket("127.0.0.1:43117", &[200], 1000),
    ];
    sockets.extend(other.iter().map(|a| socket(a, &[300], 1000)));
    raw(
        sockets,
        vec![
            login_shell(100, 1),
            sproc(200, 100, "node", &["node", "a.js"], None),
            sproc(300, 100, "node", &["node", "b.js"], None),
        ],
    )
}

/// The machine once process 200 is gone, with `other` sockets of process 300.
fn without_200(other: &[&str]) -> RawSnapshot {
    let mut r = a_and_b(other);
    r.sockets.retain(|s| s.holders != [200]);
    r.processes.retain(|p| p.pid != 200);
    r
}

#[test]
fn stop_reports_only_the_ports_seen_free_afterwards() {
    let c = clock();
    // (other sockets before, after, the ports the plan names, the ports seen free)
    for (before, after, planned, free) in [
        (&[][..], &[][..], &[3000, 43117][..], &[3000, 43117][..]),
        // Another process has the second port on another address: never named.
        (&["[::1]:43117"], &["[::1]:43117"], &[3000], &[3000]),
        // The second port is taken again after the stop.
        (&[], &["127.0.0.1:43117"], &[3000, 43117], &[3000]),
        // Something else still listens on the port asked for, on another address.
        (&["[::1]:3000"], &["[::1]:3000"], &[3000, 43117], &[43117]),
    ] {
        let first = a_and_b(before);
        let dir = TempDir::new().unwrap();
        let act = actuator_for(&first);
        let snaps = vec![first.clone(), first.clone(), without_200(after)];
        let mut engine = stop_engine(snaps, &c, dir.path(), act);
        let (snap, _) = engine.refresh(Depth::Fast).unwrap();
        let target = snap
            .listeners
            .iter()
            .find(|l| l.port == 3000 && l.process.is_some_and(|k| k.pid == 200))
            .unwrap();
        let plan = engine.plan_stop(
            &snap,
            std::slice::from_ref(&target.id),
            &StopOptions::default(),
            &cli_caller(false, false),
        );
        assert_eq!(plan.units[0].ports, planned);
        let report = engine.execute_stop(&plan, &mut |_| {});
        assert_eq!(report.units, [UnitOutcome::Stopped]);
        assert_eq!(report.free, [free]);
    }
}

#[test]
fn stop_container_the_engine_no_longer_knows_looks_at_the_port_again() {
    let mut before = raw(vec![socket("0.0.0.0:3000", &[], 0)], vec![]);
    before.containers = Some(vec![container(
        "4f2a9c1e0b7d4f2a9c1e0b7d",
        "shop-web-1",
        "shop-web:dev",
        "0.0.0.0",
        3000,
    )]);
    let mut gone = raw(vec![], vec![]);
    gone.containers = Some(vec![]);
    let mut taken = raw(vec![socket("0.0.0.0:3000", &[], 0)], vec![]);
    taken.containers = Some(vec![]);
    // (what the new look sees, if any; the outcome; the ports seen free)
    for (after, outcome, free) in [
        (Some(gone), UnitOutcome::AlreadyGone, &[3000][..]),
        (Some(taken), UnitOutcome::AlreadyGone, &[]),
        // Nothing seen: no claim about the port.
        (None, UnitOutcome::Unknown, &[]),
    ] {
        let (c, dir) = (clock(), TempDir::new().unwrap());
        let mut fake = fake_for(&before);
        fake.results.push_back(Err(ActionError::NotFound));
        let mut engine = Engine::new(
            Box::new(FailAfter {
                snaps: [before.clone(), before.clone()]
                    .into_iter()
                    .chain(after)
                    .collect(),
            }),
            Box::new(SharedActuator::new(fake)),
            whosgot_core::config::Config::default(),
            std::sync::Arc::new(c.clone()),
        )
        .with_paths(dir.path().to_path_buf())
        .with_self_pid(NOT_IN_TREE);
        let (snap, _) = engine.refresh(Depth::Fast).unwrap();
        let plan = engine.plan_stop(
            &snap,
            &[lid(&snap, 3000)],
            &StopOptions::default(),
            &cli_caller(false, false),
        );
        let report = engine.execute_stop(&plan, &mut |_| {});
        assert_eq!(report.units, [outcome]);
        assert_eq!(report.free, [free]);
    }
}
