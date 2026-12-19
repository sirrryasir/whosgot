//! Real-OS tests (spec 10.6). They spawn `devports-testbed` and touch the live process table.
//! Run with `cargo test -p devports-sys --features real-os`.
#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use devports_core::error::ActionError;
use devports_core::model::{ProcKey, Protocol};
use devports_core::probe::{Probe, Signal, Want};
use devports_core::raw::{RawProcess, RawSnapshot, RawSocket};
use std::os::unix::process::CommandExt;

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
        // killpg directly: procps-ng 4.0.4 `kill -KILL -<pgid>` (Ubuntu 24.04) sends the
        // signal to -1, every process of the user, which took down the CI runner.
        if let Some(g) = i32::try_from(self.child.id())
            .ok()
            .and_then(rustix::process::Pid::from_raw)
        {
            let _ = rustix::process::kill_process_group(g, rustix::process::Signal::KILL);
        }
        let _ = self.child.wait();
    }
}

/// The tests share one process table and time the probe: one at a time.
fn serial() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

thread_local! {
    /// The Linux tests run once with netlink and once with the `/proc/net` reader.
    static PROCNET: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn new_probe() -> Box<dyn Probe> {
    #[cfg(target_os = "linux")]
    if PROCNET.get() {
        return devports_sys::probe_procnet();
    }
    devports_sys::probe()
}

fn observe() -> RawSnapshot {
    new_probe().observe(&Want::all()).expect("observe")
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
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        if let Some(v) = f() {
            return Some(v);
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    None
}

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

fn prefork_both_holders_reported() {
    let bed = Bed::start(&["--fork-holder"]);
    let snap = observe();
    let s = socket(&snap, bed.port).expect("socket");
    assert_eq!(s.holders.len(), 2, "holders {:?}", s.holders);
    assert!(s.holders.contains(&bed.pid()));
    let other = *s.holders.iter().find(|p| **p != bed.pid()).expect("child");
    assert_eq!(proc(&snap, other).ppid, Some(bed.pid()));
}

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
    let mut probe = new_probe();
    for _ in 0..40 {
        assert!(probe.observe(&Want::all()).is_ok());
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    churn.join().expect("join");
}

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

fn stop_graceful() {
    let bed = Bed::start(&[]);
    let k = key(&observe(), bed.pid());
    let mut act = devports_sys::actuator();
    act.signal(&k, Signal::Term).expect("term");
    assert!(act.wait_exit(&[k], Duration::from_secs(3)).is_empty());
    assert!(settle(|| socket(&observe(), bed.port).is_none().then_some(())).is_some());
}

fn stop_forced_when_sigterm_ignored() {
    let bed = Bed::start(&["--ignore-term"]);
    let k = key(&observe(), bed.pid());
    let mut act = devports_sys::actuator();
    act.signal(&k, Signal::Term).expect("term");
    assert_eq!(act.wait_exit(&[k], Duration::from_millis(400)), vec![k]);
    act.signal(&k, Signal::Kill).expect("kill");
    assert!(act.wait_exit(&[k], Duration::from_secs(3)).is_empty());
}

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
            // The socket scan and the process list are separate reads: a child respawned
            // between them is a holder not yet in the list, so look again.
            .and_then(|p| Some((p, s.processes.iter().find(|q| q.pid == p)?.ppid)))
    })
    .expect("listener returns on the same port");
    assert_eq!(back.1, Some(bed.pid()));
}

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

