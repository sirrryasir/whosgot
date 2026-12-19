mod common;
use std::path::Path;

use common::{process, raw, run, socket};
use whosgot_core::model::Snapshot;
use whosgot_core::probe::{Probe, Want};
use whosgot_core::rules::Rules;
use whosgot_core::schema::{self, DocOptions, SnapshotDoc, redact, sanitize};
use whosgot_core::testing::FakeProbe;

const SCENARIOS: [&str; 8] = [
    "wsl2-nat",
    "laptop",
    "empty",
    "restricted",
    "docker-userland-proxy-off",
    "prefork",
    "orphans",
    "noise",
];

fn snapshot(name: &str) -> Snapshot {
    let path = format!(
        "{}/../../fixtures/scenarios/{name}.toml",
        env!("CARGO_MANIFEST_DIR")
    );
    let raw = FakeProbe::from_scenario(path)
        .unwrap()
        .observe(&Want::all())
        .unwrap();
    run(&raw, &Rules::builtin())
}

fn doc(name: &str) -> SnapshotDoc {
    SnapshotDoc::from_snapshot(&snapshot(name), &DocOptions::default())
}

fn golden(name: &str) {
    let mut settings = insta::Settings::clone_current();
    settings.set_snapshot_path("../../../fixtures/golden");
    settings.set_prepend_module_to_snapshot(false);
    settings.bind(|| {
        insta::assert_json_snapshot!(name, doc(name), {".generated_at" => "[taken_at]", ".host.arch" => "[arch]"});
    });
}

#[test]
fn golden_laptop() {
    golden("laptop");
}

#[test]
fn golden_empty() {
    golden("empty");
}

#[test]
fn golden_restricted() {
    golden("restricted");
}

#[test]
fn golden_docker_userland_proxy_off() {
    golden("docker-userland-proxy-off");
}

#[test]
fn golden_prefork() {
    golden("prefork");
}

#[test]
fn golden_orphans() {
    golden("orphans");
}

#[test]
fn golden_wsl2_nat() {
    golden("wsl2-nat");
}

#[test]
fn golden_noise() {
    golden("noise");
}

fn validator() -> jsonschema::Validator {
    validator_for("SnapshotDoc")
}

fn validator_for(def: &str) -> jsonschema::Validator {
    let mut root = schema::schema_value();
    let defs = root["$defs"].take();
    let wrapper = serde_json::json!({ "$ref": format!("#/$defs/{def}"), "$defs": defs });
    jsonschema::validator_for(&wrapper).unwrap()
}

/// The JSON body of an insta `.snap` file: everything after the front matter.
fn snap_body(path: &Path) -> serde_json::Value {
    let text = std::fs::read_to_string(path).unwrap();
    let body = text.splitn(3, "---\n").nth(2).unwrap();
    serde_json::from_str(body).unwrap()
}

#[test]
fn every_golden_validates_against_schema() {
    let v = validator();
    for name in SCENARIOS {
        let file = format!(
            "{}/../../fixtures/golden/{name}.snap",
            env!("CARGO_MANIFEST_DIR")
        );
        let inst = snap_body(Path::new(&file));
        let errs: Vec<String> = v.iter_errors(&inst).map(|e| e.to_string()).collect();
        assert!(errs.is_empty(), "{name}: {errs:?}");
        let live = serde_json::to_value(doc(name)).unwrap();
        assert!(v.is_valid(&live), "{name} in memory");
    }
}

#[test]
fn schema_file_is_up_to_date() {
    let committed = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schema/whosgot.v1.schema.json"),
    )
    .unwrap();
    assert_eq!(
        committed,
        schema::schema_json(),
        "run `cargo xtask schema` and commit the result"
    );
}

#[test]
fn schema_documents_the_unknown_result_and_vanished_cause() {
    let j = schema::schema_json();
    assert!(j.contains("`unknown`"), "result values");
    assert!(j.contains("`vanished`"), "cause values");
}

fn v(args: &[&str]) -> Vec<String> {
    args.iter().map(|s| s.to_string()).collect()
}

