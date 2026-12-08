//! Network interfaces for exposure classification (spec 3.10).

use devports_core::raw::{Interface, InterfaceKind};
use sysinfo::Networks;

fn kind_of(name: &str) -> Option<InterfaceKind> {
    let n = name.to_ascii_lowercase();
    let starts = |ps: &[&str]| ps.iter().any(|p| n.starts_with(p));
    if n == "lo" || n.starts_with("lo0") {
        Some(InterfaceKind::Loopback)
    } else if starts(&["wl", "wi-fi"]) {
        Some(InterfaceKind::Wifi)
    } else if starts(&["tun", "wg", "tailscale", "utun", "ppp", "zt"]) {
        Some(InterfaceKind::Vpn)
    } else if starts(&["docker", "br-", "br0", "virbr", "bridge", "vethernet"]) {
        Some(InterfaceKind::Bridge)
    } else if starts(&["veth", "vmnet", "vboxnet", "awdl", "llw"]) {
        Some(InterfaceKind::Virtual)
    } else if starts(&["en", "eth"]) {
        Some(InterfaceKind::Ethernet)
    } else {
        None
    }
}

/// `up` is false only where the OS says so (Linux `operstate`); elsewhere interfaces report up.
fn is_up(name: &str) -> bool {
    std::fs::read_to_string(format!("/sys/class/net/{name}/operstate"))
        .map(|s| s.trim() != "down")
        .unwrap_or(true)
}

pub(crate) fn list() -> Vec<Interface> {
    let Ok(nets) = Networks::new_with_refreshed_list() else {
        return Vec::new();
    };
    let mut v: Vec<Interface> = nets
        .iter()
        .map(|(name, data)| {
            let name = name.to_string_lossy();
            Interface {
                addrs: data.ip_networks().iter().map(|n| n.addr).collect(),
                up: is_up(&name),
                kind_hint: kind_of(&name),
                name: name.into_owned(),
            }
        })
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_by_name() {
        assert_eq!(kind_of("lo"), Some(InterfaceKind::Loopback));
        assert_eq!(kind_of("wlan0"), Some(InterfaceKind::Wifi));
        assert_eq!(kind_of("docker0"), Some(InterfaceKind::Bridge));
        assert_eq!(kind_of("enp3s0"), Some(InterfaceKind::Ethernet));
        assert_eq!(kind_of("zzz"), None);
    }
}
