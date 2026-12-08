#![allow(dead_code)]
use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use devports_core::config::Config;
use devports_core::enrich::{self, Caches, EnrichContext};
use devports_core::ledger::Ledger;
use devports_core::model::{Protocol, Snapshot};
use devports_core::raw::{
    HostInfo, Interface, InterfaceKind, RawProcess, RawSnapshot, RawSocket, SocketState,
};
use devports_core::rules::Rules;
use devports_core::testing::FakeClock;
use tempfile::TempDir;

/// Copies fixtures/projects into a temp dir and renames every `dot-git` to `.git`
/// (git refuses to commit paths named `.git`).
pub fn projects() -> TempDir {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/projects");
    let tmp = TempDir::new().unwrap();
    copy(&src, tmp.path());
    tmp
}

fn copy(from: &Path, to: &Path) {
    for e in fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let name = e.file_name();
        let name = if name == "dot-git" {
            ".git".into()
        } else {
            name
        };
        let dst = to.join(name);
        if e.file_type().unwrap().is_dir() {
            fs::create_dir_all(&dst).unwrap();
            copy(&e.path(), &dst);
        } else {
            fs::copy(e.path(), &dst).unwrap();
        }
    }
}

pub fn host(os: &str) -> HostInfo {
    HostInfo {
        hostname: "t".into(),
        os: os.into(),
        wsl: None,
        elevated: false,
        uid: Some(1000),
        user: None,
        arch: None,
    }
}

/// The current user's SID in Windows fixtures.
pub const ME_SID: &str = "S-1-5-21-1004336348-1177238915-682003330-1000";

/// Windows host: no numeric uid, ownership by SID (as devports-sys reports it).
pub fn windows_host() -> HostInfo {
    HostInfo {
        uid: None,
        user: Some(ME_SID.into()),
        ..host("windows")
    }
}

/// A Windows process owned by `sid`: no uid, no group or session.
pub fn win_proc(pid: u32, ppid: u32, name: &str, cmd: &[&str], sid: &str) -> RawProcess {
    let mut p = sproc(pid, ppid, name, cmd, None);
    p.uid = None;
    p.user = Some(sid.into());
    p
}

pub fn socket(addr: &str, holders: &[u32], uid: u32) -> RawSocket {
    RawSocket {
        protocol: Protocol::Tcp,
        local: addr.parse::<SocketAddr>().unwrap(),
        state: SocketState::Listen,
        inode: None,
        uid: Some(uid),
        holders: holders.to_vec(),
        v6_only: None,
    }
}

pub fn process(pid: u32, ppid: u32, name: &str) -> RawProcess {
    RawProcess {
        pid,
        ppid: Some(ppid),
        start_raw: u64::from(pid),
        started_at: Some(UNIX_EPOCH + Duration::from_secs(u64::from(pid))),
        name: name.into(),
        title: None,
        exe: None,
        exe_deleted: false,
        cmdline: None,
        cwd: None,
        cwd_deleted: false,
        user: Some("dev".into()),
        uid: Some(1000),
        pgid: None,
        sid: None,
        tty: None,
        env_markers: vec![],
        cgroup: None,
        cpu_time: None,
        rss_bytes: None,
        restricted: Default::default(),
    }
}

pub fn iface(name: &str, addrs: &[&str], kind: Option<InterfaceKind>) -> Interface {
    Interface {
        name: name.into(),
        addrs: addrs.iter().map(|a| a.parse().unwrap()).collect(),
        up: true,
        kind_hint: kind,
    }
}

pub fn raw(sockets: Vec<RawSocket>, processes: Vec<RawProcess>) -> RawSnapshot {
    RawSnapshot {
        taken_at: UNIX_EPOCH + Duration::from_secs(1000),
        host: host("linux"),
        sockets,
        connections: vec![],
        processes,
        containers: None,
        interfaces: vec![],
        diagnostics: vec![],
    }
}

pub fn run(raw: &RawSnapshot, rules: &Rules) -> Snapshot {
    run_cfg(raw, rules, &Config::default())
}

pub fn run_cfg(raw: &RawSnapshot, rules: &Rules, config: &Config) -> Snapshot {
    let clock = FakeClock::new(raw.taken_at);
    let mut caches = Caches::default();
    let mut ledger = Ledger::default();
    let mut ctx = EnrichContext {
        config,
        rules,
        clock: &clock,
        caches: &mut caches,
        ledger: &mut ledger,
        home: None,
    };
    enrich::run(raw, &mut ctx)
}

pub fn scenario(name: &str) -> String {
    format!(
        "{}/../../fixtures/scenarios/{name}.toml",
        env!("CARGO_MANIFEST_DIR")
    )
}

