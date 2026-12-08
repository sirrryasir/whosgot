//! The probe shared by every OS: sockets from the `listeners` crate, then the OS-specific
//! process reader fills in processes and the sockets the crate cannot see (spec 3.3).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::net::SocketAddr;
use std::time::SystemTime;

use devports_core::error::ProbeError;
use devports_core::model::{ProcKey, Protocol};
use devports_core::probe::{Probe, Want};
use devports_core::raw::{
    DiagLevel, Diagnostic, HostInfo, RawConnCount, RawProcess, RawSnapshot, RawSocket, SocketState,
};

/// Sockets read straight from the kernel tables (Linux `/proc/net`).
#[derive(Default)]
pub(crate) struct NetTables {
    /// Listening TCP and bound UDP sockets, with inode and uid, no holders.
    pub sockets: Vec<RawSocket>,
    /// Established TCP connections by local port.
    pub established: HashMap<u16, u32>,
}

/// What each OS supplies besides sockets.
pub(crate) trait Procs: Send {
    /// Every process with pid, ppid, start, name. A process that vanishes is left out.
    fn list(&mut self) -> Vec<RawProcess>;
    /// Fills the tier B fields of one process. Refused fields stay `None` and are listed in
    /// `restricted.missing`. Returns false when the process vanished meanwhile.
    fn detail(&mut self, p: &mut RawProcess, markers: &[String]) -> bool;
    /// Which of `candidates` hold which of `inodes` (several holders of one socket, spec 3.3).
    fn socket_holders(&mut self, _candidates: &[u32], _inodes: &HashSet<u64>) -> Vec<(u32, u64)> {
        Vec::new()
    }
    /// `None` where the OS has no kernel socket table to read.
    fn net(&mut self) -> Option<NetTables> {
        None
    }
}

pub(crate) struct ListenersProbe<P: Procs> {
    procs: P,
    markers: Vec<String>,
    host: HostInfo,
}

impl<P: Procs> ListenersProbe<P> {
    pub fn new(procs: P, markers: Vec<String>, host: HostInfo) -> Self {
        Self {
            procs,
            markers,
            host,
        }
    }
}

fn proto(p: listeners::Protocol) -> Protocol {
    match p {
        listeners::Protocol::TCP => Protocol::Tcp,
        listeners::Protocol::UDP => Protocol::Udp,
    }
}

#[derive(Default)]
struct Found {
    holders: BTreeSet<u32>,
}

/// Prefork master first: the holder that is the parent of another holder, else the oldest.
fn primary(holders: &[u32], by_pid: &HashMap<u32, &RawProcess>) -> Option<u32> {
    let parent = holders.iter().copied().find(|h| {
        holders
            .iter()
            .any(|o| by_pid.get(o).and_then(|p| p.ppid) == Some(*h))
    });
    parent.or_else(|| {
        holders
            .iter()
            .copied()
            .min_by_key(|h| by_pid.get(h).map_or(u64::MAX, |p| p.start_raw))
    })
}

/// `listeners` reports one holder per socket. Look for more among the children, grandchildren
/// and siblings of the known holders (prefork workers share the master's socket).
fn add_related_holders<P: Procs>(procs: &mut P, sockets: &mut [RawSocket], all: &[RawProcess]) {
    let inodes: HashSet<u64> = sockets
        .iter()
        .filter(|s| !s.holders.is_empty())
        .filter_map(|s| s.inode)
        .collect();
    if inodes.is_empty() {
        return;
    }
    let known: HashSet<u32> = sockets
        .iter()
        .flat_map(|s| s.holders.iter().copied())
        .collect();
    let ppid_of: HashMap<u32, u32> = all.iter().map(|p| (p.pid, p.ppid.unwrap_or(0))).collect();
    let mut parents: HashSet<u32> = known.clone();
    parents.extend(
        known
            .iter()
            .filter_map(|k| ppid_of.get(k))
            .filter(|p| **p > 1),
    );
    let children = |of: &HashSet<u32>| -> HashSet<u32> {
        all.iter()
            .filter(|p| p.ppid.is_some_and(|pp| of.contains(&pp)))
            .map(|p| p.pid)
            .collect()
    };
    let level1 = children(&parents);
    let level2 = children(&level1);
    let candidates: Vec<u32> = level1
        .union(&level2)
        .copied()
        .filter(|p| !known.contains(p))
        .collect();
    let found = procs.socket_holders(&candidates, &inodes);
    for s in sockets.iter_mut() {
        let Some(inode) = s.inode else { continue };
        if s.holders.is_empty() {
            continue;
        }
        for (pid, _) in found.iter().filter(|(_, i)| *i == inode) {
            if !s.holders.contains(pid) {
                s.holders.push(*pid);
            }
        }
        s.holders.sort_unstable();
    }
}

