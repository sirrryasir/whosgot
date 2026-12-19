//! Hand parsing of `/proc/<pid>/*` (spec 3.4). Every read can fail because the process
//! exited or refused; callers treat that as "skip" or "restricted", never as an error.

use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use devports_core::model::{Field, RestrictCause};
use devports_core::raw::RawProcess;

use crate::VALUE_ALLOWLIST;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Stat {
    pub comm: String,
    pub state: char,
    pub ppid: u32,
    pub pgrp: u32,
    pub session: u32,
    pub tty_nr: i64,
    pub utime: u64,
    pub stime: u64,
    pub starttime: u64,
    pub rss_pages: i64,
}

/// Parses `/proc/<pid>/stat`. The command name sits in parentheses and may contain spaces
/// and parentheses, so the fields are counted after the last `)`.
pub(crate) fn parse_stat(s: &str) -> Option<Stat> {
    let open = s.find('(')?;
    let close = s.rfind(')')?;
    let f: Vec<&str> = s.get(close + 1..)?.split_whitespace().collect();
    Some(Stat {
        comm: s.get(open + 1..close)?.to_string(),
        state: f.first()?.chars().next()?,
        ppid: f.get(1)?.parse().ok()?,
        pgrp: f.get(2)?.parse().ok()?,
        session: f.get(3)?.parse().ok()?,
        tty_nr: f.get(4)?.parse().ok()?,
        utime: f.get(11)?.parse().ok()?,
        stime: f.get(12)?.parse().ok()?,
        starttime: f.get(19)?.parse().ok()?,
        rss_pages: f.get(21)?.parse().ok()?,
    })
}

