//! Raw types: plain OS facts a probe returns, with no interpretation (spec 3.1, 9.2).
//! These also deserialize from scenario files, so optional and list fields default.

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Deserializer, Serialize};

use crate::model::{
    Compose, ContainerId, EngineKind, ProcKey, Protocol, PublishedPort, Restricted,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawSnapshot {
    #[serde(with = "humantime_serde")]
    pub taken_at: SystemTime,
    pub host: HostInfo,
    pub sockets: Vec<RawSocket>,
    pub connections: Vec<RawConnCount>,
    pub processes: Vec<RawProcess>,
    /// `None`: no engine reachable.
    pub containers: Option<Vec<RawContainer>>,
    pub interfaces: Vec<Interface>,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SocketState {
    Listen,
    /// UDP socket bound to a local address.
    Bound,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawSocket {
    pub protocol: Protocol,
    pub local: SocketAddr,
    pub state: SocketState,
    #[serde(default)]
    pub inode: Option<u64>,
    #[serde(default)]
    pub uid: Option<u32>,
    /// Pids holding the socket; empty when the OS refused to say.
    #[serde(default)]
    pub holders: Vec<u32>,
    #[serde(default)]
    pub v6_only: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawProcess {
    pub pid: u32,
    #[serde(default)]
    pub ppid: Option<u32>,
    pub start_raw: u64,
    #[serde(default, with = "humantime_serde")]
    pub started_at: Option<SystemTime>,
    pub name: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub exe: Option<PathBuf>,
    #[serde(default)]
    pub exe_deleted: bool,
    #[serde(default)]
    pub cmdline: Option<Vec<String>>,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    #[serde(default)]
    pub cwd_deleted: bool,
    #[serde(default)]
    pub user: Option<String>,
    #[serde(default)]
    pub uid: Option<u32>,
    #[serde(default)]
    pub pgid: Option<u32>,
    #[serde(default)]
    pub sid: Option<u32>,
    #[serde(default)]
    pub tty: Option<String>,
    /// Marker variable name, plus its value only for variables a rule needs (TERM_PROGRAM).
    /// Scenario files may write a bare name or a `[name, value]` pair.
    #[serde(default, deserialize_with = "markers")]
    pub env_markers: Vec<(String, Option<String>)>,
    #[serde(default)]
    pub cgroup: Option<String>,
    #[serde(default, with = "humantime_serde")]
    pub cpu_time: Option<Duration>,
    #[serde(default)]
    pub rss_bytes: Option<u64>,
    #[serde(default)]
    pub restricted: Restricted,
}

impl RawProcess {
    pub fn key(&self) -> ProcKey {
        ProcKey {
            pid: self.pid,
            start_raw: self.start_raw,
        }
    }
}

fn markers<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<(String, Option<String>)>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum M {
        Name(String),
        Pair(String, String),
    }
    Ok(Vec::<M>::deserialize(d)?
        .into_iter()
        .map(|m| match m {
            M::Name(n) => (n, None),
            M::Pair(n, v) => (n, Some(v)),
        })
        .collect())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawContainer {
    pub id: ContainerId,
    pub engine: EngineKind,
    pub endpoint: String,
    pub name: String,
    pub image: String,
    pub state: String,
    #[serde(with = "humantime_serde")]
    pub created_at: SystemTime,
    #[serde(default, with = "humantime_serde")]
    pub started_at: Option<SystemTime>,
    #[serde(default)]
    pub compose: Option<Compose>,
    #[serde(default)]
    pub ports: Vec<PublishedPort>,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    /// Engine restart policy name (`no`, `always`, `unless-stopped`, `on-failure`).
    #[serde(default)]
    pub restart_policy: Option<String>,
}

/// Established connections on a local port for one holder, with the age of the last data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawConnCount {
    pub protocol: Protocol,
    pub local_port: u16,
    #[serde(default)]
    pub holder: Option<ProcKey>,
    pub established: u32,
    #[serde(default, with = "humantime_serde")]
    pub last_data_age: Option<Duration>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterfaceKind {
    Loopback,
    Ethernet,
    Wifi,
    Vpn,
    Bridge,
    Virtual,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Interface {
    pub name: String,
    pub addrs: Vec<IpAddr>,
    pub up: bool,
    #[serde(default)]
    pub kind_hint: Option<InterfaceKind>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WslInfo {
    pub version: u8,
    #[serde(default)]
    pub distro: Option<String>,
    #[serde(default)]
    pub networking: WslNetworking,
}

/// WSL2 networking mode (spec 3.5). `Unknown` when `wslinfo` is missing or says something else.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WslNetworking {
    Nat,
    Mirrored,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostInfo {
    pub hostname: String,
    pub os: String,
    #[serde(default)]
    pub wsl: Option<WslInfo>,
    #[serde(default)]
    pub elevated: bool,
    #[serde(default)]
    pub uid: Option<u32>,
    /// The user devports runs as when there is no numeric uid: the SID on Windows, in the
    /// same form as `RawProcess::user` there. Ownership checks use it when `uid` is unknown.
    #[serde(default)]
    pub user: Option<String>,
    /// The machine architecture (`aarch64` under Rosetta too). `None` means this build's.
    #[serde(default)]
    pub arch: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagLevel {
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub code: String,
    pub level: DiagLevel,
    pub message: String,
    #[serde(default)]
    pub hint: Option<String>,
}
