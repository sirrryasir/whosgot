mod common;
use common::*;
use devports_core::model::{Field, Protocol};
use devports_core::raw::SocketState;
use devports_core::rules::Rules;

#[test]
fn merge_dual_stack_same_owner_is_one_listener() {
    let r = raw(
        vec![
            socket("127.0.0.1:3212", &[10], 1000),
            socket("[::1]:3212", &[10], 1000),
        ],
        vec![process(10, 1, "node")],
    );
    let s = run(&r, &Rules::builtin());
    assert_eq!(s.listeners.len(), 1);
    assert_eq!(s.listeners[0].binds.len(), 2);
    assert_eq!(s.listeners[0].id.0, "tcp:3212:10:10");
}

#[test]
fn prefork_primary_is_ancestor() {
    // The child has the lower pid and start stamp, so "oldest" would pick it.
    let mut parent = process(50, 1, "gunicorn");
    parent.started_at = Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(900));
    let mut child = process(20, 50, "gunicorn");
    child.started_at = Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(100));
    let r = raw(
        vec![socket("0.0.0.0:8000", &[20, 50], 1000)],
        vec![child, parent],
    );
    let l = &run(&r, &Rules::builtin()).listeners[0];
    assert_eq!(l.process.map(|k| k.pid), Some(50));
    assert_eq!(l.holders.len(), 2);
}

#[test]
fn owner_unknown_socket_becomes_restricted_row() {
    let r = raw(vec![socket("0.0.0.0:3000", &[], 0)], vec![]);
    let l = &run(&r, &Rules::builtin()).listeners[0];
    assert!(l.process.is_none());
    assert_eq!(l.owner_uid.as_ref().map(|u| u.0.as_str()), Some("0"));
    assert!(l.restricted.is_restricted);
    assert!(l.restricted.missing.contains(&Field::Holders));
    assert_eq!(l.id.0, "tcp:3000:u:0");
}

#[test]
fn udp_bound_counts_as_listener() {
    let mut s = socket("0.0.0.0:5353", &[10], 1000);
    s.protocol = Protocol::Udp;
    s.state = SocketState::Bound;
    let r = raw(vec![s], vec![process(10, 1, "avahi")]);
    let snap = run(&r, &Rules::builtin());
    assert_eq!(snap.listeners.len(), 1);
    assert_eq!(snap.listeners[0].protocol, Protocol::Udp);
}

#[test]
fn different_owners_on_one_port_stay_separate() {
    let r = raw(
        vec![
            socket("127.0.0.1:3000", &[10], 1000),
            socket("[::]:3000", &[11], 1000),
        ],
        vec![process(10, 1, "a"), process(11, 1, "b")],
    );
    assert_eq!(run(&r, &Rules::builtin()).listeners.len(), 2);
}

#[test]
fn laptop_scenario_merges_to_one_listener_per_socket() {
    use devports_core::probe::{Probe, Want};
    use devports_core::testing::FakeProbe;
    let path = format!(
        "{}/../../fixtures/scenarios/laptop.toml",
        env!("CARGO_MANIFEST_DIR")
    );
    let raw = FakeProbe::from_scenario(path)
        .unwrap()
        .observe(&Want::all())
        .unwrap();
    let snap = run(&raw, &Rules::builtin());
    assert_eq!(snap.listeners.len(), raw.sockets.len());
    assert_eq!(snap.processes.len(), raw.processes.len());
    let l3212 = snap.listeners.iter().find(|l| l.port == 3212).unwrap();
    assert_eq!(l3212.process.map(|k| k.pid), Some(48811));
}

#[test]
fn merge_keeps_values_only_for_allowlisted_markers() {
    let mut p = process(10, 1, "node");
    p.env_markers = vec![
        ("TERM_PROGRAM".into(), Some("vscode".into())),
        ("CLAUDECODE".into(), Some("1".into())),
        ("VSCODE_GIT_ASKPASS_NODE".into(), None),
    ];
    let r = raw(vec![socket("127.0.0.1:3000", &[10], 1000)], vec![p]);
    let s = run(&r, &Rules::builtin());
    let proc = &s.processes[0];
    assert_eq!(proc.env_markers.len(), 3);
    assert_eq!(
        proc.marker_values,
        [("TERM_PROGRAM".to_string(), "vscode".to_string())]
    );
}
#[test]
fn vanished_holder_pids_give_the_vanished_cause() {
    use devports_core::model::RestrictCause;
    // The socket names pid 77, which exited before the process list was read.
    let r = raw(vec![socket("127.0.0.1:3000", &[77], 1000)], vec![]);
    let l = &run(&r, &Rules::builtin()).listeners[0];
    assert!(l.process.is_none());
    assert_eq!(l.restricted.cause, Some(RestrictCause::Vanished));
    // Another user's socket with no holders stays other-user.
    let r = raw(vec![socket("127.0.0.1:3000", &[], 0)], vec![]);
    let l = &run(&r, &Rules::builtin()).listeners[0];
    assert_eq!(l.restricted.cause, Some(RestrictCause::OtherUser));
}

#[test]
fn dangling_holder_pid_beside_a_live_one_is_dropped() {
    let r = raw(
        vec![socket("127.0.0.1:3000", &[10, 77], 1000)],
        vec![process(10, 1, "node")],
    );
    let l = &run(&r, &Rules::builtin()).listeners[0];
    assert_eq!(l.process.map(|k| k.pid), Some(10));
    assert_eq!(l.holders.len(), 1);
    assert!(!l.restricted.is_restricted);
}

#[test]
fn unknown_start_time_is_not_the_oldest() {
    // Two unrelated holders: 20 started at a known time, 5 at an unknown one.
    let mut known = process(20, 1, "node");
    known.started_at = Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(900));
    let mut unknown = process(5, 1, "node");
    unknown.started_at = None;
    let r = raw(
        vec![socket("0.0.0.0:8000", &[5, 20], 1000)],
        vec![unknown, known],
    );
    let l = &run(&r, &Rules::builtin()).listeners[0];
    assert_eq!(l.process.map(|k| k.pid), Some(20));
}
