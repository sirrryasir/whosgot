//! Origin: who started a listener (spec 3.9). Two kinds of evidence, combined: the ancestor
//! chain (exact while the starter lives) and the holder's environment marker names (survive
//! the starter). Pure.

use crate::model::{
    Confidence, Container, Evidence, EvidenceType, Origin, OriginKind, ProcKey, Process, Session,
};
use crate::rules::{EnvCond, OriginRule, Rules, name_matches, norm};

const INTERPRETERS: &[&str] = &[
    "node", "nodejs", "python", "python3", "ruby", "bun", "deno", "perl",
];
const SUBREAPERS: &[&str] = &["systemd", "launchd"];

fn base(s: &str) -> String {
    norm(s.rsplit(['/', '\\']).next().unwrap_or(s))
}

/// PowerShell switches that take no value. Any other option is assumed to take one, so an
/// unknown option never turns its value into a script name.
const PWSH_SWITCHES: &[&str] = &[
    "nop",
    "noprofile",
    "nol",
    "nologo",
    "sta",
    "mta",
    "l",
    "login",
    "i",
    "interactive",
    "h",
    "help",
    "?",
    "noprofileloadtime",
];
/// PowerShell flags that run a command or script and exit.
const PWSH_RUN: &[&str] = &[
    "c",
    "command",
    "f",
    "file",
    "e",
    "ec",
    "encodedcommand",
    "cwa",
    "commandwithargs",
    "noni",
    "noninteractive",
];

/// A PowerShell that is not running a command: no run flag and no positional script or
/// command, or `-NoExit`, which keeps it interactive afterwards.
fn pwsh_interactive<'a>(mut args: impl Iterator<Item = &'a String>) -> bool {
    let mut ran = false;
    while let Some(a) = args.next() {
        // `/path/to/script.ps1` on Unix is a script, not a `/flag`.
        let Some(flag) = a
            .strip_prefix(['-', '/'])
            .filter(|f| !f.contains(['/', '\\', '.']))
        else {
            ran = true; // A positional script (pwsh) or command (Windows PowerShell).
            break;
        };
        let flag = flag.trim_start_matches('-').to_ascii_lowercase();
        if matches!(flag.as_str(), "noe" | "noexit") {
            return true;
        }
        if PWSH_RUN.contains(&flag.as_str()) {
            ran = true;
        } else if !PWSH_SWITCHES.contains(&flag.as_str()) {
            args.next();
        }
    }
    !ran
}

/// A POSIX shell with no `-c` in its options. Option values (`-o pipefail`, `--rcfile f`)
/// are skipped; the first operand ends the options.
fn posix_interactive<'a>(mut args: impl Iterator<Item = &'a String>) -> bool {
    while let Some(a) = args.next() {
        if a == "--" || !(a.starts_with('-') || a.starts_with('+')) || a.len() < 2 {
            break;
        }
        if let Some(long) = a.strip_prefix("--") {
            if matches!(long, "rcfile" | "init-file") {
                args.next();
            }
            continue;
        }
        // A short-option cluster is a few letters (`-lc`); a longer `-word` is something else.
        let cluster = &a[1..];
        if !(cluster.len() <= 3 && cluster.chars().all(|c| c.is_ascii_alphabetic())) {
            continue;
        }
        if a.starts_with('-') && cluster.contains('c') {
            return false;
        }
        if cluster.contains(['o', 'O']) {
            args.next();
        }
    }
    true
}

/// A shell that is not running a command: it leads its session, or carries no command flag.
/// Flags differ per shell family: POSIX `-c` clusters, PowerShell `-Command`/`-File`, cmd `/c`.
fn interactive(p: &Process) -> bool {
    if p.sid == Some(p.key.pid) {
        return true;
    }
    let Some(cmd) = &p.cmdline else { return true };
    let args = cmd.iter().skip(1);
    match norm(&p.name).as_str() {
        "pwsh" | "powershell" => pwsh_interactive(args),
        // `/k` runs the command and stays open: still interactive.
        "cmd" => !args.into_iter().any(|a| a.eq_ignore_ascii_case("/c")),
        _ => posix_interactive(args),
    }
}

