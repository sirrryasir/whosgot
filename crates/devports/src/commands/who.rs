//! `devports who <port>...` (spec 5.3).

use devports_core::engine::Depth;
use devports_core::model::{Protocol, Snapshot};
use devports_core::schema::{ListenerDoc, WhoDoc, WhoResult};

use super::{Ctx, Outcome, View, observe_view};
use crate::cli::{ProtoArg, WhoArgs};
use crate::error::NOTHING;
use crate::http_probe;
use crate::output::human::{self, duration};
use crate::output::{fields, json};

pub fn run(ctx: &Ctx, args: &WhoArgs) -> Outcome {
    let config = ctx.config_lenient();
    let mut engine = ctx.engine(config.clone())?;
    let v = observe_view(ctx, &mut engine, Depth::Full, &config, true)?;
    let protos: Vec<Protocol> = match args.proto {
        Some(ProtoArg::Tcp) => vec![Protocol::Tcp],
        Some(ProtoArg::Udp) => vec![Protocol::Udp],
        None => vec![Protocol::Tcp, Protocol::Udp],
    };
    let names = args
        .shape
        .fields
        .as_deref()
        .map(fields::parse)
        .transpose()?;
    let mut results = Vec::new();
    let mut text = String::new();
    let mut held = 0;
    for &port in &args.ports {
        let rows: Vec<usize> = (0..v.snap.listeners.len())
            .filter(|&i| {
                let l = &v.snap.listeners[i];
                l.port == port && protos.contains(&l.protocol)
            })
            .collect();
        if rows.is_empty() {
            let proto = args.proto.map_or("tcp", |p| match p {
                ProtoArg::Tcp => "tcp",
                ProtoArg::Udp => "udp",
            });
            results.push(WhoResult {
                port,
                protocol: proto.into(),
                free: true,
                listener: None,
            });
            if names.is_none() {
                text.push_str(&format!("{port}/{proto} is free.\n"));
            }
            continue;
        }
        for i in rows {
            held += 1;
            let d = &v.doc.listeners[i];
            results.push(WhoResult {
                port,
                protocol: d.protocol.clone(),
                free: false,
                listener: Some(d.clone()),
            });
            match &names {
                Some(n) => text.push_str(&format!("{}\n", fields::row(d, n))),
                None => text.push_str(&block(ctx, &v, i, args.probe)),
            }
        }
    }
    if ctx.g.json {
        json::print(&WhoDoc {
            header: json::header(),
            results,
        });
    } else {
        print!("{text}");
    }
    Ok(if held == 0 { NOTHING } else { 0 })
}

fn row(label: &str, value: &str) -> String {
    format!("  {label:<10} {value}\n")
}

fn tree(snap: &Snapshot, d: &ListenerDoc) -> Option<String> {
    let mut chain = Vec::new();
    let mut cur = d.process.as_ref().map(|p| p.pid);
    while let Some(pid) = cur {
        let Some(p) = snap.processes.iter().find(|p| p.key.pid == pid) else {
            break;
        };
        chain.push(format!(
            "{} {}",
            devports_core::schema::sanitize::text(&p.name),
            p.key.pid
        ));
        cur = p.ppid.filter(|pp| *pp != pid && chain.len() < 10);
    }
    (chain.len() > 1).then(|| {
        chain.reverse();
        chain.join(" > ")
    })
}

