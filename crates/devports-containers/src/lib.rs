//! Docker and Podman discovery, mapping and stop (spec 3.6). Blocking API; a private
//! tokio runtime (one worker thread, so concurrent callers make progress) drives `bollard`.

mod client;
pub mod discovery;
pub mod proxy_fallback;

use bollard::Docker;
use devports_core::model::EngineKind;
use devports_core::raw::RawContainer;
use discovery::Env;
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;

/// Per-endpoint answer limit during discovery (spec 3.6).
const PING_LIMIT: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerConfig {
    pub enabled: bool,
    /// Extra endpoint, tried after the discovery order (spec 3.6 step 4).
    pub endpoint: Option<String>,
}

impl Default for ContainerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            endpoint: None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ContainerError {
    #[error("no container engine endpoint answered")]
    NoEndpoint,
    #[error("container engine refused access (permission denied)")]
    Denied,
    #[error("container not found")]
    NotFound,
    #[error("container engine did not answer in time")]
    Timeout,
    #[error("container engine error: {0}")]
    Engine(String),
    #[error("could not start the container runtime: {0}")]
    Runtime(String),
}

/// An endpoint that was tried and did not answer; feeds `containers.denied` / `containers.unreachable`.
#[derive(Debug)]
pub struct Failure {
    pub endpoint: String,
    pub error: ContainerError,
}

struct Endpoint {
    addr: String,
    docker: Docker,
    kind: EngineKind,
}

pub struct ContainerSource {
    rt: Option<Runtime>,
    endpoints: Vec<Endpoint>,
    failures: Vec<Failure>,
}

impl ContainerSource {
    /// A source with no usable endpoint and the given discovery failures (seam tests).
    pub fn with_failures(failures: Vec<Failure>) -> Self {
        ContainerSource {
            rt: None,
            endpoints: Vec::new(),
            failures,
        }
    }

    pub fn discover(cfg: &ContainerConfig, deadline: Duration) -> Self {
        Self::discover_with_env(cfg, deadline, &Env::from_process())
    }

