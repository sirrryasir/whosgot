mod common;
use std::time::{Duration, UNIX_EPOCH};

use common::*;
use devports_core::engine::Depth;
use devports_core::model::{Listener, StaleReason, Verdict};
use devports_core::probe::Clock;
use devports_core::raw::{RawConnCount, RawSnapshot};
use devports_core::testing::FakeClock;
use tempfile::TempDir;

const MIN: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(3600);

fn clock() -> FakeClock {
    FakeClock::new(UNIX_EPOCH + Duration::from_secs(10 * 24 * 3600))
}

fn node() -> RawSnapshot {
    raw(
        vec![socket("127.0.0.1:3000", &[10], 1000)],
        vec![process(10, 2, "node"), process(2, 1, "zsh")],
    )
}

/// Refresh once now and once after `after`; return the listener on 3000 from the second.
fn after(r: RawSnapshot, after: Duration) -> Listener {
    let dir = TempDir::new().unwrap();
    let c = clock();
    let mut e = engine(vec![r], &c, dir.path());
    e.refresh(Depth::Fast).unwrap();
    c.advance(after);
    let (s, _) = e.refresh(Depth::Fast).unwrap();
    s.listeners.iter().find(|l| l.port == 3000).unwrap().clone()
}

#[test]
fn active_with_connections() {
    let mut r = node();
    r.connections = vec![RawConnCount {
        protocol: devports_core::model::Protocol::Tcp,
        local_port: 3000,
        holder: Some(devports_core::model::ProcKey {
            pid: 10,
            start_raw: 10,
        }),
        established: 2,
        last_data_age: None,
    }];
    let l = after(r, 9 * HOUR);
    assert_eq!(l.activity.connections, Some(2));
    assert_eq!(l.staleness.verdict, Verdict::Active);
}

#[test]
fn idle_after_30_min() {
    let l = after(node(), 31 * MIN);
    assert_eq!(l.staleness.verdict, Verdict::Idle);
    assert_eq!(l.staleness.idle_for, Some(31 * MIN));
    assert!(
        l.staleness
            .reasons
            .contains(&StaleReason::NoConnectionsFor(31 * MIN))
    );
}

#[test]
fn stale_after_8h() {
    let l = after(node(), 9 * HOUR);
    assert_eq!(l.staleness.verdict, Verdict::Stale);
}

#[test]
fn orphaned_and_idle_is_stale() {
    let mut p = process(10, 1, "node");
    p.env_markers = vec![("CLAUDECODE".into(), None)];
    let r = raw(vec![socket("127.0.0.1:3000", &[10], 1000)], vec![p]);
    let l = after(r, 31 * MIN);
    assert!(l.origin.orphaned);
    assert_eq!(l.staleness.verdict, Verdict::Stale);
    assert!(l.staleness.reasons.contains(&StaleReason::Orphaned));
}

#[test]
fn cwd_deleted_is_stale_with_reason() {
    let mut r = node();
    r.processes[0].cwd = Some("/tmp/gone".into());
    r.processes[0].cwd_deleted = true;
    let dir = TempDir::new().unwrap();
    let c = clock();
    let mut e = engine(vec![r], &c, dir.path());
    let (s, _) = e.refresh(Depth::Fast).unwrap();
    let st = &s.listeners[0].staleness;
    assert_eq!(st.verdict, Verdict::Stale, "no history needed");
    assert!(st.reasons.contains(&StaleReason::CwdDeleted));
}

#[test]
fn database_never_stale() {
    let r = raw(
        vec![socket("127.0.0.1:3000", &[10], 1000)],
        vec![process(10, 1, "postgres")],
    );
    let l = after(r, 9 * HOUR);
    assert_eq!(l.framework.as_ref().unwrap().id, "postgres");
    assert_eq!(l.staleness.verdict, Verdict::Idle);
}

#[test]
fn unknown_when_observed_less_than_idle_after() {
    let l = after(node(), 10 * MIN);
    assert_eq!(l.staleness.verdict, Verdict::Unknown);
}

#[test]
fn idle_for_measured_from_observed_since() {
    // The process started ten days before the first sample; only two hours were observed.
    let l = after(node(), 2 * HOUR);
    assert_eq!(l.staleness.idle_for, Some(2 * HOUR));
    assert_eq!(l.activity.observed_since, Some(clock().now()));
    assert_eq!(l.activity.samples, 2);
}

fn published(restart: Option<&str>) -> RawSnapshot {
    let mut r = raw(vec![], vec![]);
    let mut c = container(
        "5e6f7a8b9c0d5e6f7a8b9c0d",
        "web",
        "nginx:1",
        "0.0.0.0",
        3000,
    );
    c.restart_policy = restart.map(str::to_string);
    r.containers = Some(vec![c]);
    r
}

#[test]
fn container_with_restart_policy_never_stale() {
    assert_eq!(
        after(published(Some("unless-stopped")), 9 * HOUR)
            .staleness
            .verdict,
        Verdict::Idle
    );
    assert_eq!(
        after(published(Some("no")), 9 * HOUR).staleness.verdict,
        Verdict::Stale
    );
    assert_eq!(
        after(published(None), 9 * HOUR).staleness.verdict,
        Verdict::Stale
    );
}

#[test]
fn removed_worktree_is_stale_with_reason() {
    let tmp = TempDir::new().unwrap();
    let main = tmp.path().join("main");
    let reg = main.join(".git/worktrees/feat");
    std::fs::create_dir_all(&reg).unwrap();
    std::fs::write(reg.join("HEAD"), "ref: refs/heads/feat\n").unwrap();
    let wt = tmp.path().join("feat");
    std::fs::create_dir_all(&wt).unwrap();
    std::fs::write(wt.join(".git"), "gitdir: ../main/.git/worktrees/feat\n").unwrap();
    std::fs::write(wt.join("package.json"), r#"{"name":"feat"}"#).unwrap();

    let mut r = node();
    r.processes[0].cwd = Some(wt.clone());
    let dir = TempDir::new().unwrap();
    let c = clock();
    let mut e = engine(vec![r], &c, dir.path());
    let (s, _) = e.refresh(Depth::Fast).unwrap();
    let st = &s.listeners[0].staleness;
    assert!(!st.reasons.contains(&StaleReason::WorktreeGone));
    assert_ne!(st.verdict, Verdict::Stale);

    // `git worktree remove --force` without deleting the directory, or `git worktree prune`.
    std::fs::remove_dir_all(&reg).unwrap();
    c.advance(Duration::from_secs(2));
    let (s, _) = e.refresh(Depth::Fast).unwrap();
    let st = &s.listeners[0].staleness;
    assert!(st.reasons.contains(&StaleReason::WorktreeGone), "{st:?}");
    assert_eq!(st.verdict, Verdict::Stale);
}
