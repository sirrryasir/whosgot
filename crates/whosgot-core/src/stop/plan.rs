//! Pure planning (spec 9.6): which processes or container a stop would touch, and why not.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::time::{SystemTime, UNIX_EPOCH};

use super::{PLAN_TTL, Refusal, RefusalCode, StopOptions, StopPlan, StopUnit, UnitKind};
use crate::config::Config;
use crate::engine::{Caller, CallerKind, McpScope};
use crate::enrich::origin::{is_boundary, service_unit};
use crate::filter::{self, Query};
use crate::model::{
    Listener, ListenerId, ProcKey, Process, Protocol, ServiceManager, ServiceUnit, Snapshot, Uid,
};
use crate::probe::ContainerRef;
use crate::rules::{Rules, norm};

/// Ancestor walks stop here so a ppid cycle cannot loop.
const MAX_DEPTH: usize = 64;

pub(crate) struct PlanInput<'a> {
    pub config: &'a Config,
    pub self_pid: u32,
    pub acting_for: Option<u32>,
    pub now: SystemTime,
}

/// Lookups over one snapshot, shared by planning and the re-check before execution.
pub(crate) struct Ctx<'a> {
    pub snap: &'a Snapshot,
    rules: &'a Rules,
    config: &'a Config,
    by_pid: HashMap<u32, &'a Process>,
    children: HashMap<u32, Vec<&'a Process>>,
    /// whosgot and every one of its ancestors.
    pub self_chain: HashSet<u32>,
    /// The user whosgot runs as: uid on Unix, SID (or name) in `user` on Windows.
    me_uid: Option<Uid>,
    me_user: Option<String>,
    pub windows: bool,
    acting_for: Option<u32>,
    protect: Vec<Query>,
    /// A `[protect]` filter does not parse: user protections are incomplete.
    protect_bad: bool,
}

impl<'a> Ctx<'a> {
    fn acting_uid(&self) -> Option<u32> {
        acting_uid(self.snap.host.uid, self.acting_for, self.windows)
    }

    pub fn new(
        snap: &'a Snapshot,
        config: &'a Config,
        self_pid: u32,
        acting_for: Option<u32>,
    ) -> Self {
        let windows = snap.host.os.eq_ignore_ascii_case("windows");
        // Elevated for a user: that uid is "me". The user name is not known for it, so the
        // name fallback is off and an unknown uid stays not mine (fail closed).
        let (me_uid, me_user) = match acting_for.filter(|_| !windows) {
            Some(u) => (Some(Uid(u.to_string())), None),
            None => (
                snap.host.uid.map(|u| Uid(u.to_string())),
                snap.host.user.clone(),
            ),
        };
        let by_pid: HashMap<u32, &Process> =
            snap.processes.iter().map(|p| (p.key.pid, p)).collect();
        let mut children: HashMap<u32, Vec<&Process>> = HashMap::new();
        for p in &snap.processes {
            if let Some(pp) = parent_in(&by_pid, p) {
                children.entry(pp.key.pid).or_default().push(p);
            }
        }
        let mut self_chain = HashSet::from([self_pid]);
        let mut cur = by_pid.get(&self_pid).and_then(|p| p.ppid);
        while let Some(pid) = cur {
            if !self_chain.insert(pid) || self_chain.len() > MAX_DEPTH {
                break;
            }
            cur = by_pid.get(&pid).and_then(|p| p.ppid);
        }
        let parsed: Vec<Option<Query>> = config
            .protect
            .filters
            .iter()
            .map(|q| filter::parse(q).ok())
            .collect();
        Self {
            snap,
            rules: &config.rules,
            config,
            by_pid,
            children,
            self_chain,
            me_uid,
            me_user,
            windows,
            acting_for,
            protect_bad: parsed.iter().any(Option::is_none),
            protect: parsed.into_iter().flatten().collect(),
        }
    }

