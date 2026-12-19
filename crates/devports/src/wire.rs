//! Builds the engine: the OS probe and the container source composed into one `Probe`, the OS
//! actuator and the engine API composed into one `Actuator` (spec 9.2, 9.4).

use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use devports_containers::proxy_fallback;
use devports_containers::{ContainerConfig, ContainerError, ContainerSource};
use devports_core::config::Config;
use devports_core::engine::Engine;
use devports_core::error::{ActionError, ProbeError};
use devports_core::model::{ProcKey, Protocol};
use devports_core::probe::{Actuator, ContainerRef, Probe, Signal, SystemClock, Want};
use devports_core::raw::{DiagLevel, Diagnostic, RawContainer, RawSnapshot};

use crate::cli::Global;

/// How long the container query may take, discovery included (spec 3.6, 9.4).
pub const CONTAINER_CAP: Duration = Duration::from_millis(250);

/// Extra wait for the container answer when the OS probe used up the cap (spec 3.3: `ls` with
/// a dead engine stays under 300 ms).
const CONTAINER_GRACE: Duration = Duration::from_millis(30);

/// Marker in the error text when no engine could be reached; the exit code mapping looks for it.
pub const ENGINE_UNREACHABLE: &str = "container engine is not reachable";

/// The container source, shared by the probe (which finds it) and the actuator (which stops
/// through it).
type Slot = Arc<Mutex<Option<Arc<ContainerSource>>>>;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn build_engine(g: &Global, mut config: Config) -> anyhow::Result<Engine> {
    if g.no_containers {
        config.containers.enabled = false;
    }
    #[cfg(feature = "fake-probe")]
    if let Some(path) = &g.scenario {
        return Ok(with_state_dir(fake::engine(path, config)?, g));
    }
    let markers = config.rules.env_marker_names();
    let slot: Slot = Arc::default();
    let probe = Box::new(CompositeProbe {
        os: devports_sys::probe_with_markers(markers),
        slot: Arc::clone(&slot),
        cfg: ContainerConfig {
            enabled: config.containers.enabled,
            endpoint: config.containers.endpoints.first().cloned(),
        },
    });
    let actuator = Box::new(CompositeActuator {
        os: devports_sys::actuator(),
        slot,
    });
    // --elevated-for only counts when this process really is elevated; it never widens a
    // normal run.
    let acting_for = g
        .elevated_for
        .filter(|_| devports_sys::host_info().elevated);
    let mut engine =
        Engine::new(probe, actuator, config, Arc::new(SystemClock)).with_acting_for(acting_for);
    // Root's home would make the home-directory guard in project detection miss the user's.
    if let Some(home) = acting_for.and_then(home_of) {
        engine = engine.with_home(Some(home));
    }
    Ok(with_state_dir(engine, g))
}

/// The home directory the account database gives for `uid`.
#[cfg(unix)]
fn home_of(uid: u32) -> Option<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut buf = vec![0 as libc::c_char; 4096];
    // SAFETY: `pwd` and `buf` outlive the call; `out` is read only when it is non-null, and
    // `pw_dir` then points into `buf`.
    unsafe {
        let mut pwd: libc::passwd = std::mem::zeroed();
        let mut out: *mut libc::passwd = std::ptr::null_mut();
        if libc::getpwuid_r(uid, &raw mut pwd, buf.as_mut_ptr(), buf.len(), &raw mut out) != 0
            || out.is_null()
            || pwd.pw_dir.is_null()
        {
            return None;
        }
        let dir = std::ffi::CStr::from_ptr(pwd.pw_dir).to_bytes();
        (!dir.is_empty()).then(|| std::path::PathBuf::from(std::ffi::OsStr::from_bytes(dir)))
    }
}

#[cfg(not(unix))]
fn home_of(_uid: u32) -> Option<std::path::PathBuf> {
    None
}

/// `--state-dir`: the invoking user's ledger, leases and actions log (spec 4.12).
fn with_state_dir(engine: Engine, g: &Global) -> Engine {
    match &g.state_dir {
        Some(d) => engine.with_paths(d.clone()),
        None => engine,
    }
}

struct Found {
    list: Result<Vec<RawContainer>, ContainerError>,
    /// Endpoints that failed to list while another one answered.
    partial: Vec<String>,
    denied: bool,
}

