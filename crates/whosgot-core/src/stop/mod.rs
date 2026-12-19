//! Stop planning and safety (spec 9.6). Planning is pure; execution re-checks every
//! identity against a fresh observation before it signals anything.

mod execute;
mod plan;
mod policy;

use std::fmt;
use std::net::IpAddr;

use serde::Serialize;
use std::time::{Duration, SystemTime};

use crate::error::ActionError;
use crate::model::{ListenerId, ProcKey, Protocol, ServiceUnit};
use crate::probe::{ContainerRef, Signal};

pub(crate) use execute::execute;
pub use plan::stop_command;
pub(crate) use plan::{PlanInput, plan};

/// How long a plan stays valid (spec 7.4), for every surface. A TUI dialog left open longer
/// gets `StalePlan` and re-plans.
pub const PLAN_TTL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StopOptions {
    /// Wait this long after the graceful step before forcing survivors.
    #[serde(with = "humantime_serde")]
    pub grace: Duration,
    /// Skip the graceful step (`--now`, TUI `f`, MCP `mode: "force"`). Overrides no protection;
    /// that is `Caller::force`.
    pub force: bool,
    /// Only the processes holding the socket, not the group or chain (rule 5).
    pub only_listener: bool,
    /// For a container: every container of its compose project.
    pub compose: bool,
    /// Allow more than `stop.many_threshold` units.
    pub many: bool,
    /// First signal on Unix; `None` uses `stop.signal` from the config.
    pub signal: Option<Signal>,
}

impl Default for StopOptions {
    fn default() -> Self {
        Self {
            grace: Duration::from_secs(5),
            force: false,
            only_listener: false,
            compose: false,
            many: false,
            signal: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum UnitKind {
    Container,
    ProcessGroup,
    ProcessChain,
    ServiceManaged,
}

/// Every refusal code from the 9.6 table, plus `rules-unavailable` for a build whose
/// protected list could not be loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RefusalCode {
    RulesUnavailable,
    UnknownOwner,
    #[serde(rename = "self")]
    SelfProcess,
    Init,
    Critical,
    Protected,
    /// A shell, terminal, multiplexer, editor, agent or service manager (spec 10.7: never in
    /// a plan). Critical processes report `critical` instead.
    Boundary,
    ServiceManaged,
    SystemPort,
    OtherUser,
    NeedsElevation,
    OutOfScope,
    TooMany,
}

impl RefusalCode {
    pub const ALL: [RefusalCode; 13] = [
        RefusalCode::RulesUnavailable,
        RefusalCode::UnknownOwner,
        RefusalCode::SelfProcess,
        RefusalCode::Init,
        RefusalCode::Critical,
        RefusalCode::Protected,
        RefusalCode::Boundary,
        RefusalCode::ServiceManaged,
        RefusalCode::SystemPort,
        RefusalCode::OtherUser,
        RefusalCode::NeedsElevation,
        RefusalCode::OutOfScope,
        RefusalCode::TooMany,
    ];

    /// The code as it appears in JSON and the actions log.
    pub fn as_str(self) -> &'static str {
        match self {
            RefusalCode::RulesUnavailable => "rules-unavailable",
            RefusalCode::UnknownOwner => "unknown-owner",
            RefusalCode::SelfProcess => "self",
            RefusalCode::Init => "init",
            RefusalCode::Critical => "critical",
            RefusalCode::Protected => "protected",
            RefusalCode::Boundary => "boundary",
            RefusalCode::ServiceManaged => "service-managed",
            RefusalCode::SystemPort => "system-port",
            RefusalCode::OtherUser => "other-user",
            RefusalCode::NeedsElevation => "needs-elevation",
            RefusalCode::OutOfScope => "out-of-scope",
            RefusalCode::TooMany => "too-many",
        }
    }
}

impl fmt::Display for RefusalCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Refusal {
    pub code: RefusalCode,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StopUnit {
    pub target: ListenerId,
    pub kind: UnitKind,
    /// Ordered root first: launchers before the holder, the holder before its children.
    pub processes: Vec<ProcKey>,
    pub container: Option<ContainerRef>,
    /// `Some`: the unit is not executed.
    pub refusal: Option<Refusal>,
    pub protocol: Protocol,
    pub port: u16,
    /// `port` first, then the other ports nobody holds once this unit is stopped. `port` itself
    /// may keep a listener on another address or protocol: see `StopReport::free`.
    pub ports: Vec<u16>,
    /// The listener's addresses at plan time. Verification only looks at sockets on these
    /// (an IPv4 socket is not the `::1` one). Empty: any socket on the port.
    pub binds: Vec<IpAddr>,
    /// The primary holder at plan time; execution aborts when it changed.
    pub holder: Option<ProcKey>,
    /// Set for `ProcessGroup`: signals go to `kill(-pgid)`.
    pub pgid: Option<u32>,
    pub service: Option<ServiceUnit>,
    /// Refusals the caller overrode. `critical` still needs a typed port confirmation (CLI).
    pub overridden: Vec<RefusalCode>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StopPlan {
    pub id: String,
    #[serde(with = "humantime_serde")]
    pub created_at: SystemTime,
    #[serde(with = "humantime_serde")]
    pub expires_at: SystemTime,
    pub units: Vec<StopUnit>,
    pub options: StopOptions,
    /// Which surface planned it, for the actions log: `tui`, `cli`, `mcp:<pid>:<start>`.
    pub caller: String,
    /// Set by the engine that planned it; execution refuses a plan it did not make or that
    /// was changed after planning.
    #[serde(skip)]
    pub(crate) seal: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum StopEvent {
    UnitStarted {
        unit: usize,
    },
    Signalled {
        unit: usize,
        target: ProcKey,
        signal: Signal,
        group: bool,
    },
    ContainerStopping {
        unit: usize,
        kill: bool,
    },
    /// Windows: the process has no window and no console, so only the force step applies.
    GracefulSkipped {
        unit: usize,
        target: ProcKey,
    },
    Waiting {
        unit: usize,
        #[serde(with = "humantime_serde")]
        grace: Duration,
    },
    Forcing {
        unit: usize,
        survivors: Vec<ProcKey>,
    },
    UnitFinished {
        unit: usize,
        outcome: UnitOutcome,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum UnitOutcome {
    Stopped,
    AlreadyGone,
    Refused(Refusal),
    /// An identity or the port's holder changed since the plan was made. Nothing more is
    /// signalled once a change is seen.
    StalePlan,
    Survived(Vec<ProcKey>),
    /// The port is held again after the stop. whosgot does not chase it.
    Respawned {
        holder: Option<ProcKey>,
        parent: Option<ProcKey>,
    },
    Failed(ActionError),
    /// The processes exited but no observation succeeded afterwards, so whether the port is
    /// free is not known.
    Unknown,
}

impl UnitOutcome {
    pub fn as_str(&self) -> &'static str {
        match self {
            UnitOutcome::Stopped => "stopped",
            UnitOutcome::AlreadyGone => "already-gone",
            UnitOutcome::Refused(_) => "refused",
            UnitOutcome::StalePlan => "stale-plan",
            UnitOutcome::Survived(_) => "survived",
            UnitOutcome::Respawned { .. } => "respawned",
            UnitOutcome::Failed(_) => "failed",
            UnitOutcome::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StopReport {
    pub units: Vec<UnitOutcome>,
    /// Per unit, its `ports` that had no listener at all in the last look after the stop.
    /// Empty when the stop did not work.
    pub free: Vec<Vec<u16>>,
    /// The actions log could not be written.
    pub log_error: Option<String>,
}
