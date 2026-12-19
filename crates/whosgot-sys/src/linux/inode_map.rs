//! Socket inode to holder PID (spec 3.3). The kernel's socket table has no PIDs, so the
//! `/proc/<pid>/fd` links are read, newest PIDs first, and the walk stops as soon as every
//! socket the caller can own is matched. Matches are cached between probes.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use super::procfs::{socket_fds, socket_inode};

#[derive(Default)]
pub(crate) struct InodeMap {
    /// inode to every (pid, fd number) found holding it.
    cache: HashMap<u64, Vec<(u32, String)>>,
    root: Option<PathBuf>,
    /// Processes whose fds the last `locate` read in full, with what they held.
    pub scanned: HashSet<u32>,
    pub last_hits: Vec<(u32, u64)>,
}

impl InodeMap {
    /// Reads `root` instead of `/proc` (tests).
    #[cfg(test)]
    fn with_root(root: &Path) -> Self {
        Self {
            root: Some(root.to_path_buf()),
            ..Self::default()
        }
    }

    fn proc(&self) -> &Path {
        self.root.as_deref().unwrap_or(Path::new("/proc"))
    }

    /// Pairs of (pid, inode) for the `wanted` sockets. `required` are the ones this user
    /// could read a holder for: the walk ends once all of them have a holder, so the list can
    /// be short of co-holders. The caller completes it from the relatives of the holders
    /// found (`add_related_holders`). An unreadable or vanished process holds nothing as far
    /// as we can tell.
    pub fn locate(
        &mut self,
        wanted: &HashSet<u64>,
        required: &HashSet<u64>,
        pids: &[u32],
    ) -> Vec<(u32, u64)> {
        let proc = self.proc().to_path_buf();
        let mut hits: Vec<(u32, u64)> = Vec::new();
        let mut matched: HashSet<u64> = HashSet::new();
        self.cache.retain(|inode, holders| {
            holders.retain(|(pid, fd)| {
                let live = wanted.contains(inode)
                    && fs::read_link(proc.join(format!("{pid}/fd/{fd}")))
                        .ok()
                        .and_then(|l| socket_inode(&l.to_string_lossy()))
                        == Some(*inode);
                if live {
                    hits.push((*pid, *inode));
                    matched.insert(*inode);
                }
                live
            });
            !holders.is_empty()
        });
        self.scanned.clear();
        let mut order: Vec<u32> = pids.to_vec();
        order.sort_unstable_by(|a, b| b.cmp(a));
        for pid in order {
            if required.is_subset(&matched) {
                break;
            }
            let Some(socks) = socket_fds(&proc.join(format!("{pid}/fd"))) else {
                continue;
            };
            self.scanned.insert(pid);
            for (fd, inode) in socks {
                if wanted.contains(&inode) && !hits.contains(&(pid, inode)) {
                    hits.push((pid, inode));
                    matched.insert(inode);
                    self.cache.entry(inode).or_default().push((pid, fd));
                }
            }
        }
        self.last_hits = hits.clone();
        hits
    }

    /// Like `procfs::socket_holders`, but processes the last walk already read are answered
    /// from its result.
    pub fn holders_among(&self, candidates: &[u32], inodes: &HashSet<u64>) -> Vec<(u32, u64)> {
        let (known, rest): (Vec<u32>, Vec<u32>) =
            candidates.iter().partition(|p| self.scanned.contains(p));
        let mut out: Vec<(u32, u64)> = self
            .last_hits
            .iter()
            .filter(|(p, i)| known.contains(p) && inodes.contains(i))
            .copied()
            .collect();
        out.extend(super::procfs::socket_holders(&rest, inodes));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::os::unix::fs::MetadataExt;

    fn inode_of(l: &TcpListener) -> u64 {
        use std::os::fd::AsRawFd;
        fs::metadata(format!("/proc/self/fd/{}", l.as_raw_fd()))
            .expect("fd")
            .ino()
    }

    #[test]
    fn finds_own_socket_then_serves_it_from_cache() {
        let l = TcpListener::bind("127.0.0.1:0").expect("bind");
        let inode = inode_of(&l);
        let wanted: HashSet<u64> = [inode].into();
        let me = std::process::id();
        let mut m = InodeMap::default();
        assert_eq!(m.locate(&wanted, &wanted, &[me]), vec![(me, inode)]);
        // No pids to walk: only the cache can answer.
        assert_eq!(m.locate(&wanted, &wanted, &[]), vec![(me, inode)]);
        drop(l);
        assert!(m.locate(&wanted, &HashSet::new(), &[]).is_empty());
    }

    fn fake_proc(holders: &[(u32, u64)]) -> tempfile::TempDir {
        let t = tempfile::tempdir().expect("tmp");
        for (i, (pid, inode)) in holders.iter().enumerate() {
            let fd = t.path().join(format!("{pid}/fd"));
            fs::create_dir_all(&fd).expect("mkdir");
            std::os::unix::fs::symlink(format!("socket:[{inode}]"), fd.join(format!("{}", 3 + i)))
                .expect("link");
        }
        t
    }

    #[test]
    fn walk_stops_when_every_required_socket_has_a_holder() {
        // Both pids hold inode 7. Newest first, the walk ends at 200: pid 100 is left to the
        // relatives scan, so this is the contract that scan relies on.
        let t = fake_proc(&[(100, 7), (200, 7)]);
        let wanted: HashSet<u64> = [7].into();
        let mut m = InodeMap::with_root(t.path());
        assert_eq!(m.locate(&wanted, &wanted, &[100, 200]), vec![(200, 7)]);
        // Inode 8 is only held by pid 100, so the walk goes on and records both holders of 7.
        let t = fake_proc(&[(100, 7), (200, 7), (100, 8)]);
        let wanted: HashSet<u64> = [7, 8].into();
        let mut m = InodeMap::with_root(t.path());
        let mut all = m.locate(&wanted, &wanted, &[100, 200]);
        all.sort();
        assert_eq!(all, vec![(100, 7), (100, 8), (200, 7)]);
        // The cache keeps every holder for the next refresh.
        let mut again = m.locate(&wanted, &wanted, &[]);
        again.sort();
        assert_eq!(again, vec![(100, 7), (100, 8), (200, 7)]);
    }

    #[test]
    fn socket_link_inode() {
        assert_eq!(socket_inode("socket:[4242]"), Some(4242));
        assert_eq!(socket_inode("pipe:[4242]"), None);
    }
}
