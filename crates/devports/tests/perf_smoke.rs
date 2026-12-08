//! Timing smoke test (spec 3.3, 10.8). It has its own test binary so that it does not share
//! the machine with the other CLI tests, which run in parallel inside `cli.rs`.

#![cfg(not(debug_assertions))]

use std::time::{Duration, Instant};

use assert_cmd::Command;

fn wall(home: &std::path::Path, extra: &[(&str, &str)], args: &[&str]) -> Duration {
    let mut c = Command::cargo_bin("devports").unwrap();
    c.env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("NO_COLOR", "1")
        .args(args);
    for (k, v) in extra {
        c.env(k, v);
    }
    let start = Instant::now();
    let o = c.output().unwrap();
    let took = start.elapsed();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    took
}

/// Median of five runs: the budget is about what the binary does, not one noisy sample.
fn median(home: &std::path::Path, extra: &[(&str, &str)], args: &[&str]) -> Duration {
    let mut runs: Vec<Duration> = (0..5).map(|_| wall(home, extra, args)).collect();
    runs.sort();
    runs[2]
}

/// Release profile only (`cargo test --release`): a debug binary under a parallel test run
/// cannot hold a 300 ms wall budget, in the same way `linux_probe_under_10ms_median` skips.
#[test]
fn ls_without_engine_is_fast() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path();
    // Warm the page cache and the binary once.
    wall(h, &[], &["ls", "--no-containers"]);
    let none = median(h, &[], &["ls", "--no-containers"]);
    // 10.255.255.1 never answers: the 250 ms cap runs beside the OS probe and must hold.
    let dead = median(h, &[("DOCKER_HOST", "tcp://10.255.255.1:2375")], &["ls"]);
    // Spec 3.3 budget: under 300 ms wall, with and without a dead engine.
    let budget = Duration::from_millis(300);
    assert!(none < budget, "--no-containers took {none:?}");
    assert!(dead < budget, "unreachable engine took {dead:?}");
    eprintln!("--no-containers {none:?}, unreachable engine {dead:?}");
}