struct CompositeProbe {
    os: Box<dyn Probe>,
    slot: Slot,
    cfg: ContainerConfig,
}

impl CompositeProbe {
    /// Discovery (first call) and listing on a helper thread, in parallel with the OS probe.
    fn start(&self) -> mpsc::Receiver<Found> {
        let (tx, rx) = mpsc::channel();
        let slot = Arc::clone(&self.slot);
        let cfg = self.cfg.clone();
        std::thread::spawn(move || {
            let begun = Instant::now();
            let known = lock(&slot).clone();
            let src = known.unwrap_or_else(|| {
                let s = Arc::new(ContainerSource::discover(&cfg, CONTAINER_CAP));
                *lock(&slot) = Some(Arc::clone(&s));
                s
            });
            let left = CONTAINER_CAP.saturating_sub(begun.elapsed());
            let (list, partial) = match src.list(left) {
                Ok((list, failed)) => (Ok(list), failed.into_iter().map(|f| f.endpoint).collect()),
                Err(e) => (Err(e), Vec::new()),
            };
            let denied = src
                .failures()
                .iter()
                .any(|f| matches!(f.error, ContainerError::Denied))
                || matches!(list, Err(ContainerError::Denied));
            let _ = tx.send(Found {
                list,
                partial,
                denied,
            });
        });
        rx
    }
}

fn diag(code: &str, level: DiagLevel, message: &str, hint: &str) -> Diagnostic {
    Diagnostic {
        code: code.into(),
        level,
        message: message.into(),
        hint: Some(hint.into()),
    }
}

impl Probe for CompositeProbe {
    fn observe(&mut self, want: &Want) -> Result<RawSnapshot, ProbeError> {
        let started = Instant::now();
        let helper = (want.containers && self.cfg.enabled).then(|| self.start());
        let mut raw = self.os.observe(want)?;
        let Some(rx) = helper else {
            return Ok(raw);
        };
        // The engine query started before the OS probe; a short grace keeps an answer that is
        // just arriving when the OS probe ran long, and bounds the wait at cap plus grace.
        let wait = CONTAINER_CAP
            .saturating_sub(started.elapsed())
            .max(CONTAINER_GRACE);
        match rx.recv_timeout(wait) {
            Ok(Found {
                list: Ok(list),
                partial,
                ..
            }) => {
                raw.containers = Some(list);
                for endpoint in partial {
                    raw.diagnostics.push(diag(
                        "containers.unreachable",
                        DiagLevel::Info,
                        &format!(
                            "The container engine at {endpoint} did not list its containers, so its containers are missing."
                        ),
                        "Check that engine, or remove it from the container endpoints in your config.",
                    ));
                }
            }
            Ok(Found { denied: true, .. }) => {
                raw.containers = Some(proxy_fallback::from_cmdlines(&raw.processes));
                raw.diagnostics.push(diag(
                    "containers.denied",
                    DiagLevel::Warn,
                    "The container engine refused access, so published ports are labelled from docker-proxy command lines.",
                    "Add your user to the docker group, or re-run with --elevate.",
                ));
            }
            Ok(Found { list: Err(_), .. }) | Err(RecvTimeoutError::Timeout) => {
                raw.diagnostics.push(diag(
                    "containers.unreachable",
                    DiagLevel::Info,
                    "No container engine answered within 250 ms, so container details are unknown.",
                    "Start Docker or Podman, set DOCKER_HOST, or use --no-containers.",
                ));
            }
            Err(RecvTimeoutError::Disconnected) => {}
        }
        Ok(raw)
    }
}

fn action_error(e: ContainerError) -> ActionError {
    match e {
        ContainerError::Denied => ActionError::PermissionDenied,
        ContainerError::NotFound => ActionError::NotFound,
        ContainerError::NoEndpoint => ActionError::Engine(ENGINE_UNREACHABLE.into()),
        e => ActionError::Engine(e.to_string()),
    }
}

/// The OS actuator for processes; containers go through the engine API, never a signal.
struct CompositeActuator {
    os: Box<dyn Actuator>,
    slot: Slot,
}

impl CompositeActuator {
    fn source(&self) -> Result<Arc<ContainerSource>, ActionError> {
        lock(&self.slot)
            .clone()
            .ok_or_else(|| ActionError::Engine(ENGINE_UNREACHABLE.into()))
    }
}