#[test]
fn redacts_tokens_in_flags_and_urls() {
    let cases: [(&[&str], &[&str]); 14] = [
        (&["srv", "--token=abc123"], &["srv", "--token=***"]),
        (&["srv", "--api-key", "abc"], &["srv", "--api-key", "***"]),
        (&["srv", "--Password=x"], &["srv", "--Password=***"]),
        (
            &["srv", "--client-secret", "s"],
            &["srv", "--client-secret", "***"],
        ),
        (&["srv", "--passwd=p"], &["srv", "--passwd=***"]),
        (&["srv", "--apikey=k"], &["srv", "--apikey=***"]),
        (
            &["srv", "--auth-header", "Bearer x"],
            &["srv", "--auth-header", "***"],
        ),
        (&["srv", "--credentials=c"], &["srv", "--credentials=***"]),
        (
            &["env", "DB_PASSWORD=hunter2", "node"],
            &["env", "DB_PASSWORD=***", "node"],
        ),
        (
            &["srv", "--db=postgres://app:pw@localhost/db"],
            &["srv", "--db=postgres://app:***@localhost/db"],
        ),
        (
            &[
                "curl",
                "https://ghp_abcdefghijklmnopqrstuvwxyz0123456789@github.com/x",
            ],
            &["curl", "https://***@github.com/x"],
        ),
        (&["srv", "sk-abcdefghijklmnopqrstuvwx"], &["srv", "***"]),
        (
            &["srv", "--header=ghp_abcdefghijklmnopqrstuvwxyz0123456789"],
            &["srv", "--header=***"],
        ),
        (
            &[
                "srv",
                "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abc_DEF-123",
            ],
            &["srv", "***"],
        ),
    ];
    for (input, want) in cases {
        assert_eq!(redact::command_line(&v(input)), v(want), "{input:?}");
    }
    // Untouched arguments stay as they are.
    let plain = v(&["node", "server.js", "--port", "3000", "--host=localhost"]);
    assert_eq!(redact::command_line(&plain), plain);
    // A value-taking flag never swallows the next flag.
    assert_eq!(
        redact::command_line(&v(&["srv", "--token", "--port", "1"])),
        v(&["srv", "--token", "--port", "1"])
    );
}

#[test]
fn cmdline_redaction_sets_flag_and_can_be_disabled() {
    let mut s = snapshot("laptop");
    let p = s
        .processes
        .iter_mut()
        .find(|p| p.cmdline.is_some())
        .unwrap();
    p.cmdline = Some(v(&["node", "app.js", "--token=abc"]));
    let pid = p.key.pid;
    let find = |d: &SnapshotDoc| {
        d.listeners
            .iter()
            .find_map(|l| l.process.as_ref().filter(|p| p.pid == pid))
            .cloned()
            .unwrap()
    };
    let on = find(&SnapshotDoc::from_snapshot(&s, &DocOptions::default()));
    assert_eq!(on.cmdline.unwrap(), v(&["node", "app.js", "--token=***"]));
    assert!(on.cmdline_redacted);
    let off = find(&SnapshotDoc::from_snapshot(
        &s,
        &DocOptions {
            redact: false,
            ..DocOptions::default()
        },
    ));
    assert_eq!(off.cmdline.unwrap()[2], "--token=abc");
    assert!(!off.cmdline_redacted);
}

#[test]
fn sanitize_strips_control_chars() {
    assert_eq!(sanitize::text("\x1b[31mhi\nthere\x07"), "hi there");
    assert_eq!(
        sanitize::text("a\x1b]0;title\x07b\u{9b}31mc\u{85}d"),
        "abcd"
    );
    assert_eq!(sanitize::text(&"x".repeat(600)).chars().count(), 512);
}

