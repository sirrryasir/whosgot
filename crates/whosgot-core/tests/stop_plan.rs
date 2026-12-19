mod common;
use std::time::{Duration, UNIX_EPOCH};

use common::*;
use tempfile::TempDir;
use whosgot_core::engine::Depth;
use whosgot_core::raw::RawSnapshot;
use whosgot_core::stop::{StopOptions, UnitKind, UnitOutcome};
use whosgot_core::testing::{Call, FakeClock};

fn clock() -> FakeClock {
    FakeClock::new(UNIX_EPOCH + Duration::from_secs(1000))
}

/// bash (interactive) > npm run dev > sh -c "next dev" > node next > next-server :3000.
fn npm_tree(pgid: bool) -> RawSnapshot {
    let g = pgid.then_some(200);
    raw(
        vec![socket("127.0.0.1:3000", &[203], 1000)],
        vec![
            sproc(1, 0, "systemd", &["/sbin/init"], Some(1)),
            login_shell(100, 1),
            sproc(200, 100, "npm", &["npm", "run", "dev"], g),
            sproc(201, 200, "sh", &["sh", "-c", "next dev"], g),
            sproc(
                202,
                201,
                "node",
                &["node", "node_modules/.bin/next", "dev"],
                g,
            ),
            sproc(203, 202, "next-server", &["next-server"], g),
        ],
    )
}

fn pids(u: &whosgot_core::stop::StopUnit) -> Vec<u32> {
    u.processes.iter().map(|k| k.pid).collect()
}

#[test]
fn npm_chain_collapses_to_one_unit() {
    let dir = TempDir::new().unwrap();
    let c = clock();

    // Unix with a process group: the shell job.
    let r = npm_tree(true);
    let mut e = stop_engine(vec![r.clone()], &c, dir.path(), actuator_for(&r));
    let (snap, _) = e.refresh(Depth::Fast).unwrap();
    let plan = e.plan_stop(
        &snap,
        &[lid(&snap, 3000)],
        &StopOptions::default(),
        &cli_caller(false, false),
    );
    assert_eq!(plan.units.len(), 1);
    let u = &plan.units[0];
    assert_eq!(u.refusal, None);
    assert_eq!(u.kind, UnitKind::ProcessGroup);
    assert_eq!(u.pgid, Some(200));
    let mut got = pids(u);
    got.sort();
    assert_eq!(got, [200, 201, 202, 203]);

    // No process group known: the chain rule finds the same four, launchers first.
    let r = npm_tree(false);
    let mut e = stop_engine(vec![r.clone()], &c, dir.path(), actuator_for(&r));
    let (snap, _) = e.refresh(Depth::Fast).unwrap();
    let plan = e.plan_stop(
        &snap,
        &[lid(&snap, 3000)],
        &StopOptions::default(),
        &cli_caller(false, false),
    );
    assert_eq!(plan.units.len(), 1);
    assert_eq!(plan.units[0].kind, UnitKind::ProcessChain);
    assert_eq!(pids(&plan.units[0]), [200, 201, 202, 203]);

    // --only-listener: just the holder.
    let opts = StopOptions {
        only_listener: true,
        ..Default::default()
    };
    let plan = e.plan_stop(&snap, &[lid(&snap, 3000)], &opts, &cli_caller(false, false));
    assert_eq!(pids(&plan.units[0]), [203]);
    assert_eq!(plan.units[0].pgid, None);
}

