mod common;
use std::time::{Duration, UNIX_EPOCH};

use common::*;
use devports_core::ledger::Ledger;
use devports_core::model::Snapshot;
use devports_core::rules::Rules;
use tempfile::TempDir;

fn snap(last_active_secs: u64) -> Snapshot {
    let r = raw(
        vec![socket("127.0.0.1:3000", &[10], 1000)],
        vec![process(10, 1, "node")],
    );
    let mut s = run(&r, &Rules::builtin());
    let a = &mut s.listeners[0].activity;
    a.observed_since = Some(UNIX_EPOCH + Duration::from_secs(100));
    a.last_active_at = Some(UNIX_EPOCH + Duration::from_secs(last_active_secs));
    a.samples = 3;
    s
}

#[test]
fn ledger_atomic_write_and_merge_takes_latest_activity() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("ledger.json");
    let mut a = Ledger::open(&path).unwrap();
    let mut b = Ledger::open(&path).unwrap();

    a.record(&snap(900)).unwrap();
    // B saw older activity; the merge keeps the later one from A.
    b.record(&snap(500)).unwrap();
    let id = &snap(0).listeners[0].id;
    let t = |l: &Ledger| l.get(id).unwrap().last_active_at;
    assert_eq!(t(&b), Some(UNIX_EPOCH + Duration::from_secs(900)));
    let fresh = Ledger::open(&path).unwrap();
    assert_eq!(t(&fresh), Some(UNIX_EPOCH + Duration::from_secs(900)));
    assert_eq!(
        fresh.get(id).unwrap().first_seen,
        UNIX_EPOCH + Duration::from_secs(100)
    );

    let names: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(names.iter().all(|n| !n.contains("tmp")), "{names:?}");
    // Env marker values never reach the file.
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("marker_values"));
}

#[test]
fn ledger_prunes_dead_listeners() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("ledger.json");
    let mut l = Ledger::open(&path).unwrap();
    let first = snap(900);
    let id = first.listeners[0].id.clone();
    l.record(&first).unwrap();
    assert!(l.get(&id).is_some());

    // Process alive but no longer listening: kept for now.
    let mut quiet = first.clone();
    quiet.listeners.clear();
    l.record(&quiet).unwrap();
    assert!(l.get(&id).is_some());

    // Process gone: pruned, on disk too.
    let mut dead = quiet.clone();
    dead.processes.clear();
    l.record(&dead).unwrap();
    assert!(l.get(&id).is_none());
    assert!(Ledger::open(&path).unwrap().get(&id).is_none());
}

#[test]
fn corrupt_ledger_starts_empty() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("ledger.json");
    std::fs::write(&path, "{ not json").unwrap();
    let mut l = Ledger::open(&path).unwrap();
    l.record(&snap(900)).unwrap();
    assert!(
        Ledger::open(&path)
            .unwrap()
            .get(&snap(0).listeners[0].id)
            .is_some()
    );
}

#[cfg(unix)]
#[test]
fn unchanged_record_does_not_rewrite() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new().unwrap();
    let sub = dir.path().join("state");
    let path = sub.join("ledger.json");
    let mut l = Ledger::open(&path).unwrap();
    l.record(&snap(900)).unwrap();
    // A read-only directory makes any rewrite fail; an unchanged record must not try.
    std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o555)).unwrap();
    // root (a container or WSL CI job) ignores the mode, so nothing here would fail to write.
    if std::fs::File::create(sub.join("probe")).is_ok() {
        eprintln!("skipped: this user can write into a read-only directory (running as root)");
        return;
    }
    let same = l.record(&snap(900));
    let changed = l.record(&snap(950));
    std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o755)).unwrap();
    same.unwrap();
    assert!(changed.is_err(), "a real change still writes");
}
