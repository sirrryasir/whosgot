//! The engine thread (spec 9.4): owns the `Engine`, refreshes on a timer and plans stops. Stops
//! run on their own thread with a second engine, so the list keeps refreshing during a grace
//! period. The UI thread never touches the OS; it sends requests and receives events.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use std::collections::BTreeMap;

use whosgot_core::engine::{Caller, CallerKind, Depth, Engine};
use whosgot_core::model::{Listener, ListenerId, Snapshot};
use whosgot_core::schema::{RefusalDoc, StopHintDoc, sanitize};
use whosgot_core::stop::{StopOptions, StopPlan, UnitKind};

use crate::app::{Event, HttpProbe};

#[derive(Debug)]
pub enum Request {
    Refresh,
    PlanStop(u64, Vec<ListenerId>, StopOptions),
    ExecuteStop(StopPlan),
    Probe(String, u16),
    Pause(bool),
    Slow(bool),
    Quit,
}

const SLOW: Duration = Duration::from_secs(10);
/// Tier B (process details) every this many ticks, and at once for a new listener.
const FULL_EVERY: u32 = 5;

/// The caller of every TUI stop. Elevated, it may stop other users' processes (spec 4.12);
/// a boundary process is refused whatever this says.
pub fn caller(elevated: bool) -> Caller {
    Caller {
        kind: CallerKind::Tui,
        elevated,
        force: false,
    }
}

/// What a stop of this one listener would do right now (`listener.stop`, spec 6), planned as
/// `caller`; `forced` is the same caller with force, for `needs_force`. The CLI uses it too.
pub fn stop_hint(
    engine: &Engine,
    snap: &Snapshot,
    l: &Listener,
    caller: &Caller,
    forced: &Caller,
) -> StopHintDoc {
    let opts = StopOptions {
        many: true,
        ..StopOptions::default()
    };
    let plan = engine.plan_stop(snap, std::slice::from_ref(&l.id), &opts, caller);
    let Some(u) = plan.units.first() else {
        return StopHintDoc {
            allowed: false,
            method: "none".into(),
            pids: Vec::new(),
            container: None,
            needs_force: false,
            refusal: None,
        };
    };
    let method = match (u.kind, u.processes.len()) {
        (UnitKind::Container, _) => "container",
        (UnitKind::ProcessGroup, _) => "process-group",
        (UnitKind::ProcessChain, n) if n > 1 => "process-tree",
        (UnitKind::ProcessChain, _) => "process",
        (UnitKind::ServiceManaged, _) => "none",
    };
    StopHintDoc {
        allowed: u.refusal.is_none(),
        method: method.into(),
        pids: u.processes.iter().map(|k| k.pid).collect(),
        container: u.container.as_ref().and_then(|c| {
            snap.containers
                .iter()
                .find(|x| x.id == c.id)
                .map(|x| sanitize::text(&x.name))
        }),
        needs_force: u
            .refusal
            .as_ref()
            .is_some_and(|r| r.code.overridable_by(forced, true)),
        refusal: u.refusal.as_ref().map(|r| RefusalDoc {
            code: r.code.as_str().into(),
            message: sanitize::text(&r.message),
        }),
    }
}

/// The stop hint of every listener, for the details pane.
fn stop_hints(engine: &Engine, snap: &Snapshot) -> BTreeMap<ListenerId, StopHintDoc> {
    let me = caller(snap.host.elevated);
    let forced = Caller {
        force: true,
        ..me.clone()
    };
    snap.listeners
        .iter()
        .map(|l| (l.id.clone(), stop_hint(engine, snap, l, &me, &forced)))
        .collect()
}

struct Worker {
    engine: Engine,
    out: Sender<Event>,
    probe: Option<HttpProbe>,
    stops: Sender<StopPlan>,
}

/// The stop thread, seen from the UI: quitting sets `interrupt`, so the stop ends after the
/// unit it is running (spec 9.6: a started unit always finishes and is logged).
pub struct Stops {
    pub interrupt: Arc<AtomicBool>,
    pub busy: Arc<AtomicBool>,
    pub handle: JoinHandle<()>,
}

impl Stops {
    /// Ends the stop thread when the UI cannot go on: the running unit finishes (and is logged,
    /// spec 9.6), nothing more is started.
    pub fn end(self, req: &Sender<Request>) {
        self.interrupt.store(true, Ordering::SeqCst);
        let _ = req.send(Request::Quit);
        let _ = self.handle.join();
    }
}

