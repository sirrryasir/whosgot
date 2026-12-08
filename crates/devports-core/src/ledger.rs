//! Activity history (spec 3.11): what every devports process saw, per listener id, kept in
//! `<state_dir>/ledger.json`. Writes are atomic (temp file and rename) under an advisory lock;
//! concurrent instances merge by taking the latest activity.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::model::{ListenerId, ProcKey, Snapshot};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    #[serde(with = "humantime_serde")]
    pub first_seen: SystemTime,
    #[serde(with = "humantime_serde")]
    pub last_seen: SystemTime,
    #[serde(default, with = "humantime_serde")]
    pub last_active_at: Option<SystemTime>,
    pub samples: u32,
}

impl Entry {
    fn merge(&mut self, o: &Entry) {
        self.first_seen = self.first_seen.min(o.first_seen);
        self.last_seen = self.last_seen.max(o.last_seen);
        self.last_active_at = self.last_active_at.max(o.last_active_at);
        self.samples = self.samples.max(o.samples);
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Stored {
    #[serde(default)]
    entries: BTreeMap<ListenerId, Entry>,
}

/// Rows with no process in their id are kept this long after they were last seen.
const KEEP_UNOWNED: Duration = Duration::from_secs(24 * 3600);

#[derive(Debug, Default)]
pub struct Ledger {
    /// `None`: memory only.
    path: Option<PathBuf>,
    entries: BTreeMap<ListenerId, Entry>,
}

impl Ledger {
    /// A missing or unreadable-as-JSON file is an empty ledger; other I/O errors are errors.
    pub fn open(path: impl Into<PathBuf>) -> io::Result<Self> {
        let path = path.into();
        let entries = read::<Stored>(&path)?.entries;
        Ok(Self {
            path: Some(path),
            entries,
        })
    }

    pub fn get(&self, id: &ListenerId) -> Option<&Entry> {
        self.entries.get(id)
    }

    /// Adds what `snap` saw, merges with the file, prunes dead listeners and writes back.
    /// Memory is updated even when the write fails.
    pub fn record(&mut self, snap: &Snapshot) -> io::Result<()> {
        for l in &snap.listeners {
            let a = &l.activity;
            let seen = Entry {
                first_seen: a.observed_since.unwrap_or(snap.taken_at),
                last_seen: snap.taken_at,
                last_active_at: a.last_active_at,
                samples: a.samples,
            };
            self.entries
                .entry(l.id.clone())
                .and_modify(|e| e.merge(&seen))
                .or_insert(seen);
        }
        prune(&mut self.entries, snap);
        let Some(path) = &self.path else {
            return Ok(());
        };
        let mine = &self.entries;
        let merged = locked_update(path, |f: &mut Stored| {
            let before = f.entries.clone();
            for (id, e) in mine {
                f.entries
                    .entry(id.clone())
                    .and_modify(|d| d.merge(e))
                    .or_insert(*e);
            }
            prune(&mut f.entries, snap);
            f.entries != before
        })?;
        self.entries = merged.entries;
        Ok(())
    }
}

/// Drops entries absent from `snap` whose process is dead, and process-less entries that
/// have been absent for a day.
fn prune(entries: &mut BTreeMap<ListenerId, Entry>, snap: &Snapshot) {
    let present: BTreeSet<&ListenerId> = snap.listeners.iter().map(|l| &l.id).collect();
    let alive: BTreeSet<ProcKey> = snap.processes.iter().map(|p| p.key).collect();
    entries.retain(|id, e| {
        present.contains(id)
            || match proc_of(id) {
                Some(k) => alive.contains(&k),
                None => snap
                    .taken_at
                    .duration_since(e.last_seen)
                    .is_ok_and(|d| d < KEEP_UNOWNED),
            }
    });
}

/// `tcp:3212:48811:1796738531` names a process; `c:` and `u:` ids do not.
fn proc_of(id: &ListenerId) -> Option<ProcKey> {
    let mut it = id.0.split(':').skip(2);
    let pid = it.next()?.parse().ok()?;
    let start_raw = it.next()?.parse().ok()?;
    Some(ProcKey { pid, start_raw })
}

/// Reads JSON state; missing or corrupt is the default value.
pub(crate) fn read<T: DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    match fs::read(path) {
        Ok(b) => Ok(serde_json::from_slice(&b).unwrap_or_default()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e),
    }
}

/// Read a JSON state file under a shared lock on `<path>.lock`, so it is never seen half
/// way through a `locked_update`. A missing file is the default value and takes no lock.
pub(crate) fn locked_read<T: DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    if !path.exists() {
        return Ok(T::default());
    }
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(with_suffix(path, ".lock"))?;
    lock.lock_shared()?;
    read(path)
}

/// Read, change and atomically rewrite a JSON state file under an exclusive lock on
/// `<path>.lock` (the data file itself is replaced by rename, so it cannot carry the lock).
/// `f` returns whether it changed anything; if not, the file is not rewritten.
pub(crate) fn locked_update<T, F>(path: &Path, f: F) -> io::Result<T>
where
    T: Serialize + DeserializeOwned + Default,
    F: FnOnce(&mut T) -> bool,
{
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(with_suffix(path, ".lock"))?;
    lock.lock()?;
    let mut value: T = read(path)?;
    if !f(&mut value) && path.exists() {
        return Ok(value);
    }
    let tmp = with_suffix(path, &format!(".tmp.{}", std::process::id()));
    let written = (|| {
        let mut file = File::create(&tmp)?;
        file.write_all(&serde_json::to_vec_pretty(&value).map_err(io::Error::other)?)?;
        file.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    // The lock is released when `lock` is dropped.
    written.map(|()| value)
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}