#[test]
fn project_doc_carries_display_name_and_vcs() {
    let projects = common::projects();
    let mut raw = FakeProbe::from_scenario(common::scenario("laptop"))
        .unwrap()
        .observe(&Want::all())
        .unwrap();
    for p in &mut raw.processes {
        let rel = p
            .cwd
            .as_ref()
            .and_then(|c| c.strip_prefix("fixtures/projects").ok());
        if let Some(rel) = rel {
            p.cwd = Some(projects.path().join(rel));
        }
    }
    let snap = run(&raw, &Rules::builtin());
    let d = SnapshotDoc::from_snapshot(&snap, &DocOptions::default());
    let l = d.listeners.iter().find(|l| l.port == 3212).unwrap();
    let p = l.project.as_ref().expect("project detected");
    assert_eq!(p.display_name, format!("{}@fix-cart", p.name));
    assert_eq!(
        p.vcs.as_ref().unwrap().worktree.as_deref(),
        Some("fix-cart")
    );
    assert!(!p.path_lossy);
}

#[test]
fn title_and_headers_are_redacted() {
    let mut s = snapshot("laptop");
    let p = s
        .processes
        .iter_mut()
        .find(|p| p.cmdline.is_some())
        .unwrap();
    p.title = Some("srv --token=abc \x1b[31mAuthorization: Basic -dXNlcjpwYXNz --port 1".into());
    p.cmdline = Some(v(&[
        "curl",
        "-H",
        "Authorization: Bearer abc",
        "-H",
        "X-Api-Key: k1",
    ]));
    let pid = p.key.pid;
    let d = SnapshotDoc::from_snapshot(&s, &DocOptions::default());
    let p = d
        .listeners
        .iter()
        .find_map(|l| l.process.as_ref().filter(|p| p.pid == pid))
        .unwrap();
    assert_eq!(
        p.title.as_deref(),
        Some("srv --token=*** Authorization: *** *** --port 1")
    );
    assert_eq!(
        p.cmdline.as_ref().unwrap(),
        &v(&["curl", "-H", "Authorization: ***", "-H", "X-Api-Key: ***"])
    );
    assert!(p.cmdline_redacted);
    let off = SnapshotDoc::from_snapshot(
        &s,
        &DocOptions {
            redact: false,
            ..DocOptions::default()
        },
    );
    let t = off
        .listeners
        .iter()
        .find_map(|l| l.process.as_ref().filter(|p| p.pid == pid))
        .unwrap();
    assert!(t.title.as_deref().unwrap().contains("--token=abc"));
}

#[test]
fn redacts_header_shapes() {
    let cases: [(&[&str], &[&str]); 13] = [
        (
            &["curl", "Authorization:", "Bearer", "-AbC123xyzTOKEN"],
            &["curl", "Authorization:", "***", "***"],
        ),
        (
            &["curl", "Authorization:", "Basic", "-x9", "--port", "1"],
            &["curl", "Authorization:", "***", "***", "--port", "1"],
        ),
        (&["Authorization:", "-x9"], &["Authorization:", "***"]),
        (
            &["Author:", "bob", "tokenizer:", "x"],
            &["Author:", "bob", "tokenizer:", "x"],
        ),
        (&["-H", "Author: bob"], &["-H", "Author: bob"]),
        (
            &[
                "curl",
                "Authorization:",
                "Basic",
                "dXNlcjpwYXNz",
                "--port",
                "1",
            ],
            &["curl", "Authorization:", "***", "***", "--port", "1"],
        ),
        (&["Cookie:", "a=1;", "b=2"], &["Cookie:", "***", "***"]),
        (
            &["-H", "Proxy-Authorization:", "Basic", "x"],
            &["-H", "Proxy-Authorization:", "***", "***"],
        ),
        (
            &["--header=Authorization: Basic abc"],
            &["--header=Authorization: ***"],
        ),
        (
            &["curl", "Authorization:", "Bearer", "abc"],
            &["curl", "Authorization:", "***", "***"],
        ),
        (
            &["--data", "token Bearer abc rest"],
            &["--data", "token *** *** rest"],
        ),
        (&["-H", "x-auth-token: t"], &["-H", "x-auth-token: ***"]),
        (&["-H", "Accept: text/html"], &["-H", "Accept: text/html"]),
    ];
    for (input, want) in cases {
        assert_eq!(redact::command_line(&v(input)), v(want), "{input:?}");
    }
}