pub fn container(
    id: &str,
    name: &str,
    image: &str,
    host_ip: &str,
    port: u16,
) -> devports_core::raw::RawContainer {
    use devports_core::model::{ContainerId, EngineKind, PublishedPort};
    devports_core::raw::RawContainer {
        id: ContainerId(id.into()),
        engine: EngineKind::Docker,
        endpoint: "/var/run/docker.sock".into(),
        name: name.into(),
        image: image.into(),
        state: "running".into(),
        created_at: UNIX_EPOCH,
        started_at: Some(UNIX_EPOCH),
        compose: None,
        ports: vec![PublishedPort {
            host_ip: host_ip.parse().unwrap(),
            host_port: port,
            container_port: port,
            protocol: Protocol::Tcp,
        }],
        labels: Default::default(),
        restart_policy: None,
    }
}

/// An engine over scripted snapshots, a fake actuator and the given clock, with its state
/// directory in `dir`.
pub fn engine(
    snaps: Vec<RawSnapshot>,
    clock: &FakeClock,
    dir: &Path,
) -> devports_core::engine::Engine {
    engine_with(snaps, clock, dir, Default::default())
}

pub fn engine_with(
    snaps: Vec<RawSnapshot>,
    clock: &FakeClock,
    dir: &Path,
    actuator: devports_core::testing::FakeActuator,
) -> devports_core::engine::Engine {
    engine_cfg(snaps, clock, dir, actuator, Config::default())
}

pub fn engine_cfg(
    snaps: Vec<RawSnapshot>,
    clock: &FakeClock,
    dir: &Path,
    actuator: devports_core::testing::FakeActuator,
    config: Config,
) -> devports_core::engine::Engine {
    devports_core::engine::Engine::new(
        Box::new(devports_core::testing::FakeProbe::from_snapshots(snaps).unwrap()),
        Box::new(actuator),
        config,
        std::sync::Arc::new(clock.clone()),
    )
    .with_paths(dir.to_path_buf())
}

/// A process of user 1000 with a command line, in process group `pgid` (None: unknown).
pub fn sproc(pid: u32, ppid: u32, name: &str, cmd: &[&str], pgid: Option<u32>) -> RawProcess {
    let mut p = process(pid, ppid, name);
    p.cmdline = Some(cmd.iter().map(|s| s.to_string()).collect());
    p.pgid = pgid;
    p
}

/// An interactive shell: leads its own session and process group.
pub fn login_shell(pid: u32, ppid: u32) -> RawProcess {
    let mut p = sproc(pid, ppid, "bash", &["-bash"], Some(pid));
    p.sid = Some(pid);
    p
}

/// devports never runs as one of the fake pids unless a test says so.
pub const NOT_IN_TREE: u32 = 4_000_000;

pub fn stop_engine_cfg(
    snaps: Vec<RawSnapshot>,
    clock: &FakeClock,
    dir: &Path,
    actuator: impl devports_core::probe::Actuator + 'static,
    config: Config,
) -> devports_core::engine::Engine {
    devports_core::engine::Engine::new(
        Box::new(devports_core::testing::FakeProbe::from_snapshots(snaps).unwrap()),
        Box::new(actuator),
        config,
        std::sync::Arc::new(clock.clone()),
    )
    .with_paths(dir.to_path_buf())
    .with_self_pid(NOT_IN_TREE)
}

/// Default config, except a short `wait_free` so verification does not sleep long.
pub fn stop_engine(
    snaps: Vec<RawSnapshot>,
    clock: &FakeClock,
    dir: &Path,
    actuator: impl devports_core::probe::Actuator + 'static,
) -> devports_core::engine::Engine {
    let mut cfg = Config::default();
    cfg.stop.wait_free = Duration::from_millis(50);
    stop_engine_cfg(snaps, clock, dir, actuator, cfg)
}

/// A FakeActuator that knows every process of `raw` as alive, with its process group.
pub fn actuator_for(raw: &RawSnapshot) -> devports_core::testing::SharedActuator {
    devports_core::testing::SharedActuator::new(fake_for(raw))
}

pub fn fake_for(raw: &RawSnapshot) -> devports_core::testing::FakeActuator {
    let mut a = devports_core::testing::FakeActuator::default();
    for p in &raw.processes {
        a.alive.insert(p.key());
        if let Some(g) = p.pgid {
            a.pgids.insert(p.key(), g);
        }
    }
    a
}

pub fn cli_caller(force: bool, elevated: bool) -> devports_core::engine::Caller {
    devports_core::engine::Caller {
        kind: devports_core::engine::CallerKind::Cli,
        elevated,
        force,
    }
}

pub fn key(pid: u32) -> devports_core::model::ProcKey {
    devports_core::model::ProcKey {
        pid,
        start_raw: u64::from(pid),
    }
}

/// The listener on `port` in a snapshot.
pub fn lid(snap: &Snapshot, port: u16) -> devports_core::model::ListenerId {
    snap.listeners
        .iter()
        .find(|l| l.port == port)
        .unwrap()
        .id
        .clone()
}
