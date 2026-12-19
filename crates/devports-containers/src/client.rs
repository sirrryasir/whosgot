//! bollard calls and mapping of engine data to `RawContainer`.

use crate::ContainerError;
use bollard::Docker;
use bollard::models::{ContainerSummary, PortSummary, PortSummaryTypeEnum, SystemVersion};
use bollard::query_parameters::{
    KillContainerOptionsBuilder, ListContainersOptionsBuilder, RestartContainerOptionsBuilder,
    StopContainerOptionsBuilder,
};
use devports_core::model::{Compose, ContainerId, EngineKind, Protocol, PublishedPort};
use devports_core::raw::RawContainer;
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr};
use std::time::{Duration, Instant, SystemTime};

/// Only labels devports reads; other labels can carry arbitrary text.
const LABEL_PREFIXES: [&str; 4] = [
    "com.docker.compose.",
    "devcontainer.",
    "io.x-k8s.",
    "io.kubernetes.",
];

/// The engine as its `/version` answer names it. Podman lists a "Podman Engine" component
/// (and often says so in the platform name); any other answer is a Docker-API engine. No
/// answer at all is `Other`: the socket path is never taken as proof.
pub(crate) fn kind_from_version(v: Option<&SystemVersion>) -> EngineKind {
    let Some(v) = v else {
        return EngineKind::Other;
    };
    let podman = |s: &str| s.to_ascii_lowercase().contains("podman");
    let by_component = v.components.iter().flatten().any(|c| podman(&c.name));
    let by_platform = v.platform.as_ref().is_some_and(|p| podman(&p.name));
    if by_component || by_platform {
        EngineKind::Podman
    } else {
        EngineKind::Docker
    }
}

pub(crate) fn map_error(e: bollard::errors::Error) -> ContainerError {
    let mut src: Option<&(dyn std::error::Error + 'static)> = Some(&e);
    while let Some(s) = src {
        if let Some(io) = s.downcast_ref::<std::io::Error>()
            && io.kind() == std::io::ErrorKind::PermissionDenied
        {
            return ContainerError::Denied;
        }
        src = s.source();
    }
    if let bollard::errors::Error::DockerResponseServerError {
        status_code: 404, ..
    } = e
    {
        return ContainerError::NotFound;
    }
    ContainerError::Engine(e.to_string())
}

fn port(p: &PortSummary) -> Option<PublishedPort> {
    Some(PublishedPort {
        host_ip: p
            .ip
            .as_deref()
            .and_then(|s| s.parse::<IpAddr>().ok())
            .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED)),
        host_port: p.public_port?,
        container_port: p.private_port,
        protocol: match p.typ {
            Some(PortSummaryTypeEnum::UDP) => Protocol::Udp,
            _ => Protocol::Tcp,
        },
    })
}

fn compose(labels: &BTreeMap<String, String>) -> Option<Compose> {
    let get = |k: &str| labels.get(&format!("com.docker.compose.{k}"));
    Some(Compose {
        project: get("project")?.clone(),
        service: get("service").cloned().unwrap_or_default(),
        working_dir: get("project.working_dir").map(Into::into),
        config_files: get("project.config_files")
            .map(|s| {
                s.split(',')
                    .filter(|f| !f.is_empty())
                    .map(Into::into)
                    .collect()
            })
            .unwrap_or_default(),
    })
}

pub(crate) fn map_summary(
    s: ContainerSummary,
    endpoint: &str,
    engine: EngineKind,
) -> Option<RawContainer> {
    let labels: BTreeMap<String, String> = s
        .labels
        .unwrap_or_default()
        .into_iter()
        .filter(|(k, _)| LABEL_PREFIXES.iter().any(|p| k.starts_with(p)))
        .collect();
    let created = s.created.unwrap_or(0).max(0) as u64;
    Some(RawContainer {
        id: ContainerId(s.id?),
        engine,
        endpoint: endpoint.to_string(),
        name: s
            .names
            .and_then(|n| n.into_iter().next())
            .map(|n| n.trim_start_matches('/').to_string())
            .unwrap_or_default(),
        image: s.image.unwrap_or_default(),
        state: s.state.map(|st| st.to_string()).unwrap_or_default(),
        created_at: SystemTime::UNIX_EPOCH + Duration::from_secs(created),
        started_at: None,
        compose: compose(&labels),
        ports: s
            .ports
            .unwrap_or_default()
            .iter()
            .filter_map(port)
            .collect(),
        labels,
        restart_policy: None,
    })
}

