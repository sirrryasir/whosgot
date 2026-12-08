//! Hand parsing of `/proc/<pid>/*` (spec 3.4). Every read can fail because the process
//! exited or refused; callers treat that as "skip" or "restricted", never as an error.

use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;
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

/// `socket:[123]` link target to its inode.
fn socket_inode(link: &str) -> Option<u64> {
    link.strip_prefix("socket:[")?
        .strip_suffix(']')?
        .parse()
        .ok()
}

/// Pairs of (pid, inode) for the sockets in `inodes` that `candidates` hold. An unreadable
/// or vanished process holds nothing as far as we can tell.
pub(crate) fn socket_holders(
    candidates: &[u32],
    inodes: &std::collections::HashSet<u64>,
) -> Vec<(u32, u64)> {
    let mut out = Vec::new();
    for pid in candidates {
        let Ok(dir) = fs::read_dir(format!("/proc/{pid}/fd")) else {
            continue;
        };
        for e in dir.flatten() {
            let inode = fs::read_link(e.path())
                .ok()
                .and_then(|l| socket_inode(&l.to_string_lossy()));
            if let Some(i) = inode.filter(|i| inodes.contains(i)) {
                out.push((*pid, i));
            }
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
    clk: u64,
    page: u64,
    users: HashMap<u32, String>,
}

impl Reader {
    pub fn new() -> Self {
        Self {
            btime: 0,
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
        dir.flatten()
            .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
            .filter_map(|pid| {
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
                    pgid: Some(st.pgrp),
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
            })
            .collect()
    }

    /// Fills exe, cmdline, cwd, uid, user, env markers and cgroup. A read that fails because
    /// the process is gone is silent; a refused read lands in `restricted.missing`.
    pub fn detail(&mut self, p: &mut RawProcess, markers: &[String]) -> bool {
        if self.users.is_empty() {
            self.users = passwd();
        }
        let pid = p.pid;
        let refused = |p: &mut RawProcess, f: Field| {
            p.restricted.is_restricted = true;
            p.restricted.cause = Some(RestrictCause::OtherUser);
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
        if let Some(uid) = fs::read_to_string(format!("/proc/{pid}/status"))
            .ok()
            .and_then(|s| first_uid(&s))
        {
            p.uid = Some(uid);
            p.user = self.users.get(&uid).cloned();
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