#[test]
fn sanitize_strips_bidi_zero_width_and_string_escapes() {
    assert_eq!(
        sanitize::text("a\u{ad}b\u{fe0f}c\u{e0041}d\u{e0101}e\u{fff9}f\u{fffb}g"),
        "abcdefg"
    );
    assert_eq!(
        sanitize::text("a\u{202e}b\u{200b}c\u{2066}d\u{feff}e"),
        "abcde"
    );
    assert_eq!(
        sanitize::text("a\x1bPq;payload\x1b\\b\x1b_apc\x1b\\c\x1b^pm\x1b\\d\x1bXsos\x1b\\e"),
        "abcde"
    );
    assert_eq!(sanitize::text("a\u{90}dcs\u{9c}b"), "ab");
    assert_eq!(
        sanitize::text("a\u{2028}b\u{2029}c\u{2060}d\u{2064}e\u{61c}f\u{180e}g"),
        "a b cdefg"
    );
}

#[test]
fn schema_field_is_a_const() {
    let v = validator();
    let mut doc = serde_json::to_value(doc("empty")).unwrap();
    assert!(v.is_valid(&doc));
    doc["schema"] = "whosgot/v2".into();
    assert!(!v.is_valid(&doc));
}

#[test]
fn watch_events_and_compact_record_validate() {
    use whosgot_core::schema::{CompactListener, ListenerDoc, WatchBody, WatchEvent};
    let snap = snapshot("laptop");
    let opts = DocOptions::default();
    let l: ListenerDoc = ListenerDoc::from_listener(&snap, &snap.listeners[0], &opts);
    let ev = WatchEvent::new(WatchBody::State {
        at: "2026-12-08T14:31:02Z".into(),
        id: l.id.clone(),
        port: l.port,
        from: "idle".into(),
        to: "stale".into(),
        listener: Box::new(l.clone()),
    });
    let j = serde_json::to_value(&ev).unwrap();
    assert_eq!(j["schema"], "whosgot/v1");
    assert_eq!(j["event"], "state");
    assert_eq!(j["from"], "idle");
    assert!(validator_for("WatchEvent").is_valid(&j), "{j}");
    let removed = WatchEvent::new(WatchBody::Removed {
        at: "2026-12-08T14:40:17Z".into(),
        id: l.id.clone(),
        port: l.port,
        uptime_secs: None,
    });
    let j = serde_json::to_value(&removed).unwrap();
    assert_eq!(j["event"], "removed");
    assert!(validator_for("WatchEvent").is_valid(&j), "{j}");
    let back: WatchEvent = serde_json::from_value(j).unwrap();
    assert_eq!(back, removed);

    let c = CompactListener::new(&l, true);
    let j = serde_json::to_value(&c).unwrap();
    assert_eq!(j["port"], l.port);
    assert_eq!(j["started_by_caller"], true);
    assert!(validator_for("CompactListener").is_valid(&j), "{j}");
}

