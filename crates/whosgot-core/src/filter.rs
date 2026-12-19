//! The query language shared by the TUI filter, CLI `--filter` and MCP `query` (spec 4.6).
//! Tokens are separated by whitespace and ANDed; `-` or `!` negates one.

use std::time::Duration;

use serde::Serialize;

use crate::error::FilterError;
use crate::model::{ExposureLevel, Listener, Snapshot, Verdict};

#[derive(Debug, Clone, PartialEq)]
pub struct Query {
    terms: Vec<Term>,
}

#[derive(Debug, Clone, PartialEq)]
struct Term {
    neg: bool,
    kind: Kind,
}

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Fuzzy(String),
    Port(u16, u16),
    Field {
        key: Key,
        value: String,
        exact: bool,
    },
    Flag(Flag),
    Cmp {
        key: Num,
        op: Op,
        value: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Key {
    Project,
    App,
    Origin,
    User,
    Container,
    Pid,
    Proto,
    Bind,
    Cat,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Flag {
    Stale,
    Idle,
    Active,
    Exposed,
    Orphaned,
    Container,
    Restricted,
    Mine,
    Hidden,
    Leased,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Num {
    /// Seconds.
    Up,
    /// Seconds.
    Idle,
    Conn,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Op {
    Gt,
    Ge,
    Lt,
    Le,
    Eq,
}

fn err(pos: usize, msg: impl Into<String>) -> FilterError {
    FilterError {
        pos,
        msg: msg.into(),
    }
}

/// `3000`, `:3000` or `3000-3999`.
fn port_range(s: &str) -> Option<(u16, u16)> {
    let s = s.strip_prefix(':').unwrap_or(s);
    let (a, b) = s.split_once('-').unwrap_or((s, s));
    let (a, b) = (a.parse().ok()?, b.parse().ok()?);
    Some((a, b))
}

pub fn parse(q: &str) -> Result<Query, FilterError> {
    let mut terms = Vec::new();
    let mut rest = q;
    while let Some(start) = rest.find(|c: char| !c.is_whitespace()) {
        let tail = &rest[start..];
        let len = tail.find(char::is_whitespace).unwrap_or(tail.len());
        let pos = q.len() - rest.len() + start;
        terms.push(term(&tail[..len], pos)?);
        rest = &tail[len..];
    }
    Ok(Query { terms })
}

fn term(tok: &str, pos: usize) -> Result<Term, FilterError> {
    let (neg, t) = match tok.strip_prefix(['-', '!']) {
        Some(t) => (true, t),
        None => (false, tok),
    };
    if t.is_empty() {
        return Err(err(pos, "nothing after the negation"));
    }
    let range = |v: &str| match port_range(v) {
        Some((a, b)) if a <= b => Ok(Kind::Port(a, b)),
        _ => Err(err(pos, format!("bad port or range: {v}"))),
    };
    // `8080abc` is not a port: it falls through to a fuzzy word.
    if t.starts_with(':') || port_range(t).is_some() {
        return Ok(Term {
            neg,
            kind: range(t)?,
        });
    }
    if t.starts_with(|c: char| c.is_ascii_digit()) {
        return Ok(Term {
            neg,
            kind: Kind::Fuzzy(t.to_lowercase()),
        });
    }
    let Some(i) = t.find([':', '=', '<', '>']) else {
        return Ok(Term {
            neg,
            kind: Kind::Fuzzy(t.to_lowercase()),
        });
    };
    let (key, after) = t.split_at(i);
    let (op, value) = match after.as_bytes() {
        [b'>', b'=', ..] => (Op::Ge, &after[2..]),
        [b'<', b'=', ..] => (Op::Le, &after[2..]),
        [b'>', ..] => (Op::Gt, &after[1..]),
        [b'<', ..] => (Op::Lt, &after[1..]),
        _ => (Op::Eq, &after[1..]),
    };
    let exact = after.starts_with('=');
    let colon = after.starts_with(':');
    if value.is_empty() {
        return Err(err(pos, format!("no value after {key}")));
    }
    let key_l = key.to_ascii_lowercase();
    let num = match key_l.as_str() {
        "up" => Some(Num::Up),
        "idle" => Some(Num::Idle),
        "conn" => Some(Num::Conn),
        _ => None,
    };
    let kind = if let Some(n) = num {
        if colon {
            return Err(err(pos, format!("use {key}>, {key}< or {key}=")));
        }
        let value = if n == Num::Conn {
            value
                .parse()
                .map_err(|_| err(pos, format!("not a number: {value}")))?
        } else {
            humantime::parse_duration(value)
                .map_err(|_| err(pos, format!("not a duration: {value}")))?
                .as_secs()
        };
        Kind::Cmp { key: n, op, value }
    } else if !(colon || exact) {
        return Err(err(pos, format!("{key} does not take a comparison")));
    } else if key_l == "is" {
        Kind::Flag(
            flag(&value.to_ascii_lowercase())
                .ok_or_else(|| err(pos, format!("unknown state is:{value}")))?,
        )
    } else if key_l == "port" {
        range(value)?
    } else {
        let key = match key_l.as_str() {
            "project" => Key::Project,
            "app" => Key::App,
            "origin" => Key::Origin,
            "user" => Key::User,
            "container" => Key::Container,
            "pid" => Key::Pid,
            "proto" => Key::Proto,
            "bind" => Key::Bind,
            "cat" => Key::Cat,
            _ => return Err(err(pos, format!("unknown key {key}"))),
        };
        Kind::Field {
            key,
            value: value.to_lowercase(),
            exact,
        }
    };
    Ok(Term { neg, kind })
}

fn flag(s: &str) -> Option<Flag> {
    Some(match s {
        "stale" => Flag::Stale,
        "idle" => Flag::Idle,
        "active" => Flag::Active,
        "exposed" => Flag::Exposed,
        "orphaned" => Flag::Orphaned,
        "container" => Flag::Container,
        "restricted" => Flag::Restricted,
        "mine" => Flag::Mine,
        "hidden" => Flag::Hidden,
        "leased" => Flag::Leased,
        _ => return None,
    })
}

/// The JSON name of an enum value (`tool-internal`, `lan`).
fn json_name<T: Serialize>(t: &T) -> String {
    serde_json::to_value(t)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// Case-insensitive subsequence match.
fn fuzzy(needle: &str, hay: &str) -> bool {
    let mut it = hay.chars().flat_map(char::to_lowercase);
    needle.chars().all(|n| it.any(|h| h == n))
}

impl Query {
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    /// The plain words that match fuzzily (lowercase), for a UI to mark the matched characters.
    pub fn fuzzy_words(&self) -> Vec<&str> {
        self.terms
            .iter()
            .filter(|t| !t.neg)
            .filter_map(|t| match &t.kind {
                Kind::Fuzzy(n) => Some(n.as_str()),
                _ => None,
            })
            .collect()
    }

    /// The query asks for rows the default view hides, so it should include them (spec 4.6).
    pub fn names_hidden(&self) -> bool {
        self.terms.iter().any(|t| {
            !t.neg
                && match &t.kind {
                    Kind::Flag(Flag::Hidden) => true,
                    Kind::Field {
                        key: Key::Cat,
                        value,
                        ..
                    } => {
                        "system".contains(value.as_str())
                            || "tool-internal".contains(value.as_str())
                    }
                    _ => false,
                }
        })
    }

    pub fn matches(&self, l: &Listener, snap: &Snapshot) -> bool {
        let cx = Cx::new(l, snap);
        self.terms.iter().all(|t| cx.term(&t.kind) != t.neg)
    }
}

struct Cx<'a> {
    l: &'a Listener,
    snap: &'a Snapshot,
    proc: Option<&'a crate::model::Process>,
    project: Option<&'a crate::model::Project>,
    container: Option<&'a crate::model::Container>,
}

impl<'a> Cx<'a> {
    fn new(l: &'a Listener, snap: &'a Snapshot) -> Self {
        Self {
            l,
            snap,
            proc: l
                .process
                .and_then(|k| snap.processes.iter().find(|p| p.key == k)),
            project: l
                .project
                .as_ref()
                .and_then(|id| snap.projects.iter().find(|p| &p.id == id)),
            container: l
                .container
                .as_ref()
                .and_then(|id| snap.containers.iter().find(|c| &c.id == id)),
        }
    }

    fn values(&self, key: Key) -> Vec<String> {
        let l = self.l;
        let mut v: Vec<String> = match key {
            Key::Project => self
                .project
                .map(|p| vec![p.name.clone(), p.id.0.clone()])
                .unwrap_or_default(),
            Key::App => l
                .framework
                .iter()
                .flat_map(|f| [f.name.clone(), f.id.clone()])
                .collect(),
            Key::Origin => l.origin.id.iter().chain(&l.origin.name).cloned().collect(),
            Key::User => {
                let uid = self
                    .proc
                    .and_then(|p| p.uid.as_ref())
                    .or(l.owner_uid.as_ref());
                let mut v: Vec<String> =
                    self.proc.and_then(|p| p.user.clone()).into_iter().collect();
                if let Some(u) = uid {
                    v.push(u.0.clone());
                    if u.0 == "0" {
                        v.push("root".into());
                    }
                }
                v
            }
            Key::Container => self
                .container
                .map(|c| c.name.clone())
                .into_iter()
                .chain(l.container.as_ref().map(|c| c.0.clone()))
                .collect(),
            Key::Pid => l.process.map(|k| k.pid.to_string()).into_iter().collect(),
            Key::Proto => vec![l.protocol.as_str().into()],
            Key::Bind => {
                let mut v = vec![json_name(&l.exposure.level)];
                v.extend(l.binds.iter().map(|b| json_name(&b.scope)));
                if l.exposure.level == ExposureLevel::Loopback {
                    v.push("local".into());
                }
                v
            }
            Key::Cat => vec![json_name(&l.category)],
        };
        v.iter_mut().for_each(|s| *s = s.to_lowercase());
        v
    }

    fn up(&self) -> Option<Duration> {
        let start = self
            .proc
            .map(|p| p.started_at)
            .or(self.container.and_then(|c| c.started_at))?;
        self.snap.taken_at.duration_since(start).ok()
    }

    fn term(&self, k: &Kind) -> bool {
        let l = self.l;
        match k {
            Kind::Port(a, b) => (*a..=*b).contains(&l.port),
            Kind::Field { key, value, exact } => self.values(*key).iter().any(|v| {
                if *exact {
                    v == value
                } else {
                    v.contains(value.as_str())
                }
            }),
            Kind::Fuzzy(n) => {
                let mut hay = vec![l.port.to_string()];
                for key in [Key::Project, Key::App, Key::Origin, Key::Container] {
                    hay.extend(self.values(key));
                }
                hay.extend(
                    self.proc
                        .and_then(|p| p.cmdline.as_ref())
                        .map(|c| c.join(" ")),
                );
                hay.iter().any(|h| fuzzy(n, h))
            }
            Kind::Flag(f) => match f {
                Flag::Stale => l.staleness.verdict == Verdict::Stale,
                Flag::Idle => l.staleness.verdict == Verdict::Idle,
                Flag::Active => l.staleness.verdict == Verdict::Active,
                Flag::Exposed => matches!(
                    l.exposure.level,
                    ExposureLevel::Lan | ExposureLevel::Vpn | ExposureLevel::Public
                ),
                Flag::Orphaned => l.origin.orphaned,
                Flag::Container => l.container.is_some(),
                Flag::Restricted => l.restricted.is_restricted,
                // shortcut: the current user only; MCP narrows to the caller's session itself.
                Flag::Mine => {
                    self.snap.host.uid.is_some()
                        && l.owner_uid.as_ref().map(|u| u.0.as_str())
                            == self.snap.host.uid.map(|u| u.to_string()).as_deref()
                }
                Flag::Hidden => l.hidden_by_default,
                Flag::Leased => l.lease.is_some(),
            },
            Kind::Cmp { key, op, value } => {
                let have = match key {
                    Num::Up => self.up().map(|d| d.as_secs()),
                    Num::Idle => l.staleness.idle_for.map(|d| d.as_secs()),
                    Num::Conn => l.activity.connections.map(u64::from),
                };
                have.is_some_and(|h| match op {
                    Op::Gt => h > *value,
                    Op::Ge => h >= *value,
                    Op::Lt => h < *value,
                    Op::Le => h <= *value,
                    Op::Eq => h == *value,
                })
            }
        }
    }
}
