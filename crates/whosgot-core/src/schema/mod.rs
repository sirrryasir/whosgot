//! JSON schema v1 (spec section 6): the documents every front end prints.
//!
//! Rules: every key is always present (unknown is `null`, empty is `[]`), enum values are
//! lower-case kebab strings and consumers must tolerate new ones, so enums are plain strings
//! here. Changes within v1 are additive only.

pub mod redact;
pub mod sanitize;

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, SystemTime};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::model::{
    Container, Listener, ListenerId, ListenerSource, ProcKey, Process, Project, Snapshot,
    StaleReason, Verdict,
};
use crate::raw::{Diagnostic, WslNetworking};

pub const SCHEMA_ID: &str = "whosgot/v1";

/// What to emit and how.
#[derive(Debug, Clone)]
pub struct DocOptions {
    /// Redact command lines (spec 6.4). Only the CLI may turn this off.
    pub redact: bool,
    pub tool_version: String,
    /// What a stop would do now, per listener, filled in by the stop planner. Missing is `null`.
    pub stop: BTreeMap<ListenerId, StopHintDoc>,
}

impl Default for DocOptions {
    fn default() -> Self {
        Self {
            redact: true,
            tool_version: env!("CARGO_PKG_VERSION").into(),
            stop: BTreeMap::new(),
        }
    }
}

// ---------------------------------------------------------------- shared pieces

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ToolDoc {
    pub name: String,
    pub version: String,
}

/// `schema`, `generated_at` and `tool`, flattened into every document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Header {
    /// Always `whosgot/v1`.
    #[schemars(extend("const" = "whosgot/v1"))]
    pub schema: String,
    /// RFC 3339, UTC.
    pub generated_at: String,
    pub tool: ToolDoc,
}

impl Header {
    pub fn new(at: SystemTime, opts: &DocOptions) -> Self {
        Self {
            schema: SCHEMA_ID.into(),
            generated_at: ts(at),
            tool: ToolDoc {
                name: "whosgot".into(),
                version: opts.tool_version.clone(),
            },
        }
    }
}

fn ts(t: SystemTime) -> String {
    humantime::format_rfc3339_seconds(t).to_string()
}

/// Lower-case kebab form of a serde enum value.
fn tag<T: Serialize>(v: &T) -> String {
    match serde_json::to_value(v) {
        Ok(serde_json::Value::String(s)) => s.replace('_', "-"),
        _ => String::new(),
    }
}

fn secs(d: Duration) -> u64 {
    d.as_secs()
}

fn path(p: &Path) -> (String, bool) {
    (sanitize::text(&p.to_string_lossy()), p.to_str().is_none())
}