impl<P: Procs> Probe for ListenersProbe<P> {
    fn observe(&mut self, want: &Want) -> Result<RawSnapshot, ProbeError> {
        let mut diagnostics = Vec::new();
        let need_sockets = want.sockets || want.connections;
        let mut found: BTreeMap<(Protocol, SocketAddr), Found> = BTreeMap::new();
        let mut established_listeners: HashMap<u16, u32> = HashMap::new();
        let mut listeners_err = None;
        if need_sockets {
            match listeners::get_all() {
                Ok(all) => {
                    for l in all {
                        let pr = proto(l.protocol);
                        match l.state {
                            listeners::SocketState::Established if pr == Protocol::Tcp => {
                                *established_listeners.entry(l.socket.port()).or_default() += 1;
                            }
                            listeners::SocketState::Listen if pr == Protocol::Tcp => {
                                found
                                    .entry((pr, l.socket))
                                    .or_default()
                                    .holders
                                    .insert(l.process.pid);
                            }
                            _ if pr == Protocol::Udp && l.socket.port() != 0 => {
                                found
                                    .entry((pr, l.socket))
                                    .or_default()
                                    .holders
                                    .insert(l.process.pid);
                            }
                            _ => {}
                        }
                    }
                }
                Err(e) => listeners_err = Some(e.to_string()),
            }
        }

        let mut processes = if want.process_list || need_sockets || !want.process_details.is_empty()
        {
            self.procs.list()
        } else {
            Vec::new()
        };
        processes.sort_by_key(|p| p.pid);

        let net = if need_sockets { self.procs.net() } else { None };
        let mut sockets: Vec<RawSocket> = found
            .iter()
            .map(|((pr, addr), f)| RawSocket {
                protocol: *pr,
                local: *addr,
                state: if *pr == Protocol::Tcp {
                    SocketState::Listen
                } else {
                    SocketState::Bound
                },
                inode: None,
                uid: None,
                holders: f.holders.iter().copied().collect(),
                v6_only: None,
            })
            .collect();
        let mut established = established_listeners;
        if let Some(net) = net {
            let index: HashMap<(Protocol, SocketAddr), usize> = sockets
                .iter()
                .enumerate()
                .map(|(i, s)| ((s.protocol, s.local), i))
                .collect();
            for n in net.sockets {
                match index.get(&(n.protocol, n.local)) {
                    Some(i) => {
                        sockets[*i].inode = n.inode;
                        sockets[*i].uid = n.uid;
                    }
                    None => sockets.push(n),
                }
            }
            established = net.established;
            if let Some(e) = &listeners_err {
                diagnostics.push(Diagnostic {
                    code: "listeners-failed".into(),
                    level: DiagLevel::Warn,
                    message: format!("socket owners are unknown: {e}"),
                    hint: None,
                });
            }
        } else if let Some(e) = listeners_err {
            return Err(ProbeError::Unreadable(e));
        }

        add_related_holders(&mut self.procs, &mut sockets, &processes);

        // Tier B: holders, their ancestors and the explicitly requested keys.
        let idx: HashMap<u32, usize> = processes
            .iter()
            .enumerate()
            .map(|(i, p)| (p.pid, i))
            .collect();
        let mut deep: BTreeSet<usize> = BTreeSet::new();
        let mut add_chain = |mut pid: u32| {
            while let Some(&i) = idx.get(&pid) {
                if !deep.insert(i) {
                    break;
                }
                match processes[i].ppid {
                    Some(pp) if pp != 0 && pp != pid => pid = pp,
                    _ => break,
                }
            }
        };
        for s in &sockets {
            s.holders.iter().for_each(|h| add_chain(*h));
        }
        for k in &want.process_details {
            if idx
                .get(&k.pid)
                .is_some_and(|i| processes[*i].start_raw == k.start_raw)
            {
                add_chain(k.pid);
            }
        }
        let mut vanished = HashSet::new();
        for i in deep {
            if !self.procs.detail(&mut processes[i], &self.markers) {
                vanished.insert(processes[i].pid);
            }
        }
        processes.retain(|p| !vanished.contains(&p.pid));

        let by_pid: HashMap<u32, &RawProcess> = processes.iter().map(|p| (p.pid, p)).collect();
        let mut connections = Vec::new();
        if want.connections {
            for s in sockets.iter().filter(|s| s.protocol == Protocol::Tcp) {
                let port = s.local.port();
                let count = established.get(&port).copied().unwrap_or(0);
                if count == 0
                    || connections
                        .iter()
                        .any(|c: &RawConnCount| c.local_port == port)
                {
                    continue;
                }
                let holder = primary(&s.holders, &by_pid)
                    .and_then(|h| by_pid.get(&h))
                    .map(|p| ProcKey {
                        pid: p.pid,
                        start_raw: p.start_raw,
                    });
                connections.push(RawConnCount {
                    protocol: Protocol::Tcp,
                    local_port: port,
                    holder,
                    established: count,
                    last_data_age: None,
                });
            }
        }

        Ok(RawSnapshot {
            taken_at: SystemTime::now(),
            host: self.host.clone(),
            sockets: if want.sockets { sockets } else { Vec::new() },
            connections,
            processes,
            containers: None,
            interfaces: if want.interfaces {
                crate::interfaces::list()
            } else {
                Vec::new()
            },
            diagnostics,
        })
    }
}