#[test]
fn redaction_table() {
    let cases: &[(&[&str], &[&str])] = &[
        // Sensitive flags, value masked even when it starts with `-`.
        (&["--token", "-AbC123"], &["--token", "***"]),
        (&["--password", "-hunter2"], &["--password", "***"]),
        (&["--token=-x"], &["--token=***"]),
        (&["--access-key", "k"], &["--access-key", "***"]),
        (&["--apiKey", "k"], &["--apiKey", "***"]),
        (&["--session", "s"], &["--session", "***"]),
        (&["--pass", "p"], &["--pass", "***"]),
        (&["-Ddb.password=x"], &["-Ddb.password=***"]),
        // A following flag is not a value.
        (&["--token", "--port", "1"], &["--token", "--port", "1"]),
        (
            &["node", "--token", "-p", "1"],
            &["node", "--token", "-p", "1"],
        ),
        // Word parts, not substrings.
        (&["--author", "jane"], &["--author", "jane"]),
        (&["--tokenizer", "bpe"], &["--tokenizer", "bpe"]),
        (&["--keyboard", "us"], &["--keyboard", "us"]),
        // KEY=value.
        (
            &["API_KEY=abc", "AUTHOR=jane"],
            &["API_KEY=***", "AUTHOR=jane"],
        ),
        // URLs.
        (&["https://u:p@h/x"], &["https://u:***@h/x"]),
        (&["http://h/?a=1&token=t"], &["http://h/?a=1&token=***"]),
        // Token shapes anywhere.
        (&["ghp_abcdefghijklmnopqrstuvwxyz"], &["***"]),
        (&["xoxb-1234567890ab"], &["***"]),
        (&["AKIAABCDEFGHIJKLMNOP"], &["***"]),
        // Single-argument headers.
        (
            &["-H", "X-Client-Secret: hunter2"],
            &["-H", "X-Client-Secret: ***"],
        ),
        (&["X-Password: hunter2"], &["X-Password: ***"]),
        (&["X-Auth: x"], &["X-Auth: ***"]),
        (&["Authentication: x"], &["Authentication: ***"]),
        (&["Token: x"], &["Token: ***"]),
        (&["--header", "Cookie: a=1"], &["--header", "Cookie: ***"]),
        (&["tokenizer: x"], &["tokenizer: x"]),
        // Split headers: mask the whole value up to the next flag.
        (
            &["curl", "Authorization:", "Basic", "dXNlcjpwYXNz"],
            &["curl", "Authorization:", "***", "***"],
        ),
        (
            &["curl", "Authorization:", "Bearer", "-AbC123xyzTOKEN"],
            &["curl", "Authorization:", "***", "***"],
        ),
        (
            &["X-Auth-Token:", "a", "-bc", "c"],
            &["X-Auth-Token:", "***", "***", "***"],
        ),
        (
            &["Authorization:", "--verbose", "http://x"],
            &["Authorization:", "--verbose", "http://x"],
        ),
        (&["X-Password:", "hunter2"], &["X-Password:", "***"]),
        (
            &["Token:", "x", "-H", "Accept:", "y"],
            &["Token:", "***", "-H", "Accept:", "y"],
        ),
        // A bare scheme word masks itself and its token; a flag after it is still a flag.
        (&["Basic", "-dXNlcjpwYXNz"], &["***", "***"]),
        (
            &["Bearer", "--password", "hunter2"],
            &["***", "--password", "***"],
        ),
        // curl user:password.
        (&["curl", "-u", "bob:pw"], &["curl", "-u", "bob:***"]),
        (
            &["curl", "--user", "bob:pw"],
            &["curl", "--user", "bob:***"],
        ),
        (&["--user=bob:pw"], &["--user=bob:***"]),
        (&["--user", "root"], &["--user", "root"]),
        (&["curl", "-ubob:pw"], &["curl", "-ubob:***"]),
        (&["mysql", "-uroot"], &["mysql", "-uroot"]),
        // One-word compounds and camelCase.
        (&["PGPASSWORD=hunter2"], &["PGPASSWORD=***"]),
        (
            &["MYSQL_PWD=x", "PWD=/home/x"],
            &["MYSQL_PWD=***", "PWD=/home/x"],
        ),
        (&["--refreshToken", "abc"], &["--refreshToken", "***"]),
        (&["--secretAccessKey", "abc"], &["--secretAccessKey", "***"]),
        (
            &["GITHUBTOKEN=t", "--dbpasswd=p"],
            &["GITHUBTOKEN=***", "--dbpasswd=***"],
        ),
        (
            &["--authorName", "jane", "--tokenizerPath", "p"],
            &["--authorName", "jane", "--tokenizerPath", "p"],
        ),
        // Non-secret text stays as it is.
        (
            &["build", "Author:", "Jane", "--watch"],
            &["build", "Author:", "Jane", "--watch"],
        ),
    ];
    for (input, want) in cases {
        assert_eq!(redact::command_line(&v(input)), v(want), "{input:?}");
    }
    let texts = [
        ("X-Password: hunter2 --port 1", "X-Password: *** --port 1"),
        ("srv  --keyboard us", "srv  --keyboard us"),
        ("run Bearer --password hunter2", "run *** --password ***"),
        (
            "Authorization: Bearer -AbC123 x",
            "Authorization: *** *** ***",
        ),
    ];
    for (input, want) in texts {
        assert_eq!(redact::text(input), want, "{input:?}");
    }
}
#[test]
fn engine_only_rows_are_not_counted_restricted() {
    use whosgot_core::model::ListenerSource;
    let s = snapshot("docker-userland-proxy-off");
    let engine_only = s
        .listeners
        .iter()
        .filter(|l| l.source == ListenerSource::Engine && !l.restricted.is_restricted)
        .count();
    assert!(engine_only > 0, "the scenario has engine-only rows");
    let refused = s
        .listeners
        .iter()
        .filter(|l| {
            l.source != ListenerSource::Engine
                && (l.restricted.is_restricted || l.process.is_none())
        })
        .count() as u32;
    let d = SnapshotDoc::from_snapshot(&s, &DocOptions::default());
    assert_eq!(d.summary.restricted, refused);
}

