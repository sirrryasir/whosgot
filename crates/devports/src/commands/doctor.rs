//! `devports doctor` (spec 5.3): what devports can and cannot see here, and why.

use devports_core::config::Config;
use devports_core::engine::Depth;
use devports_core::model::Protocol;
use devports_core::raw::{DiagLevel, WslNetworking};
use devports_core::schema::{CapabilityDoc, DoctorDoc, ListenerDoc};

use super::{Ctx, Outcome, View, observe_view};
use crate::cli::DoctorArgs;
use crate::error::{CliError, NOTHING};
use crate::output::human::{self, duration};
use crate::output::json;

fn cap(area: &str, status: &str, detail: String, hint: Option<&str>) -> CapabilityDoc {
    CapabilityDoc {
        area: area.into(),
        status: status.into(),
        detail,
        hint: hint.map(Into::into),
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn lines_in(path: &std::path::Path) -> usize {
    std::fs::read_to_string(path).map_or(0, |t| t.lines().count())
}

fn capabilities(ctx: &Ctx, v: &View, config: &Config) -> Vec<CapabilityDoc> {
    let snap = &v.snap;
    let mut out = Vec::new();
    let tcp = snap
        .listeners
        .iter()
        .filter(|l| l.protocol == Protocol::Tcp)
        .count();
    let udp = snap.listeners.len() - tcp;
    out.push(cap(
        "Sockets",
        "ok",
        format!(
            "{}; {tcp} tcp, {udp} udp",
            plural(snap.listeners.len(), "listener", "listeners")
        ),
        None,
    ));
    let owned = snap
        .listeners
        .iter()
        .filter(|l| l.process.is_some())
        .count();
    let unknown = snap.listeners.len() - owned;
    out.push(if unknown == 0 {
        cap(
            "Processes",
            "ok",
            format!("all {owned} owners readable"),
            None,
        )
    } else {
        cap(
            "Processes",
            "limited",
            format!(
                "{owned} of {} owners readable; {unknown} belong to other users or containers",
                snap.listeners.len()
            ),
            Some("Run with --elevate to read other users' processes."),
        )
    });
    let has = |code: &str| snap.diagnostics.iter().any(|d| d.code == code);
    out.push(if !config.containers.enabled {
        cap("Containers", "info", "container engines are not contacted (--no-containers or config)".into(), None)
    } else if has("containers.denied") {
        cap(
            "Containers",
            "limited",
            "the engine refused access; rows are labelled from docker-proxy command lines".into(),
            Some("Add your user to the docker group, or re-run with --elevate."),
        )
    } else if has("containers.unreachable") {
        cap(
            "Containers",
            "missing",
            "no Docker or Podman engine answered within 250 ms".into(),
            Some("Start the engine, set DOCKER_HOST, or add an endpoint under [containers] endpoints."),
        )
    } else {
        let ports: usize = snap.containers.iter().map(|c| c.ports.len()).sum();
        cap(
            "Containers",
            "ok",
            format!(
                "{}, {} published",
                plural(snap.containers.len(), "container", "containers"),
                plural(ports, "port", "ports")
            ),
            None,
        )
    });
    out.push(cap(
        "Projects",
        "ok",
        format!(
            "{} detected",
            plural(snap.projects.len(), "project", "projects")
        ),
        None,
    ));
    let unknown_origin = v
        .doc
        .listeners
        .iter()
        .filter(|d| d.origin.kind == "unknown")
        .count();
    out.push(cap(
        "Origins",
        if unknown_origin == 0 { "ok" } else { "limited" },
        format!(
            "{} of {} listeners have a known starter",
            snap.listeners.len() - unknown_origin,
            snap.listeners.len()
        ),
        (unknown_origin > 0).then_some(
            "Origins need readable environments and process trees; unreadable ones stay unknown.",
        ),
    ));
    let history = snap
        .listeners
        .iter()
        .filter_map(|l| l.activity.observed_since)
        .min()
        .and_then(|t| snap.taken_at.duration_since(t).ok());
    out.push(match history {
        Some(h) if h.as_secs() >= 60 => cap(
            "Staleness",
            "ok",
            format!("ledger has {} of history", duration(h.as_secs())),
            None,
        ),
        _ => cap(
            "Staleness",
            "limited",
            "ledger has no history yet; verdicts use lifetime signals only".into(),
            Some("Run `devports watch` or the TUI for a while, or use `stale --sample 30s`."),
        ),
    });
    out.push(cap(
        "Exposure",
        "ok",
        format!(
            "{}; firewall state is not read",
            plural(snap.interfaces.len(), "interface", "interfaces")
        ),
        None,
    ));
    let path = ctx.g.config.clone().or_else(Config::default_path);
    out.push(match path {
        Some(p) if p.exists() && config.diagnostics.is_empty() => {
            cap("Config", "ok", p.display().to_string(), None)
        }
        Some(p) if p.exists() => cap(
            "Config",
            "limited",
            format!(
                "{}: {}",
                p.display(),
                plural(config.diagnostics.len(), "problem", "problems")
            ),
            Some("Run `devports config check`."),
        ),
        _ => cap(
            "Config",
            "info",
            "no config file; built-in defaults in use".into(),
            None,
        ),
    });
    out.push(match ctx.state_dir() {
        Some(d) => cap(
            "State",
            "ok",
            format!(
                "{} (actions.log {} lines)",
                d.display(),
                lines_in(&d.join("actions.log"))
            ),
            None,
        ),
        None => cap(
            "State",
            "limited",
            "no state directory; history is kept in memory".into(),
            None,
        ),
    });
    if let Some(w) = &snap.host.wsl {
        let mode = match w.networking {
            WslNetworking::Nat => "NAT networking",
            WslNetworking::Mirrored => "mirrored networking",
            WslNetworking::Unknown => "networking mode unknown",
        };
        let distro = w
            .distro
            .as_deref()
            .map_or(String::new(), |d| format!(" ({d})"));
        out.push(if w.version == 1 {
            cap(
                "WSL",
                "limited",
                format!("WSL1{distro}: support is best effort"),
                Some("WSL1 has no netlink sock_diag, so devports reads /proc/net and process ids may be missing. WSL2 is fully supported."),
            )
        } else {
            cap("WSL", "ok", format!("WSL{}{distro}, {mode}", w.version), None)
        });
    }
    out.push(cap(
        "MCP",
        "info",
        "devports mcp config claude-code | codex | cursor".into(),
        None,
    ));
    out
}

pub fn run(ctx: &Ctx, args: &DoctorArgs) -> Outcome {
    let config = ctx.config_lenient();
    let mut engine = ctx.engine(config.clone())?;
    let v = observe_view(ctx, &mut engine, Depth::Full, &config, false)?;
    if let Some(pid) = args.origin {
        return origin(&v, pid);
    }
    if let Some(path) = &args.project {
        return project(&v, path);
    }
    let caps = capabilities(ctx, &v, &config);
    if ctx.g.json {
        json::print(&DoctorDoc {
            header: json::header(),
            capabilities: caps,
        });
        return Ok(0);
    }
    let host = &v.doc.host;
    println!(
        "devports {}   {} {}   user {} ({})\n",
        env!("CARGO_PKG_VERSION"),
        host.os,
        host.arch.as_deref().unwrap_or("?"),
        host.user.as_deref().unwrap_or("unknown"),
        if host.elevated {
            "elevated"
        } else {
            "not elevated"
        }
    );
    let w = caps.iter().map(|c| c.area.len()).max().unwrap_or(0);
    for c in &caps {
        println!("{:<w$}   {:<8} {}", c.area, c.status, c.detail);
        if let (Some(h), true) = (&c.hint, ctx.g.verbose > 0 && c.status != "ok") {
            println!("{:<w$}   {:<8} fix: {h}", "", "");
        }
    }
    let limits: Vec<&CapabilityDoc> = caps
        .iter()
        .filter(|c| matches!(c.status.as_str(), "limited" | "missing" | "fail"))
        .collect();
    let diag_warns = v
        .snap
        .diagnostics
        .iter()
        .filter(|d| d.level == DiagLevel::Warn)
        .count();
    println!();
    if limits.is_empty() && diag_warns == 0 {
        println!("No problems found.");
    } else {
        println!(
            "{}. {}",
            plural(limits.len(), "limit", "limits"),
            if ctx.g.verbose == 0 && !limits.is_empty() {
                "Use -v for fix hints."
            } else {
                ""
            }
        );
    }
    Ok(0)
}

fn origin(v: &View, pid: u32) -> Outcome {
    let d: Option<&ListenerDoc> = v.doc.listeners.iter().find(|d| {
        d.process.as_ref().is_some_and(|p| p.pid == pid)
            || d.origin.chain.iter().any(|c| c.pid == pid)
    });
    let Some(d) = d else {
        return Err(CliError::new(
            NOTHING,
            format!("No listener belongs to process {pid}."),
        ));
    };
    let o = &d.origin;
    println!("Origin of port {} ({}):", d.port, human::app(d));
    println!("  kind        {}", o.kind);
    println!("  id          {}", o.id.as_deref().unwrap_or("-"));
    println!("  confidence  {}", o.confidence);
    println!("  orphaned    {}", o.orphaned);
    println!(
        "  via         {}",
        if o.via.is_empty() {
            "-".into()
        } else {
            o.via.join(", ")
        }
    );
    for e in &o.evidence {
        println!("  evidence    {}: {}", e.kind, e.detail);
    }
    let chain: Vec<String> = o
        .chain
        .iter()
        .map(|c| format!("{} {}", c.name.as_deref().unwrap_or("?"), c.pid))
        .collect();
    println!("  chain       {}", chain.join(" > "));
    Ok(0)
}

fn project(v: &View, path: &std::path::Path) -> Outcome {
    let abs = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let p = v
        .snap
        .projects
        .iter()
        .filter(|p| {
            abs.starts_with(&p.root) || abs.starts_with(p.root.canonicalize().unwrap_or_default())
        })
        .max_by_key(|p| p.root.components().count());
    let Some(p) = p else {
        return Err(CliError::new(
            NOTHING,
            format!("No detected project contains {}.", path.display()),
        ));
    };
    println!("Project {} at {}", p.name, p.root.display());
    println!("  source   {:?}", p.source);
    println!("  markers  {}", p.markers.join(", "));
    if let Some(vcs) = &p.vcs {
        println!(
            "  git      branch {}{}",
            vcs.branch.as_deref().unwrap_or("-"),
            vcs.worktree
                .as_deref()
                .map_or(String::new(), |w| format!(", worktree {w}"))
        );
    }
    Ok(0)
}