fn stop_group_refuses_ancestor_group() {
    let snap = observe();
    let mut act = devports_sys::actuator();
    // Parent, grandparent and every further ancestor that exists (pid 1 ends the walk and is
    // refused anyway): neither the pid nor its group may be signalled.
    let mut pid = std::process::id();
    let mut checked = 0;
    while let Some(p) = snap.processes.iter().find(|p| p.pid == pid) {
        let leader = p.key();
        // A group outside this pid namespace (the WSL2 init chain, a container's caller) is
        // reported as `None`: there is no group here to signal, so only the pid refusal below
        // applies to it. The kernel itself must say so (group 0), not just the probe.
        if let Some(pgid) = p.pgid {
            assert!(
                matches!(
                    act.signal_group(pgid, &leader, Signal::Term),
                    Err(ActionError::Refused(_))
                ),
                "group {pgid} of pid {pid} must be refused"
            );
        } else if cfg!(target_os = "linux") {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).expect("stat");
            let (_, after_name) = stat.rsplit_once(')').expect("stat has a name");
            assert_eq!(
                after_name.split_whitespace().nth(2),
                Some("0"),
                "the probe missed the group of pid {pid}"
            );
        }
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
    // Under a container init or a reaping supervisor the parent is pid 1, which the walk
    // leaves to `actuator_refuses_pid1_self_and_parent`; nothing above is left to check.
    if std::os::unix::process::parent_id() <= 1 {
        eprintln!("parent is pid 1: only the test's own group was checked");
        return;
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
    let _g = serial();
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

/// Spec 3.3 budget for the native Linux probe: sockets and connections, median of 20 runs.
/// The `listeners` build and `/proc/net` fallback are slower by design, so they are skipped.
#[test]
#[cfg(all(target_os = "linux", not(debug_assertions), not(feature = "listeners")))]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn linux_probe_under_10ms_median() {
    let _g = serial();
    if std::env::var_os("DEVPORTS_FORCE_PROCNET").is_some() {
        return;
    }
    let want = Want {
        sockets: true,
        connections: true,
        ..Want::default()
    };
    let mut probe = devports_sys::probe();
    probe.observe(&want).expect("warm up");
    // Median of 20 runs; the best of three rounds, so a busy host does not fail the budget.
    let mut best = Duration::MAX;
    for _ in 0..3 {
        let mut runs: Vec<Duration> = (0..20)
            .map(|_| {
                let t = Instant::now();
                probe.observe(&want).expect("observe");
                t.elapsed()
            })
            .collect();
        runs.sort();
        eprintln!("socket probe median {:?}, max {:?}", runs[10], runs[19]);
        best = best.min(runs[10]);
    }
    assert!(best < Duration::from_millis(10), "median {best:?}");
}

#[test]
#[cfg(target_os = "linux")]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn probe_details_only_for_holders_their_ancestors_groups_and_descendants() {
    let _g = serial();
    let bed = Bed::start(&[]);
    let snap = observe();
    let holders: std::collections::HashSet<u32> = snap
        .sockets
        .iter()
        .flat_map(|s| s.holders.iter().copied())
        .collect();
    assert!(holders.contains(&bed.pid()));
    let mut keep = holders.clone();
    let ppid: std::collections::HashMap<u32, u32> = snap
        .processes
        .iter()
        .map(|p| (p.pid, p.ppid.unwrap_or(0)))
        .collect();
    for h in &holders {
        let mut cur = *h;
        while let Some(pp) = ppid.get(&cur).copied().filter(|pp| *pp != 0 && *pp != cur) {
            keep.insert(pp);
            cur = pp;
        }
    }
    // The stop plan's group and chain rules need the holders' groups and descendants too.
    let groups: std::collections::HashSet<u32> = snap
        .processes
        .iter()
        .filter(|p| holders.contains(&p.pid))
        .filter_map(|p| p.pgid)
        .filter(|g| *g > 1)
        .collect();
    let roots: Vec<u32> = holders.iter().copied().filter(|h| *h > 2).collect();
    let mut stack = roots;
    let mut below = std::collections::HashSet::new();
    while let Some(pid) = stack.pop() {
        for p in snap.processes.iter().filter(|p| p.ppid == Some(pid)) {
            if below.insert(p.pid) {
                stack.push(p.pid);
            }
        }
    }
    keep.extend(below);
    for p in &snap.processes {
        if p.pgid.is_some_and(|g| groups.contains(&g)) {
            keep.insert(p.pid);
        }
    }
    let stray: Vec<u32> = snap
        .processes
        .iter()
        .filter(|p| p.cmdline.is_some() && !keep.contains(&p.pid))
        .map(|p| p.pid)
        .collect();
    assert!(stray.is_empty(), "details read for {stray:?}");
}

/// macOS: the start stamp is libproc's microseconds, and a stop by that stamp works.
#[test]
#[cfg(target_os = "macos")]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn macos_probe_and_stop_by_microsecond_stamp() {
    let _g = serial();
    let bed = Bed::start(&[]);
    let snap = observe();
    let k = key(&snap, bed.pid());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_micros() as u64;
    assert!(
        k.start_raw <= now && now - k.start_raw < 120_000_000,
        "start {} now {now}",
        k.start_raw
    );
    let mut act = devports_sys::actuator();
    act.signal(&k, Signal::Term).expect("term");
    assert!(act.wait_exit(&[k], Duration::from_secs(3)).is_empty());
}

