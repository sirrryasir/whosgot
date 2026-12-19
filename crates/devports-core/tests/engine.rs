mod common;
use std::time::{Duration, UNIX_EPOCH};

use common::*;
use devports_core::engine::{Caller, CallerKind, CancelToken, Depth, WaitOutcome, WaitRequest};
use devports_core::model::{Category, Verdict};
use devports_core::ports::FreePortRequest;
use devports_core::probe::Clock;
use devports_core::probe::{Probe, Want};
use devports_core::testing::{FakeActuator, FakeClock, FakeProbe};
use tempfile::TempDir;

fn clock() -> FakeClock {
    FakeClock::new(UNIX_EPOCH + Duration::from_secs(1000))
}

fn cli() -> Caller {
    Caller {
        kind: CallerKind::Cli,
        elevated: false,
        force: false,
    }
}

#[test]
fn engine_refresh_produces_delta() {
    let s1 = raw(
        vec![
            socket("127.0.0.1:3000", &[10], 1000),
            socket("127.0.0.1:3001", &[11], 1000),
        ],
        vec![process(10, 1, "node"), process(11, 1, "node")],
    );
    let s2 = raw(
        vec![
            socket("0.0.0.0:3001", &[11], 1000),
            socket("127.0.0.1:3002", &[12], 1000),
        ],
        vec![process(11, 1, "node"), process(12, 1, "node")],
    );
    let dir = TempDir::new().unwrap();
    let c = clock();
    let mut e = engine(vec![s1, s2], &c, dir.path());

    let (snap, d) = e.refresh(Depth::Fast).unwrap();
    assert_eq!(d.added.len(), 2);
    assert_eq!(snap.listeners.len(), 2);

    c.advance(Duration::from_secs(2));
    let (snap, d) = e.refresh(Depth::Fast).unwrap();
    let id = |port: u16| {
        snap.listeners
            .iter()
            .find(|l| l.port == port)
            .unwrap()
            .id
            .clone()
    };
    assert_eq!(d.added, [id(3002)]);
    assert_eq!(d.removed.len(), 1);
    assert!(d.removed[0].0.starts_with("tcp:3000:"));
    assert_eq!(d.changed, [id(3001)]);
    assert_eq!(e.snapshot().listeners.len(), 2);

    // Same observation again: time passing alone is not a change.
    c.advance(Duration::from_secs(2));
    let (_, d) = e.refresh(Depth::Fast).unwrap();
    assert_eq!(d, Default::default());
    assert!(dir.path().join("ledger.json").exists());
}

#[test]
fn engine_find_free_skips_held_and_leased_ports() {
    let s = raw(
        vec![
            socket("127.0.0.1:3000", &[10], 1000),
            socket("127.0.0.1:3001", &[11], 1000),
        ],
        vec![process(10, 1, "node"), process(11, 1, "node")],
    );
    let dir = TempDir::new().unwrap();
    let c = clock();
    let act = FakeActuator {
        busy_ports: [3002].into(),
        ..Default::default()
    };
    let mut e = engine_with(vec![s], &c, dir.path(), act);
    e.refresh(Depth::Fast).unwrap();
    let req = FreePortRequest {
        from: 3000,
        to: 3010,
        reserve: Some(Duration::from_secs(120)),
        label: Some("e2e api".into()),
        ..Default::default()
    };
    let first = e.find_free(&req, &cli()).unwrap();
    assert_eq!(
        first.ports,
        [3003],
        "3000-3001 held, 3002 fails the test bind"
    );
    let lease = first.lease.unwrap();
    assert_eq!(lease.purpose.as_deref(), Some("e2e api"));
    assert_eq!(lease.expires_at, c.now() + Duration::from_secs(120));

    let second = e.find_free(&req, &cli()).unwrap();
    assert_eq!(second.ports, [3004], "3003 is leased");

    // After the lease expires the port is offered again.
    c.advance(Duration::from_secs(121));
    let plain = FreePortRequest {
        from: 3000,
        to: 3010,
        ..Default::default()
    };
    assert_eq!(e.find_free(&plain, &cli()).unwrap().ports, [3003]);

    let full = FreePortRequest {
        from: 3000,
        to: 3001,
        ..Default::default()
    };
    assert!(e.find_free(&full, &cli()).is_err());
}

