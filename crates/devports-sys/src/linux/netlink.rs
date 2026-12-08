//! Sockets from `NETLINK_SOCK_DIAG` (spec 3.3): one dump per family and protocol, with
//! address, port, state, uid, inode and `IPV6_V6ONLY`. No `/proc` walk and no `unsafe`.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use devports_core::model::Protocol;
use devports_core::raw::{RawSocket, SocketState};
use rustix::net::netlink::{SOCK_DIAG, SocketAddrNetlink};
use rustix::net::{AddressFamily, RecvFlags, SendFlags, SocketFlags, SocketType};

use crate::listeners_probe::NetTables;

const SOCK_DIAG_BY_FAMILY: u16 = 20;
const NLM_F_REQUEST_DUMP: u16 = 0x301;
const NLMSG_ERROR: u16 = 2;
const NLMSG_DONE: u16 = 3;
const TCP_ESTABLISHED: u8 = 1;
const TCP_CLOSE: u8 = 7; // a bound, unconnected UDP socket
const TCP_LISTEN: u8 = 10;
const INET_DIAG_SKV6ONLY: u16 = 11;
const HDR: usize = 16;
const DIAG_MSG: usize = 72;

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_ne_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_ne_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// An `inet_diag_req_v2` dump request for one family and protocol.
fn request(family: u8, proto: u8, states: u32, seq: u32) -> Vec<u8> {
    let mut m = Vec::with_capacity(HDR + 56);
    m.extend_from_slice(&((HDR + 56) as u32).to_ne_bytes());
    m.extend_from_slice(&SOCK_DIAG_BY_FAMILY.to_ne_bytes());
    m.extend_from_slice(&NLM_F_REQUEST_DUMP.to_ne_bytes());
    m.extend_from_slice(&seq.to_ne_bytes());
    m.extend_from_slice(&0u32.to_ne_bytes());
    m.extend_from_slice(&[family, proto]);
    // idiag_ext and padding: the kernel adds INET_DIAG_SKV6ONLY to IPv6 sockets unasked.
    m.extend_from_slice(&[0, 0]);
    m.extend_from_slice(&states.to_ne_bytes());
    m.resize(HDR + 56, 0);
    m
}