/// `StartedAt` from inspect: RFC 3339 with `Z` or a `+hh:mm` / `-hh:mm` offset (Podman).
/// The zero time `0001-01-01T00:00:00Z` (never started) is `None`, and so is any value whose
/// arithmetic would overflow (engine text is not trusted).
fn parse_started(s: &str) -> Option<SystemTime> {
    let (date, rest) = s.split_once('T')?;
    let tz_at = rest.find(['Z', '+', '-'])?;
    let (clock, tz) = rest.split_at(tz_at);
    let offset: i64 = if tz == "Z" {
        0
    } else {
        let sign = if tz.starts_with('-') { -1 } else { 1 };
        let (oh, om) = tz.get(1..)?.split_once(':')?;
        sign * (num(oh)?
            .checked_mul(3600)?
            .checked_add(num(om)?.checked_mul(60)?)?)
    };
    let mut d = date.split('-');
    let (y, m, day) = (num(d.next()?)?, num(d.next()?)?, num(d.next()?)?);
    let (hms, frac) = clock.split_once('.').unwrap_or((clock, ""));
    let mut t = hms.split(':');
    let (h, mi, sec) = (num(t.next()?)?, num(t.next()?)?, num(t.next()?)?);
    if !frac.chars().all(|c| c.is_ascii_digit())
        || !(1..=12).contains(&m)
        || !(1..=31).contains(&day)
        || h > 23
        || mi > 59
        || sec > 60
    {
        return None;
    }
    let digits: String = frac.chars().chain("000000000".chars()).take(9).collect();
    let nanos = u32::try_from(num(&digits)?).ok()?;
    // days from civil (Howard Hinnant); the year is the only unbounded input.
    let y = if m <= 2 { y.checked_sub(1)? } else { y };
    let era = y.div_euclid(400);
    let yoe = y.checked_sub(era.checked_mul(400)?)?;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era
        .checked_mul(146_097)?
        .checked_add(doe)?
        .checked_sub(719_468)?;
    let secs = days
        .checked_mul(86_400)?
        .checked_add(h * 3600 + mi * 60 + sec)?
        .checked_sub(offset)?;
    let secs = u64::try_from(secs).ok()?;
    (days > 0).then(|| SystemTime::UNIX_EPOCH.checked_add(Duration::new(secs, nanos)))?
}