fn block(ctx: &Ctx, v: &View, i: usize, probe: bool) -> String {
    let d = &v.doc.listeners[i];
    let mut out = String::new();
    let app = d.framework.as_ref().map_or_else(
        || human::app(d),
        |f| match &f.version {
            Some(ver) => format!("{} {ver}", f.name),
            None => f.name.clone(),
        },
    );
    out.push_str(&format!(
        "{}/{}  {app}  {}  {}\n",
        d.port,
        d.protocol,
        human::project(d),
        ctx.style
            .paint(ctx.style.state(&d.staleness.verdict), &d.staleness.verdict)
    ));
    if let Some(u) = &d.url {
        out.push_str(&row("URL", u));
    }
    if !d.binds.is_empty() {
        let binds: Vec<String> = d
            .binds
            .iter()
            .map(|b| {
                if b.address.contains(':') {
                    format!("[{}]:{}", b.address, d.port)
                } else {
                    format!("{}:{}", b.address, d.port)
                }
            })
            .collect();
        let scope = match (d.exposure.wildcard, d.exposure.level.as_str()) {
            (_, "loopback") => "loopback only".to_string(),
            (true, l) => format!("all interfaces, {l}"),
            (_, l) => format!("reachable on {l}"),
        };
        out.push_str(&row("Bind", &format!("{} ({scope})", binds.join(", "))));
    }
    if let Some(c) = &d.container {
        let compose = c.compose.as_ref().map_or(String::new(), |k| {
            format!(", compose project {}", k.project)
        });
        out.push_str(&row(
            "Container",
            &format!("{} ({}) on {}{compose}", c.name, c.image, c.engine),
        ));
    }
    if let Some(p) = &d.process {
        let title = p
            .title
            .as_deref()
            .filter(|t| !t.starts_with(p.name.as_str()))
            .map_or(String::new(), |t| format!(" ({t})"));
        let user = p
            .user
            .as_deref()
            .map_or(String::new(), |u| format!(", user {u}"));
        let up = d.uptime_secs.map_or(String::new(), |s| {
            format!(", up {} (since {})", duration(s), p.started_at)
        });
        out.push_str(&row(
            "Process",
            &format!("{} {}{title}{user}{up}", p.pid, p.name),
        ));
        if let Some(c) = &p.cmdline {
            out.push_str(&row("Command", &c.join(" ")));
        }
        if let Some(t) = tree(&v.snap, d) {
            out.push_str(&row("Tree", &t));
        }
    } else if d.container.is_none() {
        out.push_str(&row("Process", "not visible to this user"));
    }
    if let Some(p) = &d.project {
        let branch = p
            .vcs
            .as_ref()
            .and_then(|v| v.branch.as_deref())
            .map_or(String::new(), |b| format!(" (branch {b})"));
        out.push_str(&row("Project", &format!("{}{branch}", p.root)));
    }
    let o = &d.origin;
    let who = o
        .name
        .clone()
        .or_else(|| o.id.clone())
        .unwrap_or_else(|| o.kind.clone());
    let session = match &o.session {
        Some(s) if s.alive => ", session running".to_string(),
        Some(_) => ", session ended".to_string(),
        None => String::new(),
    };
    let ev = o.evidence.first().map_or(String::new(), |e| {
        if e.detail.starts_with(e.kind.as_str()) {
            format!(" ({})", e.detail)
        } else {
            format!(" ({} {})", e.kind, e.detail)
        }
    });
    out.push_str(&row(
        "Origin",
        &format!("{who}{session}{ev}, confidence {}", o.confidence),
    ));
    let conns = d
        .activity
        .connections
        .map_or("connections unknown".to_string(), |c| {
            format!("{c} connections")
        });
    let ago = d
        .staleness
        .idle_secs
        .map_or(String::new(), |s| format!(", idle {}", duration(s)));
    out.push_str(&row("Activity", &format!("{conns}{ago}")));
    if d.staleness.verdict != "active" && !d.staleness.reasons.is_empty() {
        out.push_str(&row("Stale", &human::reasons(d)));
    }
    if probe && d.protocol == "tcp" {
        let line = match http_probe::addresses(None, d.port)
            .ok()
            .and_then(|a| http_probe::get(&a, "/", false).ok())
        {
            Some(r) => {
                let mut extra = Vec::new();
                if let Some(s) = &r.server {
                    extra.push(format!("Server: {s}"));
                }
                if let Some(t) = &r.title {
                    extra.push(format!("title {t:?}"));
                }
                let extra = if extra.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", extra.join(", "))
                };
                format!("GET / returned {}{extra}", r.status)
            }
            None => "no HTTP answer on loopback".into(),
        };
        out.push_str(&row("HTTP", &line));
    }
    if let Some(s) = &d.stop {
        let line = match (&s.refusal, s.allowed) {
            (Some(r), _) => format!("refused ({}): {}", r.code, r.message),
            (None, true) if s.method == "container" => format!(
                "devports free {}   (stops container {})",
                d.port,
                s.container.as_deref().unwrap_or("?")
            ),
            (None, true) => {
                let n = s.pids.len();
                let pids: Vec<String> = s.pids.iter().map(u32::to_string).collect();
                format!(
                    "devports free {}   (signals {n} process{}: {})",
                    d.port,
                    if n == 1 { "" } else { "es" },
                    pids.join(", ")
                )
            }
            (None, false) => "not stoppable".into(),
        };
        out.push_str(&row("Stop", &line));
    }
    out
}