impl Actuator for CompositeActuator {
    fn signal(&mut self, target: &ProcKey, sig: Signal) -> Result<(), ActionError> {
        self.os.signal(target, sig)
    }

    fn signal_group(
        &mut self,
        pgid: u32,
        leader: &ProcKey,
        sig: Signal,
    ) -> Result<(), ActionError> {
        self.os.signal_group(pgid, leader, sig)
    }

    fn close_gracefully(&mut self, target: &ProcKey, unit: &[ProcKey]) -> Result<(), ActionError> {
        self.os.close_gracefully(target, unit)
    }

    fn wait_exit(&mut self, targets: &[ProcKey], timeout: Duration) -> Vec<ProcKey> {
        self.os.wait_exit(targets, timeout)
    }

    fn container_stop(
        &mut self,
        c: &ContainerRef,
        timeout: Duration,
        kill: bool,
    ) -> Result<(), ActionError> {
        self.source()?
            .stop(&c.id.0, timeout, kill)
            .map_err(action_error)
    }

    fn container_restart(
        &mut self,
        c: &ContainerRef,
        timeout: Duration,
    ) -> Result<(), ActionError> {
        self.source()?
            .restart(&c.id.0, timeout)
            .map_err(action_error)
    }

    fn can_bind(&mut self, proto: Protocol, port: u16) -> bool {
        self.os.can_bind(proto, port)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::stop::combine;
    use crate::error::{ENGINE, PERMISSION};
    use devports_core::model::ContainerId;
    use devports_core::stop::UnitOutcome;
    use devports_core::testing::{Call, FakeActuator, FakeProbe, SharedActuator};
    use std::path::Path;

    fn no_engine() -> Arc<ContainerSource> {
        let cfg = ContainerConfig {
            enabled: false,
            endpoint: None,
        };
        Arc::new(ContainerSource::discover(&cfg, CONTAINER_CAP))
    }

    fn container() -> ContainerRef {
        ContainerRef {
            id: ContainerId("abc123".into()),
            endpoint: String::new(),
        }
    }

    #[test]
    fn container_stop_never_reaches_the_os_actuator() {
        let os = SharedActuator::new(FakeActuator::default());
        let slot: Slot = Arc::new(Mutex::new(Some(no_engine())));
        let mut a = CompositeActuator {
            os: Box::new(os.clone()),
            slot,
        };
        let r = a.container_stop(&container(), Duration::from_secs(1), false);
        assert!(matches!(r, Err(ActionError::Engine(m)) if m.contains(ENGINE_UNREACHABLE)));
        assert!(os.calls().is_empty(), "{:?}", os.calls());
    }

    #[test]
    fn process_actions_go_to_the_os_actuator() {
        let os = SharedActuator::new(FakeActuator::default());
        let mut a = CompositeActuator {
            os: Box::new(os.clone()),
            slot: Arc::default(),
        };
        assert!(a.can_bind(Protocol::Tcp, 3000));
        assert_eq!(os.calls(), vec![Call::CanBind(Protocol::Tcp, 3000)]);
    }

    #[test]
    fn no_engine_at_all_exits_8() {
        let mut a = CompositeActuator {
            os: Box::new(SharedActuator::new(FakeActuator::default())),
            slot: Arc::default(),
        };
        let err = a
            .container_restart(&container(), Duration::from_secs(1))
            .unwrap_err();
        assert_eq!(combine(&[UnitOutcome::Failed(err)]), ENGINE);
        assert_eq!(
            combine(&[UnitOutcome::Failed(action_error(
                ContainerError::NoEndpoint
            ))]),
            ENGINE
        );
    }

    #[test]
    fn engine_errors_map_to_action_errors() {
        assert!(matches!(
            action_error(ContainerError::Denied),
            ActionError::PermissionDenied
        ));
        assert!(matches!(
            action_error(ContainerError::NotFound),
            ActionError::NotFound
        ));
        assert!(matches!(
            action_error(ContainerError::Timeout),
            ActionError::Engine(m) if !m.contains(ENGINE_UNREACHABLE)
        ));
        let denied = UnitOutcome::Failed(action_error(ContainerError::Denied));
        assert_eq!(combine(&[denied]), PERMISSION);
    }

    #[test]
    fn denied_engine_falls_back_to_docker_proxy_labels() {
        let cfg = ContainerConfig::default();
        let src = ContainerSource::with_failures(vec![devports_containers::Failure {
            endpoint: "unix:///var/run/docker.sock".into(),
            error: ContainerError::Denied,
        }]);
        let scenario =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/scenarios/laptop.toml");
        let mut probe = CompositeProbe {
            os: Box::new(FakeProbe::from_scenario(scenario).unwrap()),
            slot: Arc::new(Mutex::new(Some(Arc::new(src)))),
            cfg,
        };
        let raw = probe.observe(&Want::all()).unwrap();
        assert!(raw.containers.is_some());
        assert!(
            raw.diagnostics
                .iter()
                .any(|d| d.code == "containers.denied")
        );
        assert!(
            !raw.diagnostics
                .iter()
                .any(|d| d.code == "containers.unreachable")
        );
    }
}

#[cfg(feature = "fake-probe")]
mod fake {
    //! `--scenario <file>`: the recorded snapshot and a fake actuator. A stop removes what it
    //! killed from later observations, so the verify step sees the port free.