    pub fn process(&self, k: &ProcKey) -> Option<&'a Process> {
        self.by_pid.get(&k.pid).copied().filter(|p| p.key == *k)
    }

    pub fn by_pid(&self, pid: u32) -> Option<&'a Process> {
        self.by_pid.get(&pid).copied()
    }

    fn parent(&self, p: &Process) -> Option<&'a Process> {
        parent_in(&self.by_pid, p)
    }

    /// Owned by the user whosgot runs as: by uid when both are known, else by the user
    /// string (the SID on Windows). Unknown ownership is not mine (fail closed).
    pub fn mine(&self, p: &Process) -> bool {
        match (&self.me_uid, &p.uid) {
            (Some(a), Some(b)) => a == b,
            _ => match (&self.me_user, &p.user) {
                (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                _ => false,
            },
        }
    }

    /// Why no stop may run at all, if any: the protected lists are incomplete.
    pub fn fail_closed(&self) -> Option<Refusal> {
        let message = if let Some(e) = self.rules.builtin_error() {
            format!("The built-in protected list could not be loaded, so nothing is stopped: {e}")
        } else if self.config.protect_invalid || self.protect_bad {
            "Your [protect] settings could not be read completely, so nothing is stopped until \
             they are fixed. Run `whosgot config` to see the problem."
                .to_string()
        } else {
            return None;
        };
        Some(Refusal {
            code: RefusalCode::RulesUnavailable,
            message,
        })
    }

    /// PID 0 or 1, Windows System (4), or a Linux kernel thread.
    pub fn init_like(&self, p: &Process) -> bool {
        let pid = p.key.pid;
        pid <= 1 || (self.windows && pid == 4) || (!self.windows && (pid == 2 || p.ppid == Some(2)))
    }

    fn critical(&self, p: &Process) -> bool {
        self.rules.is_protected(&p.name) || exe_base(p).is_some_and(|e| self.rules.is_protected(&e))
    }

    fn user_protected(&self, p: &Process) -> bool {
        let name = norm(&p.name);
        let base = exe_base(p);
        self.config.protect.processes.iter().any(|entry| {
            let e = norm(entry);
            e == name
                || base.as_deref() == Some(e.as_str())
                || p.exe
                    .as_ref()
                    .is_some_and(|x| x.as_os_str() == entry.as_str())
        })
    }

    fn boundary(&self, p: &Process) -> bool {
        is_boundary(p, self.rules)
    }

    /// A process no group or chain may reach through or include.
    pub fn hard_stop(&self, p: &Process) -> bool {
        self.init_like(p)
            || self.self_chain.contains(&p.key.pid)
            || self.boundary(p)
            || self.critical(p)
            || self.user_protected(p)
    }

    fn depth(&self, p: &Process) -> usize {
        let mut n = 0;
        let mut cur = self.parent(p);
        while let Some(pp) = cur {
            n += 1;
            if n >= MAX_DEPTH {
                break;
            }
            cur = self.parent(pp);
        }
        n
    }

    /// Members of process group `pgid`, root first.
    pub fn group(&self, pgid: u32) -> Vec<&'a Process> {
        let mut m: Vec<&Process> = self
            .snap
            .processes
            .iter()
            .filter(|p| p.pgid == Some(pgid))
            .collect();
        m.sort_by_key(|p| (self.depth(p), p.key.pid));
        m
    }
}

/// The parent, unless its pid was reused: a parent cannot start after its child (Windows keeps
/// a dead parent's pid in the child).
fn parent_in<'a>(by_pid: &HashMap<u32, &'a Process>, p: &Process) -> Option<&'a Process> {
    let pp = by_pid.get(&p.ppid?).copied()?;
    (pp.key.pid != p.key.pid && pp.started_at <= p.started_at).then_some(pp)
}

fn exe_base(p: &Process) -> Option<String> {
    p.exe
        .as_ref()
        .and_then(|e| e.file_name())
        .map(|n| norm(&n.to_string_lossy()))
}

/// A uid below the first login uid, or a Windows service SID (LocalSystem, LocalService,
/// NetworkService).
fn system_account(id: &str, os: &str) -> bool {
    match id.parse::<u32>() {
        Ok(n) => n < if os == "macos" { 500 } else { 1000 },
        Err(_) => matches!(id, "S-1-5-18" | "S-1-5-19" | "S-1-5-20"),
    }
}

