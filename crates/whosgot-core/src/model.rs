//! Model types (spec 3.2): what enrichers build and what every front end sees.
//! Field names match the JSON schema in spec section 6.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::raw::{Diagnostic, HostInfo, Interface};

/// Identity of a process that survives PID reuse. `start_raw` is the OS-native start stamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ProcKey {
    pub pid: u32,
    pub start_raw: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    Tcp,
    Udp,
}

impl Protocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Protocol::Tcp => "tcp",
            Protocol::Udp => "udp",
        }
    }
}

/// Opaque to consumers, stable for the life of the listener.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ListenerId(pub String);

impl ListenerId {
    /// `tcp:3212:48811:1796738531` with a process, `tcp:3000:c:4f2a9c1e` for an engine-only row
    /// (first 8 characters of the container id). A process wins over a container.
    pub fn new(
        proto: Protocol,
        port: u16,
        process: Option<&ProcKey>,
        container: Option<&str>,
    ) -> Self {
        let p = proto.as_str();
        Self(match (process, container) {
            (Some(k), _) => format!("{p}:{port}:{}:{}", k.pid, k.start_raw),
            (None, Some(c)) => format!("{p}:{port}:c:{}", c.chars().take(8).collect::<String>()),
            (None, None) => format!("{p}:{port}:u:unknown"),
        })
    }

    /// Owner-unknown row where the OS still told us the uid: `tcp:3000:u:0`.
    pub fn owner_unknown(proto: Protocol, port: u16, uid: Option<u32>) -> Self {
        let uid = uid.map_or_else(|| "unknown".to_string(), |u| u.to_string());
        Self(format!("{}:{port}:u:{uid}", proto.as_str()))
    }
}