#[test]
fn turbo_with_other_children_stops_at_runner() {
    let mut r = raw(
        vec![
            socket("127.0.0.1:3000", &[301], 1000),
            socket("127.0.0.1:3001", &[302], 1000),
        ],
        vec![
            win_proc(100, 1, "pwsh", &["pwsh"], ME_SID),
            win_proc(300, 100, "turbo", &["turbo", "run", "dev"], ME_SID),
            win_proc(301, 300, "node", &["node", "web.js"], ME_SID),
            win_proc(302, 300, "node", &["node", "api.js"], ME_SID),
            win_proc(303, 301, "node", &["node", "worker.js"], ME_SID),
        ],
    );
    r.host = windows_host();
    for s in &mut r.sockets {
        s.uid = None;
    }
    let dir = TempDir::new().unwrap();
    let c = clock();
    let mut e = stop_engine(vec![r.clone()], &c, dir.path(), actuator_for(&r));
    let (snap, _) = e.refresh(Depth::Fast).unwrap();
    let plan = e.plan_stop(
        &snap,
        &[lid(&snap, 3000)],
        &StopOptions::default(),
        &cli_caller(false, false),
    );
    assert_eq!(plan.units.len(), 1);
    let u = &plan.units[0];
    assert_eq!(u.refusal, None);
    assert_eq!(u.kind, UnitKind::ProcessChain);
    assert_eq!(pids(u), [301, 303], "turbo and the api sibling stay");
}

#[test]
fn stop_windows_graceful_close_gets_the_unit() {
    // The console helper refuses a break unless every process on the console is in the unit,
    // so the actuator must be told the whole unit, not just the target.
    let mut r = raw(
        vec![socket("127.0.0.1:3000", &[301], 1000)],
        vec![
            win_proc(100, 1, "pwsh", &["pwsh"], ME_SID),
            win_proc(300, 100, "turbo", &["turbo", "run", "dev"], ME_SID),
            win_proc(301, 300, "node", &["node", "web.js"], ME_SID),
            win_proc(302, 300, "node", &["node", "api.js"], ME_SID),
            win_proc(303, 301, "node", &["node", "worker.js"], ME_SID),
        ],
    );
    r.host = windows_host();
    r.sockets[0].uid = None;
    let mut after = r.clone();
    after.sockets.clear();
    after.processes.retain(|p| p.pid != 301 && p.pid != 303);
    let dir = TempDir::new().unwrap();
    let c = clock();
    let act = actuator_for(&r);
    let mut e = stop_engine(
        vec![r.clone(), r.clone(), after],
        &c,
        dir.path(),
        act.clone(),
    );
    let (snap, _) = e.refresh(Depth::Fast).unwrap();
    let plan = e.plan_stop(
        &snap,
        &[lid(&snap, 3000)],
        &StopOptions::default(),
        &cli_caller(false, false),
    );
    let unit = plan.units[0].processes.clone();
    assert_eq!(pids(&plan.units[0]), [301, 303]);
    let report = e.execute_stop(&plan, &mut |_| {});
    assert_eq!(report.units, [UnitOutcome::Stopped]);
    let closes: Vec<_> = act
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            Call::CloseGracefully(t, u) => Some((t.pid, u)),
            _ => None,
        })
        .collect();
    assert_eq!(closes.len(), 2, "{closes:?}");
    for (_, u) in &closes {
        assert_eq!(u, &unit);
    }
}

#[test]
fn container_listener_stops_via_engine_never_pid() {
    let mut proxy = process(900, 1, "docker-proxy");
    proxy.uid = Some(0);
    proxy.user = Some("root".into());
    proxy.pgid = Some(900);
    let mut before = raw(vec![socket("0.0.0.0:3000", &[900], 0)], vec![proxy]);
    before.containers = Some(vec![container(
        "4f2a9c1e0b7d4f2a9c1e0b7d",
        "shop-web-1",
        "shop-web:dev",
        "0.0.0.0",
        3000,
    )]);
    let mut after = raw(vec![], vec![]);
    after.containers = Some(vec![]);

    let dir = TempDir::new().unwrap();
    let c = clock();
    let act = actuator_for(&before);
    let mut e = stop_engine(
        vec![before.clone(), before.clone(), after],
        &c,
        dir.path(),
        act.clone(),
    );
    let (snap, _) = e.refresh(Depth::Fast).unwrap();
    let plan = e.plan_stop(
        &snap,
        &[lid(&snap, 3000)],
        &StopOptions::default(),
        &cli_caller(false, false),
    );
    assert_eq!(plan.units.len(), 1);
    let u = &plan.units[0];
    assert_eq!(u.kind, UnitKind::Container);
    assert_eq!(u.refusal, None, "root-owned docker-proxy does not matter");
    assert!(u.processes.is_empty());
    assert_eq!(
        u.container.as_ref().unwrap().id.0,
        "4f2a9c1e0b7d4f2a9c1e0b7d"
    );

    let report = e.execute_stop(&plan, &mut |_| {});
    assert_eq!(report.units, [UnitOutcome::Stopped]);
    let calls = act.calls();
    assert!(calls.iter().any(|c| matches!(
        c,
        Call::ContainerStop { id, kill: false } if id == "4f2a9c1e0b7d4f2a9c1e0b7d"
    )));
    assert!(!calls.iter().any(|c| matches!(
        c,
        Call::Signal(..) | Call::SignalGroup { .. } | Call::CloseGracefully(..)
    )));
}

