//! Bind scope and exposure level (spec 3.10).

use std::net::{IpAddr, Ipv4Addr};

use crate::model::{Bind, BindScope, Exposure, ExposureLevel, FirewallHint};
use crate::raw::{Interface, InterfaceKind, WslInfo, WslNetworking};

fn is_bridge(i: &Interface) -> bool {
    let n = i.name.to_ascii_lowercase();
    i.kind_hint == Some(InterfaceKind::Bridge)
        || [
            "docker",
            "br-",
            "veth",
            "virbr",
            "lxdbr",
            "vethernet",
            "bridge",
        ]
        .iter()
        .any(|p| n.starts_with(p))
}

fn is_tunnel(i: &Interface) -> bool {
    let n = i.name.to_ascii_lowercase();
    i.kind_hint == Some(InterfaceKind::Vpn)
        || ["tun", "utun", "wg", "tailscale", "zt"]
            .iter()
            .any(|p| n.starts_with(p))
}

fn cgnat(a: Ipv4Addr) -> bool {
    let o = a.octets();
    o[0] == 100 && (64..128).contains(&o[1])
}

fn link_local(a: IpAddr) -> bool {
    match a {
        IpAddr::V4(v) => v.is_link_local(),
        IpAddr::V6(v) => v.segments()[0] & 0xffc0 == 0xfe80,
    }
}

fn private(a: IpAddr) -> bool {
    match a {
        IpAddr::V4(v) => v.is_private(),
        IpAddr::V6(v) => v.segments()[0] & 0xfe00 == 0xfc00,
    }
}

pub fn bind_scope(addr: IpAddr, ifaces: &[Interface]) -> BindScope {
    let addr = addr.to_canonical();
    if addr.is_loopback() {
        return BindScope::Loopback;
    }
    if addr.is_unspecified() {
        return BindScope::Wildcard;
    }
    if link_local(addr) {
        return BindScope::LinkLocal;
    }
    let iface = ifaces.iter().find(|i| i.addrs.contains(&addr));
    if iface.is_some_and(is_bridge) {
        return BindScope::Bridge;
    }
    if iface.is_some_and(is_tunnel) || matches!(addr, IpAddr::V4(v) if cgnat(v)) {
        return BindScope::Vpn;
    }
    if private(addr) {
        return BindScope::Lan;
    }
    BindScope::Public
}

fn rank(l: ExposureLevel) -> u8 {
    match l {
        ExposureLevel::Loopback => 0,
        ExposureLevel::Host => 1,
        ExposureLevel::Vpn => 2,
        ExposureLevel::Lan => 3,
        ExposureLevel::Public => 4,
    }
}

fn of_scope(s: BindScope) -> ExposureLevel {
    match s {
        BindScope::Loopback | BindScope::Wildcard => ExposureLevel::Loopback,
        BindScope::Bridge => ExposureLevel::Host,
        BindScope::Vpn => ExposureLevel::Vpn,
        BindScope::Lan | BindScope::LinkLocal => ExposureLevel::Lan,
        BindScope::Public => ExposureLevel::Public,
    }
}

/// Widest reach among the binds. A wildcard bind expands to the addresses of every up interface.
pub fn level(binds: &[Bind], ifaces: &[Interface], wsl: Option<&WslInfo>) -> Exposure {
    // Reach of the specific binds and of the wildcard binds, kept apart because WSL2 NAT
    // narrows only the wildcard part.
    let mut level = ExposureLevel::Loopback;
    let mut wild_level = ExposureLevel::Loopback;
    let mut reachable: Vec<IpAddr> = Vec::new();
    let mut wildcard = false;
    let mut notes = Vec::new();

    for b in binds {
        if b.scope == BindScope::Wildcard {
            wildcard = true;
            let want_v4 = b.address.is_ipv4() || b.v6_only != Some(true);
            let want_v6 = b.address.is_ipv6();
            for a in ifaces.iter().filter(|i| i.up).flat_map(|i| &i.addrs) {
                let family = if a.is_ipv4() { want_v4 } else { want_v6 };
                if !family || a.is_loopback() || link_local(*a) || reachable.contains(a) {
                    continue;
                }
                reachable.push(*a);
                let l = of_scope(bind_scope(*a, ifaces));
                if rank(l) > rank(wild_level) {
                    wild_level = l;
                }
            }
        } else {
            let l = of_scope(b.scope);
            if rank(l) > rank(level) {
                level = l;
            }
        }
    }

    if let (true, Some(w)) = (wildcard, wsl) {
        match (w.version, w.networking) {
            (2, WslNetworking::Nat) => {
                wild_level = ExposureLevel::Host;
                notes.push(
                    "WSL2 NAT: reachable from Windows through localhost forwarding, not from the LAN unless a port proxy exists."
                        .to_string(),
                );
            }
            (2, WslNetworking::Mirrored) => notes.push(
                "WSL2 mirrored networking: the bind is on the Windows host interfaces and the Hyper-V firewall applies."
                    .to_string(),
            ),
            (2, WslNetworking::Unknown) => notes.push(
                "WSL2 networking mode is unknown (wslinfo not available): reach shown comes from this distro's interfaces and may differ on Windows."
                    .to_string(),
            ),
            _ => {}
        }
    }
    if rank(wild_level) > rank(level) {
        level = wild_level;
    }

    Exposure {
        level,
        wildcard,
        reachable,
        firewall: FirewallHint::Unknown,
        notes,
        warn: false,
    }
}