/// Uid on Unix, SID string on Windows.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Uid(pub String);

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ContainerId(pub String);

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProjectId(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListenerSource {
    Os,
    Engine,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BindScope {
    Loopback,
    Wildcard,
    Lan,
    Public,
    Vpn,
    Bridge,
    LinkLocal,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bind {
    pub address: IpAddr,
    pub interface: Option<String>,
    pub scope: BindScope,
    pub v6_only: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Category {
    DevServer,
    Database,
    Container,
    Tunnel,
    ToolInternal,
    System,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    High,
    Medium,
    Low,
}

/// A fact a probe can be refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    StartTime,
    Title,
    Exe,
    Cmdline,
    Cwd,
    User,
    Uid,
    Pgid,
    Sid,
    Tty,
    EnvMarkers,
    Cgroup,
    CpuTime,
    Rss,
    Holders,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestrictCause {
    OtherUser,
    ProtectedProcess,
    Hidepid,
    Sandbox,
    EngineDenied,
    Unsupported,
    /// The holder exited while whosgot was reading it.
    Vanished,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Restricted {
    #[serde(default)]
    pub is_restricted: bool,
    #[serde(default)]
    pub missing: Vec<Field>,
    #[serde(default)]
    pub cause: Option<RestrictCause>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceManager {
    Systemd,
    Launchd,
    WindowsService,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServiceUnit {
    pub manager: ServiceManager,
    pub unit: String,
    pub user_scope: bool,
}

/// Advisory port reservation (spec 7.3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lease {
    pub holder: String,
    pub purpose: Option<String>,
    #[serde(with = "humantime_serde")]
    pub expires_at: SystemTime,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Listener {
    pub id: ListenerId,
    pub protocol: Protocol,
    pub port: u16,
    pub binds: Vec<Bind>,
    pub source: ListenerSource,
    pub process: Option<ProcKey>,
    pub holders: Vec<ProcKey>,
    pub owner_uid: Option<Uid>,
    pub restricted: Restricted,
    pub container: Option<ContainerId>,
    pub project: Option<ProjectId>,
    pub framework: Option<Framework>,
    pub origin: Origin,
    pub exposure: Exposure,
    pub activity: Activity,
    pub staleness: Staleness,
    pub category: Category,
    pub hidden_by_default: bool,
    /// Visible, but started by a tool (an editor's or agent's helper in a project): stops that
    /// select by filter or take every row leave it out unless the user asks for all rows.
    pub skip_in_bulk: bool,
    pub url: Option<String>,
    pub service: Option<ServiceUnit>,
    pub lease: Option<Lease>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Process {
    pub key: ProcKey,
    #[serde(with = "humantime_serde")]
    pub started_at: SystemTime,
    pub ppid: Option<u32>,
    pub name: String,
    pub title: Option<String>,
    pub exe: Option<PathBuf>,
    pub exe_deleted: bool,
    pub cmdline: Option<Vec<String>>,
    pub cwd: Option<PathBuf>,
    pub cwd_deleted: bool,
    pub user: Option<String>,
    pub uid: Option<Uid>,
    pub pgid: Option<u32>,
    pub sid: Option<u32>,
    pub tty: Option<String>,
    /// Names of matched marker variables only, never values.
    pub env_markers: Vec<String>,
    /// Values of the few variables a rule keys on (`TERM_PROGRAM`, ...). Memory only: never
    /// serialised, never written to the ledger, JSON or MCP output.
    #[serde(skip)]
    pub marker_values: Vec<(String, String)>,
    pub cgroup: Option<String>,
    #[serde(with = "humantime_serde")]
    pub cpu_time: Option<Duration>,
    pub cpu_percent: Option<f32>,
    pub rss_bytes: Option<u64>,
    pub restricted: Restricted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VcsKind {
    Git,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Vcs {
    pub kind: VcsKind,
    pub branch: Option<String>,
    pub worktree: Option<String>,
    pub main_root: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectSource {
    Cwd,
    ScriptPath,
    ExePath,
    ContainerLabel,
    Config,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    pub root: PathBuf,
    pub package_path: Option<PathBuf>,
    pub markers: Vec<String>,
    pub vcs: Option<Vcs>,
    pub source: ProjectSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FrameworkKind {
    WebDevServer,
    Backend,
    Database,
    Cache,
    Proxy,
    Tool,
    Notebook,
    Other,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Framework {
    pub id: String,
    pub name: String,
    pub version: Option<String>,
    pub kind: FrameworkKind,
    pub evidence: Vec<String>,
    pub confidence: Confidence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineKind {
    Docker,
    Podman,
    Other,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Compose {
    pub project: String,
    pub service: String,
    pub working_dir: Option<PathBuf>,
    #[serde(default)]
    pub config_files: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PublishedPort {
    pub host_ip: IpAddr,
    pub host_port: u16,
    pub container_port: u16,
    pub protocol: Protocol,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Container {
    pub id: ContainerId,
    pub engine: EngineKind,
    pub endpoint: String,
    pub name: String,
    pub image: String,
    pub state: String,
    #[serde(with = "humantime_serde")]
    pub created_at: SystemTime,
    #[serde(with = "humantime_serde")]
    pub started_at: Option<SystemTime>,
    pub compose: Option<Compose>,
    pub ports: Vec<PublishedPort>,
    pub labels_subset: BTreeMap<String, String>,
    #[serde(default)]
    pub restart_policy: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OriginKind {
    Agent,
    Ide,
    Terminal,
    Multiplexer,
    Service,
    Container,
    Ssh,
    Ci,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceType {
    Env,
    Ancestor,
    Cgroup,
    Label,
    Lease,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Evidence {
    #[serde(rename = "type")]
    pub kind: EvidenceType,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub root: ProcKey,
    pub alive: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Origin {
    pub kind: OriginKind,
    pub id: Option<String>,
    pub name: Option<String>,
    pub via: Vec<String>,
    pub confidence: Confidence,
    pub evidence: Vec<Evidence>,
    pub session: Option<Session>,
    pub orphaned: bool,
    pub chain: Vec<ProcKey>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExposureLevel {
    Loopback,
    Host,
    Lan,
    Vpn,
    Public,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FirewallHint {
    On,
    Off,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Exposure {
    pub level: ExposureLevel,
    pub wildcard: bool,
    pub reachable: Vec<IpAddr>,
    pub firewall: FirewallHint,
    pub notes: Vec<String>,
    /// The UI should warn: level at or above `[exposure] warn_on` and not only on trusted
    /// interfaces or networks.
    #[serde(default)]
    pub warn: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Activity {
    pub connections: Option<u32>,
    #[serde(with = "humantime_serde")]
    pub last_active_at: Option<SystemTime>,
    #[serde(with = "humantime_serde")]
    pub observed_since: Option<SystemTime>,
    pub samples: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Active,
    Idle,
    Stale,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StaleReason {
    NoConnectionsFor(#[serde(with = "humantime_serde")] Duration),
    NoCpuFor(#[serde(with = "humantime_serde")] Duration),
    Orphaned,
    CwdDeleted,
    WorktreeGone,
    ExeDeleted,
    LowLifetimeCpu,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Staleness {
    pub verdict: Verdict,
    #[serde(with = "humantime_serde")]
    pub idle_for: Option<Duration>,
    pub confidence: Confidence,
    pub reasons: Vec<StaleReason>,
}

/// Immutable result of one refresh. Processes are a list here (JSON maps need string keys);
/// look them up by `Process::key`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    #[serde(with = "humantime_serde")]
    pub taken_at: SystemTime,
    pub host: HostInfo,
    pub interfaces: Vec<Interface>,
    pub listeners: Vec<Listener>,
    pub processes: Vec<Process>,
    pub projects: Vec<Project>,
    pub containers: Vec<Container>,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SnapshotDelta {
    pub added: Vec<ListenerId>,
    pub removed: Vec<ListenerId>,
    pub changed: Vec<ListenerId>,
}

impl Origin {
    /// Nothing known yet; the origin enricher replaces this.
    pub fn unknown() -> Self {
        Self {
            kind: OriginKind::Unknown,
            id: None,
            name: None,
            via: Vec::new(),
            confidence: Confidence::Low,
            evidence: Vec::new(),
            session: None,
            orphaned: false,
            chain: Vec::new(),
        }
    }
}

impl Staleness {
    /// Nothing known yet; the staleness enricher replaces this.
    pub fn unknown() -> Self {
        Self {
            verdict: Verdict::Unknown,
            idle_for: None,
            confidence: Confidence::Low,
            reasons: Vec::new(),
        }
    }
}
