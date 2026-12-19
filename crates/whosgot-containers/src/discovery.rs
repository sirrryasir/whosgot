//! Endpoint discovery order (spec 3.6). Pure over an `Env` so tests can use temp dirs.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default)]
pub struct Env {
    pub docker_host: Option<String>,
    pub docker_config: Option<PathBuf>,
    pub home: Option<PathBuf>,
    pub xdg_runtime_dir: Option<PathBuf>,
    /// Where the system-wide sockets (`/var/run/docker.sock`, `/run/podman/podman.sock`) are
    /// looked for; `None` is the real root. Tests point it at a temp dir.
    pub system_root: Option<PathBuf>,
}

impl Env {
    pub fn from_process() -> Self {
        let var = |k| std::env::var_os(k).filter(|v| !v.is_empty());
        Env {
            docker_host: std::env::var("DOCKER_HOST").ok().filter(|v| !v.is_empty()),
            docker_config: var("DOCKER_CONFIG").map(PathBuf::from),
            home: var("HOME")
                .or_else(|| var("USERPROFILE"))
                .map(PathBuf::from),
            xdg_runtime_dir: var("XDG_RUNTIME_DIR").map(PathBuf::from),
            system_root: None,
        }
    }
}

fn unix(p: &Path) -> String {
    format!("unix://{}", p.display())
}

/// Docker context host from `config.json` `currentContext` and `contexts/meta/*/meta.json`.
fn context_host(env: &Env) -> Option<String> {
    let dir = env
        .docker_config
        .clone()
        .or_else(|| env.home.as_ref().map(|h| h.join(".docker")))?;
    let cfg: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("config.json")).ok()?).ok()?;
    let name = cfg.get("currentContext")?.as_str()?;
    if name.is_empty() || name == "default" {
        return None;
    }
    for entry in std::fs::read_dir(dir.join("contexts/meta")).ok()?.flatten() {
        let Ok(bytes) = std::fs::read(entry.path().join("meta.json")) else {
            continue;
        };
        let Ok(meta) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            continue;
        };
        if meta.get("Name").and_then(|n| n.as_str()) == Some(name) {
            return meta
                .pointer("/Endpoints/docker/Host")
                .and_then(|h| h.as_str())
                .map(str::to_owned);
        }
    }
    None
}

/// Candidate endpoints in spec order, de-duplicated. Socket paths that do not exist are dropped.
/// `extra` (config) goes first when it is an override, so callers pass it where they want it.
pub fn candidates(env: &Env, extra: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    out.extend(env.docker_host.clone());
    out.extend(context_host(env));
    let home = env.home.as_deref();
    let xdg = env.xdg_runtime_dir.as_deref();
    let root = env.system_root.as_deref().unwrap_or(Path::new("/"));
    let mut socks: Vec<PathBuf> = vec![root.join("var/run/docker.sock")];
    socks.extend(xdg.map(|x| x.join("docker.sock")));
    for rel in [
        ".docker/run/docker.sock",
        ".orbstack/run/docker.sock",
        ".colima/default/docker.sock",
        ".rd/docker.sock",
    ] {
        socks.extend(home.map(|h| h.join(rel)));
    }
    socks.extend(xdg.map(|x| x.join("podman/podman.sock")));
    socks.push(root.join("run/podman/podman.sock"));
    out.extend(socks.iter().filter(|p| p.exists()).map(|p| unix(p)));
    if cfg!(windows) && env.system_root.is_none() {
        out.push("npipe:////./pipe/docker_engine".into());
        out.push("npipe:////./pipe/podman-machine-default".into());
    }
    out.extend(extra.iter().cloned());
    // The same socket reached through two names (symlink) is one endpoint.
    let mut seen: Vec<String> = Vec::new();
    out.retain(|c| {
        let key = c
            .strip_prefix("unix://")
            .and_then(|p| std::fs::canonicalize(p).ok())
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| c.clone());
        let fresh = !seen.contains(&key);
        seen.push(key);
        fresh
    });
    out
}