/// Runs each plan with `engine`, one at a time, and reports back on `out`. `again` asks the
/// refresh thread for a new list once a stop is done.
fn stop_thread(
    mut engine: Engine,
    plans: Receiver<StopPlan>,
    out: Sender<Event>,
    again: Sender<Request>,
) -> Stops {
    let interrupt = Arc::new(AtomicBool::new(false));
    let busy = Arc::new(AtomicBool::new(false));
    let (stop, running) = (Arc::clone(&interrupt), Arc::clone(&busy));
    let handle = std::thread::spawn(move || {
        while let Ok(plan) = plans.recv() {
            running.store(true, Ordering::SeqCst);
            let report =
                engine.execute_stop_until(&plan, &mut |_| {}, &|| stop.load(Ordering::SeqCst));
            running.store(false, Ordering::SeqCst);
            if out.send(Event::StopFinished(plan, report)).is_err() {
                return;
            }
            let _ = again.send(Request::Refresh);
        }
    });
    Stops {
        interrupt,
        busy,
        handle,
    }
}

impl Worker {
    /// False when the UI is gone.
    fn refresh(&mut self, depth: Depth) -> bool {
        match self.engine.refresh(depth) {
            Ok((s, d)) => {
                let added = !d.added.is_empty();
                let hints = stop_hints(&self.engine, &s);
                if self.out.send(Event::Snapshot(s, d)).is_err()
                    || self.out.send(Event::StopHints(hints)).is_err()
                {
                    return false;
                }
                if added && depth == Depth::Fast {
                    return self.refresh(Depth::Full);
                }
                true
            }
            Err(e) => self.out.send(Event::EngineError(e.to_string())).is_ok(),
        }
    }

    fn run(mut self, rx: Receiver<Request>, interval: Duration) {
        let (mut paused, mut slow, mut tick) = (false, false, 0u32);
        // Stage 1 at once, then the details (spec 4.11).
        if self.out.send(Event::Staging(true)).is_err()
            || !self.refresh(Depth::Fast)
            || !self.refresh(Depth::Full)
            || self.out.send(Event::Staging(false)).is_err()
        {
            return;
        }
        loop {
            let wait = if paused {
                Duration::from_secs(3600)
            } else if slow {
                SLOW
            } else {
                interval
            };
            let ok = match rx.recv_timeout(wait) {
                Err(RecvTimeoutError::Timeout) => {
                    if paused {
                        true
                    } else {
                        tick += 1;
                        self.refresh(if tick % FULL_EVERY == 0 {
                            Depth::Full
                        } else {
                            Depth::Fast
                        })
                    }
                }
                Err(RecvTimeoutError::Disconnected) | Ok(Request::Quit) => return,
                Ok(Request::Refresh) => self.refresh(Depth::Full),
                Ok(Request::Pause(p)) => {
                    paused = p;
                    true
                }
                Ok(Request::Slow(s)) => {
                    slow = s;
                    true
                }
                Ok(Request::PlanStop(seq, ids, opts)) => {
                    let snap = self.engine.snapshot();
                    let plan =
                        self.engine
                            .plan_stop(&snap, &ids, &opts, &caller(snap.host.elevated));
                    self.out.send(Event::Planned(seq, plan, snap)).is_ok()
                }
                Ok(Request::Probe(id, port)) => {
                    // Its own thread: a silent port takes up to a second to give up.
                    match self.probe.clone() {
                        Some(p) => {
                            let out = self.out.clone();
                            std::thread::spawn(move || {
                                let _ = out.send(Event::Probed(id, (p.0)(port)));
                            });
                            true
                        }
                        None => true,
                    }
                }
                // The stop thread is gone only when the UI is.
                Ok(Request::ExecuteStop(plan)) => self.stops.send(plan).is_ok(),
            };
            if !ok {
                return;
            }
        }
    }
}

