//! Free-port search and advisory leases (spec 5.3 `find-free`, 7.3).

use std::collections::BTreeMap;
use std::time::Duration;

use crate::error::PortError;
use crate::model::{Lease, Protocol, Snapshot};

/// Longest lease a caller may take.
pub const MAX_LEASE: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone, PartialEq)]
pub struct FreePortRequest {
    pub from: u16,
    pub to: u16,
    /// The closest free ports at or above this one.
    pub near: Option<u16>,
    pub count: usize,
    pub contiguous: bool,
    /// `None`: free on both TCP and UDP.
    pub proto: Option<Protocol>,
    /// Never offered. The engine adds the config `avoid` list and leased ports.
    pub avoid: Vec<u16>,
    /// Record a lease for this long (capped at one hour).
    pub reserve: Option<Duration>,
    pub label: Option<String>,
}

impl Default for FreePortRequest {
    fn default() -> Self {
        Self {
            from: 3000,
            to: 9999,
            near: None,
            count: 1,
            contiguous: false,
            proto: None,
            avoid: Vec::new(),
            reserve: None,
            label: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FreePorts {
    pub ports: Vec<u16>,
    pub lease: Option<Lease>,
}

/// Leases by port, as stored in `<state_dir>/leases.json`.
pub type Leases = BTreeMap<u16, Lease>;

/// Lowest free ports in the range. A port is free when no listener in the snapshot holds it
/// for the requested protocols, it is not avoided, and `can_bind` succeeds for each protocol.
pub fn find_free(
    snapshot: &Snapshot,
    req: &FreePortRequest,
    can_bind: &mut dyn FnMut(Protocol, u16) -> bool,
) -> Result<Vec<u16>, PortError> {
    let (from, to) = (req.from, req.to);
    if from == 0 || from > to {
        return Err(PortError::BadRange { from, to });
    }
    let protos: &[Protocol] = match &req.proto {
        Some(p) => std::slice::from_ref(p),
        None => &[Protocol::Tcp, Protocol::Udp],
    };
    let mut free = |port: u16| {
        !req.avoid.contains(&port)
            && !snapshot
                .listeners
                .iter()
                .any(|l| l.port == port && protos.contains(&l.protocol))
            && protos.iter().all(|p| can_bind(*p, port))
    };
    let count = req.count.max(1);
    let start = req.near.map_or(from, |n| n.max(from));
    let mut out: Vec<u16> = Vec::new();
    for port in start..=to {
        if free(port) {
            out.push(port);
            if out.len() == count {
                return Ok(out);
            }
        } else if req.contiguous {
            out.clear();
        }
    }
    Err(PortError::NoFreePort { from, to })
}
