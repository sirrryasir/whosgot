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
    /// `detail` for several processes at once; one flag per process, in order.
    fn detail_many(&mut self, procs: &mut [&mut RawProcess], markers: &[String]) -> Vec<bool> {
        procs.iter_mut().map(|p| self.detail(p, markers)).collect()
    }
    /// What a stop plan needs of a group member or descendant (owner, executable, command
    /// line). An OS may read less than `detail_many` here; the default reads everything.
    fn detail_light_many(&mut self, procs: &mut [&mut RawProcess]) -> Vec<bool> {
        self.detail_many(procs, &[])
    }
    /// Which of `candidates` hold which of `inodes` (several holders of one socket, spec 3.3).
    fn socket_holders(&mut self, _candidates: &[u32], _inodes: &HashSet<u64>) -> Vec<(u32, u64)> {
        Vec::new()
    }
    /// The process list (when `list`) and the kernel socket table (when `net` holds the
    /// wish for connection counts). An OS may read both at once.
    fn list_and_net(
        &mut self,
        list: bool,
        net: Option<bool>,
    ) -> (Vec<RawProcess>, Option<NetTables>) {
        let procs = if list { self.list() } else { Vec::new() };
        (procs, net.and_then(|c| self.net(c)))
    }
    /// `None` where the OS has no kernel socket table to read.
    fn net(&mut self, _connections: bool) -> Option<NetTables> {
        None
    }
    /// Pairs of (pid, inode) for `sockets`, when the OS can map inodes to holders itself.
    /// `None` leaves the job to the `listeners` crate.
    fn locate_holders(&mut self, _sockets: &[RawSocket], _pids: &[u32]) -> Option<Vec<(u32, u64)>> {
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

#[cfg(any(not(target_os = "linux"), feature = "listeners"))]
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

/// The `listeners` crate: one holder per socket, plus established counts. Linux builds leave
/// it out unless the `listeners` feature asks for it.
#[cfg(any(not(target_os = "linux"), feature = "listeners"))]
fn scan_listeners(
    found: &mut BTreeMap<(Protocol, SocketAddr), Found>,
    established: &mut HashMap<u16, u32>,
) -> Result<(), String> {
    for l in listeners::get_all().map_err(|e| e.to_string())? {
        let pr = proto(l.protocol);
        match l.state {
            listeners::SocketState::Established if pr == Protocol::Tcp => {
                *established.entry(l.socket.port()).or_default() += 1;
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
    Ok(())
}

#[cfg(not(any(not(target_os = "linux"), feature = "listeners")))]
fn scan_listeners(
    _found: &mut BTreeMap<(Protocol, SocketAddr), Found>,
    _established: &mut HashMap<u16, u32>,
) -> Result<(), String> {
    Err("no socket source".into())
}

/// One socket per (protocol, address), sorted. Several inodes on one address (SO_REUSEPORT)
/// become one socket with the holders of all of them.
fn merge_by_address(sockets: &[RawSocket], holders: &[(u32, u64)]) -> Vec<RawSocket> {
    let mut by_addr: BTreeMap<(Protocol, SocketAddr), RawSocket> = BTreeMap::new();
    for s in sockets {
        let e = by_addr
            .entry((s.protocol, s.local))
            .or_insert_with(|| s.clone());
        e.inode = e.inode.min(s.inode);
        for (pid, _) in holders.iter().filter(|(_, i)| Some(*i) == s.inode) {
            if !e.holders.contains(pid) {
                e.holders.push(*pid);
            }
        }
    }
    by_addr
        .into_values()
        .map(|mut s| {
            s.holders.sort_unstable();
            s
        })
        .collect()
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

/// How many levels above a known holder the related-holder scan looks for a co-holder.
const RELATED_ANCESTORS: usize = 3;

/// The inode walk may stop at the first holder of each socket. Look for more among the
/// ancestors (up to three levels), children, grandchildren and siblings of the known holders
/// (prefork workers share the master's socket).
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
    let up = |of: &HashSet<u32>| -> HashSet<u32> {
        of.iter()
            .filter_map(|k| ppid_of.get(k))
            .copied()
            .filter(|p| *p > 1)
            .collect()
    };
    let mut parents: HashSet<u32> = known.clone();
    let direct = up(&known);
    parents.extend(&direct);
    // A master may sit further up than the parent (master > launcher > worker): its
    // ancestors up to RELATED_ANCESTORS levels are read too, without their other children.
    let mut ancestors: HashSet<u32> = HashSet::new();
    let mut level = direct;
    for _ in 1..RELATED_ANCESTORS {
        level = up(&level);
        ancestors.extend(&level);
    }
    let children = |of: &HashSet<u32>| -> HashSet<u32> {
        all.iter()
            .filter(|p| p.ppid.is_some_and(|pp| of.contains(&pp)))
            .map(|p| p.pid)
            .collect()
    };
    let level1 = children(&parents);
    let level2 = children(&level1);
    // The holders' parents (a master whose worker was found first), their children and
    // grandchildren: a bounded set, read whatever the processes are called.
    let candidates: Vec<u32> = parents
        .iter()
        .chain(level1.iter())
        .chain(level2.iter())
        .chain(ancestors.iter())
        .copied()
        .filter(|p| !known.contains(p))
        .collect::<HashSet<u32>>()
        .into_iter()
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
        let need_list = want.process_list || need_sockets || !want.process_details.is_empty();
        let (mut processes, net) = self
            .procs
            .list_and_net(need_list, need_sockets.then_some(want.connections));
        processes.sort_by_key(|p| p.pid);
        let pids: Vec<u32> = processes.iter().map(|p| p.pid).collect();
        let native = net
            .as_ref()
            .and_then(|n| Some((self.procs.locate_holders(&n.sockets, &pids)?, n)));
        let mut sockets: Vec<RawSocket>;
        let mut established: HashMap<u16, u32>;
        if let Some((holders, net)) = native {
            sockets = merge_by_address(&net.sockets, &holders);
            established = net.established.clone();
        } else {
            let mut found: BTreeMap<(Protocol, SocketAddr), Found> = BTreeMap::new();
            let mut established_listeners: HashMap<u16, u32> = HashMap::new();
            let mut listeners_err = None;
            if need_sockets {
                match scan_listeners(&mut found, &mut established_listeners) {
                    Ok(()) => {}
                    Err(e) => listeners_err = Some(e),
                }
            }
            sockets = found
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
            established = established_listeners;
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
        // A stop plan may also take the holders' process groups and descendants (spec 9.6
        // rules 3 and 4). It judges them by owner, executable and command line, so those are
        // read for them (the light read); cwd and environment are not needed.
        let mut light: BTreeSet<usize> = BTreeSet::new();
        let holders: HashSet<u32> = sockets
            .iter()
            .flat_map(|s| s.holders.iter().copied())
            .collect();
        let groups: HashSet<u32> = holders
            .iter()
            .filter_map(|h| processes[*idx.get(h)?].pgid)
            .filter(|g| *g > 1)
            .collect();
        let mut children: HashMap<u32, Vec<usize>> = HashMap::new();
        for (i, p) in processes.iter().enumerate() {
            if let Some(pp) = p.ppid.filter(|pp| *pp != p.pid) {
                children.entry(pp).or_default().push(i);
            }
            if p.pgid.is_some_and(|g| groups.contains(&g)) {
                light.insert(i);
            }
        }
        // Init (socket activation) and kernel threads are never stopped; their trees are the
        // whole machine.
        let mut stack: Vec<u32> = holders
            .into_iter()
            .filter(|h| *h > 2 && idx.get(h).is_none_or(|i| processes[*i].ppid != Some(2)))
            .collect();
        let mut below: HashSet<u32> = HashSet::new();
        while let Some(pid) = stack.pop() {
            for &i in children.get(&pid).into_iter().flatten() {
                if below.insert(processes[i].pid) {
                    light.insert(i);
                    stack.push(processes[i].pid);
                }
            }
        }
        let mut full_read: Vec<&mut RawProcess> = Vec::new();
        let mut light_read: Vec<&mut RawProcess> = Vec::new();
        for (i, p) in processes.iter_mut().enumerate() {
            if deep.contains(&i) {
                full_read.push(p);
            } else if light.contains(&i) {
                light_read.push(p);
            }
        }
        let mut alive = self.procs.detail_many(&mut full_read, &self.markers);
        alive.extend(self.procs.detail_light_many(&mut light_read));
        let vanished: HashSet<u32> = full_read
            .iter()
            .chain(light_read.iter())
            .zip(alive)
            .filter_map(|(p, ok)| (!ok).then_some(p.pid))
            .collect();
        drop((full_read, light_read));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(pid: u32, ppid: u32, name: &str) -> RawProcess {
        RawProcess {
            pid,
            ppid: Some(ppid),
            start_raw: u64::from(pid),
            started_at: None,
            name: name.into(),
            title: None,
            exe: None,
            exe_deleted: false,
            cmdline: None,
            cwd: None,
            cwd_deleted: false,
            user: None,
            uid: None,
            pgid: None,
            sid: None,
            tty: None,
            env_markers: Vec::new(),
            cgroup: None,
            cpu_time: None,
            rss_bytes: None,
            restricted: Default::default(),
        }
    }

    struct Fake {
        asked: Vec<u32>,
        holds: Vec<(u32, u64)>,
    }

    impl Procs for Fake {
        fn list(&mut self) -> Vec<RawProcess> {
            Vec::new()
        }
        fn detail(&mut self, _: &mut RawProcess, _: &[String]) -> bool {
            true
        }
        fn socket_holders(&mut self, c: &[u32], _: &HashSet<u64>) -> Vec<(u32, u64)> {
            self.asked = c.to_vec();
            self.holds
                .iter()
                .filter(|(p, _)| c.contains(p))
                .copied()
                .collect()
        }
    }

    /// The walk found worker 21; the master 20 (its parent, another name) and the other
    /// worker 22 (a sibling, renamed) hold the same socket and must be reported.
    #[test]
    fn master_and_siblings_of_a_found_holder_are_added() {
        let all = [
            proc(1, 0, "init"),
            proc(20, 1, "master"),
            proc(21, 20, "worker"),
            proc(22, 20, "renamed"),
            proc(30, 1, "bystander"),
        ];
        let mut fake = Fake {
            asked: Vec::new(),
            holds: vec![(20, 9), (22, 9)],
        };
        let mut sockets = vec![RawSocket {
            protocol: Protocol::Tcp,
            local: "127.0.0.1:80".parse().expect("addr"),
            state: SocketState::Listen,
            inode: Some(9),
            uid: Some(0),
            holders: vec![21],
            v6_only: None,
        }];
        add_related_holders(&mut fake, &mut sockets, &all);
        assert_eq!(sockets[0].holders, vec![20, 21, 22]);
        assert!(
            !fake.asked.contains(&30),
            "unrelated processes are not read"
        );
    }

    fn sock(holders: Vec<u32>) -> RawSocket {
        RawSocket {
            protocol: Protocol::Tcp,
            local: "127.0.0.1:80".parse().expect("addr"),
            state: SocketState::Listen,
            inode: Some(9),
            uid: Some(0),
            holders,
            v6_only: None,
        }
    }

    /// master 51 > launcher 52 > launcher 53 > worker 54: the walk found the worker; the
    /// master, three levels up, holds the socket too. 50 is four levels up and is not read.
    #[test]
    fn grandparent_co_holder_is_found_within_three_levels() {
        let all = [
            proc(1, 0, "init"),
            proc(50, 1, "far"),
            proc(51, 50, "master"),
            proc(52, 51, "launcher"),
            proc(53, 52, "launcher"),
            proc(54, 53, "worker"),
        ];
        let mut fake = Fake {
            asked: Vec::new(),
            holds: vec![(50, 9), (51, 9)],
        };
        let mut sockets = vec![sock(vec![54])];
        add_related_holders(&mut fake, &mut sockets, &all);
        assert_eq!(sockets[0].holders, vec![51, 54]);
        assert!(!fake.asked.contains(&50), "asked {:?}", fake.asked);
    }

    /// Records which processes got the full read and which the light one.
    #[derive(Default)]
    struct Reads {
        all: Vec<RawProcess>,
        full: Vec<u32>,
        light: Vec<u32>,
    }

    impl Procs for Reads {
        fn list(&mut self) -> Vec<RawProcess> {
            self.all.clone()
        }
        fn detail(&mut self, p: &mut RawProcess, _: &[String]) -> bool {
            self.full.push(p.pid);
            true
        }
        fn detail_light_many(&mut self, procs: &mut [&mut RawProcess]) -> Vec<bool> {
            self.light.extend(procs.iter().map(|p| p.pid));
            vec![true; procs.len()]
        }
        fn net(&mut self, _: bool) -> Option<NetTables> {
            Some(NetTables {
                sockets: vec![sock(Vec::new())],
                established: HashMap::new(),
            })
        }
        fn locate_holders(&mut self, _: &[RawSocket], _: &[u32]) -> Option<Vec<(u32, u64)>> {
            Some(vec![(200, 9)])
        }
    }

    /// The holder and its ancestors are read in full; its group members and descendants get
    /// the light read a stop plan needs; unrelated processes are not read.
    #[test]
    fn group_members_and_descendants_get_the_light_read() {
        let grouped = |pid, ppid, pgid| RawProcess {
            pgid: Some(pgid),
            ..proc(pid, ppid, "p")
        };
        let reads = Reads {
            all: vec![
                grouped(1, 0, 1),
                grouped(100, 1, 100),
                grouped(200, 100, 200),
                grouped(201, 200, 200),
                grouped(300, 1, 200),
                grouped(400, 1, 400),
            ],
            ..Reads::default()
        };
        let host = HostInfo {
            hostname: "h".into(),
            os: "linux".into(),
            wsl: None,
            elevated: false,
            uid: None,
            user: None,
        };
        let mut probe = ListenersProbe::new(reads, Vec::new(), host);
        let want = Want {
            sockets: true,
            ..Want::default()
        };
        probe.observe(&want).expect("observe");
        let (mut full, mut light) = (probe.procs.full.clone(), probe.procs.light.clone());
        full.sort_unstable();
        light.sort_unstable();
        assert_eq!(full, vec![1, 100, 200]);
        assert_eq!(light, vec![201, 300]);
    }
}
