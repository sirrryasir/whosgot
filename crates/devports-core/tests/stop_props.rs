//! Spec 10.7: for random process trees, a plan never reaches what it must not.

mod common;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, UNIX_EPOCH};

use common::*;
use devports_core::config::McpScope;
use devports_core::engine::{Caller, CallerKind, Depth};
use devports_core::enrich::origin::is_boundary;
use devports_core::model::ProcKey;
use devports_core::raw::RawProcess;
use devports_core::rules::Rules;
use devports_core::stop::{StopOptions, UnitKind};
use devports_core::testing::FakeClock;
use proptest::prelude::*;
use tempfile::TempDir;

const KINDS: &[(&str, &[&str])] = &[
    ("node", &["node", "server.js"]),
    ("npm", &["npm", "run", "dev"]),
    ("sh", &["sh", "-c", "next dev"]),
    ("bash", &["bash"]),
    ("tmux", &["tmux"]),
    ("code", &["code"]),
    ("claude", &["claude"]),
    ("next-server", &["next-server"]),
    ("python3", &["python3", "app.py"]),
    ("sshd", &["sshd"]),
    ("turbo", &["turbo", "run", "dev"]),
    ("kitty", &["kitty"]),
];

#[derive(Debug, Clone)]
struct Node {
    parent: usize,
    kind: usize,
    uid: u32,
    own_group: bool,
    session_leader: bool,
}

fn node() -> impl Strategy<Value = Node> {
    (
        any::<usize>(),
        0..KINDS.len(),
        prop_oneof![6 => Just(1000u32), 1 => Just(0u32), 1 => Just(1001u32)],
        any::<bool>(),
        prop::bool::weighted(0.15),
    )
        .prop_map(|(parent, kind, uid, own_group, session_leader)| Node {
            parent,
            kind,
            uid,
            own_group,
            session_leader,
        })
}

#[derive(Debug, Clone)]
enum Who {
    Tui,
    Cli { force: bool },
    Mcp { scope: u8, session: usize },
}

fn who() -> impl Strategy<Value = Who> {
    prop_oneof![
        Just(Who::Tui),
        any::<bool>().prop_map(|force| Who::Cli { force }),
        (0u8..4, any::<usize>()).prop_map(|(scope, session)| Who::Mcp { scope, session }),
    ]
}

fn sid_of(uid: u32) -> String {
    if uid == 1000 {
        ME_SID.to_string()
    } else {
        format!("S-1-5-21-7-7-7-{uid}")
    }
}

fn pid_of(i: usize) -> u32 {
    if i == 0 { 1 } else { 100 + i as u32 }
}

/// Process tree: index 0 is init; every other node hangs under an earlier one.
fn build(nodes: &[Node], windows: bool) -> Vec<RawProcess> {
    let mut out: Vec<RawProcess> = Vec::new();
    let mut init = sproc(1, 0, "systemd", &["/sbin/init"], Some(1));
    init.uid = Some(0);
    if windows {
        init.uid = None;
        init.user = Some(sid_of(0));
    }
    init.sid = Some(1);
    out.push(init);
    for (i, n) in nodes.iter().enumerate() {
        let i = i + 1;
        let parent = n.parent % i;
        let (name, cmd) = KINDS[n.kind];
        let pid = pid_of(i);
        let pp = &out[parent];
        let pgid = if n.own_group || parent == 0 {
            pid
        } else {
            pp.pgid.unwrap_or(pid)
        };
        let sid = if n.session_leader || parent == 0 {
            pid
        } else {
            pp.sid.unwrap_or(pid)
        };
        let mut p = sproc(pid, pid_of(parent), name, cmd, Some(pgid));
        p.sid = Some(sid);
        p.uid = Some(n.uid);
        p.user = Some(format!("u{}", n.uid));
        if windows {
            // As devports-sys reports Windows: no uid, the owner's SID in `user`.
            p.pgid = None;
            p.sid = None;
            p.uid = None;
            p.user = Some(sid_of(n.uid));
        }
        out.push(p);
    }
    out
}

fn nodes_uid(procs: &[RawProcess], nodes: &[Node]) -> BTreeMap<u32, Option<u32>> {
    procs
        .iter()
        .enumerate()
        .map(|(i, p)| {
            (
                p.pid,
                if i == 0 {
                    Some(0)
                } else {
                    Some(nodes[i - 1].uid)
                },
            )
        })
        .collect()
}

fn ancestors(procs: &[RawProcess], pid: u32) -> BTreeSet<u32> {
    let by: BTreeMap<u32, &RawProcess> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut out = BTreeSet::new();
    let mut cur = by.get(&pid).and_then(|p| p.ppid);
    while let Some(pp) = cur {
        if !out.insert(pp) {
            break;
        }
        cur = by.get(&pp).and_then(|p| p.ppid);
    }
    out
}