#[test]
fn host_arch_comes_from_the_probe_when_known() {
    let mut s = snapshot("empty");
    s.host.arch = Some("aarch64".into());
    let d = SnapshotDoc::from_snapshot(&s, &DocOptions::default());
    assert_eq!(d.host.arch.as_deref(), Some("aarch64"));
    s.host.arch = None;
    let d = SnapshotDoc::from_snapshot(&s, &DocOptions::default());
    assert_eq!(d.host.arch.as_deref(), Some(std::env::consts::ARCH));
}
#[test]
fn redacts_p_passwords_but_not_ports_or_paths() {
    let cases: [(&[&str], &[&str]); 17] = [
        // A bare number is a port only for a tool that takes one.
        (&["rails", "s", "-p", "3000"], &["rails", "s", "-p", "3000"]),
        (
            &["/usr/bin/uvicorn", "app:app", "-p", "8000"],
            &["/usr/bin/uvicorn", "app:app", "-p", "8000"],
        ),
        (
            &["bundle", "exec", "puma", "-p", "9292"],
            &["bundle", "exec", "puma", "-p", "9292"],
        ),
        (
            &["sshpass", "-p", "482913", "ssh", "host"],
            &["sshpass", "-p", "***", "ssh", "host"],
        ),
        (&["ssh", "-p", "22", "host"], &["ssh", "-p", "22", "host"]),
        (
            &["python3.12", "-m", "http.server", "-p", "8000"],
            &["python3.12", "-m", "http.server", "-p", "8000"],
        ),
        (
            &["sshpass", "-p", "hunter2", "ssh"],
            &["sshpass", "-p", "***", "ssh"],
        ),
        (
            &["docker", "run", "-p", "8080:80"],
            &["docker", "run", "-p", "8080:80"],
        ),
        (
            &["docker", "run", "-p", "127.0.0.1:5432:5432/tcp"],
            &["docker", "run", "-p", "127.0.0.1:5432:5432/tcp"],
        ),
        (
            &["ssh", "-p", "2222", "host"],
            &["ssh", "-p", "2222", "host"],
        ),
        (&["mkdir", "-p", "./a/b"], &["mkdir", "-p", "./a/b"]),
        (
            &["mysql", "-uroot", "-phunter2", "db"],
            &["mysql", "-uroot", "-p***", "db"],
        ),
        (
            &["/usr/bin/mariadb-dump", "-ps3cr3t"],
            &["/usr/bin/mariadb-dump", "-p***"],
        ),
        // Not a mysql client: an attached `-pNAME` is left alone.
        (&["node", "-pconsole.log(1)"], &["node", "-pconsole.log(1)"]),
        (
            &["curl", "-u", "bob:pw@proxy.local", "x"],
            &["curl", "-u", "bob:***@proxy.local", "x"],
        ),
        (
            &["tool", "-u", "db.local:5432"],
            &["tool", "-u", "db.local:5432"],
        ),
        (&["curl", "-u", "bob:pw"], &["curl", "-u", "bob:***"]),
    ];
    for (input, want) in cases {
        assert_eq!(redact::command_line(&v(input)), v(want), "{input:?}");
    }
}