#[test]
fn never_plans_pid1_self_or_ancestors() {
    let r = raw(
        vec![
            socket("0.0.0.0:9000", &[1], 1000),
            socket("127.0.0.1:3000", &[501], 1000),
            socket("127.0.0.1:3001", &[503], 1000),
            socket("127.0.0.1:3500", &[502], 1000),
        ],
        vec![
            sproc(1, 0, "systemd", &["/sbin/init"], Some(1)),
            login_shell(100, 1),
            sproc(500, 100, "sh", &["sh", "-c", "node tool.js"], Some(500)),
            sproc(501, 500, "node", &["node", "tool.js"], Some(500)),
            sproc(502, 501, "whosgot", &["whosgot", "mcp"], Some(500)),
            sproc(503, 501, "next-server", &["next-server"], Some(500)),
        ],
    );
    let dir = TempDir::new().unwrap();
    let c = clock();
    let mut e = stop_engine(vec![r.clone()], &c, dir.path(), actuator_for(&r)).with_self_pid(502);
    let (snap, _) = e.refresh(Depth::Fast).unwrap();
    let targets = [
        lid(&snap, 9000),
        lid(&snap, 3000),
        lid(&snap, 3001),
        lid(&snap, 3500),
    ];
    let forced = cli_caller(true, true);
    let plan = e.plan_stop(&snap, &targets, &StopOptions::default(), &forced);
    assert_eq!(plan.units.len(), 4);
    let code = |port: u16| {
        plan.units
            .iter()
            .find(|u| u.port == port)
            .unwrap()
            .refusal
            .as_ref()
            .map(|r| r.code.as_str())
    };
    assert_eq!(code(9000), Some("init"));
    assert_eq!(code(3000), Some("self"), "an ancestor of whosgot");
    assert_eq!(code(3500), Some("self"));
    assert_eq!(code(3001), None);
    for u in plan.units.iter().filter(|u| u.refusal.is_none()) {
        for p in pids(u) {
            assert!(![0, 1, 100, 500, 501, 502].contains(&p), "planned {p}");
        }
    }
    let u = plan.units.iter().find(|u| u.port == 3001).unwrap();
    assert_eq!(u.kind, UnitKind::ProcessChain, "the group holds whosgot");
    assert_eq!(pids(u), [503]);
}

#[test]
fn interactive_shell_is_boundary() {
    let r = raw(
        vec![socket("127.0.0.1:3000", &[200], 1000)],
        vec![
            sproc(100, 1, "zsh", &["zsh"], None),
            sproc(200, 100, "node", &["node", "server.js"], None),
        ],
    );
    let dir = TempDir::new().unwrap();
    let c = clock();
    let mut e = stop_engine(vec![r.clone()], &c, dir.path(), actuator_for(&r));
    let (snap, _) = e.refresh(Depth::Fast).unwrap();
    let plan = e.plan_stop(
        &snap,
        &[lid(&snap, 3000)],
        &StopOptions::default(),
        &cli_caller(false, false),
    );
    assert_eq!(pids(&plan.units[0]), [200]);
}

