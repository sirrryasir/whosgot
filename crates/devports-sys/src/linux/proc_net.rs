//! `/proc/net/{tcp,tcp6,udp,udp6}`: sockets whose owner `listeners` could not read, plus
//! established connection counts (spec 3.3).

use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use devports_core::model::Protocol;
use devports_core::raw::{RawSocket, SocketState};

use crate::listeners_probe::NetTables;

/// The kernel prints each 32-bit word of an address in host byte order.
fn parse_addr(hex: &str) -> Option<IpAddr> {
    let word = |s: &str| u32::from_str_radix(s, 16).ok().map(u32::to_ne_bytes);
    match hex.len() {
        8 => Some(IpAddr::V4(Ipv4Addr::from(word(hex)?))),
        32 => {
            let mut b = [0u8; 16];
            for i in 0..4 {
                b[i * 4..i * 4 + 4].copy_from_slice(&word(hex.get(i * 8..i * 8 + 8)?)?);
            }
            Some(IpAddr::V6(Ipv6Addr::from(b)))
        }
        _ => None,
    }
}

/// Adds the rows of one table to `t`.
pub(crate) fn parse_table(text: &str, proto: Protocol, t: &mut NetTables) {
    for line in text.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        let (Some(local), Some(st), Some(uid), Some(inode)) =
            (f.get(1), f.get(3), f.get(7), f.get(9))
        else {
            continue;
        };
        let Some((a, p)) = local.split_once(':') else {
            continue;
        };
        let (Some(ip), Ok(port)) = (parse_addr(a), u16::from_str_radix(p, 16)) else {
            continue;
        };
        match (proto, *st) {
            (Protocol::Tcp, "0A") | (Protocol::Udp, "07") if port != 0 => {
                t.sockets.push(RawSocket {
                    protocol: proto,
                    local: SocketAddr::new(ip, port),
                    state: if proto == Protocol::Tcp {
                        SocketState::Listen
                    } else {
                        SocketState::Bound
                    },
                    inode: inode.parse().ok(),
                    uid: uid.parse().ok(),
                    holders: Vec::new(),
                    v6_only: None,
                });
            }
            (Protocol::Tcp, "01") => *t.established.entry(port).or_default() += 1,
            _ => {}
        }
    }
}

pub(crate) fn read() -> NetTables {
    let mut t = NetTables::default();
    for (file, proto) in [
        ("tcp", Protocol::Tcp),
        ("tcp6", Protocol::Tcp),
        ("udp", Protocol::Udp),
        ("udp6", Protocol::Udp),
    ] {
        if let Ok(text) = fs::read_to_string(format!("/proc/net/{file}")) {
            parse_table(&text, proto, &mut t);
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";

    #[test]
    fn listen_and_established_rows() {
        let text = format!(
            "{HEAD}   0: 0100007F:0BB8 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 5551 1 0 100 0 0 10 0\n   1: 0100007F:0BB8 0100007F:D2A0 01 00000000:00000000 00:00000000 00000000  1000        0 5552 1 0 100 0 0 10 0\n"
        );
        let mut t = NetTables::default();
        parse_table(&text, Protocol::Tcp, &mut t);
        assert_eq!(t.sockets.len(), 1);
        let s = &t.sockets[0];
        assert_eq!(s.local, "127.0.0.1:3000".parse().expect("addr"));
        assert_eq!((s.uid, s.inode), (Some(1000), Some(5551)));
        assert_eq!(t.established.get(&3000), Some(&1));
    }

    #[test]
    fn udp_bound_row_and_ipv6() {
        let text = format!(
            "{HEAD}  10: 00000000000000000000000001000000:1F90 00000000000000000000000000000000:0000 07 00000000:00000000 00:00000000 00000000     0        0 77 2 0 0\n"
        );
        let mut t = NetTables::default();
        parse_table(&text, Protocol::Udp, &mut t);
        assert_eq!(t.sockets[0].local, "[::1]:8080".parse().expect("addr"));
        assert_eq!(t.sockets[0].uid, Some(0));
    }
}