fn cond_holds(c: &EnvCond, holder: &Process) -> bool {
    let Some((_, v)) = holder.marker_values.iter().find(|(n, _)| *n == c.name) else {
        return false;
    };
    let v = v.to_ascii_lowercase();
    c.equals
        .as_ref()
        .is_none_or(|x| v == x.to_ascii_lowercase())
        && c.contains
            .as_ref()
            .is_none_or(|x| v.contains(&x.to_ascii_lowercase()))
        && c.not_contains
            .as_ref()
            .is_none_or(|x| !v.contains(&x.to_ascii_lowercase()))
}

/// How strongly `p` itself matches a rule's process patterns.
fn proc_match(r: &OriginRule, p: &Process) -> Option<Confidence> {
    if r.shell && !interactive(p) {
        return None;
    }
    let cmd = p.cmdline.as_deref().unwrap_or_default();
    let name = norm(&p.name);
    let exe = p
        .exe
        .as_ref()
        .and_then(|e| e.file_name())
        .map(|n| norm(&n.to_string_lossy()));
    let by_exe = exe
        .as_deref()
        .is_some_and(|e| r.exe.iter().any(|x| name_matches(e, x)));
    let by_name = r.exe.iter().any(|x| name_matches(&name, x));
    let first = cmd.first().map(|a| base(a));
    let script = first
        .as_deref()
        .filter(|f| INTERPRETERS.iter().any(|i| f.starts_with(i)))
        .and_then(|_| cmd.iter().skip(1).find(|a| !a.starts_with('-')))
        .map(|a| base(a));
    let by_argv0 = first
        .iter()
        .chain(&script)
        .any(|a| r.argv0.iter().any(|x| name_matches(a, x)));
    let by_text = r.argv_contains.iter().any(|x| {
        cmd.iter()
            .any(|a| a.to_ascii_lowercase().contains(&x.to_ascii_lowercase()))
    });
    let conf = if by_exe {
        Confidence::High
    } else if by_name || by_argv0 || by_text {
        Confidence::Medium
    } else {
        return None;
    };
    Some(if r.generic { Confidence::Low } else { conf })
}

/// Stops the tool walk and stop planning (spec 9.6): init, service managers, interactive
/// shells, terminals, multiplexers, IDEs, agents, `sshd` and container runtimes.
pub fn is_boundary(proc: &Process, rules: &Rules) -> bool {
    proc.key.pid == 1
        || rules
            .origins
            .iter()
            .any(|r| r.boundary && proc_match(r, proc).is_some())
}

fn prio(k: OriginKind) -> u8 {
    match k {
        OriginKind::Agent => 0,
        OriginKind::Ide => 1,
        OriginKind::Ci => 2,
        OriginKind::Ssh => 3,
        OriginKind::Service => 4,
        OriginKind::Multiplexer => 5,
        OriginKind::Terminal => 6,
        OriginKind::Container => 7,
        OriginKind::Unknown => 8,
    }
}

struct Layer<'a> {
    rule: &'a OriginRule,
    id: String,
    name: String,
    /// Walk index (0 is the holder), process and match strength of the nearest ancestor hit.
    anc: Option<(usize, &'a Process, Confidence)>,
    env: Vec<String>,
    weak_env: Vec<String>,
    unit: Option<String>,
}

impl Layer<'_> {
    fn confidence(&self) -> Confidence {
        let env = !self.env.is_empty();
        let other = env || self.unit.is_some();
        let c = match (&self.anc, other) {
            (Some(_), true) => Confidence::High,
            (Some((_, _, c)), false) => *c,
            (None, true) if self.unit.is_some() || self.rule.confirmed => Confidence::Medium,
            (None, _) => Confidence::Low,
        };
        if env && !self.rule.confirmed && c == Confidence::High {
            Confidence::Medium
        } else {
            c
        }
    }
}