    /// All endpoints that answer a ping within the deadline are kept. Never blocks longer than
    /// `deadline` plus scheduling slack.
    pub fn discover_with_env(cfg: &ContainerConfig, deadline: Duration, env: &Env) -> Self {
        let mut src = ContainerSource {
            rt: None,
            endpoints: Vec::new(),
            failures: Vec::new(),
        };
        if !cfg.enabled {
            return src;
        }
        let rt = match tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(e) => {
                src.failures.push(Failure {
                    endpoint: String::new(),
                    error: ContainerError::Runtime(e.to_string()),
                });
                return src;
            }
        };
        let cands = discovery::candidates(env, cfg.endpoint.as_slice());
        let limit = deadline.min(PING_LIMIT);
        let all = cands.clone();
        let results = rt.block_on(async {
            let mut set = tokio::task::JoinSet::new();
            for (i, addr) in cands.into_iter().enumerate() {
                set.spawn(async move {
                    let r = ping(&addr, limit).await;
                    (i, addr, r)
                });
            }
            let mut got = Vec::new();
            let _ = tokio::time::timeout(deadline, async {
                // A probe task that panicked counts as not answering; the others go on.
                while let Some(r) = set.join_next().await {
                    if let Ok(x) = r {
                        got.push(x);
                    }
                }
            })
            .await;
            set.abort_all();
            got
        });
        let mut results = results;
        // Candidates still pending at the hard deadline count as timed out.
        for (i, addr) in all.iter().enumerate() {
            if !results.iter().any(|(j, _, _)| *j == i) {
                results.push((i, addr.clone(), Err(ContainerError::Timeout)));
            }
        }
        results.sort_by_key(|(i, _, _)| *i);
        for (_, addr, r) in results {
            match r {
                Ok((docker, kind)) => src.endpoints.push(Endpoint { addr, docker, kind }),
                Err(error) => src.failures.push(Failure {
                    endpoint: addr,
                    error,
                }),
            }
        }
        src.rt = Some(rt);
        src
    }

    pub fn endpoints(&self) -> Vec<(&str, EngineKind)> {
        self.endpoints
            .iter()
            .map(|e| (e.addr.as_str(), e.kind))
            .collect()
    }

    pub fn failures(&self) -> &[Failure] {
        &self.failures
    }

    fn block<T>(
        &self,
        limit: Duration,
        f: impl std::future::Future<Output = Result<T, ContainerError>>,
    ) -> Result<T, ContainerError> {
        let rt = self.rt.as_ref().ok_or(ContainerError::NoEndpoint)?;
        rt.block_on(async {
            tokio::time::timeout(limit, f)
                .await
                .unwrap_or(Err(ContainerError::Timeout))
        })
    }

    /// Running containers from every answering endpoint, and the endpoints that failed to
    /// list. Fails only when none could be read; a partial answer keeps its failures so the
    /// caller can say which engine is missing.
    pub fn list(
        &self,
        deadline: Duration,
    ) -> Result<(Vec<RawContainer>, Vec<Failure>), ContainerError> {
        if self.endpoints.is_empty() {
            return Err(ContainerError::NoEndpoint);
        }
        let start = Instant::now();
        let mut out = Vec::new();
        let mut failures = Vec::new();
        for e in &self.endpoints {
            let left = deadline.saturating_sub(start.elapsed());
            match self.block(
                left.saturating_add(Duration::from_millis(20)),
                client::list(&e.docker, &e.addr, e.kind, left),
            ) {
                Ok(mut v) => out.append(&mut v),
                Err(error) => failures.push(Failure {
                    endpoint: e.addr.clone(),
                    error,
                }),
            }
        }
        if out.is_empty()
            && let Some(f) = failures.pop()
        {
            return Err(f.error);
        }
        Ok((out, failures))
    }

    /// Stop through the engine API (never a signal to a pid). `kill` sends SIGKILL.
    pub fn stop(&self, id: &str, timeout: Duration, kill: bool) -> Result<(), ContainerError> {
        self.on_owner(
            timeout.saturating_add(Duration::from_secs(5)),
            |d| async move { client::stop(&d, id, timeout, kill).await },
        )
    }

    pub fn restart(&self, id: &str, timeout: Duration) -> Result<(), ContainerError> {
        self.on_owner(
            timeout.saturating_add(Duration::from_secs(5)),
            |d| async move { client::restart(&d, id, timeout).await },
        )
    }

    /// Run `f` on the first endpoint that knows the container.
    fn on_owner<F, Fut>(&self, limit: Duration, f: F) -> Result<(), ContainerError>
    where
        F: Fn(Docker) -> Fut,
        Fut: std::future::Future<Output = Result<(), ContainerError>>,
    {
        let mut err = ContainerError::NoEndpoint;
        for e in &self.endpoints {
            match self.block(limit, f(e.docker.clone())) {
                Err(ContainerError::NotFound) => err = ContainerError::NotFound,
                other => return other,
            }
        }
        Err(err)
    }
}

/// Connects and pings within `limit`, then asks `/version` which engine answered with what is
/// left of it. A version that does not come in time leaves the kind `Other`.
async fn ping(addr: &str, limit: Duration) -> Result<(Docker, EngineKind), ContainerError> {
    let start = Instant::now();
    let docker = Docker::connect_with_host(addr).map_err(client::map_error)?;
    match tokio::time::timeout(limit, docker.ping()).await {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => return Err(client::map_error(e)),
        Err(_) => return Err(ContainerError::Timeout),
    }
    let left = limit.saturating_sub(start.elapsed());
    let version = tokio::time::timeout(left, docker.version())
        .await
        .ok()
        .and_then(Result::ok);
    let kind = client::kind_from_version(version.as_ref());
    Ok((docker, kind))
}