fn num(s: &str) -> Option<i64> {
    (!s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

/// `HostConfig.RestartPolicy.Name`; an empty name means none and is `None`.
pub(crate) fn restart_policy(info: &bollard::models::ContainerInspectResponse) -> Option<String> {
    let name = info
        .host_config
        .as_ref()?
        .restart_policy
        .as_ref()?
        .name
        .as_ref()?
        .to_string();
    (!name.is_empty()).then_some(name)
}

/// Engine grace in whole seconds: a sub-second grace rounds up, never down to an instant kill.
pub(crate) fn grace_secs(d: Duration) -> i32 {
    let s = d.as_secs() + u64::from(d.subsec_nanos() > 0);
    s.min(i32::MAX as u64) as i32
}

/// Lists running containers within `deadline`. Start-time enrichment is time-boxed and
/// concurrent; if it runs out, the summaries are returned with `started_at: None`.
pub(crate) async fn list(
    docker: &Docker,
    endpoint: &str,
    engine: EngineKind,
    deadline: Duration,
) -> Result<Vec<RawContainer>, ContainerError> {
    let start = Instant::now();
    let opts = ListContainersOptionsBuilder::default().all(false).build();
    let summaries = tokio::time::timeout(deadline, docker.list_containers(Some(opts)))
        .await
        .map_err(|_| ContainerError::Timeout)?
        .map_err(map_error)?;
    let mut out: Vec<RawContainer> = summaries
        .into_iter()
        .filter_map(|s| map_summary(s, endpoint, engine))
        .collect();
    let budget = deadline.saturating_sub(start.elapsed()).min(deadline / 2);
    let mut set = tokio::task::JoinSet::new();
    for (i, c) in out.iter().enumerate().filter(|(_, c)| !c.ports.is_empty()) {
        let (d, id) = (docker.clone(), c.id.0.clone());
        set.spawn(async move {
            let info = d.inspect_container(&id, None).await.ok();
            let started = info
                .as_ref()
                .and_then(|i| i.state.as_ref()?.started_at.as_deref())
                .and_then(parse_started);
            (i, started, info.as_ref().and_then(restart_policy))
        });
    }
    let _ = tokio::time::timeout(budget, async {
        // A task that panicked or was cancelled leaves its container unenriched; the rest go on.
        while let Some(r) = set.join_next().await {
            if let Ok((i, started, restart)) = r {
                out[i].started_at = started;
                out[i].restart_policy = restart;
            }
        }
    })
    .await;
    set.abort_all();
    Ok(out)
}

pub(crate) async fn stop(
    docker: &Docker,
    id: &str,
    timeout: Duration,
    kill: bool,
) -> Result<(), ContainerError> {
    if kill {
        let opts = KillContainerOptionsBuilder::default()
            .signal("SIGKILL")
            .build();
        return docker
            .kill_container(id, Some(opts))
            .await
            .map_err(map_error);
    }
    let opts = StopContainerOptionsBuilder::default()
        .t(grace_secs(timeout))
        .build();
    docker
        .stop_container(id, Some(opts))
        .await
        .map(|_| ())
        .map_err(map_error)
}

pub(crate) async fn restart(
    docker: &Docker,
    id: &str,
    timeout: Duration,
) -> Result<(), ContainerError> {
    let opts = RestartContainerOptionsBuilder::default()
        .t(grace_secs(timeout))
        .build();
    docker
        .restart_container(id, Some(opts))
        .await
        .map_err(map_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unix(s: &str) -> Option<Duration> {
        parse_started(s)?
            .duration_since(SystemTime::UNIX_EPOCH)
            .ok()
    }

    #[test]
    fn started_at_parses_z_form() {
        assert_eq!(
            unix("2026-12-08T10:11:12.5Z"),
            Some(Duration::new(1_796_724_672, 500_000_000))
        );
    }

    #[test]
    fn started_at_applies_offset() {
        // 12:11:12+02:00 is 10:11:12Z; nanosecond fraction is not byte-sliced. The fraction is
        // a whole number of 100 ns, the finest SystemTime step on Windows.
        assert_eq!(
            unix("2026-12-08T12:11:12.123456700123+02:00"),
            Some(Duration::new(1_796_724_672, 123_456_700))
        );
        assert_eq!(
            unix("2026-12-08T05:41:12-04:30"),
            Some(Duration::new(1_796_724_672, 0))
        );
    }

    #[test]
    fn started_at_zero_time_and_garbage_are_none() {
        assert_eq!(unix("0001-01-01T00:00:00Z"), None);
        assert_eq!(unix("2026-12-08T10:11:12.\u{e9}\u{e9}Z"), None);
        assert_eq!(unix("nope"), None);
    }

    #[test]
    fn started_at_overflow_and_out_of_range_fields_are_none() {
        assert_eq!(unix("99999999999999999-01-01T00:00:00Z"), None);
        assert_eq!(unix("2026-12-08T10:11:12+99999999999999999:00"), None);
        assert_eq!(unix("2026-13-08T10:11:12Z"), None);
        assert_eq!(unix("2026-12-08T25:11:12Z"), None);
        assert_eq!(unix("2026-12-08T10:11:12+"), None);
    }

    fn version(json: &str) -> SystemVersion {
        serde_json::from_str(json).expect("version json")
    }

    #[test]
    fn engine_kind_comes_from_the_version_answer_not_the_path() {
        let podman = version(
            r#"{"Platform":{"Name":"linux/amd64/fedora-40"},
                "Components":[{"Name":"Podman Engine","Version":"5.2.0"}]}"#,
        );
        let docker = version(
            r#"{"Platform":{"Name":"Docker Engine - Community"},
                "Components":[{"Name":"Engine","Version":"27.3.1"}]}"#,
        );
        assert_eq!(kind_from_version(Some(&podman)), EngineKind::Podman);
        assert_eq!(kind_from_version(Some(&docker)), EngineKind::Docker);
        assert_eq!(kind_from_version(None), EngineKind::Other);
    }

    #[test]
    fn restart_policy_from_inspect() {
        let info = |json: &str| -> bollard::models::ContainerInspectResponse {
            serde_json::from_str(json).unwrap()
        };
        assert_eq!(
            restart_policy(&info(
                r#"{"HostConfig":{"RestartPolicy":{"Name":"unless-stopped"}}}"#
            )),
            Some("unless-stopped".into())
        );
        assert_eq!(
            restart_policy(&info(r#"{"HostConfig":{"RestartPolicy":{"Name":""}}}"#)),
            None
        );
        assert_eq!(restart_policy(&info("{}")), None);
    }

    #[test]
    fn stop_grace_rounds_up_and_clamps() {
        assert_eq!(grace_secs(Duration::from_millis(500)), 1);
        assert_eq!(grace_secs(Duration::ZERO), 0);
        assert_eq!(grace_secs(Duration::from_secs(10)), 10);
        assert_eq!(grace_secs(Duration::new(10, 1)), 11);
        assert_eq!(grace_secs(Duration::from_secs(u64::MAX)), i32::MAX);
    }
}
