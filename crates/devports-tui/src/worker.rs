//! The engine thread (spec 9.4): owns the `Engine`, refreshes on a timer, plans and runs stops.
//! The UI thread never touches the OS; it sends requests and receives events.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use devports_core::engine::{Caller, CallerKind, Depth, Engine};
use devports_core::model::ListenerId;
use devports_core::stop::{StopOptions, StopPlan};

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

struct Worker {
    engine: Engine,
    out: Sender<Event>,
    probe: Option<HttpProbe>,
}

impl Worker {
    /// False when the UI is gone.
    fn refresh(&mut self, depth: Depth) -> bool {
        match self.engine.refresh(depth) {
            Ok((s, d)) => {
                let added = !d.added.is_empty();
                if self.out.send(Event::Snapshot(s, d)).is_err() {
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
                Ok(Request::ExecuteStop(plan)) => {
                    // shortcut: refreshes wait while a stop runs (grace is a few seconds); the
                    // UI thread stays responsive. Upgrade with an action worker if it matters.
                    let report = self.engine.execute_stop(&plan, &mut |_| {});
                    self.out.send(Event::StopFinished(plan, report)).is_ok()
                        && self.refresh(Depth::Fast)
                }
            };
            if !ok {
                return;
            }
        }
    }
}

/// Starts the engine thread. Events arrive on `out`; requests go to the returned sender.
pub fn spawn(
    engine: Engine,
    interval: Duration,
    probe: Option<HttpProbe>,
    out: Sender<Event>,
) -> (Sender<Request>, JoinHandle<()>) {
    let (tx, rx) = channel();
    let handle = std::thread::spawn(move || {
        Worker { engine, out, probe }.run(rx, interval);
    });
    (tx, handle)
}
