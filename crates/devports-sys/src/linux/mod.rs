//! Linux: sockets from `listeners` plus `/proc/net`, processes from `/proc` (spec 3.3, 3.4).

use std::collections::HashSet;

use devports_core::raw::RawProcess;

use crate::listeners_probe::{NetTables, Procs};

pub(crate) mod actuator;
mod proc_net;
mod procfs;

pub(crate) struct OsProcs(procfs::Reader);

impl Procs for OsProcs {
    fn list(&mut self) -> Vec<RawProcess> {
        self.0.list()
    }

    fn detail(&mut self, p: &mut RawProcess, markers: &[String]) -> bool {
        self.0.detail(p, markers)
    }

    fn socket_holders(&mut self, candidates: &[u32], inodes: &HashSet<u64>) -> Vec<(u32, u64)> {
        procfs::socket_holders(candidates, inodes)
    }

    fn net(&mut self) -> Option<NetTables> {
        Some(proc_net::read())
    }
}

impl OsProcs {
    pub fn new() -> Self {
        Self(procfs::Reader::new())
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