fn upsert<'a, 'b>(
    layers: &'b mut Vec<Layer<'a>>,
    rule: &'a OriginRule,
    id: String,
    name: String,
) -> &'b mut Layer<'a> {
    let i = layers
        .iter()
        .position(|l| l.rule.id == rule.id && l.id == id)
        .unwrap_or_else(|| {
            layers.push(Layer {
                rule,
                id,
                name,
                anc: None,
                env: vec![],
                weak_env: vec![],
                unit: None,
            });
            layers.len() - 1
        });
    &mut layers[i]
}

/// The systemd unit of a service, not of a login session, the user manager or a desktop
/// app. Apps launched from a desktop run in transient `app-<id>[@<random>].service` units
/// (like `app-*.scope`): a terminal there is not a service, and stopping that unit would
/// close the terminal. Only under a user manager: a system unit may be named `app-*` too.
pub(crate) fn service_unit(cgroup: &str) -> Option<&str> {
    let last = cgroup.rsplit('/').next()?;
    let desktop_app = last.starts_with("app-") && cgroup.contains("/user@");
    (last.ends_with(".service") && !last.starts_with("user@") && !desktop_app).then_some(last)
}

pub fn from_container(c: &Container, rules: &Rules) -> Origin {
    let label_rule = rules.origins.iter().find_map(|r| {
        let key = c
            .labels_subset
            .keys()
            .find(|k| r.label.iter().any(|p| k.starts_with(p.as_str())))?;
        Some((r, key.clone()))
    });
    let (id, name, detail) = match label_rule {
        Some((r, key)) => (r.id.clone(), r.name.clone(), format!("label {key}")),
        None => {
            let id = if c.engine == crate::model::EngineKind::Podman {
                "podman"
            } else {
                "docker"
            };
            let name = rules
                .origins
                .iter()
                .find(|r| r.id == id)
                .map_or(id, |r| r.name.as_str());
            (
                id.to_string(),
                name.to_string(),
                format!("container {}", c.name),
            )
        }
    };
    Origin {
        kind: OriginKind::Container,
        id: Some(id),
        name: Some(name),
        via: Vec::new(),
        confidence: Confidence::High,
        evidence: vec![Evidence {
            kind: EvidenceType::Label,
            detail,
        }],
        session: None,
        orphaned: false,
        chain: Vec::new(),
    }
}