fn port_of(id: &ListenerId) -> (Protocol, u16) {
    let mut parts = id.0.split(':');
    let proto = match parts.next() {
        Some("udp") => Protocol::Udp,
        _ => Protocol::Tcp,
    };
    (
        proto,
        parts.next().and_then(|p| p.parse().ok()).unwrap_or(0),
    )
}

fn blank(target: ListenerId, protocol: Protocol, port: u16, kind: UnitKind) -> StopUnit {
    StopUnit {
        target,
        kind,
        processes: Vec::new(),
        container: None,
        refusal: None,
        protocol,
        port,
        ports: vec![port],
        binds: Vec::new(),
        holder: None,
        pgid: None,
        service: None,
        overridden: Vec::new(),
        warnings: Vec::new(),
    }
}

/// The uid a user-scope service command is for: the user an elevated run acts for, else the
/// user whosgot runs as. Never root's own id under `--elevate`.
fn acting_uid(host_uid: Option<u32>, acting_for: Option<u32>, windows: bool) -> Option<u32> {
    acting_for.filter(|_| !windows).or(host_uid)
}

/// The command that stops a service-managed listener (spec 4.5). `uid` is the user whosgot
/// runs as, for a launchd agent's `gui/<uid>` domain; unknown, the shell fills it in.
pub fn stop_command(s: &ServiceUnit, uid: Option<u32>) -> String {
    match s.manager {
        ServiceManager::Systemd if s.user_scope => format!("systemctl --user stop {}", s.unit),
        ServiceManager::Systemd => format!("sudo systemctl stop {}", s.unit),
        ServiceManager::Launchd if s.user_scope => {
            let uid = uid.map_or_else(|| "$(id -u)".to_string(), |u| u.to_string());
            format!("launchctl bootout gui/{uid}/{}", s.unit)
        }
        ServiceManager::Launchd => format!("sudo launchctl bootout system/{}", s.unit),
        ServiceManager::WindowsService => format!("sc stop {}", s.unit),
    }
}

fn service_of(l: &Listener, holder: &Process) -> Option<ServiceUnit> {
    l.service.clone().or_else(|| {
        let cg = holder.cgroup.as_deref()?;
        service_unit(cg).map(|u| ServiceUnit {
            manager: ServiceManager::Systemd,
            unit: u.to_string(),
            user_scope: cg.contains("/user@"),
        })
    })
}

/// The processes of one listener's unit: group, chain, or the socket holders (rules 3 to 5).
fn processes(
    ctx: &Ctx<'_>,
    l: &Listener,
    holder: &Process,
    only_listener: bool,
    service: bool,
) -> (UnitKind, Vec<ProcKey>, Option<u32>) {
    // A holder that is itself a stop point gets nothing added around it; checks refuse it.
    if service || only_listener || ctx.hard_stop(holder) {
        let mut hs: Vec<&Process> = l.holders.iter().filter_map(|k| ctx.process(k)).collect();
        if hs.is_empty() {
            hs.push(holder);
        }
        hs.sort_by_key(|p| (ctx.depth(p), p.key.pid));
        let kind = if service {
            UnitKind::ServiceManaged
        } else {
            UnitKind::ProcessChain
        };
        return (kind, hs.iter().map(|p| p.key).collect(), None);
    }

    // Rule 3: the holder's process group, when it is entirely ordinary processes of this user.
    if let (false, Some(g)) = (ctx.windows, holder.pgid) {
        let members = ctx.group(g);
        if !members.is_empty() && members.iter().all(|p| ctx.mine(p) && !ctx.hard_stop(p)) {
            return (
                UnitKind::ProcessGroup,
                members.iter().map(|p| p.key).collect(),
                Some(g),
            );
        }
    }

    // Rule 4: the holder, its descendants, and launchers that have no other child.
    let mut below: Vec<&Process> = vec![holder];
    let mut seen: HashSet<u32> = HashSet::from([holder.key.pid]);
    let mut i = 0;
    while i < below.len() {
        let kids = ctx
            .children
            .get(&below[i].key.pid)
            .cloned()
            .unwrap_or_default();
        for c in kids {
            if ctx.mine(c) && !ctx.hard_stop(c) && seen.insert(c.key.pid) {
                below.push(c);
            }
        }
        i += 1;
    }
    let mut above: Vec<&Process> = Vec::new();
    let mut cur = holder;
    while above.len() < MAX_DEPTH {
        let Some(parent) = ctx.parent(cur) else {
            break;
        };
        let only_child = ctx
            .children
            .get(&parent.key.pid)
            .is_some_and(|k| k.iter().all(|c| c.key == cur.key));
        if seen.contains(&parent.key.pid)
            || !ctx.mine(parent)
            || ctx.hard_stop(parent)
            || !only_child
        {
            break;
        }
        seen.insert(parent.key.pid);
        above.push(parent);
        cur = parent;
    }
    above.reverse();
    above.extend(below);
    (
        UnitKind::ProcessChain,
        above.iter().map(|p| p.key).collect(),
        None,
    )
}

