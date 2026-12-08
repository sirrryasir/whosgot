#![cfg(unix)]

use devports_containers::discovery::{self, Env};
use devports_containers::proxy_fallback;
use devports_containers::{ContainerConfig, ContainerError, ContainerSource};
use devports_core::model::Protocol;
use devports_core::raw::RawProcess;
use std::os::unix::net::UnixListener;
use std::time::{Duration, Instant};

#[test]
fn discovery_order_matches_spec() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let xdg = dir.path().join("xdg");
    std::fs::create_dir_all(home.join(".docker/contexts/meta/abc")).unwrap();
    std::fs::create_dir_all(home.join(".colima/default")).unwrap();
    std::fs::create_dir_all(xdg.join("podman")).unwrap();
    let ctx_sock = dir.path().join("ctx.sock");
    std::fs::write(
        home.join(".docker/config.json"),
        r#"{"currentContext":"mine"}"#,
    )
    .unwrap();
    std::fs::write(
        home.join(".docker/contexts/meta/abc/meta.json"),
        format!(
            r#"{{"Name":"mine","Endpoints":{{"docker":{{"Host":"unix://{}"}}}}}}"#,
            ctx_sock.display()
        ),
    )
    .unwrap();
    let colima = home.join(".colima/default/docker.sock");
    let podman = xdg.join("podman/podman.sock");
    let _l1 = UnixListener::bind(&colima).unwrap();
    let _l2 = UnixListener::bind(&podman).unwrap();
    let env = Env {
        docker_host: Some("unix:///from/env.sock".into()),
        docker_config: None,
        home: Some(home),
        xdg_runtime_dir: Some(xdg),
        system_root: Some(dir.path().join("root")),
    };
    let c = discovery::candidates(&env, &["tcp://127.0.0.1:2375".into()]);
    let pos = |s: &str| {
        c.iter()
            .position(|x| x == s)
            .unwrap_or_else(|| panic!("{s} in {c:?}"))
    };
    assert_eq!(c[0], "unix:///from/env.sock");
    assert_eq!(c[1], format!("unix://{}", ctx_sock.display()));
    assert!(
        pos(&format!("unix://{}", colima.display())) < pos(&format!("unix://{}", podman.display()))
    );
    assert_eq!(c.last().unwrap(), "tcp://127.0.0.1:2375");
}

#[test]
fn discovery_times_out_unreachable_endpoint() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("silent.sock");
    let _l = UnixListener::bind(&sock).unwrap(); // accepts in the kernel, never answers
    let cfg = ContainerConfig {
        enabled: true,
        endpoint: Some(format!("unix://{}", sock.display())),
    };
    let deadline = Duration::from_millis(250);
    // No real engine on this machine is a candidate: only the silent socket is tried.
    let env = Env {
        system_root: Some(dir.path().join("root")),
        ..Env::default()
    };
    let t = Instant::now();
    let src = ContainerSource::discover_with_env(&cfg, deadline, &env);
    assert!(
        t.elapsed() <= deadline + Duration::from_millis(50),
        "{:?}",
        t.elapsed()
    );
    let addr = format!("unix://{}", sock.display());
    assert!(src.endpoints().is_empty(), "{:?}", src.endpoints());
    assert_eq!(src.failures().len(), 1, "{:?}", src.failures());
    assert_eq!(src.failures()[0].endpoint, addr);
    assert!(matches!(src.failures()[0].error, ContainerError::Timeout));
}

fn proc(name: &str, args: &[&str]) -> RawProcess {
    let mut p: RawProcess = serde_json::from_value(serde_json::json!({
        "pid": 1, "start_raw": 1, "name": name
    }))
    .unwrap();
    p.cmdline = Some(args.iter().map(|s| s.to_string()).collect());
    p
}

#[test]
fn proxy_cmdline_parsed() {
    let procs = [
        proc(
            "docker-proxy",
            &[
                "/usr/bin/docker-proxy",
                "-proto",
                "tcp",
                "-host-ip",
                "127.0.0.1",
                "-host-port",
                "8080",
                "-container-ip",
                "172.17.0.2",
                "-container-port",
                "80",
            ],
        ),
        proc("nginx", &["nginx"]),
        proc("docker-proxy", &["docker-proxy", "-host-port", "x"]),
    ];
    let out = proxy_fallback::from_cmdlines(&procs);
    assert_eq!(out.len(), 1);
    let p = &out[0].ports[0];
    assert_eq!(
        (p.host_port, p.container_port, p.protocol),
        (8080, 80, Protocol::Tcp)
    );
    assert_eq!(p.host_ip.to_string(), "127.0.0.1");
    assert_eq!(out[0].name, "container (engine not readable)");
    assert_eq!(out[0].labels["devports.container_ip"], "172.17.0.2");
}

