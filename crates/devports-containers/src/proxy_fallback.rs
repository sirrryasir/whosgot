//! Engine API denied: label rows from world-readable `docker-proxy` command lines (spec 3.6).

use devports_core::model::{ContainerId, EngineKind, Protocol, PublishedPort};
use devports_core::raw::{RawContainer, RawProcess};
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr};
use std::time::SystemTime;

pub const DENIED_NAME: &str = "container (engine not readable)";

fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let i = args.iter().position(|a| a == name)?;
    args.get(i + 1).map(String::as_str)
}

pub fn from_cmdlines(procs: &[RawProcess]) -> Vec<RawContainer> {
    procs
        .iter()
        .filter(|p| p.name.trim_end_matches(".exe") == "docker-proxy")
        .filter_map(|p| {
            let a = p.cmdline.as_deref()?;
            let host_port: u16 = flag(a, "-host-port")?.parse().ok()?;
            let container_port: u16 = flag(a, "-container-port")?.parse().ok()?;
            let ip = flag(a, "-container-ip")?;
            let protocol = match flag(a, "-proto") {
                Some("udp") => Protocol::Udp,
                _ => Protocol::Tcp,
            };
            let host_ip = flag(a, "-host-ip")
                .and_then(|s| s.parse::<IpAddr>().ok())
                .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
            Some(RawContainer {
                id: ContainerId(format!(
                    "proxy:{}:{host_port}",
                    if protocol == Protocol::Udp {
                        "udp"
                    } else {
                        "tcp"
                    }
                )),
                engine: EngineKind::Docker,
                endpoint: "docker-proxy".into(),
                name: DENIED_NAME.into(),
                image: String::new(),
                state: "running".into(),
                created_at: p.started_at.unwrap_or(SystemTime::UNIX_EPOCH),
                started_at: p.started_at,
                compose: None,
                ports: vec![PublishedPort {
                    host_ip,
                    host_port,
                    container_port,
                    protocol,
                }],
                labels: BTreeMap::from([("devports.container_ip".into(), ip.into())]),
                restart_policy: None,
            })
        })
        .collect()
}