/// Whether a socket on `a` and one on `b` (same protocol and port) can take the same
/// connections: equal addresses, or a wildcard covering the other's family. `::` covers IPv4
/// too unless it is v6-only (`b_v6_only` is the second socket's flag; unknown counts as dual).
pub fn overlaps(a: IpAddr, b: IpAddr, b_v6_only: Option<bool>) -> bool {
    let (a, b) = (a.to_canonical(), b.to_canonical());
    let covers = |w: IpAddr, o: IpAddr, v6_only: Option<bool>| {
        w.is_unspecified() && (w.is_ipv4() == o.is_ipv4() || (w.is_ipv6() && v6_only != Some(true)))
    };
    a == b || covers(a, b, None) || covers(b, a, b_v6_only)
}

/// `addr` inside `net` (`192.168.1.0/24`, `fd00::/8`). A malformed network matches nothing.
pub fn in_network(addr: IpAddr, net: &str) -> bool {
    let Some((base, bits)) = net.split_once('/') else {
        return false;
    };
    let (Ok(base), Ok(bits)) = (base.trim().parse::<IpAddr>(), bits.trim().parse::<u32>()) else {
        return false;
    };
    let (a, b, width) = match (addr.to_canonical(), base) {
        (IpAddr::V4(a), IpAddr::V4(b)) => (u128::from(a.to_bits()), u128::from(b.to_bits()), 32),
        (IpAddr::V6(a), IpAddr::V6(b)) => (a.to_bits(), b.to_bits(), 128),
        _ => return false,
    };
    if bits > width {
        return false;
    }
    let shift = width - bits;
    shift >= 128 || (a >> shift) == (b >> shift)
}

/// Whether the UI should warn about this exposure (spec 3.10, `[exposure]` in 8.2): the
/// level reaches `warn_on` and some address at that level is not on a trusted interface or
/// network.
pub fn warn(
    e: &Exposure,
    binds: &[Bind],
    ifaces: &[Interface],
    cfg: &crate::config::Exposure,
) -> bool {
    let threshold = match cfg.warn_on.as_str() {
        "never" => return false,
        "vpn" => ExposureLevel::Vpn,
        "public" => ExposureLevel::Public,
        _ => ExposureLevel::Lan,
    };
    // A wildcard bind with no interface list has an unknown reach: warn rather than stay quiet.
    if e.wildcard && ifaces.is_empty() && e.level == ExposureLevel::Loopback {
        return true;
    }
    if rank(e.level) < rank(threshold) {
        return false;
    }
    let addrs = e.reachable.iter().copied().chain(
        binds
            .iter()
            .filter(|b| b.scope != BindScope::Wildcard)
            .map(|b| b.address),
    );
    let trusted = |a: IpAddr| {
        ifaces
            .iter()
            .filter(|i| i.addrs.contains(&a))
            .any(|i| cfg.trusted_interfaces.contains(&i.name))
            || cfg.trusted_networks.iter().any(|n| in_network(a, n))
    };
    addrs
        .filter(|a| rank(of_scope(bind_scope(*a, ifaces))) >= rank(threshold))
        .any(|a| !trusted(a))
}