#[test]
fn find_free_counts_near_and_contiguous() {
    use devports_core::ports::find_free;
    let s = run(
        &raw(
            vec![socket("127.0.0.1:3003", &[10], 1000)],
            vec![process(10, 1, "node")],
        ),
        &devports_core::rules::Rules::builtin(),
    );
    let mut ok = |_, _| true;
    let req = |near, count, contiguous| FreePortRequest {
        from: 3000,
        to: 3010,
        near,
        count,
        contiguous,
        ..Default::default()
    };
    assert_eq!(
        find_free(&s, &req(Some(3002), 3, false), &mut ok).unwrap(),
        [3002, 3004, 3005]
    );
    assert_eq!(
        find_free(&s, &req(None, 3, true), &mut ok).unwrap(),
        [3000, 3001, 3002]
    );
    assert_eq!(
        find_free(&s, &req(Some(3002), 3, true), &mut ok).unwrap(),
        [3004, 3005, 3006]
    );
}

#[test]
fn scenarios_run_through_engine() {
    let dir = TempDir::new().unwrap();
    let c = clock();
    let load = |name: &str| {
        FakeProbe::from_scenario(scenario(name))
            .unwrap()
            .observe(&Want::all())
            .unwrap()
    };
    let snap = |name: &str| {
        let mut e = engine(vec![load(name)], &c, &dir.path().join(name));
        e.refresh(Depth::Fast).unwrap().0
    };

    let s = snap("restricted");
    assert_eq!(s.listeners.len(), 3);
    assert!(s.listeners.iter().all(|l| l.restricted.is_restricted));

    let s = snap("prefork");
    assert_eq!(s.listeners.len(), 1);
    assert_eq!(s.listeners[0].process.map(|k| k.pid), Some(7000));
    assert_eq!(s.listeners[0].holders.len(), 4);

    let s = snap("orphans");
    let agent = s.listeners.iter().find(|l| l.port == 3210).unwrap();
    assert!(agent.origin.orphaned);
    let gone = s.listeners.iter().find(|l| l.port == 3400).unwrap();
    assert_eq!(gone.staleness.verdict, Verdict::Stale);

    let s = snap("noise");
    let shown: Vec<u16> = s
        .listeners
        .iter()
        .filter(|l| !l.hidden_by_default)
        .map(|l| l.port)
        .collect();
    assert_eq!(shown, [5173]);

    let s = snap("docker-userland-proxy-off");
    assert_eq!(
        s.listeners
            .iter()
            .filter(|l| l.category == Category::Container)
            .count(),
        2
    );
}

#[test]
fn wait_returns_when_port_appears() {
    let before = raw(vec![], vec![]);
    let after = raw(
        vec![socket("127.0.0.1:5173", &[10], 1000)],
        vec![process(10, 1, "node")],
    );
    let dir = TempDir::new().unwrap();
    let c = clock();
    let mut e = engine(vec![before, after], &c, dir.path());
    let req = WaitRequest {
        ports: vec![5173],
        free: false,
        timeout: Duration::from_secs(30),
        interval: Duration::from_millis(1),
        pid: None,
    };
    let r = e.wait(&req, &CancelToken::default());
    assert_eq!(r.outcome, WaitOutcome::Ready);
}