fn in_scope(ctx: &Ctx<'_>, l: &Listener, caller: &Caller) -> bool {
    let CallerKind::Mcp {
        session,
        scope,
        project,
        ..
    } = &caller.kind
    else {
        return true;
    };
    let own = session.is_some() && l.origin.session.as_ref().map(|s| s.root) == *session;
    let in_project = || {
        let (Some(root), Some(id)) = (project, &l.project) else {
            return false;
        };
        ctx.snap
            .projects
            .iter()
            .any(|p| &p.id == id && p.root.starts_with(root))
    };
    match scope {
        McpScope::None => false,
        McpScope::Mine => own,
        McpScope::Project => own || in_project(),
        McpScope::User => true,
    }
}

/// Every refusal that applies, in table order.
fn checks(ctx: &Ctx<'_>, l: &Listener, u: &StopUnit, caller: &Caller) -> Vec<Refusal> {
    let mut out = Vec::new();
    let mut add = |code, message: String| out.push(Refusal { code, message });
    let procs: Vec<&Process> = u.processes.iter().filter_map(|k| ctx.process(k)).collect();
    let named = |p: &Process| format!("{} (pid {})", p.name, p.key.pid);

    if let Some(r) = ctx.fail_closed() {
        add(r.code, r.message);
    }
    if let Some(p) = procs.iter().find(|p| ctx.init_like(p)) {
        add(
            RefusalCode::Init,
            format!("{} is the init process or part of the kernel.", named(p)),
        );
    }
    if let Some(p) = procs
        .iter()
        .find(|p| !ctx.init_like(p) && ctx.self_chain.contains(&p.key.pid))
    {
        add(
            RefusalCode::SelfProcess,
            format!(
                "{} is whosgot or one of the processes that started it.",
                named(p)
            ),
        );
    }
    if let Some(p) = procs.iter().find(|p| ctx.critical(p)) {
        add(
            RefusalCode::Critical,
            format!("{} is a critical system process.", named(p)),
        );
    }
    if let Some(p) = procs.iter().find(|p| ctx.user_protected(p)) {
        add(
            RefusalCode::Protected,
            format!("{} matches your [protect] settings.", named(p)),
        );
    } else if ctx.protect.iter().any(|q| q.matches(l, ctx.snap)) {
        add(
            RefusalCode::Protected,
            format!("Port {} matches a [protect] filter.", l.port),
        );
    }
    // A boundary is never planned, critical or not (spec 10.7).
    if let Some(p) = procs
        .iter()
        .find(|p| ctx.boundary(p) && !ctx.init_like(p) && !ctx.self_chain.contains(&p.key.pid))
    {
        add(
            RefusalCode::Boundary,
            format!(
                "{} is a shell, terminal, editor, agent or service manager. Stopping it closes everything it runs.",
                named(p)
            ),
        );
    }
    if let Some(s) = &u.service {
        add(
            RefusalCode::ServiceManaged,
            format!(
                "Managed by {}. Stop it with: {}",
                s.unit,
                stop_command(s, ctx.acting_uid())
            ),
        );
    }
    let holder = u.holder.and_then(|k| ctx.process(&k));
    let owner = l
        .owner_uid
        .as_ref()
        .or(holder.and_then(|p| p.uid.as_ref()))
        .map(|u| u.0.as_str())
        .or(holder.and_then(|p| p.user.as_deref()));
    if l.port < 1024 && owner.is_some_and(|id| system_account(id, &ctx.snap.host.os)) {
        add(
            RefusalCode::SystemPort,
            format!("Port {} is a system port held by a system account.", l.port),
        );
    }
    if let Some(p) = procs.iter().find(|p| !ctx.mine(p)) {
        add(
            RefusalCode::OtherUser,
            format!(
                "{} belongs to user {}. It needs --force and elevation.",
                named(p),
                p.user.as_deref().unwrap_or("unknown")
            ),
        );
    }
    if !in_scope(ctx, l, caller) {
        add(
            RefusalCode::OutOfScope,
            format!(
                "Port {} is outside this session's stop scope. Ask the user to run: whosgot stop {}",
                l.port, l.port
            ),
        );
    }
    out
}

