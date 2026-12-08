//! The read-only MCP server (spec 7): `devports mcp`.
//!
//! Tools: `list_listeners`, `port_status`, `find_free_port`, `wait_for_port`, `list_stale` and
//! `doctor`. There is no stop tool in v0.1, whatever the config says (spec 7.4, rule 9).

mod policy;
mod tools;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use devports_core::config::{Config, McpScope};
use devports_core::engine::{Depth, Engine};
use devports_core::schema::{DocOptions, SnapshotDoc};
use rmcp::ServiceExt;
use rmcp::service::{RoleServer, ServerInitializeError};
use rmcp::transport::IntoTransport;

use policy::{Me, View};

/// A tool call older than this since the last snapshot refreshes first (spec 7.1).
const MAX_AGE: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq)]
pub struct McpOptions {
    /// `--read-only` or `[mcp] read_only`: `find_free_port` writes no lease.
    pub read_only: bool,
    /// `--allow-stop` or `[mcp] allow_stop`. Recorded for the caller identity; the stop tool
    /// ships in v0.2, so it changes nothing here.
    pub allow_stop: McpScope,
    /// The server's own pid, to find its place in the process tree. `None` is this process.
    pub self_pid: Option<u32>,
    /// Background sampling that feeds the ledger (spec 7.1).
    pub sample_interval: Duration,
}

impl Default for McpOptions {
    fn default() -> Self {
        Self::from_config(&Config::default())
    }
}

impl McpOptions {
    pub fn from_config(c: &Config) -> Self {
        Self {
            read_only: c.mcp.read_only,
            allow_stop: c.mcp.allow_stop,
            self_pid: None,
            sample_interval: c.mcp.sample_interval,
        }
    }
}

/// The engine behind one lock; every call that touches it runs on a blocking thread.
pub(crate) struct Inner {
    engine: Engine,
    cached: Option<(Instant, Depth, Arc<View>)>,
    self_pid: u32,
    /// Leases this session took, released when it ends (spec 7.3).
    leased: Vec<(u16, String)>,
}

impl Inner {
    pub(crate) fn track_leases(&mut self, ports: &[u16], holder: &str) {
        self.leased
            .extend(ports.iter().map(|p| (*p, holder.to_string())));
    }

    /// Observe now, whatever the cache says.
    pub(crate) fn refresh(&mut self, depth: Depth) -> Result<Arc<View>, String> {
        let first = self.cached.is_none();
        let (mut snap, _) = self.engine.refresh(depth).map_err(|e| e.to_string())?;
        let pid = self.self_pid;
        if first
            && snap
                .processes
                .iter()
                .any(|p| p.key.pid == pid && p.cwd.is_none())
        {
            // Our own details (cwd, uid) are asked for by key, known only after one observation.
            snap = self.engine.refresh(depth).map_err(|e| e.to_string())?.0;
        }
        let docs = SnapshotDoc::from_snapshot(&snap, &DocOptions::default()).listeners;
        let me = Me::resolve(&snap, &self.engine.config().rules, self.self_pid);
        let v = Arc::new(View { snap, docs, me });
        self.cached = Some((Instant::now(), depth, Arc::clone(&v)));
        Ok(v)
    }

    /// The last view when it is under a second old and at least as deep as asked.
    pub(crate) fn fresh(&mut self, depth: Depth) -> Result<Arc<View>, String> {
        match &self.cached {
            Some((at, d, v)) if at.elapsed() < MAX_AGE && (*d == Depth::Full || depth == *d) => {
                Ok(Arc::clone(v))
            }
            _ => self.refresh(depth),
        }
    }

    pub(crate) fn engine(&mut self) -> &mut Engine {
        &mut self.engine
    }
}

#[derive(Clone)]
pub(crate) struct Shared {
    inner: Arc<Mutex<Inner>>,
    pub(crate) opts: Arc<McpOptions>,
}

impl Shared {
    fn new(engine: Engine, opts: McpOptions) -> Self {
        let self_pid = opts.self_pid.unwrap_or_else(std::process::id);
        Self {
            inner: Arc::new(Mutex::new(Inner {
                engine: engine.with_details_for(vec![self_pid]),
                cached: None,
                self_pid,
                leased: Vec::new(),
            })),
            opts: Arc::new(opts),
        }
    }

    /// Run `f` with the engine, off the async threads (probes block).
    pub(crate) async fn run<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Inner) -> R + Send + 'static,
    ) -> Result<R, String> {
        let inner = Arc::clone(&self.inner);
        tokio::task::spawn_blocking(move || {
            let mut g = inner.lock().unwrap_or_else(PoisonError::into_inner);
            f(&mut g)
        })
        .await
        .map_err(|e| format!("internal error: {e}"))
    }
}

/// The tool list with input and output schemas, for `devports mcp tools`.
pub fn tools_json() -> serde_json::Value {
    serde_json::to_value(tools::tool_list()).unwrap_or_default()
}

/// Serve on stdio until the client closes it. stdout carries protocol messages only.
pub async fn serve(engine: Engine, opts: McpOptions) -> anyhow::Result<()> {
    serve_transport(engine, opts, rmcp::transport::stdio()).await
}

/// Serve on any transport (tests use an in-memory duplex stream).
pub async fn serve_transport<T, E, A>(
    engine: Engine,
    opts: McpOptions,
    transport: T,
) -> anyhow::Result<()>
where
    T: IntoTransport<RoleServer, E, A>,
    E: std::error::Error + Send + Sync + 'static,
{
    let every = opts.sample_interval;
    let shared = Shared::new(engine, opts);
    let sampler = tokio::spawn({
        let shared = shared.clone();
        async move {
            // A zero interval would spin; treat it as "no sampling".
            if every.is_zero() {
                return;
            }
            loop {
                tokio::time::sleep(every).await;
                let _ = shared.run(|i| i.refresh(Depth::Fast).map(|_| ())).await;
            }
        }
    });
    let running = match tools::Server::new(shared.clone()).serve(transport).await {
        Ok(r) => r,
        // The client went away before it said hello: nothing to report.
        Err(ServerInitializeError::ConnectionClosed(_)) => {
            sampler.abort();
            return Ok(());
        }
        Err(e) => {
            sampler.abort();
            return Err(e.into());
        }
    };
    let done = running.waiting().await;
    sampler.abort();
    let _ = shared
        .run(|i| {
            let leased = std::mem::take(&mut i.leased);
            i.engine.release_leases(&leased);
        })
        .await;
    done?;
    Ok(())
}
