//! CLI tests: the binary built with `fake-probe`, scenario `laptop` (spec 10.5).

use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use serde_json::Value;

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Out {
    fn json(&self) -> Value {
        serde_json::from_str(&self.stdout)
            .unwrap_or_else(|e| panic!("stdout is not JSON ({e}):\n{}", self.stdout))
    }
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn laptop() -> PathBuf {
    root().join("fixtures/scenarios/laptop.toml")
}

/// A private HOME and state directory per test, the repository root as working directory
/// (the scenario's project paths are relative to it).
struct Env {
    tmp: tempfile::TempDir,
    scenario: PathBuf,
}

impl Env {
    /// The laptop after a day of use: the ledger has seen 3210 idle since the early morning.
    fn new() -> Self {
        let env = Self::with(laptop());
        let dir = env.state();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("ledger.json"),
            r#"{"entries":{"tcp:3210:47001:1796700500":{"first_seen":"2026-12-08T02:00:00Z","last_seen":"2026-12-08T14:16:00Z","last_active_at":null,"samples":400}}}"#,
        )
        .unwrap();
        env
    }

    fn with(scenario: PathBuf) -> Self {
        Self {
            tmp: tempfile::tempdir().unwrap(),
            scenario,
        }
    }

    /// The state directory every command of this test uses. HOME and XDG_* do not move it on
    /// Windows (known-folder API) or macOS (`~/Library`), so it is passed as `--state-dir`.
    fn state(&self) -> PathBuf {
        self.tmp.path().join("state/devports")
    }

    fn command(&self) -> Command {
        let mut c = self.bare();
        c.arg("--state-dir").arg(self.state());
        c
    }

    /// Without `--state-dir`, for the test that passes its own.
    fn bare(&self) -> Command {
        let mut c = Command::cargo_bin("devports").unwrap();
        let t = self.tmp.path();
        c.current_dir(root())
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", t)
            .env("XDG_CONFIG_HOME", t.join("config"))
            .env("XDG_STATE_HOME", t.join("state"))
            .env("XDG_DATA_HOME", t.join("data"))
            .env("NO_COLOR", "1")
            .env("TZ", "UTC");
        // Winsock cannot load its providers without SystemRoot: every socket call fails.
        if let Some(root) = std::env::var_os("SystemRoot") {
            c.env("SystemRoot", root);
        }
        c
    }

    fn out(&self, mut c: Command) -> Out {
        let o = c.output().unwrap();
        Out {
            code: o.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }

    /// Runs `devports --scenario <laptop> <args>`.
    fn run(&self, args: &[&str]) -> Out {
        let mut c = if args.contains(&"--state-dir") {
            self.bare()
        } else {
            self.command()
        };
        c.arg("--scenario").arg(&self.scenario).args(args);
        self.out(c)
    }

    /// Runs without a scenario (real probe).
    fn real(&self, args: &[&str]) -> Out {
        let mut c = self.command();
        c.args(args);
        self.out(c)
    }
}

fn run(args: &[&str]) -> Out {
    Env::new().run(args)
}

fn stop_redactions() -> insta::Settings {
    let mut s = insta::Settings::clone_current();
    s.add_redaction(".generated_at", "[time]");
    s.add_redaction(".plan.id", "[id]");
    s.add_redaction(".plan.expires_at", "[time]");
    s.add_redaction(".report.duration_ms", "[ms]");
    s
}

/// Timing and plan ids in human output change between runs.
fn clean(s: &str) -> String {
    let mut out = String::new();
    for line in s.lines() {
        let line = match line.find(" in ") {
            Some(i) if line.starts_with("Stopped") && line.contains("Port") => {
                let rest = &line[i + 4..];
                let end = rest.find('s').map_or(0, |e| e + 1);
                format!("{}[time]{}", &line[..i + 4], &rest[end..])
            }
            _ => line.to_string(),
        };
        out.push_str(&line);
        out.push('\n');
    }
    out
}

fn schema_check(def: &str, v: &Value) {
    let mut root = devports_core::schema::schema_value();
    let defs = root["$defs"].take();
    let wrapper = serde_json::json!({ "$ref": format!("#/$defs/{def}"), "$defs": defs });
    let validator = jsonschema::validator_for(&wrapper).unwrap();
    let errs: Vec<String> = validator.iter_errors(v).map(|e| e.to_string()).collect();
    assert!(errs.is_empty(), "{def}: {errs:?}");
}

// ---------------------------------------------------------------- ls

#[test]
fn ls_human() {
    let o = run(&["ls"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    insta::assert_snapshot!("ls_stdout", o.stdout);
    insta::assert_snapshot!("ls_stderr", o.stderr);
}

#[test]
fn ls_all_shows_hidden_rows() {
    let plain = run(&["ls"]);
    let all = run(&["ls", "--all"]);
    assert_eq!(all.code, 0);
    assert!(all.stdout.lines().count() > plain.stdout.lines().count());
    insta::assert_snapshot!("ls_all_stdout", all.stdout);
    insta::assert_snapshot!("ls_all_stderr", all.stderr);
}

#[test]
fn ls_alias_list() {
    assert_eq!(run(&["list"]).stdout, run(&["ls"]).stdout);
}

#[test]
fn ls_fields_is_plain_tab_separated() {
    let o = run(&["ls", "--fields", "port,pid,project", "--origin", "agent"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    insta::assert_snapshot!("ls_fields", o.stdout);
    assert!(o.stdout.lines().all(|l| l.split('\t').count() == 3));
}

#[test]
fn ls_unknown_field_is_a_usage_error() {
    let o = run(&["ls", "--fields", "port,nope"]);
    assert_eq!(o.code, 2);
    assert!(o.stderr.contains("nope"), "{}", o.stderr);
}

#[test]
fn ls_group_project() {
    let o = run(&["ls", "--group", "project"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    insta::assert_snapshot!("ls_group_project", o.stdout);
}

#[test]
fn ls_sort_and_reverse() {
    let a = run(&["ls", "--fields", "port"]);
    let b = run(&["ls", "--fields", "port", "--reverse"]);
    let mut rev: Vec<&str> = a.stdout.lines().collect();
    rev.reverse();
    assert_eq!(rev.join("\n") + "\n", b.stdout);
    let p = run(&["ls", "--fields", "pid", "--sort", "pid"]);
    assert_eq!(p.code, 0, "{}", p.stderr);
}

#[test]
fn ls_json_snapshot_and_schema() {
    let o = run(&["ls", "--json"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let v = o.json();
    schema_check("SnapshotDoc", &v);
    assert_eq!(v["schema"], "devports/v1");
    // The stop hint is filled in for every listener.
    assert!(
        v["listeners"]
            .as_array()
            .unwrap()
            .iter()
            .all(|l| !l["stop"].is_null())
    );
    let one = run(&["ls", "--json", "-p", "3210"]);
    insta::assert_json_snapshot!("ls_json_3210", one.json());
}

#[test]
fn ls_json_summary_covers_the_whole_machine() {
    let v = run(&["ls", "--json", "-p", "3210"]).json();
    assert_eq!(v["listeners"].as_array().unwrap().len(), 1);
    assert!(v["summary"]["total"].as_u64().unwrap() > 1);
    assert_eq!(v["summary"]["shown"], 1);
}

// ---------------------------------------------------------------- filters (spec 5.1)

fn ports(args: &[&str]) -> Vec<String> {
    let mut a = vec!["ls", "--fields", "port"];
    a.extend_from_slice(args);
    let o = run(&a);
    assert_eq!(o.code, 0, "{args:?}: {}", o.stderr);
    o.stdout.lines().map(str::to_string).collect()
}

#[test]
fn filter_port_list_and_range() {
    assert_eq!(ports(&["-p", "3210,3212"]), ["3210", "3212"]);
    assert_eq!(
        ports(&["-p", "3210-3211", "-p", "3100"]),
        ["3100", "3210", "3211"]
    );
}

#[test]
fn filter_project() {
    // The worktree project shares the name.
    assert_eq!(ports(&["--project", "shop-web"]), ["3100", "3210", "3212"]);
    assert!(ports(&["--project", "nope"]).is_empty());
}

#[test]
fn filter_framework() {
    let p = ports(&["--framework", "nextjs"]);
    assert_eq!(p, ["3210", "3212"]);
}

#[test]
fn filter_origin_id_and_kind() {
    assert_eq!(ports(&["--origin", "claude-code"]), ["3210", "3212"]);
    assert_eq!(ports(&["--origin", "agent"]), ["3210", "3212"]);
}

#[test]
fn filter_exposure() {
    // `lan` matches that level or wider; `=loopback` is exact.
    let wide = ports(&["--exposure", "lan"]);
    assert!(wide.contains(&"3211".to_string()));
    assert!(!wide.contains(&"3210".to_string()));
    let exact = ports(&["--exposure", "=loopback"]);
    assert!(exact.contains(&"3210".to_string()));
    assert!(!exact.contains(&"3211".to_string()));
}

#[test]
fn filter_proto() {
    assert!(ports(&["--proto", "udp"]).is_empty());
    assert!(!ports(&["--proto", "tcp"]).is_empty());
}

#[test]
fn filter_state() {
    assert_eq!(ports(&["--state", "stale"]), ["3210"]);
    let both = ports(&["--state", "stale,active"]);
    assert!(both.contains(&"3210".to_string()) && both.contains(&"3212".to_string()));
}

#[test]
fn filter_category() {
    let c = ports(&["--category", "container"]);
    assert!(c.contains(&"5433".to_string()) && !c.contains(&"3210".to_string()));
    // Naming a hidden category shows those rows without `--all`.
    assert!(!ports(&["--category", "tool-internal"]).is_empty());
}

#[test]
fn filter_user() {
    let root = ports(&["--user", "root", "--all"]);
    assert!(root.contains(&"3000".to_string()));
    assert!(!root.contains(&"3210".to_string()));
}

#[test]
fn filter_container() {
    assert_eq!(ports(&["--container", "shop-db-1"]), ["5433"]);
}

#[test]
fn filter_orphaned_mine_restricted() {
    assert!(ports(&["--mine"]).contains(&"3210".to_string()));
    assert!(!ports(&["--mine"]).contains(&"3000".to_string()));
    assert!(ports(&["--restricted", "--all"]).contains(&"3000".to_string()));
    assert!(ports(&["--orphaned"]).iter().all(|p| p != "3212"));
}

#[test]
fn filter_query_language() {
    assert_eq!(ports(&["--filter", "origin:claude is:stale"]), ["3210"]);
}

#[test]
fn filter_flags_are_anded() {
    assert_eq!(ports(&["--origin", "agent", "--state", "stale"]), ["3210"]);
    assert!(ports(&["--origin", "agent", "--category", "database"]).is_empty());
}

#[test]
fn bad_filter_is_a_usage_error() {
    let o = run(&["ls", "--filter", "nokey:abc"]);
    assert_eq!(o.code, 2);
    assert!(o.stderr.contains("unknown key"), "{}", o.stderr);
    assert_eq!(run(&["ls", "-p", "abc"]).code, 2);
    assert_eq!(run(&["ls", "--exposure", "nowhere"]).code, 2);
}

// ---------------------------------------------------------------- who

#[test]
fn who_human() {
    let o = run(&["who", "3210"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    insta::assert_snapshot!("who_3210", o.stdout);
}

#[test]
fn who_free_port_exits_3() {
    let o = run(&["who", "1"]);
    assert_eq!(o.code, 3);
    assert_eq!(o.stdout, "1/tcp is free.\n");
}

#[test]
fn who_mixed_ports_exit_0() {
    let o = run(&["who", "3210", "1"]);
    assert_eq!(o.code, 0);
    assert!(o.stdout.contains("1/tcp is free."));
}

#[test]
fn who_json() {
    let o = run(&["who", "3210", "4000", "--json"]);
    assert_eq!(o.code, 0);
    let v = o.json();
    schema_check("WhoDoc", &v);
    assert_eq!(v["results"][0]["free"], false);
    assert_eq!(v["results"][0]["listener"]["port"], 3210);
    assert_eq!(v["results"][1]["free"], true);
    assert!(v["results"][1]["listener"].is_null());
    let free = run(&["who", "4000", "--json"]);
    assert_eq!(free.code, 3);
    schema_check("WhoDoc", &free.json());
}

#[test]
fn who_container_row() {
    let o = run(&["who", "5433"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    insta::assert_snapshot!("who_5433", o.stdout);
}

// ---------------------------------------------------------------- free, kill

#[test]
fn free_process_json_stop_doc() {
    let env = Env::new();
    let o = env.run(&["free", "3210", "--yes", "--json"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let v = o.json();
    schema_check("StopDoc", &v);
    assert_eq!(v["report"]["ok"], true);
    assert_eq!(v["report"]["units"][0]["result"], "stopped");
    assert_eq!(v["report"]["units"][0]["port_free"], true);
    stop_redactions().bind(|| insta::assert_json_snapshot!("free_3210_json", v));
    // The stop is in the action log.
    let log = env.run(&["log"]);
    assert_eq!(log.code, 0, "{}", log.stderr);
    assert!(log.stdout.contains("3210"), "{}", log.stdout);
    assert!(log.stdout.contains("stopped"), "{}", log.stdout);
}

#[test]
fn free_process_human() {
    let o = run(&["free", "3210", "--yes"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    insta::assert_snapshot!("free_3210_human", clean(&o.stdout));
}

#[test]
fn free_container_goes_through_the_engine() {
    let o = run(&["free", "3000", "--yes", "--json"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let v = o.json();
    assert_eq!(v["plan"]["units"][0]["method"], "container");
    assert_eq!(v["report"]["units"][0]["result"], "stopped");
    stop_redactions().bind(|| insta::assert_json_snapshot!("free_3000_json", v));
    let h = run(&["free", "5433", "--yes"]);
    assert_eq!(h.code, 0, "{}", h.stderr);
    insta::assert_snapshot!("free_5433_human", clean(&h.stdout));
}

#[test]
fn free_already_free_port() {
    let o = run(&["free", "4000"]);
    assert_eq!(o.code, 0);
    assert_eq!(o.stdout, "Port 4000 is already free.\n");
}

#[test]
fn free_dry_run_changes_nothing() {
    let env = Env::new();
    let o = env.run(&["free", "3210", "--dry-run", "--json"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let v = o.json();
    assert!(v["report"].is_null());
    schema_check("StopDoc", &v);
    assert_eq!(env.run(&["who", "3210"]).code, 0);
}

#[test]
fn free_without_yes_and_without_a_terminal_is_a_usage_error() {
    let o = run(&["free", "3210"]);
    assert_eq!(o.code, 2);
    assert!(o.stderr.contains("--yes"), "{}", o.stderr);
}

#[test]
fn kill_needs_a_selector() {
    let o = run(&["kill"]);
    assert_eq!(o.code, 2);
    assert!(o.stderr.contains("selector"), "{}", o.stderr);
}

#[test]
fn kill_without_yes_and_without_a_terminal_exits_2() {
    let o = run(&["kill", "--origin", "claude-code"]);
    assert_eq!(o.code, 2);
    assert!(o.stderr.contains("--yes"), "{}", o.stderr);
    assert!(o.stderr.contains("terminal"), "{}", o.stderr);
}

#[test]
fn kill_by_filter_stops_the_matches() {
    let env = Env::new();
    let o = env.run(&["kill", "--origin", "claude-code", "--yes", "--json"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let v = o.json();
    assert_eq!(v["plan"]["units"].as_array().unwrap().len(), 2);
    assert_eq!(v["report"]["ok"], true);
}

#[test]
fn kill_by_pid() {
    let o = run(&["kill", "--pid", "47001", "--yes", "--json"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert_eq!(o.json()["plan"]["units"][0]["ports"][0], 3210);
}

#[test]
fn kill_selecting_nothing_exits_3() {
    let o = run(&["kill", "--project", "nope", "--yes"]);
    assert_eq!(o.code, 3);
}

#[test]
fn kill_dry_run_lists_the_plan() {
    let o = run(&["kill", "--origin", "claude-code", "--dry-run"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    insta::assert_snapshot!("kill_dry_run", o.stdout);
}

#[test]
fn refusal_exits_4() {
    // The Claude Code process holding 41055 is protected.
    let o = run(&["free", "41055", "--yes"]);
    assert_eq!(o.code, 4, "{}{}", o.stdout, o.stderr);
    insta::assert_snapshot!("refusal_stdout", o.stdout);
    insta::assert_snapshot!("refusal_stderr", o.stderr);
    let j = run(&["free", "41055", "--yes", "--json"]);
    assert_eq!(j.code, 4);
    let v = j.json();
    assert!(v["plan"]["units"][0]["refusal"]["code"].is_string());
    assert_eq!(v["report"]["units"][0]["result"], "refused");
}

#[test]
fn mixed_results_exit_7() {
    let o = run(&["free", "3210", "41055", "--yes"]);
    assert_eq!(o.code, 7, "{}{}", o.stdout, o.stderr);
}

#[test]
fn secrets_in_the_plan_are_redacted() {
    let text = std::fs::read_to_string(laptop()).unwrap().replace(
        r#"cmdline = ["node", "node_modules/.bin/next", "dev", "-p", "3210"]"#,
        r#"cmdline = ["node", "node_modules/.bin/next", "dev", "-p", "3210", "--api-token=hunter2secret", "--note=\u001b[31mred"]"#,
    );
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("s.toml");
    std::fs::write(&file, text).unwrap();
    let env = Env::with(file);
    let h = env.run(&["free", "3210", "--dry-run"]);
    assert_eq!(h.code, 0, "{}", h.stderr);
    assert!(!h.stdout.contains("hunter2secret"), "{}", h.stdout);
    assert!(!h.stdout.contains('\u{1b}'), "{:?}", h.stdout);
    assert!(h.stdout.contains("***"), "{}", h.stdout);
    let j = env.run(&["free", "3210", "--dry-run", "--json"]);
    assert!(!j.stdout.contains("hunter2secret"));
    let raw = env.run(&["free", "3210", "--dry-run", "--no-redact"]);
    assert!(raw.stdout.contains("hunter2secret"));
}

// ---------------------------------------------------------------- stale

#[test]
fn stale_lists_3210_with_reasons() {
    let o = run(&["stale"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    insta::assert_snapshot!("stale_stdout", o.stdout);
    insta::assert_snapshot!("stale_stderr", o.stderr);
    let j = run(&["stale", "--json"]);
    let v = j.json();
    schema_check("SnapshotDoc", &v);
    assert_eq!(v["listeners"].as_array().unwrap().len(), 1);
    assert_eq!(v["listeners"][0]["port"], 3210);
}

#[test]
fn stale_exit_code_flag() {
    assert_eq!(run(&["stale", "--exit-code"]).code, 0);
    assert_eq!(run(&["stale", "--exit-code", "--project", "nope"]).code, 3);
    assert_eq!(run(&["stale", "--project", "nope"]).code, 0);
}

#[test]
fn stale_kill() {
    let env = Env::new();
    let o = env.run(&["stale", "--kill", "--yes", "--json"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert_eq!(o.json()["report"]["ok"], true);
}

// ---------------------------------------------------------------- find-free

#[test]
fn find_free_skips_held_ports() {
    let o = run(&["find-free", "3200-3220"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert_eq!(o.stdout, "3200\n");
    let o = run(&["find-free", "3210-3220"]);
    assert_eq!(o.stdout, "3213\n");
}

#[test]
fn find_free_count_near_and_json() {
    let o = run(&["find-free", "--near", "3210", "--count", "2"]);
    assert_eq!(o.stdout, "3213\n3214\n");
    let j = run(&["find-free", "3210-3220", "--json"]);
    let v = j.json();
    schema_check("FindFreeDoc", &v);
    assert_eq!(v["ports"][0], 3213);
    assert_eq!(v["range"]["from"], 3210);
    assert_eq!(v["range"]["to"], 3220);
    assert!(v["lease"].is_null());
}

#[test]
fn find_free_next_free_alias() {
    assert_eq!(run(&["next-free", "3210-3220"]).stdout, "3213\n");
}

#[test]
fn find_free_no_port_exits_9() {
    let o = run(&["find-free", "3210-3212"]);
    assert_eq!(o.code, 9, "{}", o.stderr);
}

#[test]
fn find_free_bad_range_exits_2() {
    assert_eq!(run(&["find-free", "9-1"]).code, 2);
    assert_eq!(run(&["find-free", "abc"]).code, 2);
}

#[test]
fn find_free_random_stays_in_range() {
    for _ in 0..5 {
        let o = run(&["find-free", "3300-3310", "--random"]);
        assert_eq!(o.code, 0, "{}", o.stderr);
        let p: u16 = o.stdout.trim().parse().unwrap();
        assert!((3300..=3310).contains(&p));
    }
}

#[test]
fn find_free_reserve_records_a_lease() {
    let env = Env::new();
    let a = env.run(&[
        "find-free",
        "3300-3302",
        "--reserve",
        "2m",
        "--label",
        "e2e api",
        "--json",
    ]);
    assert_eq!(a.code, 0, "{}", a.stderr);
    let v = a.json();
    assert_eq!(v["ports"][0], 3300);
    assert_eq!(v["lease"]["label"], "e2e api");
    // Another call skips the leased port.
    assert_eq!(env.run(&["find-free", "3300-3302"]).stdout, "3301\n");
}

#[test]
fn leases_lists_and_releases() {
    let env = Env::new();
    assert_eq!(
        env.run(&["leases", "--json"]).json()["leases"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    let r = env.run(&[
        "find-free",
        "3300-3302",
        "--reserve",
        "2m",
        "--label",
        "e2e api",
    ]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let human = env.run(&["leases"]);
    assert_eq!(human.code, 0);
    assert!(
        human.stdout.contains("3300") && human.stdout.contains("e2e api"),
        "{}",
        human.stdout
    );
    let v = env.run(&["leases", "--json"]).json();
    assert_eq!(v["leases"][0]["port"], 3300);
    assert_eq!(v["leases"][0]["holder"], "cli");
    assert_eq!(v["leases"][0]["label"], "e2e api");
    assert!(v["leases"][0]["expires_at"].is_string());
    let rel = env.run(&["leases", "release", "3300", "--json"]).json();
    assert_eq!(rel["released"], true);
    assert_eq!(
        env.run(&["leases", "--json"]).json()["leases"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    // The port is offered again.
    assert_eq!(env.run(&["find-free", "3300-3302"]).stdout, "3300\n");
}

#[test]
fn leases_release_of_an_unknown_port_exits_3() {
    let env = Env::new();
    let o = env.run(&["leases", "release", "3300"]);
    assert_eq!(o.code, 3);
    assert!(o.stderr.contains("No lease on port 3300"), "{}", o.stderr);
    assert_eq!(env.run(&["leases", "release", "0"]).code, 2);
}

#[test]
fn find_free_uses_the_config_range_and_lease() {
    let env = Env::new();
    let cfg = env.tmp.path().join("c.toml");
    std::fs::write(
        &cfg,
        "[find_free]\nrange = \"3400-3405\"\navoid = [3400]\nlease = \"90s\"\n",
    )
    .unwrap();
    let c = cfg.to_str().unwrap();
    let a = env.run(&["--config", c, "find-free", "--reserve", "--json"]);
    assert_eq!(a.code, 0, "{}", a.stderr);
    let v = a.json();
    assert_eq!(v["range"]["from"], 3400);
    assert_eq!(v["ports"][0], 3401);
    assert!(v["lease"]["expires_at"].is_string());
}

// ---------------------------------------------------------------- wait

#[test]
fn wait_times_out_with_exit_6() {
    let o = run(&["wait", "1", "--timeout", "200ms"]);
    assert_eq!(o.code, 6, "{}", o.stderr);
    assert!(o.stderr.contains("Timed out"), "{}", o.stderr);
    // The wait's own clock: process start-up on a loaded runner is not part of the timeout.
    let j = run(&["wait", "1", "--timeout", "200ms", "--json"]);
    assert_eq!(j.code, 6, "{}", j.stderr);
    let waited = j.json()["results"][0]["waited_ms"].as_u64().unwrap();
    assert!((200..5000).contains(&waited), "{waited}");
}

#[test]
fn wait_for_a_listening_port() {
    let o = run(&["wait", "3212", "--timeout", "2s"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        o.stdout
            .starts_with("3212 is listening (Next.js 16, pid 48811) after"),
        "{}",
        o.stdout
    );
    let j = run(&["wait", "3212", "--timeout", "2s", "--json"]);
    let v = j.json();
    schema_check("WaitDoc", &v);
    assert_eq!(v["results"][0]["state"], "listening");
    assert_eq!(v["timed_out"], false);
}

#[test]
fn wait_free_port() {
    let o = run(&["wait", "4000", "--free", "--timeout", "2s"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.starts_with("4000 is free after"), "{}", o.stdout);
}

#[test]
fn wait_timeout_json() {
    let o = run(&["wait", "1", "--timeout", "150ms", "--json"]);
    assert_eq!(o.code, 6);
    let v = o.json();
    schema_check("WaitDoc", &v);
    assert_eq!(v["timed_out"], true);
}

#[test]
fn wait_pid_that_is_not_running_fails_at_once() {
    let o = run(&["wait", "1", "--pid", "999999", "--timeout", "5s"]);
    assert_eq!(o.code, 1, "{}", o.stderr);
}

#[test]
fn wait_http_checks_the_status() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for conn in server.incoming().flatten() {
            let mut conn = conn;
            let mut buf = [0u8; 1024];
            let n = std::io::Read::read(&mut conn, &mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let status = if req.starts_with("GET /health ") {
                "200 OK"
            } else {
                "503 Service Unavailable"
            };
            let _ = write!(
                conn,
                "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
        }
    });
    let scenario = format!(
        "[[snapshot]]\nat = \"2026-12-08T14:16:40Z\"\n[snapshot.host]\nhostname = \"t\"\nos = \"linux\"\nelevated = false\nuid = 1000\n\n[[snapshot.socket]]\nprotocol = \"tcp\"\nlocal = \"127.0.0.1:{port}\"\nstate = \"listen\"\nuid = 1000\nholders = []\n"
    );
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("s.toml");
    std::fs::write(&file, scenario).unwrap();
    let env = Env::with(file);
    let p = port.to_string();
    let ok = env.run(&["wait", &p, "--http", "/health", "--timeout", "3s"]);
    assert_eq!(ok.code, 0, "{}", ok.stderr);
    assert!(
        ok.stdout.contains("GET /health returned 200"),
        "{}",
        ok.stdout
    );
    let class = env.run(&[
        "wait",
        &p,
        "--http",
        "/health",
        "--status",
        "2xx",
        "--timeout",
        "3s",
        "--json",
    ]);
    assert_eq!(class.code, 0);
    assert_eq!(class.json()["results"][0]["http"]["status"], 200);
    let bad = env.run(&[
        "wait",
        &p,
        "--http",
        "/other",
        "--status",
        "200",
        "--timeout",
        "400ms",
    ]);
    assert_eq!(bad.code, 6, "{}", bad.stderr);
    let https = env.run(&["wait", &p, "--https"]);
    assert_eq!(https.code, 2);
}

/// A TLS server with a self-signed certificate that answers 200 to `GET /health`.
fn tls_server() -> u16 {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/selfsigned");
    let certs: Vec<_> = CertificateDer::pem_file_iter(dir.join("cert.pem"))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let key = PrivateKeyDer::from_pem_file(dir.join("key.pem")).unwrap();
    let config = std::sync::Arc::new(
        rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .unwrap(),
    );
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for tcp in server.incoming().flatten() {
            let Ok(conn) = rustls::ServerConnection::new(config.clone()) else {
                continue;
            };
            let mut tls = rustls::StreamOwned::new(conn, tcp);
            let mut buf = [0u8; 1024];
            if std::io::Read::read(&mut tls, &mut buf).unwrap_or(0) > 0 {
                let _ = write!(
                    tls,
                    "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                tls.conn.send_close_notify();
                let _ = tls.flush();
            }
        }
    });
    port
}

#[test]
fn wait_https_accepts_a_self_signed_certificate() {
    let port = tls_server();
    let scenario = format!(
        "[[snapshot]]\nat = \"2026-12-08T14:16:40Z\"\n[snapshot.host]\nhostname = \"t\"\nos = \"linux\"\nelevated = false\nuid = 1000\n\n[[snapshot.socket]]\nprotocol = \"tcp\"\nlocal = \"127.0.0.1:{port}\"\nstate = \"listen\"\nuid = 1000\nholders = []\n"
    );
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("s.toml");
    std::fs::write(&file, scenario).unwrap();
    let env = Env::with(file);
    let p = port.to_string();
    let ok = env.run(&[
        "wait",
        &p,
        "--https",
        "--http",
        "/health",
        "--timeout",
        "3s",
        "--json",
    ]);
    assert_eq!(ok.code, 0, "{}", ok.stderr);
    assert_eq!(ok.json()["results"][0]["http"]["status"], 200);
    // The same server over plain HTTP is not an HTTP answer, so the check times out.
    let plain = env.run(&["wait", &p, "--http", "/health", "--timeout", "600ms"]);
    assert_eq!(plain.code, 6, "{}", plain.stderr);
}

// ---------------------------------------------------------------- open

#[test]
fn open_print_url() {
    let o = run(&["open", "3210", "--print"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert_eq!(o.stdout, "http://localhost:3210\n");
    let p = run(&["open", "3210", "--print", "--path", "/admin", "--https"]);
    assert_eq!(p.stdout, "https://localhost:3210/admin\n");
}

#[test]
fn open_free_port_exits_3_and_database_exits_1() {
    assert_eq!(run(&["open", "4000", "--print"]).code, 3);
    let o = run(&["open", "5433", "--print"]);
    assert_eq!(o.code, 1, "{}", o.stdout);
    assert_eq!(
        run(&["open", "5433", "--print", "--force"]).stdout,
        "http://localhost:5433\n"
    );
}

// ---------------------------------------------------------------- doctor

#[test]
fn doctor_human_and_json() {
    let o = run(&["doctor"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("Sockets"), "{}", o.stdout);
    assert!(o.stdout.contains("Containers"), "{}", o.stdout);
    let j = run(&["doctor", "--json"]);
    let v = j.json();
    schema_check("DoctorDoc", &v);
    let areas: Vec<&str> = v["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["area"].as_str().unwrap())
        .collect();
    for a in ["Sockets", "Processes", "Containers", "Config", "State"] {
        assert!(areas.contains(&a), "{areas:?}");
    }
}

fn doctor_wsl_line(scenario: PathBuf) -> (String, String) {
    let env = Env::with(scenario);
    let j = env.run(&["doctor", "--json"]).json();
    let c = j["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["area"] == "WSL")
        .expect("WSL capability")
        .clone();
    (
        c["status"].as_str().unwrap().into(),
        c["detail"].as_str().unwrap().into(),
    )
}

#[test]
fn doctor_reports_wsl2_version_distro_and_networking() {
    let (status, detail) = doctor_wsl_line(root().join("fixtures/scenarios/wsl2-nat.toml"));
    assert_eq!(status, "ok");
    assert_eq!(detail, "WSL2 (Ubuntu), NAT networking");
    // Outside WSL there is no WSL line.
    let j = Env::new().run(&["doctor", "--json"]).json();
    assert!(
        !j["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["area"] == "WSL")
    );
}

#[test]
fn doctor_says_wsl1_is_best_effort() {
    let text = std::fs::read_to_string(root().join("fixtures/scenarios/wsl2-nat.toml"))
        .unwrap()
        .replace("version = 2", "version = 1");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wsl1.toml");
    std::fs::write(&path, text).unwrap();
    let (status, detail) = doctor_wsl_line(path);
    assert_eq!(status, "limited");
    assert!(
        detail.contains("WSL1") && detail.contains("best effort"),
        "{detail}"
    );
}

#[test]
fn doctor_origin_prints_the_evidence() {
    let o = run(&["doctor", "--origin", "47001"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("claude-code"), "{}", o.stdout);
}

// ---------------------------------------------------------------- config, schema, version, ...

#[test]
fn config_init_path_show_check() {
    let env = Env::new();
    let path = env.tmp.path().join("devports.toml");
    let p = path.to_str().unwrap();
    let init = env.run(&["--config", p, "config", "init"]);
    assert_eq!(init.code, 0, "{}", init.stderr);
    assert!(path.exists());
    // Never overwrites.
    assert_eq!(env.run(&["--config", p, "config", "init"]).code, 1);
    assert_eq!(env.run(&["--config", p, "config", "check"]).code, 0);
    let shown = env.run(&["--config", p, "config", "show"]);
    assert_eq!(shown.code, 0, "{}", shown.stderr);
    assert!(shown.stdout.contains("[stop]"), "{}", shown.stdout);
    assert!(shown.stdout.contains("grace"), "{}", shown.stdout);
    let pa = env.run(&["--config", p, "config", "path"]);
    assert!(pa.stdout.contains(p), "{}", pa.stdout);
    std::fs::write(&path, "[stop\ngrace = ").unwrap();
    let bad = env.run(&["--config", p, "config", "check"]);
    assert_eq!(bad.code, 2);
    assert!(bad.stderr.contains("line"), "{}", bad.stderr);
}

#[test]
fn config_show_merges_the_file_over_defaults() {
    let env = Env::new();
    let path = env.tmp.path().join("c.toml");
    std::fs::write(&path, "[stop]\ngrace = \"9s\"\n").unwrap();
    let o = env.run(&["--config", path.to_str().unwrap(), "config", "show"]);
    assert!(o.stdout.contains("grace = \"9s\""), "{}", o.stdout);
    assert!(o.stdout.contains("container_grace"), "{}", o.stdout);
}

#[test]
fn config_rules_prints_builtin_rules() {
    let o = run(&["config", "rules"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        o.stdout.contains("[[framework]]") || o.stdout.contains("[[rule"),
        "{}",
        &o.stdout[..o.stdout.len().min(300)]
    );
}

#[test]
fn bad_config_stops_stop_commands_but_not_reads() {
    let env = Env::new();
    let path = env.tmp.path().join("bad.toml");
    std::fs::write(&path, "[stop\n").unwrap();
    let p = path.to_str().unwrap();
    let free = env.run(&["--config", p, "free", "3210", "--yes"]);
    assert_eq!(free.code, 2, "{}", free.stdout);
    assert!(free.stderr.contains("bad.toml"), "{}", free.stderr);
    assert_eq!(
        env.run(&["--config", p, "kill", "--pid", "47001", "--yes"])
            .code,
        2
    );
    let ls = env.run(&["--config", p, "ls"]);
    assert_eq!(ls.code, 0);
    assert!(ls.stderr.contains("defaults"), "{}", ls.stderr);
    assert!(ls.stdout.contains("3210"));
}

#[test]
fn schema_prints_the_committed_schema() {
    let o = run(&["schema"]);
    assert_eq!(o.code, 0);
    let committed = std::fs::read_to_string(root().join("schema/devports.v1.schema.json")).unwrap();
    assert_eq!(o.stdout, committed);
    assert_eq!(run(&["schema", "--version", "1"]).stdout, committed);
    assert_eq!(run(&["schema", "--version", "2"]).code, 2);
}

#[test]
fn version_and_man_and_completions() {
    let o = run(&["version"]);
    assert_eq!(o.code, 0);
    assert!(o.stdout.starts_with("devports 0.1.0"), "{}", o.stdout);
    let j = run(&["version", "--json"]).json();
    assert_eq!(j["version"], "0.1.0");
    assert_eq!(j["schema_version"], "devports/v1");
    assert!(run(&["man"]).stdout.contains(".TH devports"));
    for sh in ["bash", "zsh", "fish", "powershell", "elvish", "nushell"] {
        let c = run(&["completions", sh]);
        assert_eq!(c.code, 0, "{sh}: {}", c.stderr);
        assert!(c.stdout.contains("devports"), "{sh}");
    }
    assert_eq!(run(&["completions", "nope"]).code, 2);
}

#[test]
fn no_args_without_a_terminal_behaves_like_ls() {
    let o = run(&[]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        o.stdout.contains("3210"),
        "no arguments and no terminal behave like ls"
    );
}

#[test]
fn mcp_exits_cleanly_when_the_client_closes_stdin() {
    let m = run(&["mcp"]);
    assert_eq!(m.code, 0, "{}", m.stderr);
    assert_eq!(m.stdout, "", "stdout carries protocol messages only");
}

#[test]
fn mcp_speaks_json_rpc_on_stdout() {
    let env = Env::new();
    let mut c = env.command();
    c.arg("--scenario").arg(&env.scenario).arg("mcp").write_stdin(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-06-18\",\"capabilities\":{},\"clientInfo\":{\"name\":\"t\",\"version\":\"1\"}}}\n\
         {\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n\
         {\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"port_status\",\"arguments\":{\"port\":3210}}}\n",
    );
    let o = env.out(c);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let lines: Vec<Value> = o
        .stdout
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("not JSON ({e}): {l}")))
        .collect();
    assert_eq!(lines.len(), 2, "{}", o.stdout);
    assert_eq!(lines[0]["result"]["serverInfo"]["name"], "devports");
    assert_eq!(lines[1]["result"]["structuredContent"]["port"], 3210);
    assert_eq!(lines[1]["result"]["structuredContent"]["free"], false);
}

#[test]
fn mcp_with_an_unreadable_config_serves_read_only() {
    let env = Env::new();
    let cfg = env.tmp.path().join("broken.toml");
    std::fs::write(&cfg, "[mcp]\nread_only = tru\n").unwrap();
    let mut c = env.command();
    c.arg("--scenario").arg(&env.scenario).arg("--config").arg(&cfg).arg("mcp").write_stdin(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-06-18\",\"capabilities\":{},\"clientInfo\":{\"name\":\"t\",\"version\":\"1\"}}}\n\
         {\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n\
         {\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"find_free_port\",\"arguments\":{}}}\n\
         {\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"doctor\",\"arguments\":{}}}\n",
    );
    let o = env.out(c);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stderr.contains("serving read-only"), "{}", o.stderr);
    let mut lines: Vec<Value> = o
        .stdout
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 3, "{}", o.stdout);
    // Tool calls run concurrently, so replies can arrive in any order.
    lines.sort_by_key(|l| l["id"].as_u64());
    assert!(lines[1]["result"]["structuredContent"]["lease"].is_null());
    assert_eq!(
        lines[2]["result"]["structuredContent"]["policy"]["read_only"],
        true
    );
}

#[test]
fn mcp_config_prints_a_snippet_per_client() {
    for (client, needle) in [
        ("claude-code", "claude mcp add devports"),
        ("codex", "[mcp_servers.devports]"),
        ("cursor", "mcpServers"),
        ("gemini", "gemini mcp add"),
        ("vscode", "\"tools\": [\"*\"]"),
        ("generic", "Transport: stdio"),
    ] {
        let o = run(&["mcp", "config", client]);
        assert_eq!(o.code, 0, "{client}: {}", o.stderr);
        assert!(o.stdout.contains(needle), "{client}: {}", o.stdout);
    }
    assert_eq!(run(&["mcp", "config", "nope"]).code, 2);
    let t = run(&["mcp", "tools"]);
    assert_eq!(t.code, 0, "{}", t.stderr);
    assert_eq!(t.json().as_array().map(Vec::len), Some(6));
}

#[test]
fn log_is_empty_before_any_stop() {
    let o = run(&["log"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert_eq!(o.stdout, "");
}

// ---------------------------------------------------------------- errors

#[test]
fn json_errors_print_an_error_doc() {
    let o = run(&["free", "abc", "--json"]);
    assert_eq!(o.code, 2);
    let v = o.json();
    schema_check("ErrorDoc", &v);
    assert_eq!(v["error"]["code"], "usage");
    assert_eq!(v["error"]["exit_code"], 2);
    assert!(!v["error"]["message"].as_str().unwrap().is_empty());
}

#[test]
fn json_error_for_unknown_flag() {
    let o = run(&["ls", "--nonsense", "--json"]);
    assert_eq!(o.code, 2);
    assert_eq!(o.json()["error"]["code"], "usage");
}

#[test]
fn json_error_for_confirmation_required() {
    let o = run(&["kill", "--origin", "claude-code", "--json"]);
    assert_eq!(o.code, 2);
    schema_check("ErrorDoc", &o.json());
}

#[test]
fn human_errors_go_to_stderr() {
    let o = run(&["free", "abc"]);
    assert_eq!(o.code, 2);
    assert_eq!(o.stdout, "");
    assert!(!o.stderr.is_empty());
}

#[test]
fn help_and_version_flags() {
    let h = run(&["--help"]);
    assert_eq!(h.code, 0);
    assert!(h.stdout.contains("find-free"));
    assert!(!h.stdout.contains("__ctrl"));
    assert!(!h.stdout.contains("--scenario"));
    assert_eq!(run(&["--version"]).stdout, "devports 0.1.0\n");
}

// ---------------------------------------------------------------- real probe

#[test]
fn unreachable_engine_is_a_diagnostic_not_an_error() {
    let env = Env::new();
    let mut c = env.command();
    c.env("DOCKER_HOST", "tcp://10.255.255.1:2375")
        .args(["ls", "--json"]);
    let o = env.out(c);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let v = o.json();
    let codes: Vec<&str> = v["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["code"].as_str().unwrap())
        .collect();
    assert!(
        codes.contains(&"containers.unreachable"),
        "{codes:?}\n{}",
        o.stderr
    );
}

#[test]
fn real_probe_sees_a_listener_of_this_test() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port().to_string();
    let env = Env::new();
    let o = env.real(&["who", &port, "--no-containers", "--json"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert_eq!(o.json()["results"][0]["free"], false);
}

#[test]
fn sort_by_exposure_and_state_uses_rank_not_the_word() {
    let p = run(&["ls", "-a", "--fields", "exposure", "--sort", "exposure"]);
    assert_eq!(p.code, 0, "{}", p.stderr);
    let levels: Vec<&str> = p.stdout.lines().collect();
    // Alphabetically `lan` would come before `loopback`.
    let first_lan = levels.iter().position(|l| *l == "lan").unwrap();
    assert!(
        levels[..first_lan].iter().all(|l| *l == "loopback"),
        "{levels:?}"
    );
    assert!(
        levels[first_lan..].iter().all(|l| *l != "loopback"),
        "{levels:?}"
    );
    let p = run(&["ls", "-a", "--fields", "state", "--sort", "state"]);
    let states: Vec<&str> = p.stdout.lines().collect();
    let rank = |s: &str| {
        ["active", "idle", "stale", "unknown"]
            .iter()
            .position(|x| *x == s)
    };
    assert!(
        states.windows(2).all(|w| rank(w[0]) <= rank(w[1])),
        "{states:?}"
    );
}

#[test]
fn find_free_random_and_contiguous_is_a_usage_error() {
    let o = run(&["find-free", "--count", "2", "--contiguous", "--random"]);
    assert_eq!(o.code, 2, "{}", o.stderr);
    assert!(o.stderr.contains("--random"), "{}", o.stderr);
}

#[cfg(unix)]
#[test]
fn wait_exits_130_on_ctrl_c() {
    let env = Env::new();
    let mut c = std::process::Command::new(assert_cmd::cargo::cargo_bin("devports"));
    let t = env.tmp.path();
    // Port 1 never listens in the scenario.
    c.current_dir(root())
        .env_clear()
        .env("HOME", t)
        .env("XDG_STATE_HOME", t.join("state"))
        .env("XDG_CONFIG_HOME", t.join("config"))
        .arg("--scenario")
        .arg(&env.scenario)
        .args(["wait", "1", "--timeout", "30s"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    let mut child = c.spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(700));
    let killed = std::process::Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    let began = std::time::Instant::now();
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(130), "{status:?}");
    assert!(began.elapsed() < std::time::Duration::from_secs(5));
}

#[test]
fn colour_follows_the_shared_rules() {
    let env = Env::new();
    let ls = |vars: &[(&str, &str)]| {
        let mut c = env.command();
        c.env_remove("NO_COLOR");
        for (k, v) in vars {
            c.env(k, v);
        }
        c.arg("--scenario").arg(&env.scenario).arg("ls");
        env.out(c).stdout
    };
    // A pipe gets no colour, CLICOLOR_FORCE forces it, NO_COLOR (even empty) wins.
    assert!(!ls(&[]).contains('\x1b'));
    assert!(ls(&[("CLICOLOR_FORCE", "1")]).contains('\x1b'));
    assert!(!ls(&[("CLICOLOR_FORCE", "1"), ("NO_COLOR", "")]).contains('\x1b'));
    assert!(ls(&[("TERM", "dumb"), ("CLICOLOR_FORCE", "1")]).contains('\x1b'));
}

#[test]
fn state_dir_flag_moves_the_actions_log_and_leases() {
    // What an elevated run gets from the invoking user (spec 4.12).
    let env = Env::new();
    let other = env.tmp.path().join("invoker-state");
    let dir = other.to_str().unwrap();
    let o = env.run(&["--state-dir", dir, "free", "3210", "--yes"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(other.join("actions.log").exists());
    assert!(!env.tmp.path().join("state/devports/actions.log").exists());
    let log = env.run(&["--state-dir", dir, "log"]);
    assert!(log.stdout.contains("3210"), "{}", log.stdout);
    let o = env.run(&["--state-dir", dir, "find-free", "--reserve", "1m"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(other.join("leases.json").exists());
}