/// Adds the sockets of one reply buffer to `t`. Returns true once the dump is complete.
pub(crate) fn parse(buf: &[u8], proto: Protocol, t: &mut NetTables) -> io::Result<bool> {
    let mut at = 0;
    while at + HDR <= buf.len() {
        let len = u32_at(buf, at).unwrap_or(0) as usize;
        let kind = u16_at(buf, at + 4).unwrap_or(0);
        if len < HDR || at + len > buf.len() {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
        let body = &buf[at + HDR..at + len];
        match kind {
            NLMSG_DONE => return Ok(true),
            NLMSG_ERROR => {
                let errno = u32_at(body, 0).map_or(0, |v| v as i32);
                return Err(io::Error::from_raw_os_error(-errno));
            }
            SOCK_DIAG_BY_FAMILY => add_socket(body, proto, t),
            _ => {}
        }
        at += len.next_multiple_of(4);
    }
    Ok(false)
}

fn add_socket(m: &[u8], proto: Protocol, t: &mut NetTables) {
    if m.len() < DIAG_MSG {
        return;
    }
    let (family, state) = (m[0], m[1]);
    let port = u16::from_be_bytes([m[4], m[5]]);
    let ip = match family {
        2 => IpAddr::V4(Ipv4Addr::new(m[8], m[9], m[10], m[11])),
        10 => {
            let mut b = [0u8; 16];
            b.copy_from_slice(&m[8..24]);
            IpAddr::V6(Ipv6Addr::from(b))
        }
        _ => return,
    };
    match (proto, state) {
        (Protocol::Tcp, TCP_ESTABLISHED) => *t.established.entry(port).or_default() += 1,
        (Protocol::Tcp, TCP_LISTEN) | (Protocol::Udp, TCP_CLOSE) if port != 0 => {
            let mut v6_only = None;
            let mut a = DIAG_MSG;
            while a + 4 <= m.len() {
                let alen = u16_at(m, a).unwrap_or(0) as usize;
                if alen < 4 || a + alen > m.len() {
                    break;
                }
                if u16_at(m, a + 2) == Some(INET_DIAG_SKV6ONLY) {
                    v6_only = m.get(a + 4).map(|v| *v != 0);
                }
                a += alen.next_multiple_of(4);
            }
            t.sockets.push(RawSocket {
                protocol: proto,
                local: SocketAddr::new(ip, port),
                state: if proto == Protocol::Tcp {
                    SocketState::Listen
                } else {
                    SocketState::Bound
                },
                inode: u32_at(m, 68).map(u64::from),
                uid: u32_at(m, 64),
                holders: Vec::new(),
                v6_only: if family == 10 { v6_only } else { None },
            });
        }
        _ => {}
    }
}

/// Listening TCP, bound UDP and (with `connections`) established TCP counts.
pub(crate) fn read(connections: bool) -> io::Result<NetTables> {
    let fd = rustix::net::socket_with(
        AddressFamily::NETLINK,
        SocketType::RAW,
        SocketFlags::CLOEXEC,
        Some(SOCK_DIAG),
    )?;
    let kernel = SocketAddrNetlink::new(0, 0);
    let tcp_states = (1u32 << TCP_LISTEN) | if connections { 1 << TCP_ESTABLISHED } else { 0 };
    let udp_states = 1u32 << TCP_CLOSE;
    let mut t = NetTables::default();
    let mut buf = vec![0u8; 1 << 16];
    for (seq, (family, ip_proto, states, proto)) in [
        (2u8, 6u8, tcp_states, Protocol::Tcp),
        (10, 6, tcp_states, Protocol::Tcp),
        (2, 17, udp_states, Protocol::Udp),
        (10, 17, udp_states, Protocol::Udp),
    ]
    .into_iter()
    .enumerate()
    {
        let req = request(family, ip_proto, states, seq as u32 + 1);
        rustix::net::sendto(&fd, &req, SendFlags::empty(), &kernel)?;
        loop {
            let (n, _) = rustix::net::recv(&fd, &mut buf[..], RecvFlags::empty())?;
            if n == 0 || parse(&buf[..n], proto, &mut t)? {
                break;
            }
        }
    }
    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(
        family: u8,
        state: u8,
        port: u16,
        addr: &[u8],
        uid: u32,
        inode: u32,
        v6: Option<u8>,
    ) -> Vec<u8> {
        let mut m = vec![family, state, 0, 0];
        m.extend_from_slice(&port.to_be_bytes());
        m.extend_from_slice(&[0, 0]);
        let mut a = [0u8; 16];
        a[..addr.len()].copy_from_slice(addr);
        m.extend_from_slice(&a);
        m.resize(52, 0);
        m.extend_from_slice(&[0; 12]); // expires, rqueue, wqueue
        m.extend_from_slice(&uid.to_ne_bytes());
        m.extend_from_slice(&inode.to_ne_bytes());
        if let Some(v) = v6 {
            m.extend_from_slice(&[5, 0, INET_DIAG_SKV6ONLY as u8, 0, v, 0, 0, 0]);
        }
        let mut out = ((HDR + m.len()) as u32).to_ne_bytes().to_vec();
        out.extend_from_slice(&SOCK_DIAG_BY_FAMILY.to_ne_bytes());
        out.extend_from_slice(&[0; 10]);
        out.extend(m);
        out
    }

    fn done() -> Vec<u8> {
        let mut out = 20u32.to_ne_bytes().to_vec();
        out.extend_from_slice(&NLMSG_DONE.to_ne_bytes());
        out.extend_from_slice(&[0; 14]);
        out
    }

    #[test]
    fn listen_established_and_v6only() {
        let mut buf = reply(2, TCP_LISTEN, 3000, &[127, 0, 0, 1], 1000, 5551, None);
        buf.extend(reply(
            2,
            TCP_ESTABLISHED,
            3000,
            &[127, 0, 0, 1],
            1000,
            5552,
            None,
        ));
        buf.extend(reply(10, TCP_LISTEN, 8080, &[0; 16], 0, 77, Some(1)));
        buf.extend(done());
        let mut t = NetTables::default();
        assert!(parse(&buf, Protocol::Tcp, &mut t).expect("parses"));
        assert_eq!(t.sockets.len(), 2);
        let s = &t.sockets[0];
        assert_eq!(s.local, "127.0.0.1:3000".parse().expect("addr"));
        assert_eq!((s.uid, s.inode, s.v6_only), (Some(1000), Some(5551), None));
        assert_eq!(t.sockets[1].local, "[::]:8080".parse().expect("addr"));
        assert_eq!(t.sockets[1].v6_only, Some(true));
        assert_eq!(t.established.get(&3000), Some(&1));
    }

    #[test]
    fn udp_unconnected_only_and_error_reply() {
        let mut t = NetTables::default();
        let buf = reply(2, TCP_CLOSE, 5353, &[0, 0, 0, 0], 1, 9, None);
        assert!(!parse(&buf, Protocol::Udp, &mut t).expect("parses"));
        assert_eq!(t.sockets[0].state, SocketState::Bound);
        let mut err = 24u32.to_ne_bytes().to_vec();
        err.extend_from_slice(&NLMSG_ERROR.to_ne_bytes());
        err.extend_from_slice(&[0; 10]);
        err.extend_from_slice(&(-1i32).to_ne_bytes());
        assert!(parse(&err, Protocol::Udp, &mut t).is_err());
        assert!(parse(&buf[..40], Protocol::Udp, &mut t).is_err());
    }
}