fn descendants(procs: &[RawProcess], pid: u32) -> BTreeSet<u32> {
    let mut out = BTreeSet::new();
    let mut todo = vec![pid];
    while let Some(p) = todo.pop() {
        for c in procs.iter().filter(|c| c.ppid == Some(p)) {
            if out.insert(c.pid) {
                todo.push(c.pid);
            }
        }
    }
    out
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]
    #[test]
    fn prop_plan_is_safe(
        nodes in prop::collection::vec(node(), 1..24),
        self_at in any::<usize>(),
        holders in prop::collection::vec((any::<usize>(), any::<bool>()), 1..4),
        who in who(),
        elevated in any::<bool>(),
        only_listener in any::<bool>(),
        windows in any::<bool>(),
    ) {
        let procs = build(&nodes, windows);
        let n = procs.len();
        let self_pid = procs[self_at % n].pid;
        let mut sockets = Vec::new();
        for (k, (h, low)) in holders.iter().enumerate() {
            let p = &procs[h % n];
            let port = if *low { 80 + k as u16 } else { 3000 + k as u16 };
            sockets.push(socket(&format!("127.0.0.1:{port}"), &[p.pid], p.uid.unwrap_or(0)));
        }
        let mut r = raw(sockets, procs.clone());
        if windows {
            r.host = windows_host();
            for s in &mut r.sockets {
                s.uid = None;
            }
        }
        r.host.elevated = elevated;

        let caller = Caller {
            kind: match &who {
                Who::Tui => CallerKind::Tui,
                Who::Cli { .. } => CallerKind::Cli,
                Who::Mcp { scope, session } => CallerKind::Mcp {
                    session: Some(procs[session % n].key()),
                    scope: [McpScope::None, McpScope::Mine, McpScope::Project, McpScope::User]
                        [*scope as usize],
                    project: None,
                    server: None,
                },
            },
            elevated,
            force: matches!(who, Who::Cli { force: true }),
        };
        let cli_force = matches!(who, Who::Cli { force: true });

        let dir = TempDir::new().unwrap();
        let c = FakeClock::new(UNIX_EPOCH + Duration::from_secs(1000));
        let mut e = stop_engine(vec![r.clone()], &c, dir.path(), actuator_for(&r))
            .with_self_pid(self_pid);
        let (snap, _) = e.refresh(Depth::Fast).unwrap();
        let targets: Vec<_> = snap.listeners.iter().map(|l| l.id.clone()).collect();
        let opts = StopOptions { only_listener, many: true, ..Default::default() };
        let plan = e.plan_stop(&snap, &targets, &opts, &caller);

        let rules = Rules::builtin();
        let mut self_chain = ancestors(&procs, self_pid);
        self_chain.insert(self_pid);
        // Owner as a number on Unix, as a SID on Windows; 1000 is devports' user.
        let uid_of: BTreeMap<u32, Option<u32>> = nodes_uid(&procs, &nodes);
        let pgid_of: BTreeMap<u32, Option<u32>> = procs.iter().map(|p| (p.pid, p.pgid)).collect();

        for u in plan.units.iter().filter(|u| u.refusal.is_none()) {
            let l = snap.listeners.iter().find(|l| l.id == u.target).unwrap();
            prop_assert_ne!(u.kind, UnitKind::Container);
            let holder = l.process.unwrap();
            let holder_pids: BTreeSet<u32> = l.holders.iter().map(|k| k.pid).collect();
            let mut chain = ancestors(&procs, holder.pid);
            chain.extend(descendants(&procs, holder.pid));
            chain.extend(&holder_pids);

            if let CallerKind::Mcp { scope, session, .. } = &caller.kind {
                prop_assert!(*scope != McpScope::None);
                if matches!(scope, McpScope::Mine | McpScope::Project) {
                    prop_assert_eq!(
                        l.origin.session.as_ref().map(|s| s.root),
                        *session,
                        "outside the session scope"
                    );
                }
            }
            for k in &u.processes {
                let pid = k.pid;
                prop_assert!(pid != 0 && pid != 1, "init in plan: {:?}", u);
                prop_assert!(!self_chain.contains(&pid), "devports or ancestor {}: {:?}", pid, u);
                let p = snap.processes.iter().find(|p| p.key == *k).unwrap();
                prop_assert!(
                    !is_boundary(p, &rules),
                    "boundary {} {} planned: {:?}", pid, p.name, u
                );
                if rules.is_protected(&p.name) {
                    prop_assert!(
                        cli_force && holder_pids.contains(&pid),
                        "critical {} {} planned: {:?}", pid, p.name, u
                    );
                }
                if uid_of[&pid] != Some(1000) {
                    let tui = matches!(who, Who::Tui);
                    prop_assert!(
                        elevated && (cli_force || tui),
                        "other user's {} planned", pid
                    );
                }
                let in_group = u.kind == UnitKind::ProcessGroup
                    && u.pgid.is_some()
                    && pgid_of[&pid] == u.pgid
                    && pgid_of[&holder.pid] == u.pgid;
                prop_assert!(
                    in_group || chain.contains(&pid),
                    "{} is outside the group and chain of {}", pid, holder.pid
                );
                if only_listener {
                    prop_assert!(holder_pids.contains(&pid));
                }
            }
            let keys: BTreeSet<ProcKey> = u.processes.iter().copied().collect();
            prop_assert_eq!(keys.len(), u.processes.len(), "duplicate process in unit");
        }
    }
}