#[test]
fn unreadable_socket_is_reported_as_denied() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::process::Command::new("id")
        .arg("-u")
        .output()
        .map(|o| o.stdout == b"0\n")
        .unwrap_or(false);
    if root {
        eprintln!("skipped: root ignores socket permissions, so a denied socket cannot be made");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("denied.sock");
    let _l = UnixListener::bind(&sock).unwrap();
    std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o000)).unwrap();
    let addr = format!("unix://{}", sock.display());
    let cfg = ContainerConfig {
        enabled: true,
        endpoint: Some(addr.clone()),
    };
    let env = Env {
        system_root: Some(dir.path().join("root")),
        ..Env::default()
    };
    let src = ContainerSource::discover_with_env(&cfg, Duration::from_millis(250), &env);
    assert!(
        src.failures()
            .iter()
            .any(|f| f.endpoint == addr && matches!(f.error, ContainerError::Denied)),
        "{:?}",
        src.failures()
    );
}

/// A fake engine on a Unix socket: answers `/_ping`, `/version` and `/containers/json` with
/// the given body, or 500 when there is none.
fn fake_engine(
    path: &std::path::Path,
    version: &'static str,
    list: Option<&'static str>,
) -> String {
    use std::io::{Read, Write};
    let l = UnixListener::bind(path).unwrap();
    std::thread::spawn(move || {
        for mut c in l.incoming().flatten() {
            std::thread::spawn(move || {
                let mut buf: Vec<u8> = Vec::new();
                let mut tmp = [0u8; 4096];
                loop {
                    let end = loop {
                        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break i + 4;
                        }
                        match c.read(&mut tmp) {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&tmp[..n]),
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
                    buf.drain(..end);
                    let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
                    let (status, body) = if path.ends_with("/_ping") {
                        ("200 OK", "OK")
                    } else if path.ends_with("/version") {
                        ("200 OK", version)
                    } else if path.contains("/containers/json") {
                        list.map_or(
                            ("500 Internal Server Error", r#"{"message":"boom"}"#),
                            |b| ("200 OK", b),
                        )
                    } else {
                        ("404 Not Found", r#"{"message":"no"}"#)
                    };
                    let reply = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    if c.write_all(reply.as_bytes()).is_err() {
                        return;
                    }
                }
            });
        }
    });
    format!("unix://{}", path.display())
}

/// One engine lists, the other fails: the containers come back with the failure, not
/// instead of it, and each engine's kind comes from its `/version` answer.
#[test]
fn a_failing_endpoint_is_reported_beside_a_working_one() {
    use devports_core::model::EngineKind;
    let dir = tempfile::tempdir().unwrap();
    let podman = fake_engine(
        &dir.path().join("a.sock"),
        r#"{"Components":[{"Name":"Podman Engine","Version":"5.2.0"}]}"#,
        Some(
            r#"[{"Id":"abc","Names":["/web"],"Image":"nginx","State":"running","Ports":[],"Labels":{}}]"#,
        ),
    );
    // Named like a Docker socket path on purpose: the kind must not come from the name.
    let broken = fake_engine(
        &dir.path().join("podman-b.sock"),
        r#"{"Platform":{"Name":"Docker Engine - Community"},"Components":[{"Name":"Engine","Version":"27.3.1"}]}"#,
        None,
    );
    let env = Env {
        docker_host: Some(podman.clone()),
        system_root: Some(dir.path().join("root")),
        ..Env::default()
    };
    let cfg = ContainerConfig {
        enabled: true,
        endpoint: Some(broken.clone()),
    };
    let src = ContainerSource::discover_with_env(&cfg, Duration::from_secs(2), &env);
    let kinds: Vec<(String, EngineKind)> = src
        .endpoints()
        .into_iter()
        .map(|(a, k)| (a.to_string(), k))
        .collect();
    assert_eq!(
        kinds,
        vec![
            (podman.clone(), EngineKind::Podman),
            (broken.clone(), EngineKind::Docker)
        ]
    );
    let (list, failed) = src
        .list(Duration::from_secs(2))
        .expect("one engine answered");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].engine, EngineKind::Podman);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!(failed[0].endpoint, broken);
}