pub(crate) fn read_stat(pid: u32) -> Option<Stat> {
    parse_stat(&fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

/// Start stamp for identity checks. A zombie counts as gone.
pub(crate) fn start_raw(pid: u32) -> Option<u64> {
    read_stat(pid)
        .filter(|s| s.state != 'Z' && s.state != 'X')
        .map(|s| s.starttime)
}

pub(crate) fn ppid(pid: u32) -> Option<u32> {
    read_stat(pid).map(|s| s.ppid)
}

/// `/proc/<pid>/stat` field 7 as `pts/N` for pseudo terminals (major 136).
fn tty_name(nr: i64) -> Option<String> {
    let major = (nr >> 8) & 0xfff;
    let minor = (nr & 0xff) | ((nr >> 12) & 0xfff00);
    (nr != 0 && major == 136).then(|| format!("pts/{minor}"))
}

fn first_uid(status: &str) -> Option<u32> {
    status
        .lines()
        .find_map(|l| l.strip_prefix("Uid:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

fn cgroup_path(s: &str) -> Option<String> {
    let line = s
        .lines()
        .find(|l| l.starts_with("0::"))
        .or_else(|| s.lines().next())?;
    line.rsplit(':').next().map(str::to_string)
}

/// Environment entries as kept by the probe: only marker names, values only for the allowlist.
pub(crate) fn scan_env(raw: &[u8], markers: &[String]) -> Vec<(String, Option<String>)> {
    let mut out: Vec<(String, Option<String>)> = Vec::new();
    for entry in raw.split(|b| *b == 0) {
        let Some(eq) = entry.iter().position(|b| *b == b'=') else {
            continue;
        };
        let name = String::from_utf8_lossy(&entry[..eq]);
        if !markers.iter().any(|m| m == name.as_ref()) || out.iter().any(|(n, _)| *n == name) {
            continue;
        }
        let value = VALUE_ALLOWLIST
            .contains(&name.as_ref())
            .then(|| String::from_utf8_lossy(&entry[eq + 1..]).into_owned());
        out.push((name.into_owned(), value));
    }
    out
}

fn strip_deleted(p: PathBuf) -> (PathBuf, bool) {
    match p.to_str().and_then(|s| s.strip_suffix(" (deleted)")) {
        Some(s) => (PathBuf::from(s), true),
        None => (p, false),
    }
}

/// The sockets in one `/proc/<pid>/fd` directory as (fd name, inode). `None` when the
/// directory cannot be read. Links are read relative to the open directory, which saves the
/// path walk of `/proc/<pid>/fd/<n>` for every descriptor.
pub(super) fn socket_fds(dir: &Path) -> Option<Vec<(String, u64)>> {
    use rustix::fs::{CWD, Dir, Mode, OFlags, openat, readlinkat};
    let fd = openat(
        CWD,
        dir,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()?;
    let mut entries = Dir::read_from(&fd).ok()?;
    let mut out = Vec::new();
    while let Some(Ok(e)) = entries.next() {
        let name = e.file_name();
        if name.to_bytes().first() == Some(&b'.') {
            continue;
        }
        let Ok(link) = readlinkat(&fd, name, Vec::with_capacity(48)) else {
            continue;
        };
        if let Some(inode) = socket_inode(&link.to_string_lossy()) {
            out.push((name.to_string_lossy().into_owned(), inode));
        }
    }
    Some(out)
}

/// `socket:[123]` link target to its inode.
pub(super) fn socket_inode(link: &str) -> Option<u64> {
    link.strip_prefix("socket:[")?
        .strip_suffix(']')?
        .parse()
        .ok()
}

/// Pairs of (pid, inode) for the sockets in `inodes` that `candidates` hold. An unreadable
/// or vanished process holds nothing as far as we can tell. Read on a few threads: a browser
/// has thousands of fds.
pub(crate) fn socket_holders(
    candidates: &[u32],
    inodes: &std::collections::HashSet<u64>,
) -> Vec<(u32, u64)> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    // Threads take the next process in turn, so one huge fd table does not hold a chunk back.
    let next = std::sync::atomic::AtomicUsize::new(0);
    let work = || {
        let mut out = Vec::new();
        while let Some(pid) =
            candidates.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
        {
            out.extend(holders_of(std::slice::from_ref(pid), inodes));
        }
        out
    };
    std::thread::scope(|s| {
        let workers: Vec<_> = (0..threads).map(|_| s.spawn(work)).collect();
        // A panicked worker's share is lost: read everything again here in that case.
        let mut all = Vec::new();
        for w in workers {
            match w.join() {
                Ok(v) => all.extend(v),
                Err(_) => return holders_of(candidates, inodes),
            }
        }
        all
    })
}

fn holders_of(candidates: &[u32], inodes: &std::collections::HashSet<u64>) -> Vec<(u32, u64)> {
    let mut out = Vec::new();
    for pid in candidates {
        let Some(socks) = socket_fds(Path::new(&format!("/proc/{pid}/fd"))) else {
            continue;
        };
        out.extend(
            socks
                .into_iter()
                .filter(|(_, i)| inodes.contains(i))
                .map(|(_, i)| (*pid, i)),
        );
    }
    out
}

/// `f` over `items` on a few threads, results in order. The items of a worker that panicked
/// are run again on this thread: a panic must not make a live process look exited.
fn par_map<T: Send>(items: &mut [T], f: &(dyn Fn(&mut T) -> bool + Sync)) -> Vec<bool> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let chunk = items.len().div_ceil(threads).max(1);
    let joined: Vec<Option<Vec<bool>>> = std::thread::scope(|s| {
        let workers: Vec<_> = items
            .chunks_mut(chunk)
            .map(|c| s.spawn(move || c.iter_mut().map(f).collect::<Vec<bool>>()))
            .collect();
        workers.into_iter().map(|w| w.join().ok()).collect()
    });
    let mut out = Vec::with_capacity(items.len());
    for (c, done) in items.chunks_mut(chunk).zip(joined) {
        match done {
            Some(v) => out.extend(v),
            None => out.extend(c.iter_mut().map(f)),
        }
    }
    out
}

/// Reads uid to name once per probe.
fn passwd() -> HashMap<u32, String> {
    let text = fs::read_to_string("/etc/passwd").unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let mut f = l.split(':');
            let name = f.next()?;
            let uid = f.nth(1)?.parse().ok()?;
            Some((uid, name.to_string()))
        })
        .collect()
}

pub(crate) struct Reader {
    btime: u64,
    /// Effective uid of this process, to tell a refusal by another user from a protected one.
    me: u32,
    clk: u64,
    page: u64,
    users: HashMap<u32, String>,
}

impl Reader {
    pub fn new() -> Self {
        Self {
            btime: 0,
            me: rustix::process::geteuid().as_raw(),
            clk: rustix::param::clock_ticks_per_second().max(1),
            page: rustix::param::page_size() as u64,
            users: HashMap::new(),
        }
    }

    fn started_at(&self, ticks: u64) -> SystemTime {
        UNIX_EPOCH
            + Duration::from_secs(self.btime)
            + Duration::from_millis(ticks * 1000 / self.clk)
    }

    /// pid, ppid, start, name for every process. Vanished processes are skipped.
    pub fn list(&mut self) -> Vec<RawProcess> {
        self.btime = fs::read_to_string("/proc/stat")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find_map(|l| l.strip_prefix("btime ")?.trim().parse().ok())
            })
            .unwrap_or(0);
        let Ok(dir) = fs::read_dir("/proc") else {
            return Vec::new();
        };
        let pids: Vec<u32> = dir
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
            .collect();
        // Hundreds of small reads: spread them over a few threads.
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
        let chunk = pids.len().div_ceil(threads).max(1);
        let this = &*self;
        std::thread::scope(|s| {
            let workers: Vec<_> = pids
                .chunks(chunk)
                .map(|c| {
                    let w = s.spawn(move || c.iter().filter_map(|p| this.process(*p)).collect());
                    (c, w)
                })
                .collect();
            workers
                .into_iter()
                .flat_map(|(c, w)| {
                    // A panicked worker must not drop its processes: read them here instead.
                    w.join().unwrap_or_else(|_| {
                        c.iter()
                            .filter_map(|p| this.process(*p))
                            .collect::<Vec<_>>()
                    })
                })
                .collect()
        })
    }

    fn process(&self, pid: u32) -> Option<RawProcess> {
        let st = read_stat(pid)?;
        Some(RawProcess {
            pid,
            ppid: Some(st.ppid),
            start_raw: st.starttime,
            started_at: Some(self.started_at(st.starttime)),
            name: st.comm.clone(),
            title: None,
            exe: None,
            exe_deleted: false,
            cmdline: None,
            cwd: None,
            cwd_deleted: false,
            user: None,
            uid: None,
            // 0: the group lives in an ancestor pid namespace (WSL2 init chain), so no group.
            pgid: Some(st.pgrp).filter(|g| *g > 0),
            sid: Some(st.session),
            tty: tty_name(st.tty_nr),
            env_markers: Vec::new(),
            cgroup: None,
            cpu_time: Some(Duration::from_millis(
                (st.utime + st.stime) * 1000 / self.clk,
            )),
            rss_bytes: u64::try_from(st.rss_pages).ok().map(|p| p * self.page),
            restricted: Default::default(),
        })
    }

    /// Details for several processes on a few threads. `full` false reads only what a stop
    /// plan needs to judge a group member or descendant: owner, executable and command line.
    pub fn detail_many(
        &mut self,
        procs: &mut [&mut RawProcess],
        markers: &[String],
        full: bool,
    ) -> Vec<bool> {
        if self.users.is_empty() {
            self.users = passwd();
        }
        let this = &*self;
        par_map(procs, &|p: &mut &mut RawProcess| {
            this.detail(p, markers, full)
        })
    }

    /// Fills exe, cmdline, cwd, uid, user, env markers and cgroup. A read that fails because
    /// the process is gone is silent; a refused read lands in `restricted.missing`, with the
    /// cause told by the owner (another user, or a protected process of this user).
    /// `users` must be loaded.
    pub fn detail(&self, p: &mut RawProcess, markers: &[String], full: bool) -> bool {
        let pid = p.pid;
        // A clean record: a read retried after a panic must not list a field twice.
        p.restricted = Default::default();
        // The owner first: it decides the cause of any refusal below.
        if let Some(uid) = fs::read_to_string(format!("/proc/{pid}/status"))
            .ok()
            .and_then(|s| first_uid(&s))
        {
            p.uid = Some(uid);
            p.user = self.users.get(&uid).cloned();
        }
        let owner_is_me = crate::sid::owner_is_me(p.uid, None, Some(self.me), None);
        let refused = |p: &mut RawProcess, f: Field| {
            p.restricted.is_restricted = true;
            p.restricted.cause = Some(crate::refusal_cause(owner_is_me, RestrictCause::Hidepid));
            p.restricted.missing.push(f);
        };
        match fs::read_link(format!("/proc/{pid}/exe")) {
            Ok(l) => {
                (p.exe, p.exe_deleted) = {
                    let (e, d) = strip_deleted(l);
                    (Some(e), d)
                }
            }
            Err(e) if e.kind() == ErrorKind::PermissionDenied => refused(p, Field::Exe),
            Err(_) => {}
        }
        match fs::read(format!("/proc/{pid}/cmdline")) {
            Ok(b) if !b.is_empty() => {
                let args: Vec<String> = b
                    .strip_suffix(&[0])
                    .unwrap_or(&b)
                    .split(|c| *c == 0)
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .collect();
                if args.len() == 1 && args[0].contains(' ') {
                    p.title = Some(args[0].clone());
                }
                p.cmdline = Some(args);
            }
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::PermissionDenied => refused(p, Field::Cmdline),
            Err(_) => {}
        }
        if !full {
            return read_stat(pid).is_some_and(|s| s.starttime == p.start_raw);
        }
        match fs::read_link(format!("/proc/{pid}/cwd")) {
            Ok(l) => {
                (p.cwd, p.cwd_deleted) = {
                    let (c, d) = strip_deleted(l);
                    (Some(c), d)
                }
            }
            Err(e) if e.kind() == ErrorKind::PermissionDenied => refused(p, Field::Cwd),
            Err(_) => {}
        }
        match fs::read(format!("/proc/{pid}/environ")) {
            Ok(b) => p.env_markers = scan_env(&b, markers),
            Err(e) if e.kind() == ErrorKind::PermissionDenied => refused(p, Field::EnvMarkers),
            Err(_) => {}
        }
        p.cgroup = fs::read_to_string(format!("/proc/{pid}/cgroup"))
            .ok()
            .and_then(|s| cgroup_path(&s));
        // Gone or replaced while we read: the half-filled record would be misleading.
        read_stat(pid).is_some_and(|s| s.starttime == p.start_raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_with_awkward_comm() {
        let line = "42 (node (npx remot) S 7 42 40 34816 42 4194560 100 0 0 0 5 3 0 0 20 0 1 0 987654 1000 250 18446744073709551615";
        let s = parse_stat(line).expect("parses");
        assert_eq!(s.comm, "node (npx remot");
        assert_eq!((s.state, s.ppid, s.pgrp, s.session), ('S', 7, 42, 40));
        assert_eq!(
            (s.utime, s.stime, s.starttime, s.rss_pages),
            (5, 3, 987654, 250)
        );
    }

    /// A worker that panics on its first item must not drop its share: every item is run
    /// again and reported alive.
    #[test]
    fn panicked_worker_items_are_read_again_not_reported_gone() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let panicked = AtomicBool::new(false);
        let mut items: Vec<u32> = (0..64).collect();
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let out = par_map(&mut items, &|i: &mut u32| {
            if *i == 40 && !panicked.swap(true, Ordering::SeqCst) {
                panic!("first read of 40 fails");
            }
            *i += 1000;
            true
        });
        std::panic::set_hook(hook);
        assert!(panicked.load(Ordering::SeqCst));
        assert_eq!(out, vec![true; 64]);
        assert!(items.iter().all(|i| *i >= 1000));
    }

    #[test]
    fn stat_truncated_is_none() {
        assert!(parse_stat("1 (a) S 0").is_none());
    }

    #[test]
    fn env_keeps_marker_names_and_allowlisted_values_only() {
        let env = b"PATH=/bin\0TERM_PROGRAM=vscode\0SECRET_TOKEN=abc\0CI=1\0";
        let markers = vec!["TERM_PROGRAM".to_string(), "CI".to_string()];
        let got = scan_env(env, &markers);
        assert_eq!(
            got,
            vec![
                ("TERM_PROGRAM".to_string(), Some("vscode".to_string())),
                ("CI".to_string(), None)
            ]
        );
    }

    #[test]
    fn socket_link_inode() {
        assert_eq!(socket_inode("socket:[4242]"), Some(4242));
        assert_eq!(socket_inode("pipe:[4242]"), None);
    }

    #[test]
    fn pty_names() {
        assert_eq!(tty_name(34816), Some("pts/0".into()));
        assert_eq!(tty_name(0), None);
    }

    #[test]
    fn cgroup_v2_path() {
        assert_eq!(
            cgroup_path("0::/user.slice/a.scope\n"),
            Some("/user.slice/a.scope".into())
        );
    }
}
