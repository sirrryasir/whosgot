use std::time::{Duration, SystemTime};

use devports_core::error::ActionError;
use devports_core::model::ProcKey;
use devports_core::probe::{Actuator, Clock, Signal};
use devports_core::testing::{Call, FakeActuator, FakeClock};

const A: ProcKey = ProcKey {
    pid: 10,
    start_raw: 1,
};
const B: ProcKey = ProcKey {
    pid: 11,
    start_raw: 2,
};

#[test]
fn process_that_ignores_term_dies_on_kill() {
    let mut act = FakeActuator::default();
    act.alive.extend([A, B]);
    act.ignores_term.insert(B);

    act.signal(&A, Signal::Term).unwrap();
    act.signal(&B, Signal::Term).unwrap();
    assert_eq!(act.wait_exit(&[A, B], Duration::from_secs(5)), vec![B]);

    act.signal(&B, Signal::Kill).unwrap();
    assert!(act.wait_exit(&[B], Duration::from_secs(5)).is_empty());
    assert_eq!(act.calls[0], Call::Signal(A, Signal::Term));
}

#[test]
fn scripted_error_leaves_process_alive() {
    let mut act = FakeActuator::default();
    act.alive.insert(A);
    act.results.push_back(Err(ActionError::PermissionDenied));
    assert_eq!(
        act.signal(&A, Signal::Term),
        Err(ActionError::PermissionDenied)
    );
    assert_eq!(act.wait_exit(&[A], Duration::ZERO), vec![A]);
}

#[test]
fn signal_verifies_identity() {
    let mut act = FakeActuator::default();
    act.alive.insert(A);
    let reused = ProcKey {
        pid: A.pid,
        start_raw: 99,
    };
    assert_eq!(
        act.signal(&reused, Signal::Term),
        Err(ActionError::IdentityChanged)
    );
    assert_eq!(act.signal(&B, Signal::Term), Err(ActionError::NotFound));
    assert!(act.alive.contains(&A));
}

#[test]
fn group_signal_hits_only_members() {
    let mut act = FakeActuator::default();
    act.alive.extend([A, B]);
    act.pgids.insert(A, 10);
    act.pgids.insert(B, 11);
    act.signal_group(10, &A, Signal::Kill).unwrap();
    assert!(!act.alive.contains(&A));
    assert!(act.alive.contains(&B));
    assert_eq!(
        act.signal_group(10, &A, Signal::Kill),
        Err(ActionError::NotFound)
    );
}

#[test]
fn fake_clock_is_settable_and_shared() {
    let clock = FakeClock::new(SystemTime::UNIX_EPOCH);
    let other = clock.clone();
    other.advance(Duration::from_secs(30));
    assert_eq!(
        clock.now(),
        SystemTime::UNIX_EPOCH + Duration::from_secs(30)
    );
}
