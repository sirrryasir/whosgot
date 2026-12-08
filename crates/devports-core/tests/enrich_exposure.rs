mod common;
use common::*;
use devports_core::enrich::exposure::{bind_scope, level};
use devports_core::model::{Bind, BindScope, ExposureLevel};
use devports_core::raw::{InterfaceKind, WslInfo, WslNetworking};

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
        distro: None,
        networking: WslNetworking::Nat,
    };
    let e = level(&[wildcard()], &i, Some(&wsl));
    assert_eq!(e.level, ExposureLevel::Host);
    assert_eq!(e.notes.len(), 1);
}
#[test]
fn wsl2_nat_does_not_lower_a_wider_specific_bind() {
    let i = vec![iface("eth0", &["172.30.1.2", "8.8.4.4"], None)];
    let wsl = WslInfo {
        version: 2,
        distro: None,
        networking: WslNetworking::Nat,
    };
    let public = Bind {
        address: "8.8.4.4".parse().unwrap(),
        interface: None,
        scope: BindScope::Public,
        v6_only: None,
    };
    let e = level(&[wildcard(), public], &i, Some(&wsl));
    assert_eq!(e.level, ExposureLevel::Public);
}

#[test]
fn wildcard_with_no_interface_list_warns() {
    use devports_core::config::Exposure as Cfg;
    use devports_core::enrich::exposure::warn;
    let e = level(&[wildcard()], &[], None);
    assert!(warn(&e, &[wildcard()], &[], &Cfg::default()));
    let never = Cfg {
        warn_on: "never".into(),
        ..Cfg::default()
    };
    assert!(!warn(&e, &[wildcard()], &[], &never));
}

#[test]
fn overlap_follows_address_family() {
    use devports_core::enrich::exposure::overlaps;
    let ip = |s: &str| s.parse::<std::net::IpAddr>().unwrap();
    assert!(overlaps(ip("0.0.0.0"), ip("127.0.0.1"), None));
    assert!(!overlaps(ip("0.0.0.0"), ip("::1"), None));
    assert!(!overlaps(ip("127.0.0.1"), ip("::1"), None));
    assert!(overlaps(ip("127.0.0.1"), ip("::"), None));
    assert!(!overlaps(ip("127.0.0.1"), ip("::"), Some(true)));
    assert!(overlaps(ip("::"), ip("::1"), None));
}