fn container_units(ctx: &Ctx<'_>, l: &Listener, opts: &StopOptions) -> Vec<StopUnit> {
    let Some(c) = l
        .container
        .as_ref()
        .and_then(|id| ctx.snap.containers.iter().find(|c| &c.id == id))
    else {
        let mut u = blank(l.id.clone(), l.protocol, l.port, UnitKind::Container);
        u.refusal = Some(Refusal {
            code: RefusalCode::UnknownOwner,
            message: "The container for this port is no longer known.".into(),
        });
        return vec![u];
    };
    let mut cs = vec![c];
    if let (true, Some(project)) = (opts.compose, &c.compose) {
        cs.extend(ctx.snap.containers.iter().filter(|o| {
            o.id != c.id
                && o.endpoint == c.endpoint
                && o.compose
                    .as_ref()
                    .is_some_and(|x| x.project == project.project)
        }));
    }
    cs.into_iter()
        .map(|c| {
            let mut u = blank(l.id.clone(), l.protocol, l.port, UnitKind::Container);
            u.binds = l.binds.iter().map(|b| b.address).collect();
            u.container = Some(ContainerRef {
                id: c.id.clone(),
                endpoint: c.endpoint.clone(),
            });
            u
        })
        .collect()
}

/// `StopUnit::ports`. A port with a socket that anything else holds too, on any address or
/// protocol, stays in use, so it does not count.
fn freed_ports(snap: &Snapshot, u: &StopUnit) -> Vec<u16> {
    let (ours, others): (Vec<&Listener>, Vec<&Listener>) =
        snap.listeners.iter().partition(|l| match &u.container {
            Some(c) => l.container.as_ref() == Some(&c.id),
            None => !l.holders.is_empty() && l.holders.iter().all(|k| u.processes.contains(k)),
        });
    let kept: BTreeSet<u16> = others.iter().map(|l| l.port).collect();
    let more: BTreeSet<u16> = ours
        .iter()
        .map(|l| l.port)
        .filter(|p| *p != u.port && !kept.contains(p))
        .collect();
    std::iter::once(u.port).chain(more).collect()
}

/// The units for one listener, before refusals.
fn units_for(ctx: &Ctx<'_>, l: &Listener, opts: &StopOptions) -> Vec<StopUnit> {
    if l.container.is_some() {
        return container_units(ctx, l, opts);
    }
    let Some(holder) = l.process.and_then(|k| ctx.process(&k)) else {
        let mut u = blank(l.id.clone(), l.protocol, l.port, UnitKind::ProcessChain);
        u.refusal = Some(Refusal {
            code: RefusalCode::UnknownOwner,
            message: format!(
                "whosgot cannot see which process holds port {}, so there is nothing to signal. It may belong to another user or to the system.",
                l.port
            ),
        });
        return vec![u];
    };
    let service = service_of(l, holder);
    let (kind, procs, pgid) = processes(ctx, l, holder, opts.only_listener, service.is_some());
    let mut u = blank(l.id.clone(), l.protocol, l.port, kind);
    u.binds = l.binds.iter().map(|b| b.address).collect();
    u.processes = procs;
    u.holder = Some(holder.key);
    u.pgid = pgid;
    u.service = service;
    vec![u]
}

