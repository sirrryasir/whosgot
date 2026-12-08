mod common;
use common::*;
use devports_core::enrich::exposure::{bind_scope, level};
use devports_core::model::{Bind, BindScope, ExposureLevel};
use devports_core::raw::{InterfaceKind, WslInfo};

fn ifaces() -> Vec<devports_core::raw::Interface> {
    vec![
        iface("lo", &["127.0.0.1", "::1"], Some(InterfaceKind::Loopback)),
        iface(
            "wlp2s0",
            &["192.168.1.20", "192.168.1.150"],
            Some(InterfaceKind::Wifi),
        ),
        iface("docker0", &["172.17.0.1"], Some(InterfaceKind::Bridge)),
        iface("tailscale0", &["100.100.1.1"], None),
    ]
}

#[test]
fn bind_scope_table() {
    let i = ifaces();
    let cases = [
        ("127.0.0.5", BindScope::Loopback),
        ("::1", BindScope::Loopback),
        ("0.0.0.0", BindScope::Wildcard),
        ("::", BindScope::Wildcard),
        ("172.17.0.1", BindScope::Bridge),
        ("100.100.1.1", BindScope::Vpn),
        ("100.70.0.9", BindScope::Vpn),
        ("fe80::1", BindScope::LinkLocal),
        ("169.254.3.4", BindScope::LinkLocal),
        ("192.168.1.20", BindScope::Lan),
        ("fd00::5", BindScope::Lan),
        ("8.8.8.8", BindScope::Public),
        ("::ffff:127.0.0.1", BindScope::Loopback),
        ("::ffff:192.168.1.20", BindScope::Lan),
        ("::ffff:8.8.8.8", BindScope::Public),
    ];
    for (a, want) in cases {
        assert_eq!(bind_scope(a.parse().unwrap(), &i), want, "{a}");
    }
}

fn wildcard() -> Bind {
    Bind {
        address: "0.0.0.0".parse().unwrap(),
        interface: None,
        scope: BindScope::Wildcard,
        v6_only: None,
    }
}

#[test]
fn wildcard_expands_to_reachable_addresses() {
    let i = vec![
        iface("lo", &["127.0.0.1"], Some(InterfaceKind::Loopback)),
        iface("wlp2s0", &["192.168.1.150"], Some(InterfaceKind::Wifi)),
    ];
    let e = level(&[wildcard()], &i, None);
    assert_eq!(e.level, ExposureLevel::Lan);
    assert!(e.wildcard);
    assert_eq!(
        e.reachable,
        vec!["192.168.1.150".parse::<std::net::IpAddr>().unwrap()]
    );
}

#[test]
fn loopback_only_is_loopback_and_bridge_is_host() {
    let i = ifaces();
    let lo = Bind {
        address: "127.0.0.1".parse().unwrap(),
        interface: None,
        scope: BindScope::Loopback,
        v6_only: None,
    };
    assert_eq!(level(&[lo], &i, None).level, ExposureLevel::Loopback);
    let br = Bind {
        address: "172.17.0.1".parse().unwrap(),
        interface: None,
        scope: BindScope::Bridge,
        v6_only: None,
    };
    assert_eq!(level(&[br], &i, None).level, ExposureLevel::Host);
}

#[test]
fn wsl2_nat_wildcard_is_host_with_note() {
    let i = vec![iface("eth0", &["172.30.1.2"], None)];
    let wsl = WslInfo {
        version: 2,
        mirrored: false,
    };
    let e = level(&[wildcard()], &i, Some(&wsl));
    assert_eq!(e.level, ExposureLevel::Host);
    assert_eq!(e.notes.len(), 1);
}