    use std::path::Path;
    use std::sync::{Arc, Mutex};
    use std::time::{Instant, SystemTime};

    use devports_core::config::Config;
    use devports_core::engine::Engine;
    use devports_core::error::ProbeError;
    use devports_core::probe::{Clock, Probe, Want};
    use devports_core::raw::RawSnapshot;
    use devports_core::testing::{Call, FakeActuator, FakeProbe, SharedActuator};

    use super::lock;

    /// The scenario's own time plus real elapsed time, so reports are stable and `wait` ends.
    struct OffsetClock {
        base: SystemTime,
        start: Instant,
    }

    impl Clock for OffsetClock {
        fn now(&self) -> SystemTime {
            self.base + self.start.elapsed()
        }
    }

    struct ScenarioProbe {
        inner: FakeProbe,
        actuator: Arc<Mutex<FakeActuator>>,
    }

    impl Probe for ScenarioProbe {
        fn observe(&mut self, want: &Want) -> Result<RawSnapshot, ProbeError> {
            let mut raw = self.inner.observe(want)?;
            let a = lock(&self.actuator);
            raw.processes.retain(|p| a.alive.contains(&p.key()));
            let alive = |pid: &u32| a.alive.iter().any(|k| k.pid == *pid);
            let stopped_ports: Vec<u16> = raw
                .containers
                .iter()
                .flatten()
                .filter(|c| {
                    a.calls
                        .iter()
                        .any(|x| matches!(x, Call::ContainerStop { id, .. } if *id == c.id.0))
                })
                .flat_map(|c| c.ports.iter().map(|p| p.host_port))
                .collect();
            if let Some(list) = &mut raw.containers {
                list.retain(|c| {
                    !a.calls
                        .iter()
                        .any(|x| matches!(x, Call::ContainerStop { id, .. } if *id == c.id.0))
                });
            }
            raw.sockets.retain(|s| {
                (s.holders.is_empty() || s.holders.iter().any(alive))
                    && !stopped_ports.contains(&s.local.port())
            });
            raw.connections
                .retain(|c| c.holder.is_none_or(|k| a.alive.contains(&k)));
            Ok(raw)
        }
    }

    pub fn engine(path: &Path, config: Config) -> anyhow::Result<Engine> {
        let mut first = FakeProbe::from_scenario(path)?;
        let snap = first.observe(&Want::all())?;
        let mut actuator = FakeActuator::default();
        for p in &snap.processes {
            actuator.alive.insert(p.key());
            if let Some(g) = p.pgid {
                actuator.pgids.insert(p.key(), g);
            }
        }
        let shared = SharedActuator::new(actuator);
        let probe = ScenarioProbe {
            inner: FakeProbe::from_scenario(path)?,
            actuator: Arc::clone(&shared.0),
        };
        let clock = OffsetClock {
            base: snap.taken_at,
            start: Instant::now(),
        };
        Ok(Engine::new(
            Box::new(probe),
            Box::new(shared),
            config,
            Arc::new(clock),
        ))
    }
}

#[cfg(all(test, unix))]
mod home_tests {
    #[test]
    fn home_of_root_and_of_a_missing_user() {
        assert!(super::home_of(0).is_some());
        assert_eq!(super::home_of(4_000_000_000), None);
    }
}
