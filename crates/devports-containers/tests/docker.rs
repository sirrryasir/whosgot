#![cfg(feature = "real-docker")]

use devports_containers::{ContainerConfig, ContainerSource};
use std::process::Command;
use std::time::Duration;

fn docker(args: &[&str]) -> String {
    let o = Command::new("docker")
        .args(args)
        .output()
        .expect("docker cli");
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

#[test]
fn nginx_published_port_maps_to_container() {
    let name = format!("devports-test-{}", std::process::id());
    docker(&[
        "run",
        "-d",
        "--name",
        &name,
        "-p",
        "127.0.0.1::80",
        "nginx:alpine",
    ]);
    let result = std::panic::catch_unwind(|| {
        let host_port: u16 = docker(&["port", &name, "80/tcp"])
            .lines()
            .next()
            .and_then(|l| l.rsplit(':').next())
            .and_then(|p| p.parse().ok())
            .expect("host port");
        let src = ContainerSource::discover(&ContainerConfig::default(), Duration::from_secs(2));
        let (list, _) = src.list(Duration::from_secs(5)).expect("list");
        let c = list
            .iter()
            .find(|c| c.ports.iter().any(|p| p.host_port == host_port))
            .expect("container with the published port");
        assert_eq!(c.name, name);
        assert!(c.image.starts_with("nginx"));
        assert!(c.started_at.is_some());
        src.stop(&c.id.0, Duration::from_secs(3), false)
            .expect("stop");
        // Inspect says exited at once, but the daemon's container list can still say running
        // for a moment after the stop call returns: give the list a few seconds to agree.
        let end = std::time::Instant::now() + Duration::from_secs(5);
        let left = loop {
            let (after, _) = src.list(Duration::from_secs(5)).expect("list");
            let left: Vec<_> = after.into_iter().filter(|c| c.name == name).collect();
            if left.is_empty() || std::time::Instant::now() >= end {
                break left;
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        let state = docker(&["inspect", "-f", "{{.State.Status}}", &name]);
        assert!(
            left.is_empty(),
            "still listed after stop ({state}): {left:?}"
        );
    });
    let _ = Command::new("docker").args(["rm", "-f", &name]).output();
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
}

#[test]
fn list_is_not_blocked_by_stop() {
    use std::time::Instant;
    let name = format!("devports-test-slow-{}", std::process::id());
    // `sleep` as PID 1 ignores SIGTERM, so a stop waits out the whole grace period.
    docker(&[
        "run",
        "-d",
        "--name",
        &name,
        "-p",
        "127.0.0.1::80",
        "nginx:alpine",
        "sleep",
        "600",
    ]);
    let result = std::panic::catch_unwind(|| {
        let src = std::sync::Arc::new(ContainerSource::discover(
            &ContainerConfig::default(),
            Duration::from_secs(2),
        ));
        let id = src
            .list(Duration::from_secs(5))
            .unwrap()
            .0
            .into_iter()
            .find(|c| c.name == name)
            .expect("container")
            .id
            .0;
        let s2 = src.clone();
        let stopper = std::thread::spawn(move || {
            let t = Instant::now();
            s2.stop(&id, Duration::from_secs(4), false).unwrap();
            t.elapsed()
        });
        std::thread::sleep(Duration::from_millis(500));
        let t = Instant::now();
        src.list(Duration::from_millis(250))
            .expect("list during stop");
        assert!(
            t.elapsed() <= Duration::from_millis(300),
            "{:?}",
            t.elapsed()
        );
        assert!(!stopper.is_finished(), "stop should still be waiting");
        assert!(stopper.join().unwrap() >= Duration::from_secs(3));
    });
    let _ = Command::new("docker").args(["rm", "-f", &name]).output();
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
}
