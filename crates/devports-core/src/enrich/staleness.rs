//! Staleness verdict (spec 3.11). Never claims idleness for time it did not observe, except
//! through lifetime signals, which are named in `reasons`.

use std::time::{Duration, SystemTime};

use crate::config;
use crate::enrich::project;
use crate::model::{
    Confidence, Container, FrameworkKind, Listener, Process, Project, StaleReason, Staleness,
    Verdict,
};

const HOUR: Duration = Duration::from_secs(3600);

/// Databases, caches, service-managed listeners and containers with a restart policy are
/// idle by nature; they stop at `Idle`.
pub fn never_stale(l: &Listener, container: Option<&Container>) -> bool {
    l.service.is_some()
        || container
            .and_then(|c| c.restart_policy.as_deref())
            .is_some_and(|r| r != "no")
        || matches!(
            l.framework.as_ref().map(|f| f.kind),
            Some(FrameworkKind::Database | FrameworkKind::Cache)
        )
}

pub fn verdict(
    l: &Listener,
    p: Option<&Process>,
    project: Option<&Project>,
    container: Option<&Container>,
    active_now: bool,
    now: SystemTime,
    th: &config::Stale,
) -> Staleness {
    let a = &l.activity;
    let observed_since = a.observed_since.unwrap_or(now);
    let since = a
        .last_active_at
        .map_or(observed_since, |t| t.max(observed_since));
    let idle_for = now.duration_since(since).unwrap_or_default();

    let mut reasons = Vec::new();
    if l.origin.orphaned {
        reasons.push(StaleReason::Orphaned);
    }
    let cwd_deleted = p.is_some_and(|p| p.cwd_deleted);
    if cwd_deleted {
        reasons.push(StaleReason::CwdDeleted);
    }
    let worktree_gone = project.is_some_and(project::worktree_gone);
    if worktree_gone {
        reasons.push(StaleReason::WorktreeGone);
    }
    if p.is_some_and(|p| p.exe_deleted) {
        reasons.push(StaleReason::ExeDeleted);
    }
    let low_cpu = p.is_some_and(|p| {
        let up = now.duration_since(p.started_at).unwrap_or_default();
        p.cpu_time
            .is_some_and(|c| up > HOUR && c.as_secs_f64() / up.as_secs_f64() < 0.0001)
    });
    if low_cpu {
        reasons.push(StaleReason::LowLifetimeCpu);
    }

    let recently_active = a
        .last_active_at
        .and_then(|t| now.duration_since(t).ok())
        .is_some_and(|d| d <= th.idle_after);
    if active_now || recently_active {
        return Staleness {
            verdict: Verdict::Active,
            idle_for: Some(idle_for),
            confidence: Confidence::High,
            reasons,
        };
    }

    let observed_idle = idle_for > th.idle_after;
    if observed_idle {
        reasons.insert(0, StaleReason::NoConnectionsFor(idle_for));
    }
    let known_idle = observed_idle || low_cpu;
    let (mut verdict, confidence) = if cwd_deleted || worktree_gone {
        (Verdict::Stale, Confidence::High)
    } else if known_idle {
        let conf = if a.samples >= 2 {
            Confidence::High
        } else {
            Confidence::Medium
        };
        if idle_for > th.stale_after || l.origin.orphaned {
            (Verdict::Stale, conf)
        } else {
            (Verdict::Idle, conf)
        }
    } else {
        (Verdict::Unknown, Confidence::Low)
    };
    if verdict == Verdict::Stale && never_stale(l, container) {
        verdict = Verdict::Idle;
    }
    Staleness {
        verdict,
        idle_for: Some(idle_for),
        confidence,
        reasons,
    }
}