#[test]
fn wait_stops_when_cancelled_or_timed_out() {
    let dir = TempDir::new().unwrap();
    let c = clock();
    let mut e = engine(vec![raw(vec![], vec![])], &c, dir.path());
    let req = WaitRequest {
        ports: vec![5173],
        free: false,
        timeout: Duration::ZERO,
        interval: Duration::from_millis(1),
        pid: None,
    };
    assert_eq!(
        e.wait(&req, &CancelToken::default()).outcome,
        WaitOutcome::TimedOut
    );
    let t = CancelToken::default();
    t.cancel();
    let req = WaitRequest {
        timeout: Duration::from_secs(30),
        ..req
    };
    assert_eq!(e.wait(&req, &t).outcome, WaitOutcome::Cancelled);
}

fn cfg(text: &str) -> devports_core::config::Config {
    devports_core::config::Config::from_toml(text, "test").unwrap()
}

#[test]
fn show_wins_over_hide_and_never_stale_caps() {
    let s = raw(
        vec![
            socket("127.0.0.1:3000", &[10], 1000),
            socket("127.0.0.1:3001", &[11], 1000),
            socket("127.0.0.1:3002", &[12], 1000),
        ],
        vec![
            process(10, 1, "node"),
            process(11, 1, "node"),
            process(12, 1, "node"),
        ],
    );
    let config = cfg(
        "[hide]\nports = [3000, 3001]\n\n[show]\nfilters = [\"port:3000\"]\n\n[stale]\nnever_stale = [\"port:3002\"]\n",
    );
    assert!(config.diagnostics.is_empty(), "{:?}", config.diagnostics);
    let dir = TempDir::new().unwrap();
    let c = clock();
    let mut e = engine_cfg(vec![s], &c, dir.path(), FakeActuator::default(), config);
    e.refresh(Depth::Fast).unwrap();
    c.advance(Duration::from_secs(9 * 3600));
    let (snap, _) = e.refresh(Depth::Fast).unwrap();
    let l = |p: u16| snap.listeners.iter().find(|l| l.port == p).unwrap();
    assert!(!l(3000).hidden_by_default, "show wins");
    assert!(l(3001).hidden_by_default, "hidden by port");
    assert_eq!(l(3001).staleness.verdict, Verdict::Stale);
    assert_eq!(l(3002).staleness.verdict, Verdict::Idle, "never_stale cap");
}

fn wait_req(port: u16) -> WaitRequest {
    WaitRequest {
        ports: vec![port],
        free: false,
        timeout: Duration::from_secs(30),
        interval: Duration::from_millis(1),
        pid: None,
    }
}

#[test]
fn wait_free_returns_when_port_goes() {
    let busy = raw(
        vec![socket("127.0.0.1:5173", &[10], 1000)],
        vec![process(10, 1, "node")],
    );
    let dir = TempDir::new().unwrap();
    let c = clock();
    let mut e = engine(vec![busy, raw(vec![], vec![])], &c, dir.path());
    let req = WaitRequest {
        free: true,
        ..wait_req(5173)
    };
    let r = e.wait(&req, &CancelToken::default());
    assert_eq!(r.outcome, WaitOutcome::Ready);
    assert!(r.listeners.is_empty());
}

#[test]
fn wait_stops_when_watched_process_exits() {
    let alive = raw(vec![], vec![process(10, 1, "npm")]);
    let gone = raw(vec![], vec![]);
    let dir = TempDir::new().unwrap();
    let c = clock();
    let mut e = engine(vec![alive, gone], &c, dir.path());
    let req = WaitRequest {
        pid: Some(10),
        ..wait_req(5173)
    };
    assert_eq!(
        e.wait(&req, &CancelToken::default()).outcome,
        WaitOutcome::ProcessExited
    );
}

struct Broken;
impl Probe for Broken {
    fn observe(
        &mut self,
        _: &Want,
    ) -> Result<devports_core::raw::RawSnapshot, devports_core::error::ProbeError> {
        Err(devports_core::error::ProbeError::Unreadable(
            "denied".into(),
        ))
    }
}

