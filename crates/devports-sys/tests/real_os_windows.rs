//! Real-OS tests for Windows (spec 10.6): probe and stop of a `devports-testbed` child this
//! test starts. Run with `cargo test -p devports-sys --features real-os`.
#![cfg(windows)]

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

use devports_core::error::ActionError;
use devports_core::model::{ProcKey, Protocol};
use devports_core::probe::{Signal, Want};
use devports_core::raw::RawSnapshot;

/// Builds the testbed and asks cargo where it put it: the test binary's own directory is not
/// the target directory under cargo's per-package build-dir layout.
fn testbed_path() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        // The testbed must come from the same profile as this test binary.
        let mut build = Command::new(cargo);
        build.args([
            "build",
            "-q",
            "-p",
            "devports-testbed",
            "--message-format=json",
        ]);
        if !cfg!(debug_assertions) {
            build.arg("--release");
        }
        let out = build
            .stderr(Stdio::inherit())
            .output()
            .expect("cargo build");
        assert!(out.status.success());
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| {
                l.contains("\"compiler-artifact\"") && l.contains("\"name\":\"devports-testbed\"")
            })
            .find_map(|l| {
                let rest = l.split("\"executable\":\"").nth(1)?;
                // JSON escapes: only backslashes (Windows paths) matter here.
                Some(PathBuf::from(rest.split('"').next()?.replace("\\\\", "\\")))
            })
            .expect("cargo reports the testbed executable")
    })
    .clone()
}

/// A testbed child, killed on drop.
struct Bed {
    child: Child,
    port: u16,
}

impl Bed {
    fn start() -> Bed {
        let mut child = Command::new(testbed_path())
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn testbed");
        let out = child.stdout.take().expect("stdout");
        let mut line = String::new();
        BufReader::new(out).read_line(&mut line).expect("port line");
        let port = line.trim().parse().expect("port number");
        Bed { child, port }
    }
}

impl Drop for Bed {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn serial() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn observe() -> RawSnapshot {
    devports_sys::probe()
        .observe(&Want::all())
        .expect("observe")
}

fn key(snap: &RawSnapshot, pid: u32) -> ProcKey {
    snap.processes
        .iter()
        .find(|p| p.pid == pid)
        .expect("process in snapshot")
        .key()
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn probe_finds_testbed_listener_windows() {
    let _g = serial();
    let bed = Bed::start();
    let snap = observe();
    let s = snap
        .sockets
        .iter()
        .find(|s| s.local.port() == bed.port)
        .expect("socket");
    assert_eq!(s.protocol, Protocol::Tcp);
    assert_eq!(s.holders, vec![bed.child.id()]);
    let p = snap
        .processes
        .iter()
        .find(|p| p.pid == bed.child.id())
        .expect("process");
    assert!(p.start_raw > 0 && p.started_at.is_some());
    assert!(
        p.exe
            .as_deref()
            .is_some_and(|e| e.ends_with("devports-testbed.exe"))
    );
    assert!(p.user.is_some(), "the SID of a process of this user");
    assert_eq!(p.user, snap.host.user);
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn stop_forced_windows() {
    let _g = serial();
    let bed = Bed::start();
    let k = key(&observe(), bed.child.id());
    let mut act = devports_sys::actuator();
    act.signal(&k, Signal::Kill).expect("terminate");
    assert!(act.wait_exit(&[k], Duration::from_secs(5)).is_empty());
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn stop_refuses_start_time_mismatch_windows() {
    let _g = serial();
    let bed = Bed::start();
    let mut k = key(&observe(), bed.child.id());
    k.start_raw += 1;
    let mut act = devports_sys::actuator();
    assert_eq!(
        act.signal(&k, Signal::Kill),
        Err(ActionError::IdentityChanged)
    );
    let again = observe();
    assert!(again.sockets.iter().any(|s| s.local.port() == bed.port));
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn stop_refuses_system_and_self_windows() {
    let _g = serial();
    let snap = observe();
    let me = std::process::id();
    let mut act = devports_sys::actuator();
    for pid in [0, 4, me] {
        let k = ProcKey {
            pid,
            start_raw: snap
                .processes
                .iter()
                .find(|p| p.pid == pid)
                .map_or(1, |p| p.start_raw),
        };
        assert!(
            matches!(act.signal(&k, Signal::Kill), Err(ActionError::Refused(_))),
            "pid {pid} must be refused"
        );
    }
}
