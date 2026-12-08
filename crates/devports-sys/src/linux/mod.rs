//! Linux: sockets from netlink `sock_diag` (or `/proc/net`), holders from `/proc/<pid>/fd`,
//! processes from `/proc` (spec 3.3, 3.4).

use std::collections::HashSet;

use devports_core::raw::RawProcess;
#[cfg(not(feature = "listeners"))]
use devports_core::raw::RawSocket;

use crate::listeners_probe::{NetTables, Procs};

pub(crate) mod actuator;
#[cfg(not(feature = "listeners"))]
mod inode_map;
mod netlink;
mod proc_net;
mod procfs;

pub(crate) struct OsProcs {
    reader: procfs::Reader,
    #[cfg(not(feature = "listeners"))]
    inodes: inode_map::InodeMap,
    /// Read `/proc/net` even where netlink works (`DEVPORTS_FORCE_PROCNET=1`, or tests).
    force_procnet: bool,
}

impl Procs for OsProcs {
    fn list(&mut self) -> Vec<RawProcess> {
        self.reader.list()
    }

    fn detail(&mut self, p: &mut RawProcess, markers: &[String]) -> bool {
        self.reader.detail_many(&mut [p], markers, true)[0]
    }

    fn detail_many(&mut self, procs: &mut [&mut RawProcess], markers: &[String]) -> Vec<bool> {
        self.reader.detail_many(procs, markers, true)
    }

    fn detail_light_many(&mut self, procs: &mut [&mut RawProcess]) -> Vec<bool> {
        self.reader.detail_many(procs, &[], false)
    }

    fn socket_holders(&mut self, candidates: &[u32], inodes: &HashSet<u64>) -> Vec<(u32, u64)> {
        #[cfg(not(feature = "listeners"))]
        return self.inodes.holders_among(candidates, inodes);
        #[cfg(feature = "listeners")]
        procfs::socket_holders(candidates, inodes)
    }

    /// Netlink runs on a second thread while the process list is read.
    fn list_and_net(
        &mut self,
        list: bool,
        net: Option<bool>,
    ) -> (Vec<RawProcess>, Option<NetTables>) {
        let force = self.force_procnet;
        std::thread::scope(|s| {
            let table = net.map(|c| s.spawn(move || read_net(force, c)));
            let procs = if list { self.list() } else { Vec::new() };
            let table = table.map(|t| t.join().unwrap_or_else(|_| proc_net::read()));
            (procs, table)
        })
    }

    /// Netlink first. `/proc/net` when it is refused (sandboxes, WSL1) or when
    /// `DEVPORTS_FORCE_PROCNET=1`.
    fn net(&mut self, connections: bool) -> Option<NetTables> {
        Some(read_net(self.force_procnet, connections))
    }

    #[cfg(not(feature = "listeners"))]
    fn locate_holders(&mut self, sockets: &[RawSocket], pids: &[u32]) -> Option<Vec<(u32, u64)>> {
        let me = uid();
        let root = elevated();
        let wanted: HashSet<u64> = sockets.iter().filter_map(|s| s.inode).collect();
        // Only sockets of this user have holders this user can read (all of them as root).
        let required: HashSet<u64> = sockets
            .iter()
            .filter(|s| root || s.uid == me)
            .filter_map(|s| s.inode)
            .collect();
        Some(self.inodes.locate(&wanted, &required, pids))
    }
}

fn read_net(force_procnet: bool, connections: bool) -> NetTables {
    let native = if force_procnet {
        None
    } else {
        netlink::read(connections).ok()
    };
    native.unwrap_or_else(proc_net::read)
}

impl OsProcs {
    /// The `/proc/net` reader whatever the environment says.
    pub fn new_procnet() -> Self {
        Self {
            force_procnet: true,
            ..Self::new()
        }
    }

    pub fn new() -> Self {
        Self {
            reader: procfs::Reader::new(),
            #[cfg(not(feature = "listeners"))]
            inodes: Default::default(),
            force_procnet: std::env::var_os("DEVPORTS_FORCE_PROCNET").is_some_and(|v| v == "1"),
        }
    }
}

pub(crate) fn elevated() -> bool {
    rustix::process::geteuid().is_root()
}

pub(crate) fn uid() -> Option<u32> {
    Some(rustix::process::getuid().as_raw())
}

/// Unix compares ownership by uid, which is always known here.
pub(crate) fn user() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    type Row = (String, Option<u32>, Option<u64>);

    fn rows(t: &NetTables) -> Vec<Row> {
        let mut v: Vec<Row> = t
            .sockets
            .iter()
            .map(|s| (format!("{:?} {}", s.protocol, s.local), s.uid, s.inode))
            .collect();
        v.sort();
        v
    }

    /// Both readers see the same listening and bound sockets. Sockets can come and go between
    /// the two reads, so a few tries are allowed.
    #[test]
    #[cfg_attr(not(feature = "real-os"), ignore)]
    fn netlink_and_procnet_agree() {
        let _keep = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        for _ in 0..5 {
            let n = netlink::read(true).expect("netlink works on this host");
            let p = proc_net::read();
            if rows(&n) == rows(&p) {
                assert!(!n.sockets.is_empty());
                return;
            }
        }
        panic!("netlink and /proc/net disagree");
    }
}