#[test]
fn wait_reports_probe_failure() {
    let dir = TempDir::new().unwrap();
    let mut e = devports_core::engine::Engine::new(
        Box::new(Broken),
        Box::new(FakeActuator::default()),
        devports_core::config::Config::default(),
        std::sync::Arc::new(clock()),
    )
    .with_paths(dir.path().to_path_buf());
    let r = e.wait(&wait_req(5173), &CancelToken::default());
    assert!(matches!(r.outcome, WaitOutcome::ProbeFailed(m) if m.contains("denied")));
}
#[test]
fn lease_is_released_when_a_listener_appears_and_shown_on_it() {
    let empty = raw(vec![], vec![process(1, 0, "init")]);
    let bound = raw(
        vec![socket("127.0.0.1:3003", &[10], 1000)],
        vec![process(1, 0, "init"), process(10, 1, "node")],
    );
    let dir = TempDir::new().unwrap();
    let c = clock();
    let mut e = engine(vec![empty, bound.clone(), bound], &c, dir.path());
    let req = FreePortRequest {
        from: 3003,
        to: 3010,
        reserve: Some(Duration::from_secs(120)),
        label: Some("api".into()),
        ..Default::default()
    };
    assert_eq!(e.find_free(&req, &cli()).unwrap().ports, [3003]);
    assert!(e.lease_of(3003).is_some());

    // The server binds the leased port: the lease ends and the listener carries it.
    let (snap, _) = e.refresh(Depth::Fast).unwrap();
    let l = snap.listeners.iter().find(|l| l.port == 3003).unwrap();
    assert_eq!(
        l.lease.as_ref().and_then(|x| x.purpose.as_deref()),
        Some("api")
    );
    assert_eq!(e.lease_of(3003), None);
    assert!(e.leases().unwrap().is_empty());
    // It stays on that listener for the engine's lifetime.
    let (snap, _) = e.refresh(Depth::Fast).unwrap();
    assert!(
        snap.listeners
            .iter()
            .any(|l| l.port == 3003 && l.lease.is_some())
    );
}

#[test]
fn release_leases_drops_only_the_holders_own() {
    let s = raw(vec![], vec![process(1, 0, "init")]);
    let dir = TempDir::new().unwrap();
    let c = clock();
    let mut e = engine(vec![s], &c, dir.path());
    let req = FreePortRequest {
        from: 3000,
        to: 3010,
        count: 2,
        reserve: Some(Duration::from_secs(120)),
        ..Default::default()
    };
    let got = e.find_free(&req, &cli()).unwrap();
    let holder = got.lease.unwrap().holder;
    let other = e
        .find_free(
            &FreePortRequest {
                count: 1,
                ..req.clone()
            },
            &cli(),
        )
        .unwrap();
    e.release_leases(&[
        (got.ports[0], holder.clone()),
        (got.ports[1], holder.clone()),
        (other.ports[0], "someone-else".into()),
    ]);
    let left = e.leases().unwrap();
    assert_eq!(left.keys().copied().collect::<Vec<_>>(), other.ports);
}

#[test]
fn can_bind_ignores_the_avoid_list_and_leases() {
    let s = raw(vec![], vec![process(1, 0, "init")]);
    let dir = TempDir::new().unwrap();
    let c = clock();
    let act = FakeActuator {
        busy_ports: [3002].into(),
        ..Default::default()
    };
    let mut cfg = devports_core::config::Config::default();
    cfg.find_free.avoid = vec![3001];
    let mut e = engine_cfg(vec![s], &c, dir.path(), act, cfg);
    assert!(e.can_bind(None, 3001), "avoided is not unbindable");
    assert!(!e.can_bind(Some(devports_core::model::Protocol::Tcp), 3002));
}

/// Records what each observation asked for.
struct Recording {
    inner: FakeProbe,
    wants: std::sync::Arc<std::sync::Mutex<Vec<Want>>>,
}

impl Probe for Recording {
    fn observe(
        &mut self,
        want: &Want,
    ) -> Result<devports_core::raw::RawSnapshot, devports_core::error::ProbeError> {
        self.wants.lock().unwrap().push(want.clone());
        self.inner.observe(want)
    }
}

