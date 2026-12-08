//! What an agent may see (spec 7.4, 13.22): who the caller is, which rows belong to other
//! users, and the last clean-up of every string before it leaves the server.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use devports_core::enrich::origin;
use devports_core::model::{Origin, ProcKey, Process, Snapshot};
use devports_core::rules::Rules;
use devports_core::schema::sanitize;
use devports_core::schema::{CompactListener, ListenerDoc};
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Longest text field in a result (spec 7.4, rule 6).
const MAX_TEXT: usize = 300;

/// The caller as the server sees itself, from the server's own process.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CallerDoc {
    /// Origin id of the session that runs this server (`claude-code`), or `unknown`.
    pub origin: String,
    pub session_root_pid: Option<u32>,
    pub project_root: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Me {
    pub origin: String,
    pub session: Option<ProcKey>,
    pub uid: Option<String>,
    pub cwd: Option<PathBuf>,
    pub project_root: Option<PathBuf>,
    /// This server's own process, recorded in the leases it takes.
    pub server: Option<ProcKey>,
}

fn ancestors<'a>(snap: &'a Snapshot, p: &'a Process) -> Vec<&'a Process> {
    let mut out: Vec<&Process> = Vec::new();
    let mut cur = p.ppid;
    // The depth cap also ends a cycle in a damaged process table.
    while let Some(pid) = cur.filter(|_| out.len() < 64) {
        let Some(q) = snap.processes.iter().find(|q| q.key.pid == pid) else {
            break;
        };
        if q.key.pid == p.key.pid {
            break;
        }
        out.push(q);
        cur = q.ppid;
    }
    out
}

impl Me {
    pub fn resolve(snap: &Snapshot, rules: &Rules, self_pid: u32) -> Self {
        let host_uid = snap
            .host
            .uid
            .map(|u| u.to_string())
            .or(snap.host.user.clone());
        let Some(p) = snap.processes.iter().find(|p| p.key.pid == self_pid) else {
            return Self {
                origin: "unknown".into(),
                session: None,
                uid: host_uid,
                cwd: None,
                project_root: None,
                server: None,
            };
        };
        let o: Origin = origin::detect(&ancestors(snap, p), p, p.cgroup.as_deref(), None, rules);
        let project_root = p.cwd.as_deref().and_then(|c| project_of(snap, c));
        Self {
            origin: o.id.unwrap_or_else(|| "unknown".into()),
            session: o.session.map(|s| s.root),
            uid: p.uid.as_ref().map(|u| u.0.clone()).or(host_uid),
            cwd: p.cwd.clone(),
            project_root,
            server: Some(p.key),
        }
    }

    pub fn doc(&self) -> CallerDoc {
        CallerDoc {
            origin: self.origin.clone(),
            session_root_pid: self.session.map(|s| s.pid),
            project_root: self
                .project_root
                .as_deref()
                .map(|p| sanitize::text(&p.to_string_lossy())),
        }
    }
}

/// The root of the deepest detected project that contains `path`.
pub fn project_of(snap: &Snapshot, path: &Path) -> Option<PathBuf> {
    snap.projects
        .iter()
        .filter(|p| path.starts_with(&p.root))
        .max_by_key(|p| p.root.components().count())
        .map(|p| p.root.clone())
}

/// One snapshot, its documents (one per listener, same order) and the caller.
pub struct View {
    pub snap: Arc<Snapshot>,
    pub docs: Vec<ListenerDoc>,
    pub me: Me,
}

impl View {
    /// Spec 13.22: the row belongs to another user of this machine.
    pub fn other_user(&self, i: usize) -> bool {
        matches!(
            (&self.snap.listeners[i].owner_uid, &self.me.uid),
            (Some(o), Some(m)) if o.0 != *m
        )
    }

    pub fn started_by_caller(&self, i: usize) -> bool {
        let mine = self.snap.listeners[i]
            .origin
            .session
            .as_ref()
            .map(|s| s.root);
        mine.is_some() && mine == self.me.session
    }
}

/// A listener as a model sees it. Rows of other users carry only port, bind and owner.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Row {
    #[serde(flatten)]
    pub listener: CompactListener,
    /// Other users' rows only: the owner's user name or uid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// Other users' rows only: bind addresses.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub binds: Vec<String>,
    /// Section 6 record, with `detail: "full"`. Never present for other users' rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<ListenerDoc>,
}

pub fn row(v: &View, i: usize, full: bool) -> Row {
    let d = &v.docs[i];
    if !v.other_user(i) {
        return Row {
            // No stop tool in v0.1: nothing is offered as stoppable.
            listener: CompactListener::new(d, v.started_by_caller(i)),
            owner: None,
            binds: Vec::new(),
            record: full.then(|| d.clone()),
        };
    }
    let owner = d
        .owner
        .as_ref()
        .map(|o| o.user.clone().unwrap_or_else(|| o.uid.clone()));
    Row {
        listener: CompactListener {
            // The real id carries the pid and start time.
            id: format!("{}:{}", d.protocol, d.port),
            port: d.port,
            protocol: d.protocol.clone(),
            app: None,
            project: None,
            project_root: None,
            origin: "unknown".into(),
            started_by_caller: false,
            orphaned: false,
            uptime_secs: None,
            state: "unknown".into(),
            connections: None,
            exposure: d.exposure.level.clone(),
            container: None,
            pid: None,
            url: None,
            stoppable: false,
        },
        owner,
        binds: d.binds.iter().map(|b| b.address.clone()).collect(),
        record: None,
    }
}

fn clamp_value(v: &mut Value) {
    match v {
        Value::String(s) => {
            let clean = sanitize::text(s);
            *s = clean.chars().take(MAX_TEXT).collect();
        }
        Value::Array(a) => a.iter_mut().for_each(clamp_value),
        Value::Object(o) => o.values_mut().for_each(clamp_value),
        _ => {}
    }
}

/// Every string in a result: controls and escapes stripped, at most 300 characters.
/// The records are already sanitised; this is the check at the door.
pub fn clamp<T: Serialize + DeserializeOwned>(out: &T) -> Result<T, String> {
    let mut v = serde_json::to_value(out).map_err(|e| e.to_string())?;
    clamp_value(&mut v);
    serde_json::from_value(v).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_strips_and_truncates() {
        let mut v = serde_json::json!({"a": ["\u{1b}[31mred\u{1b}[0m\u{7}", "x".repeat(400)]});
        clamp_value(&mut v);
        assert_eq!(v["a"][0], "red");
        assert_eq!(
            v["a"][1].as_str().map(|s| s.chars().count()),
            Some(MAX_TEXT)
        );
    }
}
