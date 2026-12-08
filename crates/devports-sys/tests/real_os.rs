//! Real-OS tests (spec 10.6). They spawn `devports-testbed` and touch the live process table.
//! Run with `cargo test -p devports-sys --features real-os`.
#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Once;
use std::time::{Duration, Instant};

use devports_core::error::ActionError;
use devports_core::model::{ProcKey, Protocol};
use devports_core::probe::{Signal, Want};
use devports_core::raw::{RawProcess, RawSnapshot, RawSocket};
use std::os::unix::process::CommandExt;

fn testbed_path() -> PathBuf {
    static BUILD: Once = Once::new();
    let mut p = std::env::current_exe().expect("exe");
    p.pop();
    if p.ends_with("deps") {
        p.pop();
    }
    p.push("devports-testbed");
    BUILD.call_once(|| {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let st = Command::new(cargo)
            .args(["build", "-q", "-p", "devports-testbed"])
            .status()
            .expect("cargo build");
        assert!(st.success());
    });
    p
}

/// A testbed process group, killed on drop.
struct Bed {
    child: Child,
    port: u16,
}

impl Bed {
    fn start(args: &[&str]) -> Bed {
        let mut child = Command::new(testbed_path())
            .args(args)
            .stdout(Stdio::piped())
            .process_group(0)
            .spawn()
            .expect("spawn testbed");
        let out = child.stdout.take().expect("stdout");
        let mut line = String::new();
        BufReader::new(out).read_line(&mut line).expect("port line");
        let port = line.trim().parse().expect("port number");
        Bed { child, port }
    }
    fn pid(&self) -> u32 {
        self.child.id()
    }
}

impl Drop for Bed {
    fn drop(&mut self) {
        // SAFETY-free: kill(-pgid) through the shell keeps the test code free of unsafe.
        let _ = Command::new("kill")
            .args(["-KILL", &format!("-{}", self.child.id())])
            .status();
        let _ = self.child.wait();
    }
}

fn observe() -> RawSnapshot {
    devports_sys::probe()
        .observe(&Want::all())
        .expect("observe")
}

fn socket(s: &RawSnapshot, port: u16) -> Option<&RawSocket> {
    s.sockets.iter().find(|k| k.local.port() == port)
}

fn proc(s: &RawSnapshot, pid: u32) -> &RawProcess {
    s.processes
        .iter()
        .find(|p| p.pid == pid)
        .expect("process in snapshot")
}