#[test]
fn sh_dash_c_wrapper_is_not_boundary() {
    let r = raw(
        vec![socket("127.0.0.1:3000", &[200], 1000)],
        vec![
            login_shell(100, 1),
            sproc(150, 100, "sh", &["sh", "-c", "node server.js"], None),
            sproc(200, 150, "node", &["node", "server.js"], None),
        ],
    );
    let dir = TempDir::new().unwrap();
    let c = clock();
    let mut e = stop_engine(vec![r.clone()], &c, dir.path(), actuator_for(&r));
    let (snap, _) = e.refresh(Depth::Fast).unwrap();
    let plan = e.plan_stop(
        &snap,
        &[lid(&snap, 3000)],
        &StopOptions::default(),
        &cli_caller(false, false),
    );
    assert_eq!(pids(&plan.units[0]), [150, 200]);
}

#[test]
fn reused_parent_pid_is_not_a_launcher() {
    // Windows keeps a dead parent's pid in the child; pid 300 now names a newer process.
    let mut newer = win_proc(300, 100, "node", &["node", "other.js"], ME_SID);
    newer.started_at = Some(UNIX_EPOCH + Duration::from_secs(900));
    let mut r = raw(
        vec![socket("127.0.0.1:3000", &[301], 1000)],
        vec![
            win_proc(100, 1, "pwsh", &["pwsh"], ME_SID),
            newer,
            win_proc(301, 300, "node", &["node", "web.js"], ME_SID),
        ],
    );
    r.host = windows_host();
    for s in &mut r.sockets {
        s.uid = None;
    }
    let dir = TempDir::new().unwrap();
    let c = clock();
    let mut e = stop_engine(vec![r.clone()], &c, dir.path(), actuator_for(&r));
    let (snap, _) = e.refresh(Depth::Fast).unwrap();
    let plan = e.plan_stop(
        &snap,
        &[lid(&snap, 3000)],
        &StopOptions::default(),
        &cli_caller(false, false),
    );
    assert_eq!(pids(&plan.units[0]), [301]);
}

#[test]
fn boundary_holder_gets_nothing_added() {
    // code-server holds the port and has a child; neither is planned, even with --force.
    let r = raw(
        vec![socket("127.0.0.1:8080", &[200], 1000)],
        vec![
            login_shell(100, 1),
            sproc(200, 100, "code-server", &["code-server"], None),
            sproc(201, 200, "node", &["node", "ext.js"], None),
        ],
    );
    let dir = TempDir::new().unwrap();
    let c = clock();
    let mut e = stop_engine(vec![r.clone()], &c, dir.path(), actuator_for(&r));
    let (snap, _) = e.refresh(Depth::Fast).unwrap();
    let plan = e.plan_stop(
        &snap,
        &[lid(&snap, 8080)],
        &StopOptions::default(),
        &cli_caller(true, true),
    );
    let u = &plan.units[0];
    assert_eq!(
        u.refusal.as_ref().map(|r| r.code.as_str()),
        Some("boundary")
    );
    assert_eq!(pids(u), [200]);
}

#[test]
fn stop_unit_lists_every_port_that_goes_away() {
    let dir = TempDir::new().unwrap();
    let c = clock();
    let r = raw(
        vec![
            socket("127.0.0.1:3555", &[200], 1000),
            socket("127.0.0.1:43117", &[200], 1000),
            // Another process holds this one too: it stays open.
            socket("127.0.0.1:3600", &[200, 300], 1000),
            socket("127.0.0.1:3700", &[], 1000),
            // On another address or protocol another process has the port too.
            socket("127.0.0.1:3800", &[200], 1000),
            socket("[::1]:3800", &[300], 1000),
        ],
        vec![
            login_shell(100, 1),
            sproc(200, 100, "node", &["node", "a.js"], None),
            sproc(300, 100, "node", &["node", "b.js"], None),
        ],
    );
    let mut e = stop_engine(vec![r.clone()], &c, dir.path(), actuator_for(&r));
    let (snap, _) = e.refresh(Depth::Fast).unwrap();
    let caller = cli_caller(false, false);
    let plan = e.plan_stop(
        &snap,
        &[lid(&snap, 43117)],
        &StopOptions::default(),
        &caller,
    );
    assert_eq!(plan.units[0].ports, [43117, 3555]);
}