// Each scenario above runs with the OS's default socket reader (`_default_reader`: netlink
// on Linux, the `listeners` crate and libproc on macOS) and, on Linux only, with /proc/net
// (`_procnet`).

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn probe_finds_testbed_listener_default_reader() {
    let _g = serial();
    probe_finds_testbed_listener();
}

#[test]
#[cfg(target_os = "linux")]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn probe_finds_testbed_listener_procnet() {
    let _g = serial();
    PROCNET.set(true);
    probe_finds_testbed_listener();
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn probe_project_from_testbed_cwd_default_reader() {
    let _g = serial();
    probe_project_from_testbed_cwd();
}

#[test]
#[cfg(target_os = "linux")]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn probe_project_from_testbed_cwd_procnet() {
    let _g = serial();
    PROCNET.set(true);
    probe_project_from_testbed_cwd();
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn prefork_both_holders_reported_default_reader() {
    let _g = serial();
    prefork_both_holders_reported();
}

#[test]
#[cfg(target_os = "linux")]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn prefork_both_holders_reported_procnet() {
    let _g = serial();
    PROCNET.set(true);
    prefork_both_holders_reported();
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn probe_survives_vanishing_process_default_reader() {
    let _g = serial();
    probe_survives_vanishing_process();
}

#[test]
#[cfg(target_os = "linux")]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn probe_survives_vanishing_process_procnet() {
    let _g = serial();
    PROCNET.set(true);
    probe_survives_vanishing_process();
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn connection_count_changes_default_reader() {
    let _g = serial();
    connection_count_changes();
}

#[test]
#[cfg(target_os = "linux")]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn connection_count_changes_procnet() {
    let _g = serial();
    PROCNET.set(true);
    connection_count_changes();
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn stop_graceful_default_reader() {
    let _g = serial();
    stop_graceful();
}

#[test]
#[cfg(target_os = "linux")]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn stop_graceful_procnet() {
    let _g = serial();
    PROCNET.set(true);
    stop_graceful();
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn stop_forced_when_sigterm_ignored_default_reader() {
    let _g = serial();
    stop_forced_when_sigterm_ignored();
}

#[test]
#[cfg(target_os = "linux")]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn stop_forced_when_sigterm_ignored_procnet() {
    let _g = serial();
    PROCNET.set(true);
    stop_forced_when_sigterm_ignored();
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn chain_stop_leaves_sibling_default_reader() {
    let _g = serial();
    chain_stop_leaves_sibling();
}

#[test]
#[cfg(target_os = "linux")]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn chain_stop_leaves_sibling_procnet() {
    let _g = serial();
    PROCNET.set(true);
    chain_stop_leaves_sibling();
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn respawn_reported_default_reader() {
    let _g = serial();
    respawn_reported();
}

#[test]
#[cfg(target_os = "linux")]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn respawn_reported_procnet() {
    let _g = serial();
    PROCNET.set(true);
    respawn_reported();
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn actuator_refuses_pid1_self_and_parent_default_reader() {
    let _g = serial();
    actuator_refuses_pid1_self_and_parent();
}

#[test]
#[cfg(target_os = "linux")]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn actuator_refuses_pid1_self_and_parent_procnet() {
    let _g = serial();
    PROCNET.set(true);
    actuator_refuses_pid1_self_and_parent();
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn actuator_refuses_start_time_mismatch_default_reader() {
    let _g = serial();
    actuator_refuses_start_time_mismatch();
}

#[test]
#[cfg(target_os = "linux")]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn actuator_refuses_start_time_mismatch_procnet() {
    let _g = serial();
    PROCNET.set(true);
    actuator_refuses_start_time_mismatch();
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn stop_group_signals_only_its_members_default_reader() {
    let _g = serial();
    stop_group_signals_only_its_members();
}

#[test]
#[cfg(target_os = "linux")]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn stop_group_signals_only_its_members_procnet() {
    let _g = serial();
    PROCNET.set(true);
    stop_group_signals_only_its_members();
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn stop_group_refuses_ancestor_group_default_reader() {
    let _g = serial();
    stop_group_refuses_ancestor_group();
}

#[test]
#[cfg(target_os = "linux")]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn stop_group_refuses_ancestor_group_procnet() {
    let _g = serial();
    PROCNET.set(true);
    stop_group_refuses_ancestor_group();
}

