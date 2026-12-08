//! OS probes and actuators (spec 3.3, 3.4, 3.5, 9.6). The only crate that touches the OS
//! besides the container source. `unsafe` lives in small wrappers marked `// SAFETY:`.

use std::io::ErrorKind;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, UdpSocket};

use devports_core::model::{Protocol, RestrictCause};
use devports_core::probe::{Actuator, Probe};
use devports_core::raw::HostInfo;

mod interfaces;
mod listeners_probe;
mod sid;
mod wsl;

#[cfg(any(target_os = "linux", target_os = "macos"))]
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

#[cfg(target_os = "freebsd")]
mod freebsd;
#[cfg(target_os = "freebsd")]
use freebsd as os;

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

/// The Linux probe reading `/proc/net` instead of netlink, for tests of the fallback.
#[cfg(target_os = "linux")]
#[doc(hidden)]
pub fn probe_procnet() -> Box<dyn Probe> {
    Box::new(listeners_probe::ListenersProbe::new(
        os::OsProcs::new_procnet(),
        devports_core::rules::Rules::builtin().env_marker_names(),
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
        arch: Some(arch()),
    }
}

/// The machine's architecture, not this build's: an x86_64 build under Rosetta is on arm64.
fn arch() -> String {
    #[cfg(target_os = "macos")]
    if macos::translated() {
        return "aarch64".into();
    }
    std::env::consts::ARCH.into()
}

/// Why the OS refused a read of a process (EACCES or a missing field). A process of another
/// user is `OtherUser`; one of this user (or any, as root) is `ProtectedProcess`; when the
/// owner is unknown the OS-specific `unknown` cause applies.
pub(crate) fn refusal_cause(owner_is_me: Option<bool>, unknown: RestrictCause) -> RestrictCause {
    match owner_is_me {
        Some(false) => RestrictCause::OtherUser,
        Some(true) => RestrictCause::ProtectedProcess,
        None => unknown,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refused_reads_are_labelled_by_owner() {
        let u = RestrictCause::Hidepid;
        assert_eq!(refusal_cause(Some(false), u), RestrictCause::OtherUser);
        assert_eq!(
            refusal_cause(Some(true), u),
            RestrictCause::ProtectedProcess
        );
        assert_eq!(refusal_cause(None, u), RestrictCause::Hidepid);
    }
}