/// `chain` is the holder's ancestors, nearest first.
pub fn detect(
    chain: &[&Process],
    holder: &Process,
    cgroup: Option<&str>,
    container: Option<&Container>,
    rules: &Rules,
) -> Origin {
    if let Some(c) = container {
        return from_container(c, rules);
    }
    let walk: Vec<&Process> = std::iter::once(holder)
        .chain(chain.iter().copied())
        .collect();
    let mut layers: Vec<Layer<'_>> = Vec::new();

    for (idx, p) in walk.iter().enumerate() {
        for r in &rules.origins {
            if (r.parent_only && idx != 1)
                || (r.exe.is_empty() && r.argv0.is_empty() && r.argv_contains.is_empty())
            {
                continue;
            }
            let Some(c) = proc_match(r, p) else { continue };
            let (id, name) = if r.shell {
                let n = norm(&p.name);
                (n.clone(), n)
            } else {
                (r.id.clone(), r.name.clone())
            };
            let l = upsert(&mut layers, r, id, name);
            l.anc.get_or_insert((idx, p, c));
        }
    }
    for r in &rules.origins {
        let hit = |names: &[String]| -> Vec<String> {
            names
                .iter()
                .filter(|n| holder.env_markers.contains(n))
                .cloned()
                .collect()
        };
        let (mut env, weak) = (hit(&r.env), hit(&r.weak_env));
        if !r.env_all.is_empty() && r.env_all.iter().all(|c| cond_holds(c, holder)) {
            env.extend(r.env_all.iter().map(|c| c.name.clone()));
        }
        if env.is_empty() && weak.is_empty() {
            continue;
        }
        let l = upsert(&mut layers, r, r.id.clone(), r.name.clone());
        l.env = env;
        l.weak_env = weak;
    }
    if let (Some(unit), Some(r)) = (
        cgroup.and_then(service_unit),
        rules.origins.iter().find(|r| r.id == "systemd"),
    ) {
        upsert(&mut layers, r, r.id.clone(), r.name.clone()).unit = Some(unit.to_string());
    }

    // A layer seen only through a weak marker (`CI`, `VSCODE_PID`) never outranks one with
    // an ancestor, a strong marker or a unit, whatever its kind.
    let order = |l: &Layer<'_>| {
        (
            l.anc.is_none() && l.env.is_empty() && l.unit.is_none(),
            prio(l.rule.kind),
            l.rule.shell,
            l.anc.map_or(usize::MAX, |a| a.0),
        )
    };
    let Some(best) = (0..layers.len()).min_by_key(|&i| (order(&layers[i]), i)) else {
        return Origin::unknown();
    };
    let main = &layers[best];
    let mut confidence = main.confidence();
    let mut evidence = Vec::new();
    if let Some((_, p, _)) = main.anc {
        evidence.push(Evidence {
            kind: EvidenceType::Ancestor,
            detail: format!("{} (pid {})", p.name, p.key.pid),
        });
    }
    for m in main.env.iter().chain(&main.weak_env) {
        evidence.push(Evidence {
            kind: EvidenceType::Env,
            detail: m.clone(),
        });
    }
    if let Some(u) = &main.unit {
        evidence.push(Evidence {
            kind: EvidenceType::Cgroup,
            detail: u.clone(),
        });
    }
    // The ancestor wins; an environment-only layer of the same kind with another id is recorded.
    if main.anc.is_some() {
        for l in layers.iter().filter(|l| {
            l.anc.is_none()
                && !l.env.is_empty()
                && l.rule.kind == main.rule.kind
                && l.id != main.id
                && !l.rule.shell
        }) {
            confidence = Confidence::Low;
            evidence.push(Evidence {
                kind: EvidenceType::Env,
                detail: format!("conflict: {} suggests {}", l.env.join(","), l.id),
            });
        }
    }

    let mut rest: Vec<&Layer<'_>> = layers
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != best)
        .map(|(_, l)| l)
        .collect();
    rest.sort_by_key(|l| l.anc.map_or(usize::MAX, |a| a.0));
    let mut via: Vec<String> = Vec::new();
    for l in rest {
        if l.id != main.id && !via.contains(&l.id) {
            via.push(l.id.clone());
        }
    }

    let (session, chain_keys): (Option<Session>, Vec<ProcKey>) = match main.anc {
        Some((idx, p, _)) => (
            Some(Session {
                root: p.key,
                alive: true,
            }),
            walk.iter().skip(1).take(idx).map(|q| q.key).collect(),
        ),
        // The starter is gone and its pid unknown: the holder stands in as the root.
        None => (
            Some(Session {
                root: holder.key,
                alive: false,
            }),
            Vec::new(),
        ),
    };
    let alive = session.as_ref().is_some_and(|s| s.alive);
    let parent_gone = matches!(holder.ppid, None | Some(0) | Some(1))
        || chain
            .first()
            .is_none_or(|p| SUBREAPERS.contains(&norm(&p.name).as_str()));
    let orphaned = matches!(
        main.rule.kind,
        OriginKind::Agent
            | OriginKind::Ide
            | OriginKind::Terminal
            | OriginKind::Multiplexer
            | OriginKind::Ssh
    ) && !alive
        && parent_gone;

    Origin {
        kind: main.rule.kind,
        id: Some(main.id.clone()),
        name: Some(main.name.clone()),
        via,
        confidence,
        evidence,
        session,
        orphaned,
        chain: chain_keys,
    }
}
