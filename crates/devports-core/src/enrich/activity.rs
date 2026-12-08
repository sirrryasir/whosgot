//! Activity (spec 3.11): established connections, recent data and holder CPU, combined with
//! the ledger's history for this listener.

use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use crate::ledger::Ledger;
use crate::model::{Activity, Listener, ProcKey, Process};
use crate::raw::RawConnCount;

/// Sampling interval assumed for the first run, when there is no previous sample.
const FIRST_INTERVAL: Duration = Duration::from_secs(2);

/// CPU time per process at the previous run, for deltas.
#[derive(Debug, Default)]
pub struct CpuSamples {
    prev: HashMap<ProcKey, Duration>,
    last_run: Option<SystemTime>,
}

/// Fills `cpu_percent` from the delta since the last run and returns the sampling interval.
pub fn sample_cpu(procs: &mut [Process], s: &mut CpuSamples, now: SystemTime) -> Duration {
    let interval = s
        .last_run
        .and_then(|t| now.duration_since(t).ok())
        .filter(|d| !d.is_zero());
    for p in procs.iter_mut() {
        if let (Some(i), Some(cur), Some(prev)) = (interval, p.cpu_time, s.prev.get(&p.key)) {
            let delta = cur.saturating_sub(*prev);
            p.cpu_percent = Some((delta.as_secs_f64() / i.as_secs_f64() * 100.0) as f32);
        }
    }
    s.prev = procs
        .iter()
        .filter_map(|p| Some((p.key, p.cpu_time?)))
        .collect();
    s.last_run = Some(now);
    interval.unwrap_or(FIRST_INTERVAL)
}

/// The listener's activity and whether it is active right now.
pub fn measure(
    l: &Listener,
    conns: &[RawConnCount],
    procs: &[Process],
    ledger: &Ledger,
    now: SystemTime,
    interval: Duration,
    cpu_floor_percent: f32,
) -> (Activity, bool) {
    let mine: Vec<&RawConnCount> = conns
        .iter()
        .filter(|c| {
            c.protocol == l.protocol
                && c.local_port == l.port
                && c.holder.is_none_or(|h| l.holders.contains(&h))
        })
        .collect();
    let connections: u32 = mine.iter().map(|c| c.established).sum();
    let recent_data = mine
        .iter()
        .any(|c| c.last_data_age.is_some_and(|a| a <= interval));
    let busy = procs.iter().any(|p| {
        l.holders.contains(&p.key) && p.cpu_percent.is_some_and(|c| c > cpu_floor_percent)
    });
    let active = connections > 0 || recent_data || busy;

    let entry = ledger.get(&l.id);
    let activity = Activity {
        connections: Some(connections),
        last_active_at: if active {
            Some(now)
        } else {
            entry.and_then(|e| e.last_active_at)
        },
        observed_since: Some(entry.map_or(now, |e| e.first_seen.min(now))),
        samples: entry.map_or(0, |e| e.samples).saturating_add(1),
    };
    (activity, active)
}
