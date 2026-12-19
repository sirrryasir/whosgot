//! Free-port search and advisory leases (spec 5.3 `find-free`, 7.3).

use std::collections::BTreeMap;
use std::time::Duration;

use crate::error::PortError;
use crate::model::{Lease, ProcKey, Protocol, Snapshot};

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
    /// Start the search at a random port in the range and wrap around, instead of the lowest.
    pub random: bool,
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
            random: false,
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

/// The live lease on `port` in `<dir>/leases.json`, if any. Reads only, under the lock.
pub fn lease_at(dir: &std::path::Path, port: u16, now: std::time::SystemTime) -> Option<Lease> {
    let leases: Leases = crate::ledger::locked_read(&dir.join("leases.json")).ok()?;
    leases.get(&port).filter(|l| l.expires_at > now).cloned()
}

/// The process that keeps a lease alive: the `@<pid>:<start>` suffix an MCP server adds to
/// its holder label (`Caller::label`).
pub fn keeper(holder: &str) -> Option<ProcKey> {
    let (pid, start) = holder.rsplit_once('@')?.1.split_once(':')?;
    Some(ProcKey {
        pid: pid.parse().ok()?,
        start_raw: start.parse().ok()?,
    })
}

/// True when the lease names a keeper process that `snapshot` no longer shows.
pub fn orphaned(lease: &Lease, snapshot: &Snapshot) -> bool {
    keeper(&lease.holder).is_some_and(|k| !snapshot.processes.iter().any(|p| p.key == k))
}

/// Drop each `(port, holder)` lease whose holder still owns it, in one locked update.
pub fn release_at(dir: &std::path::Path, leases: &[(u16, String)]) -> std::io::Result<()> {
    let path = dir.join("leases.json");
    if leases.is_empty() || !path.exists() {
        return Ok(());
    }
    crate::ledger::locked_update(&path, |l: &mut Leases| {
        let before = l.len();
        l.retain(|p, x| !leases.iter().any(|(lp, h)| lp == p && *h == x.holder));
        l.len() != before
    })
    .map(|_: Leases| ())
}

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
    let start = match req.near {
        Some(n) => n.max(from),
        None if req.random && !req.contiguous => random_in(from, to),
        None => from,
    };
    let mut out: Vec<u16> = Vec::new();
    // A random start wraps around so every port in the range is still tried once.
    let wrap = req.random && req.near.is_none() && !req.contiguous;
    let order = (start..=to).chain(if wrap { from..start } else { 1..1 });
    for port in order {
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

/// A port in `from..=to` from the standard library's randomly seeded hasher (no rng crate).
fn random_in(from: u16, to: u16) -> u16 {
    use std::hash::{BuildHasher, Hasher};
    let r = std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish();
    from + (r % (u64::from(to - from) + 1)) as u16
}