#[test]
fn negated_flag_names_are_not_secret() {
    for flag in ["--detoken", "--nopassword", "--unsecret", "--antipassword"] {
        let a = v(&["srv", flag, "value"]);
        let red = redact::command_line(&a);
        assert_eq!(red[2], "value", "{flag}");
    }
    // A real compound still is.
    assert_eq!(
        redact::command_line(&v(&["srv", "--githubtoken", "x"]))[2],
        "***"
    );
}

#[test]
fn redacts_secret_keys_inside_json_arguments() {
    let red = redact::command_line(&v(&[
        "srv",
        r#"{"user":"bob","password":"pw","nested":{"apiKey":"k"},"list":[{"token":1}]}"#,
    ]));
    let doc: serde_json::Value = serde_json::from_str(&red[1]).unwrap();
    assert_eq!(doc["user"], "bob");
    assert_eq!(doc["password"], "***");
    assert_eq!(doc["nested"]["apiKey"], "***");
    assert_eq!(doc["list"][0]["token"], "***");
    // Flag values too, and JSON with nothing secret is left byte for byte.
    let red = redact::command_line(&v(&["srv", r#"--config={"secret": "s"}"#]));
    assert_eq!(red[1], r#"--config={"secret":"***"}"#);
    let clean = v(&["srv", r#"{"port": 3000}"#]);
    assert_eq!(redact::command_line(&clean), clean);
}

#[test]
fn a_node_process_is_labelled_by_its_script() {
    let label = |name: &str, argv: Option<&[&str]>| {
        let mut p = process(10, 1, name);
        p.cmdline = argv.map(|a| a.iter().map(|s| s.to_string()).collect());
        let snap = run(
            &raw(vec![socket("127.0.0.1:3000", &[10], 1000)], vec![p]),
            &Rules::builtin(),
        );
        let doc = SnapshotDoc::from_snapshot(&snap, &DocOptions::default());
        let p = doc.listeners[0].process.clone().unwrap();
        assert_eq!(p.name, name, "the fact in the JSON stays");
        p.label()
    };
    let node = "node-MainThread";
    assert_eq!(label(node, Some(&["node", "server.js"])), "node server.js");
    assert_eq!(
        label(
            "node",
            Some(&["/usr/bin/node", "--inspect", "-r", "x", "/srv/app/main.mjs"])
        ),
        "node main.mjs"
    );
    assert_eq!(
        label("node.exe", Some(&["node", "C:\\app\\srv.js"])),
        "node srv.js"
    );
    assert_eq!(label(node, Some(&["node", "-e", "listen(1)"])), "node");
    assert_eq!(label(node, Some(&["node"])), "node");
    assert_eq!(label(node, None), "node");
    for (args, want) in [
        ("--env-file .env server.js", "node server.js"),
        ("--env-file=.env server.js", "node server.js"),
        (
            "--env-file-if-exists .env.local --watch server.js",
            "node server.js",
        ),
        ("--watch-path ./src server.js", "node server.js"),
        ("--inspect-port 9230 server.js", "node server.js"),
        (
            "--inspect --no-warnings -- server.js --port 1",
            "node server.js",
        ),
        ("--enable-source-maps dist/main.js", "node main.js"),
        ("src/", "node src"),
        // An option not known here may take the next word as its value.
        ("--some-new-option ./value server.js", "node"),
        ("--some-new-option --watch server.js", "node server.js"),
        ("--run dev", "node"),
        ("-", "node"),
        ("--env-file .env", "node"),
        ("/", "node"),
    ] {
        let argv: Vec<&str> = std::iter::once("node").chain(args.split(' ')).collect();
        assert_eq!(label("node", Some(&argv)), want, "{args}");
    }
    assert_eq!(label("python3", Some(&["python3", "x.py"])), "python3");
}
