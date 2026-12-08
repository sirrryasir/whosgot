//! OS probes and actuators (spec 3.3, 3.4, 3.5, 9.6). The only crate that touches the OS
//! besides the container source. `unsafe` lives in small wrappers marked `// SAFETY:`.

use std::io::ErrorKind;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, UdpSocket};

use devports_core::model::Protocol;
use devports_core::probe::{Actuator, Probe};
use devports_core::raw::HostInfo;

mod interfaces;
mod listeners_probe;
mod wsl;

#[cfg(unix)]
mod unix_actuator;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as os;

#[cfg(not(target_os = "linux"))]
mod sysinfo_procs;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as os;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as os;

/// Environment variables whose values a rule needs (spec 3.4). Every other marker keeps its
/// name only.
pub(crate) const VALUE_ALLOWLIST: [&str; 2] = ["TERM_PROGRAM", "VSCODE_GIT_ASKPASS_NODE"];

/// The OS probe. Marker names come from the built-in rules; use [`probe_with_markers`] to
/// add the names that user rules need.
pub fn probe() -> Box<dyn Probe> {
    probe_with_markers(devports_core::rules::Rules::builtin().env_marker_names())
}

pub fn probe_with_markers(markers: Vec<String>) -> Box<dyn Probe> {
    Box::new(listeners_probe::ListenersProbe::new(
        os::OsProcs::new(),
        markers,
        host_info(),
    ))
}

pub fn actuator() -> Box<dyn Actuator> {
    Box::new(os::actuator::new())
}

pub fn host_info() -> HostInfo {
    HostInfo {
        hostname: sysinfo::System::host_name().unwrap_or_else(|_| "unknown".into()),
        os: std::env::consts::OS.to_string(),
        wsl: wsl::detect(),
        elevated: os::elevated(),
        uid: os::uid(),
        user: os::user(),
    }
}

/// Test bind for find-free: the port must be free on the IPv4 wildcard and on IPv6 loopback
/// (a missing IPv6 stack counts as free).
pub(crate) fn can_bind(proto: Protocol, port: u16) -> bool {
    let try_bind = |a: SocketAddr| match proto {
        Protocol::Tcp => TcpListener::bind(a).map(drop),
        Protocol::Udp => UdpSocket::bind(a).map(drop),
    };
    let v6_free = match try_bind(SocketAddr::from((Ipv6Addr::LOCALHOST, port))) {
        Ok(()) => true,
        Err(e) => e.kind() == ErrorKind::AddrNotAvailable,
    };
    try_bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port))).is_ok() && v6_free
}