// ---------------------------------------------------------------- snapshot document

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WslDoc {
    pub version: u8,
    /// Kept from the first schema revision: true when `networking` is `mirrored`.
    pub mirrored: bool,
    pub distro: Option<String>,
    /// `nat`, `mirrored` or `unknown`.
    pub networking: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HostDoc {
    pub os: String,
    pub os_version: Option<String>,
    pub arch: Option<String>,
    pub hostname: String,
    pub user: Option<String>,
    pub elevated: bool,
    pub wsl: Option<WslDoc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SummaryDoc {
    pub total: u32,
    pub shown: u32,
    pub hidden: u32,
    pub stale: u32,
    pub exposed: u32,
    pub restricted: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DiagnosticDoc {
    pub code: String,
    pub level: String,
    pub message: String,
    pub hint: Option<String>,
}

impl From<&Diagnostic> for DiagnosticDoc {
    fn from(d: &Diagnostic) -> Self {
        Self {
            code: d.code.clone(),
            level: tag(&d.level),
            message: sanitize::text(&d.message),
            hint: d.hint.as_deref().map(sanitize::text),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SnapshotDoc {
    #[serde(flatten)]
    pub header: Header,
    pub host: HostDoc,
    pub summary: SummaryDoc,
    pub listeners: Vec<ListenerDoc>,
    pub diagnostics: Vec<DiagnosticDoc>,
}

impl SnapshotDoc {
    pub fn from_snapshot(snap: &Snapshot, opts: &DocOptions) -> Self {
        let listeners: Vec<ListenerDoc> = snap
            .listeners
            .iter()
            .map(|l| ListenerDoc::from_listener(snap, l, opts))
            .collect();
        let count =
            |f: &dyn Fn(&Listener) -> bool| snap.listeners.iter().filter(|l| f(l)).count() as u32;
        let total = listeners.len() as u32;
        let hidden = count(&|l| l.hidden_by_default);
        let user = snap
            .host
            .uid
            .and_then(|u| {
                snap.processes
                    .iter()
                    .find(|p| p.uid.as_ref().is_some_and(|x| x.0 == u.to_string()))
            })
            .and_then(|p| p.user.clone());
        Self {
            header: Header::new(snap.taken_at, opts),
            host: HostDoc {
                os: snap.host.os.clone(),
                os_version: None,
                arch: snap
                    .host
                    .arch
                    .clone()
                    .or_else(|| Some(std::env::consts::ARCH.into())),
                hostname: sanitize::text(&snap.host.hostname),
                user,
                elevated: snap.host.elevated,
                wsl: snap.host.wsl.as_ref().map(|w| WslDoc {
                    version: w.version,
                    mirrored: w.networking == WslNetworking::Mirrored,
                    distro: w.distro.as_deref().map(sanitize::text),
                    networking: match w.networking {
                        WslNetworking::Nat => "nat",
                        WslNetworking::Mirrored => "mirrored",
                        WslNetworking::Unknown => "unknown",
                    }
                    .into(),
                }),
            },
            summary: SummaryDoc {
                total,
                shown: total - hidden,
                hidden,
                stale: count(&|l| l.staleness.verdict == Verdict::Stale),
                exposed: count(&|l| {
                    matches!(tag(&l.exposure.level).as_str(), "lan" | "vpn" | "public")
                }),
                restricted: count(&|l| {
                    l.restricted.is_restricted
                        || (l.process.is_none() && l.source != ListenerSource::Engine)
                }),
            },
            listeners,
            diagnostics: snap.diagnostics.iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct BindDoc {
    pub address: String,
    pub family: String,
    pub interface: Option<String>,
    pub scope: String,
    pub v6_only: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct OwnerDoc {
    pub uid: String,
    pub user: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RestrictedDoc {
    pub is_restricted: bool,
    pub missing: Vec<String>,
    /// `other_user`, `protected_process`, `hidepid`, `sandbox`, `engine_denied`, `unsupported`
    /// or `vanished` (the holder exited while it was being read).
    pub cause: Option<String>,
}

impl From<&crate::model::Restricted> for RestrictedDoc {
    fn from(r: &crate::model::Restricted) -> Self {
        Self {
            is_restricted: r.is_restricted,
            missing: r.missing.iter().map(tag).collect(),
            cause: r.cause.as_ref().map(tag),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProcessDoc {
    pub pid: u32,
    pub started_at: String,
    pub ppid: Option<u32>,
    pub name: String,
    pub title: Option<String>,
    pub exe: Option<String>,
    pub exe_deleted: bool,
    pub cmdline: Option<Vec<String>>,
    pub cmdline_redacted: bool,
    pub cwd: Option<String>,
    pub cwd_deleted: bool,
    pub path_lossy: bool,
    pub user: Option<String>,
    pub uid: Option<String>,
    pub pgid: Option<u32>,
    pub tty: Option<String>,
    pub cpu_percent: Option<f32>,
    pub cpu_time_secs: Option<u64>,
    pub rss_bytes: Option<u64>,
    pub holders: Vec<u32>,
    pub restricted: RestrictedDoc,
}

/// Node options that take the next word as their value when written without `=`.
const NODE_VALUE_OPTIONS: &[&str] = &[
    "-r",
    "--require",
    "--import",
    "--loader",
    "--experimental-loader",
    "-C",
    "--conditions",
    "--env-file",
    "--env-file-if-exists",
    "--watch-path",
    "--inspect-port",
    "--debug-port",
    "--title",
    "--disable-warning",
    "--unhandled-rejections",
    "--dns-result-order",
    "--max-http-header-size",
    "--openssl-config",
    "--icu-data-dir",
];

/// Node options without a value that servers are commonly started with.
const NODE_SWITCHES: &[&str] = &[
    "--inspect",
    "--inspect-brk",
    "--inspect-wait",
    "--watch",
    "--watch-preserve-output",
    "--enable-source-maps",
    "--preserve-symlinks",
    "--preserve-symlinks-main",
    "--experimental-strip-types",
    "--experimental-transform-types",
    "--experimental-vm-modules",
    "--expose-gc",
    "--permission",
    "--trace-deprecation",
    "--trace-uncaught",
    "--trace-warnings",
    "--throw-deprecation",
    "--pending-deprecation",
    "--use-openssl-ca",
    "--use-system-ca",
    "--cpu-prof",
    "--heap-prof",
    "--prof",
    "--test",
];

fn node_script(path: Option<&String>) -> String {
    path.and_then(|p| p.split(['/', '\\']).rfind(|s| !s.is_empty()))
        .map_or_else(|| "node".into(), |s| format!("node {s}"))
}

impl ProcessDoc {
    /// The name to show a person when no framework is known. A Node process reports its main
    /// thread (`node-MainThread`) or just `node`: the script says more.
    pub fn label(&self) -> String {
        if !matches!(self.name.as_str(), "node" | "node.exe" | "node-MainThread") {
            return self.name.clone();
        }
        let mut args = self.cmdline.iter().flatten().skip(1);
        while let Some(a) = args.next() {
            match a.as_str() {
                // Inline code, a package script or stdin is not a name.
                "-" | "-e" | "--eval" | "-p" | "--print" | "-pe" | "--run" => break,
                "--" => return node_script(args.next()),
                a if NODE_VALUE_OPTIONS.contains(&a) => {
                    args.next();
                }
                a if a.starts_with("--no-")
                    || a.contains('=') && a.starts_with('-')
                    || NODE_SWITCHES.contains(&a) => {}
                // Not known here: the next word may be its value, so it is not taken as the script.
                a if a.starts_with('-') => {
                    if args.clone().next().is_some_and(|n| !n.starts_with('-')) {
                        break;
                    }
                }
                _ => return node_script(Some(a)),
            }
        }
        node_script(None)
    }

    fn new(p: &Process, holders: &[ProcKey], opts: &DocOptions) -> Self {
        let exe = p.exe.as_deref().map(path);
        let cwd = p.cwd.as_deref().map(path);
        let (cmdline, cmdline_redacted) = match &p.cmdline {
            None => (None, false),
            Some(args) => {
                let clean: Vec<String> = args.iter().map(|a| sanitize::text(a)).collect();
                if opts.redact {
                    let red = redact::command_line(&clean);
                    let changed = red != clean;
                    (Some(red), changed)
                } else {
                    (Some(clean), false)
                }
            }
        };
        Self {
            pid: p.key.pid,
            started_at: ts(p.started_at),
            ppid: p.ppid,
            name: sanitize::text(&p.name),
            title: p.title.as_deref().map(|t| {
                let t = sanitize::text(t);
                if opts.redact { redact::text(&t) } else { t }
            }),
            path_lossy: exe.as_ref().is_some_and(|e| e.1) || cwd.as_ref().is_some_and(|c| c.1),
            exe: exe.map(|e| e.0),
            exe_deleted: p.exe_deleted,
            cmdline,
            cmdline_redacted,
            cwd: cwd.map(|c| c.0),
            cwd_deleted: p.cwd_deleted,
            user: p.user.as_deref().map(sanitize::text),
            uid: p.uid.as_ref().map(|u| u.0.clone()),
            pgid: p.pgid,
            tty: p.tty.as_deref().map(sanitize::text),
            cpu_percent: p.cpu_percent,
            cpu_time_secs: p.cpu_time.map(secs),
            rss_bytes: p.rss_bytes,
            holders: holders.iter().map(|k| k.pid).collect(),
            restricted: (&p.restricted).into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct VcsDoc {
    pub kind: String,
    pub branch: Option<String>,
    pub worktree: Option<String>,
    pub main_root: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProjectDoc {
    pub name: String,
    pub display_name: String,
    pub root: String,
    pub package_path: Option<String>,
    pub path_lossy: bool,
    pub markers: Vec<String>,
    pub vcs: Option<VcsDoc>,
    pub source: String,
}

impl ProjectDoc {
    fn new(p: &Project) -> Self {
        let name = sanitize::text(&p.name);
        let worktree = p.vcs.as_ref().and_then(|v| v.worktree.as_deref());
        let (root, lossy) = path(&p.root);
        Self {
            display_name: worktree
                .map_or_else(|| name.clone(), |w| format!("{name}@{}", sanitize::text(w))),
            name,
            root,
            path_lossy: lossy
                || p.package_path
                    .as_deref()
                    .is_some_and(|x| x.to_str().is_none()),
            package_path: p.package_path.as_deref().map(|x| path(x).0),
            markers: p.markers.iter().map(|m| sanitize::text(m)).collect(),
            vcs: p.vcs.as_ref().map(|v| VcsDoc {
                kind: tag(&v.kind),
                branch: v.branch.as_deref().map(sanitize::text),
                worktree: v.worktree.as_deref().map(sanitize::text),
                main_root: v.main_root.as_deref().map(|x| path(x).0),
            }),
            source: tag(&p.source),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FrameworkDoc {
    pub id: String,
    pub name: String,
    pub version: Option<String>,
    pub kind: String,
    pub confidence: String,
    pub evidence: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ComposeDoc {
    pub project: String,
    pub service: String,
    pub working_dir: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PublishedDoc {
    pub host_ip: String,
    pub host_port: u16,
    pub container_port: u16,
    pub protocol: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ContainerDoc {
    pub id: String,
    pub name: String,
    pub image: String,
    pub engine: String,
    pub state: String,
    pub started_at: Option<String>,
    pub compose: Option<ComposeDoc>,
    pub published: Vec<PublishedDoc>,
}

impl ContainerDoc {
    fn new(c: &Container) -> Self {
        Self {
            id: c.id.0.clone(),
            name: sanitize::text(&c.name),
            image: sanitize::text(&c.image),
            engine: tag(&c.engine),
            state: sanitize::text(&c.state),
            started_at: c.started_at.map(ts),
            compose: c.compose.as_ref().map(|k| ComposeDoc {
                project: sanitize::text(&k.project),
                service: sanitize::text(&k.service),
                working_dir: k.working_dir.as_deref().map(|x| path(x).0),
            }),
            published: c
                .ports
                .iter()
                .map(|p| PublishedDoc {
                    host_ip: p.host_ip.to_string(),
                    host_port: p.host_port,
                    container_port: p.container_port,
                    protocol: tag(&p.protocol),
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EvidenceDoc {
    #[serde(rename = "type")]
    pub kind: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SessionDoc {
    pub root_pid: u32,
    pub root_started_at: Option<String>,
    pub alive: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ChainDoc {
    pub pid: u32,
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct OriginDoc {
    pub kind: String,
    pub id: Option<String>,
    pub name: Option<String>,
    pub via: Vec<String>,
    pub confidence: String,
    /// Names of matched marker variables only, never values.
    pub evidence: Vec<EvidenceDoc>,
    pub session: Option<SessionDoc>,
    pub orphaned: bool,
    pub chain: Vec<ChainDoc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ExposureDoc {
    pub level: String,
    pub wildcard: bool,
    pub reachable: Vec<String>,
    pub firewall: String,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ActivityDoc {
    pub connections: Option<u32>,
    pub last_active_at: Option<String>,
    pub observed_since: Option<String>,
    pub samples: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ReasonDoc {
    pub code: String,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StalenessDoc {
    pub verdict: String,
    pub idle_secs: Option<u64>,
    pub confidence: String,
    pub reasons: Vec<ReasonDoc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ServiceDoc {
    pub manager: String,
    pub unit: String,
    pub scope: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LeaseDoc {
    pub holder: String,
    pub purpose: Option<String>,
    pub expires_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RefusalDoc {
    /// One of the refusal codes of spec 9.6 (`crate::stop::RefusalCode::as_str`).
    #[schemars(extend("enum" = [
        "rules-unavailable", "unknown-owner", "self", "init", "critical", "protected",
        "boundary", "service-managed", "system-port", "other-user", "needs-elevation",
        "out-of-scope", "too-many"
    ]))]
    pub code: String,
    pub message: String,
}

/// What a stop would do right now (spec 6.2 `stop`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StopHintDoc {
    pub allowed: bool,
    /// `process-tree`, `process-group`, `process`, `container` or `none`.
    pub method: String,
    pub pids: Vec<u32>,
    pub container: Option<String>,
    pub needs_force: bool,
    pub refusal: Option<RefusalDoc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ListenerDoc {
    pub id: String,
    pub protocol: String,
    pub port: u16,
    pub source: String,
    pub binds: Vec<BindDoc>,
    pub url: Option<String>,
    pub category: String,
    pub hidden_by_default: bool,
    pub uptime_secs: Option<u64>,
    pub owner: Option<OwnerDoc>,
    pub process: Option<ProcessDoc>,
    pub project: Option<ProjectDoc>,
    pub framework: Option<FrameworkDoc>,
    pub container: Option<ContainerDoc>,
    pub origin: OriginDoc,
    pub exposure: ExposureDoc,
    pub activity: ActivityDoc,
    pub staleness: StalenessDoc,
    pub service: Option<ServiceDoc>,
    pub lease: Option<LeaseDoc>,
    /// `null` until a stop plan is attached through `DocOptions::stop`.
    pub stop: Option<StopHintDoc>,
}

impl ListenerDoc {
    pub fn from_listener(snap: &Snapshot, l: &Listener, opts: &DocOptions) -> Self {
        let proc_of = |k: &ProcKey| snap.processes.iter().find(|p| p.key == *k);
        let process = l.process.as_ref().and_then(proc_of);
        let owner = l.owner_uid.as_ref().map(|u| OwnerDoc {
            uid: u.0.clone(),
            user: snap
                .processes
                .iter()
                .find(|p| p.uid.as_ref() == Some(u) && p.user.is_some())
                .and_then(|p| p.user.as_deref().map(sanitize::text)),
        });
        let o = &l.origin;
        Self {
            id: l.id.0.clone(),
            protocol: tag(&l.protocol),
            port: l.port,
            source: tag(&l.source),
            binds: l
                .binds
                .iter()
                .map(|b| BindDoc {
                    address: b.address.to_string(),
                    family: if b.address.is_ipv4() { "ipv4" } else { "ipv6" }.into(),
                    interface: b.interface.clone(),
                    scope: tag(&b.scope),
                    v6_only: b.v6_only,
                })
                .collect(),
            url: l.url.clone(),
            category: tag(&l.category),
            hidden_by_default: l.hidden_by_default,
            uptime_secs: process
                .and_then(|p| snap.taken_at.duration_since(p.started_at).ok())
                .map(secs),
            owner,
            process: process.map(|p| ProcessDoc::new(p, &l.holders, opts)),
            project: l
                .project
                .as_ref()
                .and_then(|id| snap.projects.iter().find(|p| p.id == *id))
                .map(ProjectDoc::new),
            framework: l.framework.as_ref().map(|f| FrameworkDoc {
                id: f.id.clone(),
                name: sanitize::text(&f.name),
                version: f.version.as_deref().map(sanitize::text),
                kind: tag(&f.kind),
                confidence: tag(&f.confidence),
                evidence: f.evidence.iter().map(|e| sanitize::text(e)).collect(),
            }),
            container: l
                .container
                .as_ref()
                .and_then(|id| snap.containers.iter().find(|c| c.id == *id))
                .map(ContainerDoc::new),
            origin: OriginDoc {
                kind: tag(&o.kind),
                id: o.id.clone(),
                name: o.name.as_deref().map(sanitize::text),
                via: o.via.iter().map(|v| sanitize::text(v)).collect(),
                confidence: tag(&o.confidence),
                evidence: o
                    .evidence
                    .iter()
                    .map(|e| EvidenceDoc {
                        kind: tag(&e.kind),
                        detail: sanitize::text(&e.detail),
                    })
                    .collect(),
                session: o.session.as_ref().map(|s| SessionDoc {
                    root_pid: s.root.pid,
                    root_started_at: proc_of(&s.root).map(|p| ts(p.started_at)),
                    alive: s.alive,
                }),
                orphaned: o.orphaned,
                chain: o
                    .chain
                    .iter()
                    .map(|k| ChainDoc {
                        pid: k.pid,
                        name: proc_of(k).map(|p| sanitize::text(&p.name)),
                    })
                    .collect(),
            },
            exposure: ExposureDoc {
                level: tag(&l.exposure.level),
                wildcard: l.exposure.wildcard,
                reachable: l
                    .exposure
                    .reachable
                    .iter()
                    .map(ToString::to_string)
                    .collect(),
                firewall: tag(&l.exposure.firewall),
                notes: l.exposure.notes.iter().map(|n| sanitize::text(n)).collect(),
            },
            activity: ActivityDoc {
                connections: l.activity.connections,
                last_active_at: l.activity.last_active_at.map(ts),
                observed_since: l.activity.observed_since.map(ts),
                samples: l.activity.samples,
            },
            staleness: StalenessDoc {
                verdict: tag(&l.staleness.verdict),
                idle_secs: l.staleness.idle_for.map(secs),
                confidence: tag(&l.staleness.confidence),
                reasons: l.staleness.reasons.iter().map(reason).collect(),
            },
            service: l.service.as_ref().map(|s| ServiceDoc {
                manager: tag(&s.manager),
                unit: sanitize::text(&s.unit),
                scope: if s.user_scope { "user" } else { "system" }.into(),
            }),
            lease: l.lease.as_ref().map(|x| LeaseDoc {
                holder: sanitize::text(&x.holder),
                purpose: x.purpose.as_deref().map(sanitize::text),
                expires_at: ts(x.expires_at),
            }),
            stop: opts.stop.get(&l.id).cloned(),
        }
    }
}

fn reason(r: &StaleReason) -> ReasonDoc {
    let fmt =
        |d: &Duration| humantime::format_duration(Duration::from_secs(d.as_secs())).to_string();
    let (code, detail) = match r {
        StaleReason::NoConnectionsFor(d) => ("no-connections", Some(fmt(d))),
        StaleReason::NoCpuFor(d) => ("no-cpu", Some(fmt(d))),
        StaleReason::Orphaned => ("orphaned", None),
        StaleReason::CwdDeleted => ("cwd-deleted", None),
        StaleReason::WorktreeGone => ("worktree-gone", None),
        StaleReason::ExeDeleted => ("exe-deleted", None),
        StaleReason::LowLifetimeCpu => ("low-lifetime-cpu", None),
    };
    ReasonDoc {
        code: code.into(),
        detail,
    }
}

// ---------------------------------------------------------------- MCP compact record (7.1)

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CompactListener {
    pub id: String,
    pub port: u16,
    pub protocol: String,
    /// Framework name and major version, for example `Next.js 16`.
    pub app: Option<String>,
    pub project: Option<String>,
    pub project_root: Option<String>,
    pub origin: String,
    pub started_by_caller: bool,
    pub orphaned: bool,
    pub uptime_secs: Option<u64>,
    pub state: String,
    pub connections: Option<u32>,
    pub exposure: String,
    pub container: Option<String>,
    pub pid: Option<u32>,
    pub url: Option<String>,
    pub stoppable: bool,
}

impl CompactListener {
    pub fn new(l: &ListenerDoc, started_by_caller: bool) -> Self {
        let app = l.framework.as_ref().map(|f| {
            let major = f.version.as_deref().and_then(|v| v.split('.').next());
            major.map_or_else(|| f.name.clone(), |m| format!("{} {m}", f.name))
        });
        Self {
            id: l.id.clone(),
            port: l.port,
            protocol: l.protocol.clone(),
            app,
            project: l.project.as_ref().map(|p| p.name.clone()),
            project_root: l.project.as_ref().map(|p| p.root.clone()),
            origin: l.origin.id.clone().unwrap_or_else(|| l.origin.kind.clone()),
            started_by_caller,
            orphaned: l.origin.orphaned,
            uptime_secs: l.uptime_secs,
            state: l.staleness.verdict.clone(),
            connections: l.activity.connections,
            exposure: l.exposure.level.clone(),
            container: l.container.as_ref().map(|c| c.name.clone()),
            pid: l.process.as_ref().map(|p| p.pid),
            url: l.url.clone(),
            stoppable: l.stop.as_ref().is_some_and(|s| s.allowed),
        }
    }
}

// ---------------------------------------------------------------- other documents (6.3)

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WhoResult {
    pub port: u16,
    pub protocol: String,
    pub free: bool,
    pub listener: Option<ListenerDoc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WhoDoc {
    #[serde(flatten)]
    pub header: Header,
    pub results: Vec<WhoResult>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RangeDoc {
    pub from: u16,
    pub to: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FindFreeLease {
    pub expires_at: String,
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FindFreeDoc {
    #[serde(flatten)]
    pub header: Header,
    pub ports: Vec<u16>,
    pub range: RangeDoc,
    pub lease: Option<FindFreeLease>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LeaseEntryDoc {
    pub port: u16,
    pub holder: String,
    pub label: Option<String>,
    pub expires_at: String,
}

/// `whosgot leases --json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LeasesDoc {
    #[serde(flatten)]
    pub header: Header,
    pub leases: Vec<LeaseEntryDoc>,
}

/// `whosgot leases release <port> --json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LeaseReleaseDoc {
    #[serde(flatten)]
    pub header: Header,
    pub port: u16,
    pub released: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PlanProcessDoc {
    pub pid: u32,
    pub name: String,
    pub cmdline: Option<Vec<String>>,
    /// `launcher` or `listener`.
    pub role: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StepDoc {
    /// `signal` or `wait`.
    pub action: String,
    pub signal: Option<String>,
    pub secs: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PlanUnitDoc {
    pub listener_ids: Vec<String>,
    pub ports: Vec<u16>,
    pub method: String,
    pub processes: Vec<PlanProcessDoc>,
    pub container: Option<String>,
    pub steps: Vec<StepDoc>,
    pub warnings: Vec<String>,
    pub refusal: Option<RefusalDoc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PlanDoc {
    pub id: String,
    pub expires_at: String,
    pub units: Vec<PlanUnitDoc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ReportUnitDoc {
    pub ports: Vec<u16>,
    /// `stopped`, `already-gone`, `refused`, `failed`, `respawned` or `unknown` (every check of
    /// the port failed, so it is not known whether it is free).
    pub result: String,
    pub forced: bool,
    /// Nothing at all listens on the first of `ports` any more: that port was looked at after
    /// the stop. `free_ports` has the others.
    pub port_free: bool,
    /// The `ports` that had no listener, on any address or protocol, after the stop.
    #[serde(default)]
    pub free_ports: Vec<u16>,
    pub survivors: Vec<u32>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ReportDoc {
    pub ok: bool,
    pub duration_ms: u64,
    pub units: Vec<ReportUnitDoc>,
}

/// `stop`, `kill` and `stale --kill`. These are schema-side structs, not the stop module's
/// types; the binary maps a stop plan and report into them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StopDoc {
    #[serde(flatten)]
    pub header: Header,
    pub plan: PlanDoc,
    /// `null` with `--dry-run`.
    pub report: Option<ReportDoc>,
}

/// `stop --json` shares the plan and report shape with `kill`.
pub type FreeDoc = StopDoc;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HttpWaitDoc {
    pub status: u16,
    pub waited_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WaitResultDoc {
    pub port: u16,
    pub state: String,
    pub waited_ms: u64,
    pub http: Option<HttpWaitDoc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WaitDoc {
    #[serde(flatten)]
    pub header: Header,
    pub results: Vec<WaitResultDoc>,
    pub timed_out: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CapabilityDoc {
    pub area: String,
    pub status: String,
    pub detail: String,
    pub hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DoctorDoc {
    #[serde(flatten)]
    pub header: Header,
    pub capabilities: Vec<CapabilityDoc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
    pub exit_code: i32,
    pub hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ErrorDoc {
    #[serde(flatten)]
    pub header: Header,
    pub error: ErrorBody,
}

// ---------------------------------------------------------------- watch events (6.5)

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum WatchBody {
    Added {
        at: String,
        listener: Box<ListenerDoc>,
    },
    Removed {
        at: String,
        id: String,
        port: u16,
        uptime_secs: Option<u64>,
    },
    /// Staleness verdict change.
    State {
        at: String,
        id: String,
        port: u16,
        from: String,
        to: String,
        listener: Box<ListenerDoc>,
    },
    /// Exposure level change.
    Exposure {
        at: String,
        id: String,
        port: u16,
        from: String,
        to: String,
        listener: Box<ListenerDoc>,
    },
    /// Any other field; `fields` names them.
    Changed {
        at: String,
        id: String,
        port: u16,
        fields: Vec<String>,
        listener: Box<ListenerDoc>,
    },
    Error {
        at: String,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WatchEvent {
    #[schemars(extend("const" = "whosgot/v1"))]
    pub schema: String,
    #[serde(flatten)]
    pub body: WatchBody,
}

impl WatchEvent {
    pub fn new(body: WatchBody) -> Self {
        Self {
            schema: SCHEMA_ID.into(),
            body,
        }
    }
}

// ---------------------------------------------------------------- schema generation

/// Every top-level document, so one file describes the whole v1 surface.
#[derive(JsonSchema)]
#[allow(dead_code)]
struct AllDocs {
    snapshot: SnapshotDoc,
    who: WhoDoc,
    find_free: FindFreeDoc,
    leases: LeasesDoc,
    lease_release: LeaseReleaseDoc,
    stop: StopDoc,
    wait: WaitDoc,
    doctor: DoctorDoc,
    error: ErrorDoc,
    watch: WatchEvent,
    compact: CompactListener,
}

/// The schema as a JSON value, with every declared property required (every key is always
/// present; unknown is `null`).
pub fn schema_value() -> serde_json::Value {
    let mut v = schemars::SchemaGenerator::default()
        .into_root_schema_for::<AllDocs>()
        .to_value();
    require_all(&mut v);
    v
}

fn require_all(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::Object(m) => {
            let keys = m.get("properties").and_then(|p| p.as_object()).map(|p| {
                p.keys()
                    .cloned()
                    .map(serde_json::Value::String)
                    .collect::<Vec<_>>()
            });
            if let Some(keys) = keys {
                m.insert("required".into(), keys.into());
            }
            m.values_mut().for_each(require_all);
        }
        serde_json::Value::Array(a) => a.iter_mut().for_each(require_all),
        _ => {}
    }
}

/// Pretty JSON with a trailing newline: the content of `schema/whosgot.v1.schema.json`.
pub fn schema_json() -> String {
    let mut s = serde_json::to_string_pretty(&schema_value()).unwrap_or_default();
    s.push('\n');
    s
}
