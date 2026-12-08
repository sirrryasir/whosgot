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
    let t = Instant::now();
    let src = ContainerSource::discover_with_env(&cfg, deadline, &Env::default());
    assert!(
        t.elapsed() <= deadline + Duration::from_millis(50),
        "{:?}",
        t.elapsed()
    );
    // A real engine on this machine may still answer; the silent socket must not.
    let addr = format!("unix://{}", sock.display());
    assert!(src.endpoints().iter().all(|(a, _)| *a != addr));
    assert!(
        src.failures()
            .iter()
            .any(|f| f.endpoint == addr && matches!(f.error, ContainerError::Timeout))
    );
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
        return; // root ignores socket permissions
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
    let src = ContainerSource::discover_with_env(&cfg, Duration::from_millis(250), &Env::default());
    assert!(
        src.failures()
            .iter()
            .any(|f| f.endpoint == addr && matches!(f.error, ContainerError::Denied)),
        "{:?}",
        src.failures()
    );
}