/// Starts the engine thread and the stop thread (with `stopper`, a second engine). Events
/// arrive on `out`; requests go to the returned sender.
pub fn spawn(
    engine: Engine,
    stopper: Engine,
    interval: Duration,
    probe: Option<HttpProbe>,
    out: Sender<Event>,
) -> (Sender<Request>, JoinHandle<()>, Stops) {
    let (tx, rx) = channel();
    let (plans_tx, plans) = channel();
    // Plans are made by `engine` and run by `stopper`: they must share the plan seal.
    let stops = stop_thread(
        stopper.with_seal_of(&engine),
        plans,
        out.clone(),
        tx.clone(),
    );
    let handle = std::thread::spawn(move || {
        Worker {
            engine,
            out,
            probe,
            stops: plans_tx,
        }
        .run(rx, interval);
    });
    (tx, handle, stops)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::UNIX_EPOCH;

    use whosgot_core::config::Config;
    use whosgot_core::error::ProbeError;
    use whosgot_core::probe::{Probe, Want};
    use whosgot_core::raw::RawSnapshot;
    use whosgot_core::stop::UnitOutcome;
    use whosgot_core::testing::{FakeActuator, FakeClock, FakeProbe};

    use super::*;

    fn laptop() -> FakeProbe {
        let path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/scenarios/laptop.toml");
        FakeProbe::from_scenario(path).unwrap()
    }

    fn engine(probe: Box<dyn Probe>) -> Engine {
        let at = UNIX_EPOCH + Duration::from_secs(1_796_739_400);
        Engine::new(
            probe,
            Box::new(FakeActuator::default()),
            Config::default(),
            Arc::new(FakeClock::new(at)),
        )
        .with_paths(
            std::env::temp_dir().join(format!("whosgot-worker-test-{}", std::process::id())),
        )
    }

    /// Each observation waits until `open` sends or is dropped: holds a stop mid-unit.
    struct Gate {
        inner: FakeProbe,
        open: Receiver<()>,
    }

    impl Probe for Gate {
        fn observe(&mut self, want: &Want) -> Result<RawSnapshot, ProbeError> {
            let _ = self.open.recv();
            self.inner.observe(want)
        }
    }

    fn next(events: &Receiver<Event>) -> Event {
        events
            .recv_timeout(Duration::from_secs(10))
            .expect("an event")
    }

    #[test]
    fn stop_runs_on_its_own_thread_while_refreshes_continue() {
        let mut planner = engine(Box::new(laptop()));
        let (snap, _) = planner.refresh(Depth::Full).unwrap();
        let id = snap
            .listeners
            .iter()
            .find(|l| l.port == 3210)
            .unwrap()
            .id
            .clone();
        let plan = planner.plan_stop(&snap, &[id], &StopOptions::default(), &caller(false));
        assert!(
            plan.units[0].refusal.is_none(),
            "{:?}",
            plan.units[0].refusal
        );

        let (open, gate) = channel();
        let stopper = engine(Box::new(Gate {
            inner: laptop(),
            open: gate,
        }));
        let (out, events) = channel();
        let (req, worker, stops) = spawn(
            engine(Box::new(laptop())).with_seal_of(&planner),
            stopper,
            Duration::from_millis(5),
            None,
            out,
        );
        req.send(Request::ExecuteStop(plan)).unwrap();
        // The stop is held inside its unit, and the list keeps refreshing.
        let mut snaps = 0;
        while snaps < 5 {
            match next(&events) {
                Event::Snapshot(..) => snaps += 1,
                Event::StopFinished(..) => panic!("the stop was not held"),
                _ => {}
            }
        }
        assert!(stops.busy.load(Ordering::SeqCst));

        // Quitting now lets the started unit finish; it is not cut short.
        stops.interrupt.store(true, Ordering::SeqCst);
        drop(open);
        let report = loop {
            if let Event::StopFinished(_, r) = next(&events) {
                break r;
            }
        };
        assert!(
            !matches!(report.units[0], UnitOutcome::Failed(_)),
            "{:?}",
            report.units
        );
        req.send(Request::Quit).unwrap();
        worker.join().unwrap();
        stops.handle.join().unwrap();
    }

    #[test]
    fn stop_running_unit_finishes_when_the_ui_ends_the_stop_thread() {
        let mut planner = engine(Box::new(laptop()));
        let (snap, _) = planner.refresh(Depth::Fast).unwrap();
        let id = snap
            .listeners
            .iter()
            .find(|l| l.port == 3210)
            .unwrap()
            .id
            .clone();
        let plan = planner.plan_stop(&snap, &[id], &StopOptions::default(), &caller(false));
        let (open, gate) = channel();
        let stopper = engine(Box::new(Gate {
            inner: laptop(),
            open: gate,
        }));
        let (out, events) = channel();
        let (req, worker, stops) = spawn(
            engine(Box::new(laptop())).with_seal_of(&planner),
            stopper,
            Duration::from_millis(5),
            None,
            out,
        );
        req.send(Request::ExecuteStop(plan)).unwrap();
        while !stops.busy.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            drop(open);
        });
        // The refresh thread died: the stop is not abandoned between its steps.
        stops.end(&req);
        release.join().unwrap();
        assert!(
            events
                .try_iter()
                .any(|e| matches!(e, Event::StopFinished(..))),
            "the running stop was cut off"
        );
        worker.join().unwrap();
    }
}