fn plan_id(now: SystemTime, targets: &[ListenerId]) -> String {
    let mut h = DefaultHasher::new();
    targets.hash(&mut h);
    let nanos = now
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    nanos.hash(&mut h);
    format!("{:016x}", h.finish())
}

fn refuse(u: &mut StopUnit, found: Vec<Refusal>, caller: &Caller) {
    for r in found {
        if r.code.overridable_by(caller, caller.force) {
            match r.code {
                RefusalCode::ServiceManaged => u
                    .warnings
                    .push(format!("{} The manager may start it again.", r.message)),
                RefusalCode::Critical => u
                    .warnings
                    .push(format!("{} Type the port number to confirm.", r.message)),
                _ => {}
            }
            u.overridden.push(r.code);
        } else if u
            .refusal
            .as_ref()
            .is_none_or(|k| !k.code.is_hard() && r.code.is_hard())
        {
            // A hard refusal wins, so callers never offer `--force` for a unit force cannot lift.
            u.refusal = Some(r);
        }
    }
}

pub(crate) fn plan(
    snap: &Snapshot,
    targets: &[ListenerId],
    opts: &StopOptions,
    caller: &Caller,
    input: &PlanInput<'_>,
) -> StopPlan {
    let ctx = Ctx::new(snap, input.config, input.self_pid, input.acting_for);
    let mut units: Vec<StopUnit> = Vec::new();
    let mut seen_procs: BTreeSet<Vec<ProcKey>> = BTreeSet::new();
    let mut seen_containers = BTreeSet::new();

    for t in targets {
        let Some(l) = snap.listeners.iter().find(|l| &l.id == t) else {
            let (proto, port) = port_of(t);
            let mut u = blank(t.clone(), proto, port, UnitKind::ProcessChain);
            u.refusal = Some(Refusal {
                code: RefusalCode::UnknownOwner,
                message: "This listener is no longer present.".into(),
            });
            units.push(u);
            continue;
        };
        for mut u in units_for(&ctx, l, opts) {
            if let Some(c) = &u.container
                && !seen_containers.insert(c.id.clone())
            {
                continue;
            }
            if !u.processes.is_empty() {
                let mut key = u.processes.clone();
                key.sort();
                if !seen_procs.insert(key) {
                    continue;
                }
            }
            if u.refusal.is_none() {
                let found = checks(&ctx, l, &u, caller);
                refuse(&mut u, found, caller);
            } else if let Some(r) = ctx.fail_closed() {
                u.refusal = Some(r);
            }
            u.ports = freed_ports(snap, &u);
            units.push(u);
        }
    }

    let threshold = input.config.stop.many_threshold as usize;
    let n = units.iter().filter(|u| u.refusal.is_none()).count();
    if matches!(caller.kind, CallerKind::Cli) && !opts.many && n > threshold {
        for u in units.iter_mut().filter(|u| u.refusal.is_none()) {
            u.refusal = Some(Refusal {
                code: RefusalCode::TooMany,
                message: format!(
                    "{n} stop units selected, more than {threshold}. Add --many to go ahead."
                ),
            });
        }
    }

    StopPlan {
        id: plan_id(input.now, targets),
        created_at: input.now,
        expires_at: input.now + PLAN_TTL,
        units,
        options: opts.clone(),
        caller: caller.label(),
        seal: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_service_command_uses_the_acting_user_not_root() {
        assert_eq!(acting_uid(Some(0), Some(501), false), Some(501));
        assert_eq!(acting_uid(Some(501), None, false), Some(501));
        assert_eq!(acting_uid(None, Some(501), true), None);
        let u = ServiceUnit {
            manager: ServiceManager::Launchd,
            unit: "com.example.web".into(),
            user_scope: true,
        };
        assert_eq!(
            stop_command(&u, acting_uid(Some(0), Some(501), false)),
            "launchctl bootout gui/501/com.example.web"
        );
    }
}
