use thiserror::Error;

/// The socket table itself could not be read. Anything less is data, not an error.
#[derive(Debug, Error)]
pub enum ProbeError {
    #[error("cannot read the socket table: {0}")]
    Unreadable(String),
    #[error("not supported on this platform: {0}")]
    Unsupported(String),
}

#[derive(Debug, Clone, Error, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "detail")]
pub enum ActionError {
    /// The pid now belongs to a different process (start stamp changed).
    #[error("process identity changed since the plan was made")]
    IdentityChanged,
    #[error("process or container not found")]
    NotFound,
    #[error("permission denied")]
    PermissionDenied,
    #[error("refused by the actuator: {0}")]
    Refused(String),
    #[error("container engine error: {0}")]
    Engine(String),
    #[error("not supported on this platform: {0}")]
    Unsupported(String),
}

#[cfg(feature = "testing")]
#[derive(Debug, Error)]
pub enum ScenarioError {
    #[error("cannot read scenario {path}: {source}")]
    Read {
        path: String,
        source: std::io::Error,
    },
    #[error("invalid scenario {path}: {source}")]
    Parse {
        path: String,
        source: toml::de::Error,
    },
    #[error("scenario {0} has no [[snapshot]]")]
    Empty(String),
}

/// A rules or config file could not be used. Always names the offending rule.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("cannot read {path}: {msg}")]
    Read { path: String, msg: String },
    #[error("cannot parse {what}: {msg}")]
    Parse { what: String, msg: String },
    #[error("invalid rule {id}: {msg}")]
    Invalid { id: String, msg: String },
}

/// A filter query could not be parsed. `pos` is the byte offset of the bad token.
#[derive(Debug, Error, PartialEq, Eq)]
#[error("filter error at column {pos}: {msg}")]
pub struct FilterError {
    pub pos: usize,
    pub msg: String,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum PortError {
    #[error("invalid port range {from}-{to}")]
    BadRange { from: u16, to: u16 },
    #[error("no free port in {from}-{to}")]
    NoFreePort { from: u16, to: u16 },
    #[error("cannot update the lease file: {0}")]
    Leases(String),
}
