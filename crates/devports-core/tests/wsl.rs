mod common;
use common::run;
use devports_core::model::ExposureLevel;
use devports_core::probe::{Probe, Want};
use devports_core::raw::{RawSnapshot, WslInfo, WslNetworking};
use devports_core::rules::Rules;
use devports_core::schema::{DocOptions, SnapshotDoc};
use devports_core::testing::FakeProbe;

fn nat_scenario() -> RawSnapshot {
    let path = format!(
        "{}/../../fixtures/scenarios/wsl2-nat.toml",
        env!("CARGO_MANIFEST_DIR")
    );
    FakeProbe::from_scenario(path)
        .unwrap()
        .observe(&Want::all())
        .unwrap()
}

fn with_mode(networking: WslNetworking) -> RawSnapshot {
    let mut raw = nat_scenario();
    raw.host.wsl = Some(WslInfo {
        version: 2,
        distro: Some("Ubuntu".into()),
        networking,
    });
    raw
}

#[test]
fn wsl_nat_wildcard_is_host_level_with_note() {
    let snap = run(&nat_scenario(), &Rules::builtin());
    let web = snap.listeners.iter().find(|l| l.port == 3000).unwrap();
    assert_eq!(web.exposure.level, ExposureLevel::Host);
    assert!(web.exposure.notes.iter().any(|n| n.contains("WSL2 NAT")));
    let db = snap.listeners.iter().find(|l| l.port == 5432).unwrap();
    assert_eq!(db.exposure.level, ExposureLevel::Loopback);
    assert!(db.exposure.notes.is_empty());
}

#[test]
fn wsl_mirrored_wildcard_keeps_interface_level_with_firewall_note() {
    let snap = run(&with_mode(WslNetworking::Mirrored), &Rules::builtin());
    let web = snap.listeners.iter().find(|l| l.port == 3000).unwrap();
    assert_eq!(web.exposure.level, ExposureLevel::Lan);
    assert!(web.exposure.notes.iter().any(|n| n.contains("Hyper-V")));
}

#[test]
fn wsl_unknown_mode_says_so_and_does_not_guess_host() {
    let snap = run(&with_mode(WslNetworking::Unknown), &Rules::builtin());
    let web = snap.listeners.iter().find(|l| l.port == 3000).unwrap();
    assert_ne!(web.exposure.level, ExposureLevel::Host);
    assert!(web.exposure.notes.iter().any(|n| n.contains("unknown")));
}

#[test]
fn wsl_fields_reach_the_document() {
    let snap = run(&nat_scenario(), &Rules::builtin());
    let doc = SnapshotDoc::from_snapshot(&snap, &DocOptions::default());
    let w = doc.host.wsl.unwrap();
    assert_eq!(
        (
            w.version,
            w.distro.as_deref(),
            w.networking.as_str(),
            w.mirrored
        ),
        (2, Some("Ubuntu"), "nat", false)
    );
}
