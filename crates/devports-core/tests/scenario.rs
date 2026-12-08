use devports_core::probe::{Probe, Want};
use devports_core::testing::FakeProbe;

fn scenario(name: &str) -> String {
    format!(
        "{}/../../fixtures/scenarios/{name}.toml",
        env!("CARGO_MANIFEST_DIR")
    )
}

#[test]
fn laptop_scenario_loads() {
    let mut probe = FakeProbe::from_scenario(scenario("laptop")).unwrap();
    let snap = probe.observe(&Want::all()).unwrap();
    assert!(snap.sockets.len() >= 15, "got {}", snap.sockets.len());

    let s3210 = snap
        .sockets
        .iter()
        .find(|s| s.local.port() == 3210)
        .unwrap();
    let pid = s3210.holders[0];
    let holder = snap.processes.iter().find(|p| p.pid == pid).unwrap();
    assert!(holder.cwd.as_ref().unwrap().ends_with("shop/web"));

    for s in snap.sockets.iter().filter(|s| s.local.port() == 3000) {
        assert_eq!(s.uid, Some(0));
        assert!(s.holders.is_empty());
    }
    assert!(snap.containers.as_ref().is_some_and(|c| !c.is_empty()));
}

#[test]
fn fake_probe_repeats_last_snapshot() {
    let mut probe = FakeProbe::from_scenario(scenario("laptop")).unwrap();
    let first = probe.observe(&Want::all()).unwrap();
    let second = probe.observe(&Want::all()).unwrap();
    let third = probe.observe(&Want::all()).unwrap();
    assert_eq!(
        first.taken_at, second.taken_at,
        "single-snapshot scenario repeats"
    );
    assert_eq!(second, third);
}

#[test]
fn snapshots_come_in_order_then_repeat_last() {
    let mut probe = FakeProbe::from_scenario(scenario("empty")).unwrap();
    let a = probe.observe(&Want::all()).unwrap();
    let b = probe.observe(&Want::all()).unwrap();
    let c = probe.observe(&Want::all()).unwrap();
    assert!(a.taken_at < b.taken_at);
    assert_eq!(b, c);
    assert!(a.sockets.is_empty());
}

#[test]
fn missing_scenario_is_an_error() {
    assert!(FakeProbe::from_scenario(scenario("nope")).is_err());
}

#[test]
fn listener_ids_follow_spec() {
    use devports_core::model::{ListenerId, ProcKey, Protocol};
    let k = ProcKey {
        pid: 48811,
        start_raw: 1796738531,
    };
    assert_eq!(
        ListenerId::new(Protocol::Tcp, 3212, Some(&k), None).0,
        "tcp:3212:48811:1796738531"
    );
    assert_eq!(
        ListenerId::new(Protocol::Tcp, 3000, None, Some("4f2a9c1e77aa")).0,
        "tcp:3000:c:4f2a9c1e"
    );
    assert_eq!(
        ListenerId::owner_unknown(Protocol::Tcp, 3000, Some(0)).0,
        "tcp:3000:u:0"
    );
    assert_eq!(
        ListenerId::owner_unknown(Protocol::Udp, 53, None).0,
        "udp:53:u:unknown"
    );
}