/// In a private network namespace every socket is this user's and the holder walk stops as
/// soon as each has one holder: the prefork master must still be reported. Skipped only
/// where `unshare` is refused; a namespace that starts but cannot be set up is a failure.
#[test]
#[cfg(target_os = "linux")]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn prefork_holders_complete_in_a_private_netns() {
    let allowed = Command::new("unshare")
        .args(["-rn", "true"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !allowed {
        eprintln!("skipped: user and network namespaces are not allowed here");
        return;
    }
    let exe = std::env::current_exe().expect("exe");
    let script = format!(
        "ip link set lo up && exec '{}' prefork_both_holders_reported_default_reader --exact",
        exe.display()
    );
    let out = Command::new("unshare")
        .args(["-rn", "sh", "-c", &script])
        .output()
        .expect("unshare ran once already");
    let text = String::from_utf8_lossy(&out.stdout);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}\n{err}");
    assert!(text.contains("running 1 test"), "{text}\n{err}");
}

/// The real probe without cgroups. GitHub's Linux runners run each job inside a system
/// service (hosted-compute-agent.service), so everything a test starts is refused as
/// service-managed (spec 9.6 rule 2) before the rule under test is reached.
struct OutsideServices(Box<dyn Probe>);

impl Probe for OutsideServices {
    fn observe(&mut self, want: &Want) -> Result<RawSnapshot, devports_core::error::ProbeError> {
        let mut snap = self.0.observe(want)?;
        for p in &mut snap.processes {
            p.cgroup = None;
        }
        Ok(snap)
    }
}

/// Spec 9.6 rule 3 through the real probe: a job whose listener has a child that holds no
/// socket stops as one process group, child included.
fn stop_plan_takes_group_with_non_holder_child() {
    use devports_core::config::Config;
    use devports_core::engine::{Caller, CallerKind, Depth, Engine};
    use devports_core::probe::SystemClock;
    use devports_core::stop::{StopOptions, UnitKind};

    // sh starts `sleep` in the background, then becomes the listener: the holder's child
    // holds no socket. process_group(0) makes it a job of its own, like an interactive shell.
    let mut child = Command::new("sh")
        .args([
            "-c",
            "sleep 300 & exec \"$0\"",
            &testbed_path().to_string_lossy(),
        ])
        .stdout(Stdio::piped())
        .process_group(0)
        .spawn()
        .expect("spawn sh");
    let out = child.stdout.take().expect("stdout");
    let mut line = String::new();
    BufReader::new(out).read_line(&mut line).expect("port line");
    let bed = Bed {
        port: line.trim().parse().expect("port number"),
        child,
    };
    let sleeper = settle(|| {
        observe()
            .processes
            .iter()
            .find(|p| p.ppid == Some(bed.pid()) && p.name == "sleep")
            .map(|p| p.pid)
    })
    .expect("sleep child");

    let dir = tempfile::TempDir::new().expect("tempdir");
    let mut cfg = Config::default();
    cfg.containers.enabled = false;
    let mut engine = Engine::new(
        Box::new(OutsideServices(new_probe())),
        Box::new(devports_core::testing::FakeActuator::default()),
        cfg,
        std::sync::Arc::new(SystemClock),
    )
    .with_paths(dir.path().to_path_buf());
    let (snap, _) = engine.refresh(Depth::Fast).expect("refresh");
    let l = snap
        .listeners
        .iter()
        .find(|l| l.port == bed.port)
        .expect("listener");
    let caller = Caller {
        kind: CallerKind::Cli,
        elevated: false,
        force: false,
    };
    let plan = engine.plan_stop(
        &snap,
        std::slice::from_ref(&l.id),
        &StopOptions::default(),
        &caller,
    );
    assert_eq!(plan.units.len(), 1);
    let u = &plan.units[0];
    assert_eq!(u.refusal, None, "{u:?}");
    assert_eq!(u.kind, UnitKind::ProcessGroup, "{u:?}");
    assert_eq!(u.pgid, Some(bed.pid()));
    let mut pids: Vec<u32> = u.processes.iter().map(|k| k.pid).collect();
    pids.sort();
    let mut want = vec![bed.pid(), sleeper];
    want.sort();
    assert_eq!(pids, want);
}

#[test]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn stop_plan_takes_group_with_non_holder_child_default_reader() {
    let _g = serial();
    stop_plan_takes_group_with_non_holder_child();
}

#[test]
#[cfg(target_os = "linux")]
#[cfg_attr(not(feature = "real-os"), ignore)]
fn stop_plan_takes_group_with_non_holder_child_procnet() {
    let _g = serial();
    PROCNET.set(true);
    stop_plan_takes_group_with_non_holder_child();
}