#[test]
fn details_for_asks_for_a_pid_by_its_identity_once_seen() {
    let s = raw(
        vec![],
        vec![process(10, 1, "devports"), process(11, 1, "node")],
    );
    let wants = std::sync::Arc::default();
    let probe = Recording {
        inner: FakeProbe::from_snapshots(vec![s]).unwrap(),
        wants: std::sync::Arc::clone(&wants),
    };
    let mut e = devports_core::engine::Engine::new(
        Box::new(probe),
        Box::new(FakeActuator::default()),
        devports_core::config::Config::default(),
        std::sync::Arc::new(clock()),
    )
    .with_details_for(vec![10]);
    e.refresh(Depth::Fast).unwrap();
    e.refresh(Depth::Fast).unwrap();
    let w = wants.lock().unwrap();
    // The first observation has not seen pid 10 yet; the second names it with its start time.
    assert!(w[0].process_details.is_empty());
    assert_eq!(
        w[1].process_details
            .iter()
            .map(|k| k.pid)
            .collect::<Vec<_>>(),
        [10]
    );
}

#[test]
fn leases_of_an_exited_mcp_server_are_dropped_on_read() {
    let with = raw(
        vec![],
        vec![process(10, 1, "devports"), process(11, 1, "node")],
    );
    let without = raw(vec![], vec![process(11, 1, "node")]);
    let dir = TempDir::new().unwrap();
    let c = clock();
    let mut e = engine_with(vec![with, without], &c, dir.path(), FakeActuator::default());
    e.refresh(Depth::Fast).unwrap();
    let server = e
        .snapshot()
        .processes
        .iter()
        .find(|p| p.key.pid == 10)
        .map(|p| p.key);
    let mcp = Caller {
        kind: CallerKind::Mcp {
            session: None,
            scope: devports_core::config::McpScope::Mine,
            project: None,
            server,
        },
        elevated: false,
        force: false,
    };
    let req = FreePortRequest {
        from: 3000,
        to: 3010,
        reserve: Some(Duration::from_secs(120)),
        ..Default::default()
    };
    let lease = e.find_free(&req, &mcp).unwrap().lease.unwrap();
    assert!(lease.holder.starts_with("mcp@10:"), "{}", lease.holder);
    assert!(e.lease_of(3000).is_some());
    assert_eq!(e.find_free(&req, &cli()).unwrap().ports, [3001]);

    // The server is gone: its lease no longer holds the port and leaves the file.
    e.refresh(Depth::Fast).unwrap();
    assert!(e.lease_of(3000).is_none());
    assert!(!e.leases().unwrap().contains_key(&3000));
    assert!(
        e.leases().unwrap().contains_key(&3001),
        "the CLI lease stays"
    );
    assert_eq!(e.find_free(&req, &cli()).unwrap().ports, [3000]);
}

#[test]
fn elevated_engine_uses_the_given_home_for_project_detection() {
    let t = projects();
    let home = t.path().join("home-decoy");
    let mut p = sproc(10, 1, "node", &["node", "server.js"], None);
    p.cwd = Some(home.join("work/scratch"));
    let r = raw(vec![socket("127.0.0.1:3000", &[10], 1000)], vec![p]);
    let (c, dir) = (clock(), TempDir::new().unwrap());
    let mut plain = engine(vec![r.clone()], &c, dir.path());
    let (s, _) = plain.refresh(Depth::Fast).unwrap();
    assert!(
        s.listeners[0].project.is_some(),
        "the decoy matches without a home"
    );
    // Elevated as root, the engine is told the invoking user's home.
    let mut e = engine(vec![r], &c, dir.path()).with_home(Some(home));
    let (s, _) = e.refresh(Depth::Fast).unwrap();
    assert!(
        s.listeners[0].project.is_none(),
        "{:?}",
        s.listeners[0].project
    );
}