fn settle<T>(mut f: impl FnMut() -> Option<T>) -> Option<T> {
    let end = Instant::now() + Duration::from_secs(3);
    while Instant::now() < end {
        if let Some(v) = f() {
            return Some(v);
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    None
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn probe_finds_testbed_listener() {
    let dir = tempfile::tempdir().expect("tmp");
    let cwd = dir.path().canonicalize().expect("canon");
    let bed = Bed::start(&["--cwd", cwd.to_str().expect("utf8")]);
    let snap = observe();
    let s = socket(&snap, bed.port).expect("socket");
    assert_eq!(s.protocol, Protocol::Tcp);
    assert_eq!(s.local.ip().to_string(), "127.0.0.1");
    assert_eq!(s.holders, vec![bed.pid()]);
    let p = proc(&snap, bed.pid());
    assert!(p.start_raw > 0 && p.started_at.is_some());
    assert!(
        p.exe
            .as_deref()
            .is_some_and(|e| e.ends_with("devports-testbed"))
    );
    let cmd = p.cmdline.as_ref().expect("cmdline");
    assert!(cmd[0].ends_with("devports-testbed"));
    assert_eq!(p.cwd.as_deref(), Some(cwd.as_path()));
    assert!(p.uid.is_some() && p.pgid == Some(bed.pid()));
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn probe_project_from_testbed_cwd() {
    let dir = tempfile::tempdir().expect("tmp");
    let root = dir.path().canonicalize().expect("canon");
    std::fs::write(root.join("package.json"), r#"{"name":"demo-app"}"#).expect("write");
    let sub = root.join("web");
    std::fs::create_dir(&sub).expect("mkdir");
    let bed = Bed::start(&["--cwd", sub.to_str().expect("utf8")]);
    let snap = observe();
    let cwd = proc(&snap, bed.pid()).cwd.clone().expect("cwd");
    let mut cache = devports_core::enrich::project::ProjectCache::default();
    let project = devports_core::enrich::project::detect(&cwd, None, &mut cache).expect("project");
    assert_eq!(project.root, root);
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn prefork_both_holders_reported() {
    let bed = Bed::start(&["--fork-holder"]);
    let snap = observe();
    let s = socket(&snap, bed.port).expect("socket");
    assert_eq!(s.holders.len(), 2, "holders {:?}", s.holders);
    assert!(s.holders.contains(&bed.pid()));
    let other = *s.holders.iter().find(|p| **p != bed.pid()).expect("child");
    assert_eq!(proc(&snap, other).ppid, Some(bed.pid()));
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn probe_survives_vanishing_process() {
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = stop.clone();
    let churn = std::thread::spawn(move || {
        while !flag.load(std::sync::atomic::Ordering::Relaxed) {
            if let Ok(mut c) = Command::new("sleep").arg("5").spawn() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    });
    let mut probe = devports_sys::probe();
    for _ in 0..40 {
        assert!(probe.observe(&Want::all()).is_ok());
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    churn.join().expect("join");
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn connection_count_changes() {
    let bed = Bed::start(&[]);
    let count = || {
        observe()
            .connections
            .iter()
            .filter(|c| c.local_port == bed.port)
            .map(|c| c.established)
            .sum::<u32>()
    };
    assert_eq!(count(), 0);
    let a = TcpStream::connect(("127.0.0.1", bed.port)).expect("connect");
    let b = TcpStream::connect(("127.0.0.1", bed.port)).expect("connect");
    assert_eq!(settle(|| (count() == 2).then_some(())), Some(()));
    drop((a, b));
    assert_eq!(settle(|| (count() == 0).then_some(())), Some(()));
}

fn key(snap: &RawSnapshot, pid: u32) -> ProcKey {
    proc(snap, pid).key()
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn stop_graceful() {
    let bed = Bed::start(&[]);
    let k = key(&observe(), bed.pid());
    let mut act = devports_sys::actuator();
    act.signal(&k, Signal::Term).expect("term");
    assert!(act.wait_exit(&[k], Duration::from_secs(3)).is_empty());
    assert!(settle(|| socket(&observe(), bed.port).is_none().then_some(())).is_some());
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn stop_forced_when_sigterm_ignored() {
    let bed = Bed::start(&["--ignore-term"]);
    let k = key(&observe(), bed.pid());
    let mut act = devports_sys::actuator();
    act.signal(&k, Signal::Term).expect("term");
    assert_eq!(act.wait_exit(&[k], Duration::from_millis(400)), vec![k]);
    act.signal(&k, Signal::Kill).expect("kill");
    assert!(act.wait_exit(&[k], Duration::from_secs(3)).is_empty());
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn chain_stop_leaves_sibling() {
    // wrapper1 > wrapper2 > listener, and a sibling `sleep` next to wrapper1.
    let bed = Bed::start(&["--chain", "2"]);
    let mut sibling = Command::new("sleep").arg("30").spawn().expect("sleep");
    let snap = observe();
    let holder = socket(&snap, bed.port).expect("socket").holders[0];
    let mut chain = vec![holder];
    while let Some(parent) = proc(&snap, *chain.last().expect("non-empty")).ppid {
        if parent == bed.pid() {
            chain.push(parent);
            break;
        }
        chain.push(parent);
    }
    assert_eq!(chain.len(), 3);
    let keys: Vec<ProcKey> = chain.iter().map(|p| key(&snap, *p)).collect();
    let sib = ProcKey {
        pid: sibling.id(),
        start_raw: proc(&snap, sibling.id()).start_raw,
    };
    let mut act = devports_sys::actuator();
    for k in keys.iter().rev() {
        act.signal(k, Signal::Term).expect("term");
    }
    assert!(act.wait_exit(&keys, Duration::from_secs(3)).is_empty());
    assert!(act.wait_exit(&[sib], Duration::from_millis(100)) == vec![sib]);
    sibling.kill().expect("kill sibling");
    let _ = sibling.wait();
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn respawn_reported() {
    let bed = Bed::start(&["--respawn"]);
    let snap = observe();
    let first = socket(&snap, bed.port).expect("socket").holders[0];
    let mut act = devports_sys::actuator();
    act.signal(&key(&snap, first), Signal::Kill).expect("kill");
    let back = settle(|| {
        let s = observe();
        socket(&s, bed.port)
            .and_then(|k| k.holders.first().copied())
            .filter(|p| *p != first)
            .map(|p| (p, proc(&s, p).ppid))
    })
    .expect("listener returns on the same port");
    assert_eq!(back.1, Some(bed.pid()));
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn actuator_refuses_pid1_self_and_parent() {
    let mut act = devports_sys::actuator();
    let snap = observe();
    let me = std::process::id();
    let parent = std::os::unix::process::parent_id();
    for pid in [0, 1, me, parent] {
        let k = ProcKey {
            pid,
            start_raw: snap
                .processes
                .iter()
                .find(|p| p.pid == pid)
                .map_or(1, |p| p.start_raw),
        };
        for sig in [Signal::Term, Signal::Kill] {
            assert!(
                matches!(act.signal(&k, sig), Err(ActionError::Refused(_))),
                "pid {pid} must be refused"
            );
        }
    }
    let leader = ProcKey {
        pid: me,
        start_raw: 1,
    };
    assert!(matches!(
        act.signal_group(me, &leader, Signal::Term),
        Err(ActionError::Refused(_))
    ));
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn actuator_refuses_start_time_mismatch() {
    let bed = Bed::start(&[]);
    let mut k = key(&observe(), bed.pid());
    k.start_raw += 1;
    let mut act = devports_sys::actuator();
    assert_eq!(
        act.signal(&k, Signal::Kill),
        Err(ActionError::IdentityChanged)
    );
    assert!(socket(&observe(), bed.port).is_some(), "still alive");
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn stop_group_signals_only_its_members() {
    // The bed leads its own group and a forked child shares it; `sleep` leads another group.
    let bed = Bed::start(&["--fork-holder"]);
    let mut foreign = Command::new("sleep")
        .arg("30")
        .process_group(0)
        .spawn()
        .expect("sleep");
    let snap = observe();
    let members = socket(&snap, bed.port).expect("socket").holders.clone();
    assert_eq!(members.len(), 2);
    let keys: Vec<ProcKey> = members.iter().map(|p| key(&snap, *p)).collect();
    let foreign_key = key(&snap, foreign.id());
    let mut act = devports_sys::actuator();
    act.signal_group(bed.pid(), &key(&snap, bed.pid()), Signal::Term)
        .expect("group term");
    assert!(act.wait_exit(&keys, Duration::from_secs(3)).is_empty());
    assert_eq!(
        act.wait_exit(&[foreign_key], Duration::from_millis(100)),
        vec![foreign_key]
    );
    foreign.kill().expect("kill");
    let _ = foreign.wait();
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn stop_group_refuses_ancestor_group() {
    let snap = observe();
    let mut act = devports_sys::actuator();
    // Parent, grandparent and every further ancestor that exists (pid 1 ends the walk and is
    // refused anyway): neither the pid nor its group may be signalled.
    let mut pid = std::process::id();
    let mut checked = 0;
    while let Some(p) = snap.processes.iter().find(|p| p.pid == pid) {
        let leader = p.key();
        let pgid = p.pgid.expect("pgid");
        assert!(
            matches!(
                act.signal_group(pgid, &leader, Signal::Term),
                Err(ActionError::Refused(_))
            ),
            "group {pgid} of pid {pid} must be refused"
        );
        if pid != std::process::id() {
            assert!(
                matches!(
                    act.signal(&leader, Signal::Term),
                    Err(ActionError::Refused(_))
                ),
                "ancestor {pid} must be refused"
            );
            checked += 1;
        }
        match p.ppid {
            Some(pp) if pp > 1 => pid = pp,
            _ => break,
        }
    }
    assert!(
        checked >= 1,
        "expected at least the parent to be checked, got {checked}"
    );
}

#[test]
fn host_info_is_filled() {
    let h = devports_sys::host_info();
    assert!(!h.hostname.is_empty());
    assert_eq!(h.os, std::env::consts::OS);
    let _ = Path::new("/");
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn probe_time_is_reasonable() {
    let mut probe = devports_sys::probe();
    let _ = probe.observe(&Want::all());
    let t = Instant::now();
    for _ in 0..20 {
        probe.observe(&Want::all()).expect("observe");
    }
    let avg = t.elapsed() / 20;
    eprintln!("probe observe average: {avg:?}");
    assert!(avg < Duration::from_millis(500));
}
