mod common;
use common::*;
use whosgot_core::model::{Category, ContainerId, Protocol};
use whosgot_core::rules::{Rules, ToolMatcher};

fn ide_rules() -> Rules {
    Rules {
        tool_internal: vec![ToolMatcher {
            names: vec!["code".into()],
            env_markers: vec![],
        }],
        ..Rules::default()
    }
}

#[test]
fn category_docker_published_is_container() {
    let mut r = raw(vec![socket("0.0.0.0:3000", &[], 0)], vec![]);
    let l = run(&r, &Rules::builtin()).listeners.remove(0);
    assert_eq!(l.category, Category::System, "root owner, no container");
    // The same socket published by a container, through the whole pipeline.
    r.containers = Some(vec![container(
        "4f2a9c1e0b7d4f2a9c1e0b7d",
        "shop-web-1",
        "shop-web:dev",
        "0.0.0.0",
        3000,
    )]);
    let l = run(&r, &Rules::builtin()).listeners.remove(0);
    assert_eq!(
        l.container,
        Some(ContainerId("4f2a9c1e0b7d4f2a9c1e0b7d".into()))
    );
    assert_eq!(l.category, Category::Container);
    assert!(!l.hidden_by_default);
}

#[test]
fn category_ephemeral_under_ide_is_tool_internal_hidden() {
    let mut java = process(30, 20, "java");
    java.cwd = None;
    let r = raw(
        vec![
            socket("127.0.0.1:41877", &[30], 1000),
            socket("127.0.0.1:3100", &[30], 1000),
        ],
        vec![process(20, 1, "code"), java],
    );
    let s = run(&r, &ide_rules());
    let eph = s.listeners.iter().find(|l| l.port == 41877).unwrap();
    assert_eq!(
        (eph.category, eph.hidden_by_default),
        (Category::ToolInternal, true)
    );
    // Fixed port, no project, started by the tool: shown (spec 3.12, typically ephemeral).
    let fixed = s.listeners.iter().find(|l| l.port == 3100).unwrap();
    assert_eq!(
        (fixed.category, fixed.hidden_by_default),
        (Category::Unknown, false)
    );
}

#[test]
fn tool_own_fixed_port_is_tool_internal() {
    let r = raw(
        vec![socket("127.0.0.1:3100", &[20], 1000)],
        vec![process(20, 1, "code")],
    );
    let l = &run(&r, &ide_rules()).listeners[0];
    assert_eq!(
        (l.category, l.hidden_by_default),
        (Category::ToolInternal, true)
    );
}

#[test]
fn tool_name_match_is_case_insensitive_on_the_base_name() {
    let r = raw(
        vec![socket("127.0.0.1:41877", &[30], 1000)],
        vec![
            process(20, 1, "/usr/share/code/Code.exe"),
            process(30, 20, "x"),
        ],
    );
    assert_eq!(
        run(&r, &ide_rules()).listeners[0].category,
        Category::ToolInternal
    );
}

fn node_under_code(cwd: std::path::PathBuf, port: &str) -> whosgot_core::model::Snapshot {
    let mut node = process(30, 20, "node");
    node.cwd = Some(cwd);
    run(
        &raw(
            vec![socket(port, &[30], 1000)],
            vec![process(20, 1, "code"), node],
        ),
        &ide_rules(),
    )
}

#[test]
fn project_on_fixed_port_under_ide_is_dev_server() {
    let t = projects();
    let s = node_under_code(t.path().join("shop/web"), "127.0.0.1:3100");
    let l = &s.listeners[0];
    assert_eq!(
        (l.category, l.hidden_by_default),
        (Category::DevServer, false)
    );
}

#[test]
fn project_on_ephemeral_port_under_ide_is_dev_server() {
    let t = projects();
    let s = node_under_code(t.path().join("shop/web"), "127.0.0.1:40000");
    let l = &s.listeners[0];
    assert_eq!(
        (l.category, l.hidden_by_default),
        (Category::DevServer, false)
    );
}

#[test]
fn an_agents_server_in_a_project_is_shown_and_the_agent_itself_is_not() {
    // As on a real machine: the server inherits the agent's environment markers.
    let t = projects();
    let web = t.path().join("shop/web");
    let mut claude = process(20, 1, "claude");
    claude.cwd = Some(web.clone());
    let mut server = with_cmd(30, 20, "node-MainThread", &["node", "server.js"]);
    server.cwd = Some(web.clone());
    server.env_markers = vec![("CLAUDECODE".into(), None)];
    // An agent started by the agent, seen only as `node cli.js`.
    let mut nested = with_cmd(
        40,
        20,
        "node",
        &["node", "/lib/node_modules/@anthropic-ai/claude-code/cli.js"],
    );
    nested.cwd = Some(web);
    nested.env_markers = vec![("CLAUDECODE".into(), None)];
    let s = run(
        &raw(
            vec![
                socket("127.0.0.1:43117", &[30], 1000),
                socket("127.0.0.1:43200", &[20], 1000),
                socket("127.0.0.1:43300", &[40], 1000),
            ],
            vec![claude, server, nested],
        ),
        &Rules::builtin(),
    );
    let got: Vec<_> = s
        .listeners
        .iter()
        .map(|l| (l.port, l.project.is_some(), l.category, l.hidden_by_default))
        .collect();
    let want = [
        (43117, true, Category::DevServer, false),
        (43200, true, Category::ToolInternal, true),
        (43300, true, Category::ToolInternal, true),
    ];
    assert_eq!(got, want);
}

#[test]
fn a_java_server_in_a_project_is_shown_on_a_fixed_port() {
    // `java` is a tool name (Gradle and language server daemons, on ephemeral ports).
    let t = projects();
    let mut java = with_cmd(30, 1, "java", &["java", "-jar", "app.jar"]);
    java.cwd = Some(t.path().join("shop/web"));
    let r = raw(
        vec![
            socket("127.0.0.1:8085", &[30], 1000),
            socket("127.0.0.1:43000", &[30], 1000),
        ],
        vec![java],
    );
    let s = run(&r, &Rules::builtin());
    let hidden: Vec<_> = s
        .listeners
        .iter()
        .map(|l| (l.port, l.hidden_by_default))
        .collect();
    assert_eq!(hidden, [(8085, false), (43000, true)]);
}

#[test]
fn tool_name_match_is_exact() {
    let r = raw(
        vec![socket("127.0.0.1:41877", &[30], 1000)],
        vec![process(20, 1, "codesign"), process(30, 20, "x")],
    );
    assert_eq!(
        run(&r, &ide_rules()).listeners[0].category,
        Category::Unknown
    );
}

#[test]
fn ephemeral_range_depends_on_os() {
    let mut r = raw(
        vec![socket("127.0.0.1:40000", &[30], 1000)],
        vec![process(20, 1, "code"), process(30, 20, "node")],
    );
    assert_eq!(
        run(&r, &ide_rules()).listeners[0].category,
        Category::ToolInternal
    );
    r.host = host("macos");
    assert_eq!(
        run(&r, &ide_rules()).listeners[0].category,
        Category::Unknown
    );
}

#[test]
fn category_port_631_root_is_system_hidden() {
    let mut cups = process(40, 1, "cupsd");
    cups.user = Some("root".into());
    cups.uid = Some(0);
    let r = raw(vec![socket("127.0.0.1:631", &[40], 0)], vec![cups]);
    let l = &run(&r, &Rules::builtin()).listeners[0];
    assert_eq!((l.category, l.hidden_by_default), (Category::System, true));
}

#[test]
fn project_makes_a_dev_server_and_udp_unknown_is_hidden() {
    let t = projects();
    let mut node = process(10, 1, "node");
    node.cwd = Some(t.path().join("shop/web"));
    let mut udp = socket("0.0.0.0:9999", &[10], 1000);
    udp.protocol = Protocol::Udp;
    let r = raw(vec![socket("127.0.0.1:3210", &[10], 1000), udp], vec![node]);
    let s = run(&r, &Rules::builtin());
    let tcp = s.listeners.iter().find(|l| l.port == 3210).unwrap();
    assert_eq!(tcp.category, Category::DevServer);
    assert_eq!(
        tcp.project.as_ref().map(|p| p.0.as_str()),
        Some(t.path().join("shop").to_str().unwrap())
    );
    assert_eq!(s.projects.len(), 1);
}

fn category_of(name: &str, exe: Option<&str>, rule: &str) -> Category {
    let mut parent = process(20, 1, name);
    parent.exe = exe.map(Into::into);
    let r = raw(
        vec![socket("127.0.0.1:41877", &[30], 1000)],
        vec![parent, process(30, 20, "x")],
    );
    let rules = Rules {
        tool_internal: vec![ToolMatcher {
            names: vec![rule.into()],
            env_markers: vec![],
        }],
        ..Rules::default()
    };
    run(&r, &rules).listeners[0].category
}

#[test]
fn tool_name_matching_handles_platform_forms() {
    let t = Category::ToolInternal;
    assert_eq!(category_of("Code.exe", None, "code"), t);
    assert_eq!(
        category_of("Code Helper (Renderer)", None, "code helper"),
        t
    );
    assert_eq!(category_of("code", None, "Code"), t);
    assert_eq!(
        category_of("unrelated", Some("/usr/share/code/code"), "code"),
        t
    );
    assert_eq!(category_of("codesign", None, "code"), Category::Unknown);
    assert_eq!(
        category_of("unrelated", Some("/usr/bin/codesign"), "code"),
        Category::Unknown
    );
}

fn with_cmd(pid: u32, ppid: u32, name: &str, argv: &[&str]) -> whosgot_core::raw::RawProcess {
    let mut p = process(pid, ppid, name);
    p.cmdline = Some(argv.iter().map(|s| s.to_string()).collect());
    p
}

#[test]
fn framework_match_keeps_a_process_under_an_ide_out_of_tool_internal() {
    let r = raw(
        vec![socket("127.0.0.1:41000", &[30], 1000)],
        vec![
            process(20, 1, "code"),
            with_cmd(30, 20, "node", &["node", "/p/node_modules/.bin/vite"]),
        ],
    );
    let l = &run(&r, &Rules::builtin()).listeners[0];
    assert_eq!(l.framework.as_ref().map(|f| f.id.as_str()), Some("vite"));
    assert_eq!(l.category, Category::DevServer);
    assert_eq!(l.url.as_deref(), Some("http://localhost:41000"));
}

#[test]
fn tool_walk_stops_at_an_interactive_shell() {
    let helper = with_cmd(40, 30, "x", &["x"]);
    let under = |shell_argv: &[&str]| {
        let r = raw(
            vec![socket("127.0.0.1:41000", &[40], 1000)],
            vec![
                process(20, 1, "code"),
                with_cmd(30, 20, "zsh", shell_argv),
                helper.clone(),
            ],
        );
        run(&r, &Rules::builtin()).listeners[0].category
    };
    assert_eq!(
        under(&["zsh"]),
        Category::Unknown,
        "terminal inside the IDE"
    );
    assert_eq!(
        under(&["zsh", "-c", "x"]),
        Category::ToolInternal,
        "command wrapper"
    );
}

#[test]
fn tunnel_rule_sets_category_and_origin_is_wired() {
    let r = raw(
        vec![socket("127.0.0.1:5433", &[30], 1000)],
        vec![
            process(10, 1, "claude"),
            with_cmd(30, 10, "ssh", &["ssh", "-N", "-L", "5433:db:5432", "host"]),
        ],
    );
    let l = &run(&r, &Rules::builtin()).listeners[0];
    assert_eq!((l.category, l.hidden_by_default), (Category::Tunnel, false));
    assert_eq!(l.origin.id.as_deref(), Some("claude-code"));
}
fn ssh(port: &str, argv: &[&str]) -> whosgot_core::model::Listener {
    let p = sproc(10, 1, "ssh", argv, None);
    run(
        &raw(vec![socket(port, &[10], 1000)], vec![p]),
        &Rules::builtin(),
    )
    .listeners
    .remove(0)
}

#[test]
fn ssh_tunnel_needs_the_forward_local_port() {
    let l = ssh(
        "127.0.0.1:8080",
        &["ssh", "-N", "-L", "8080:db:5432", "jump"],
    );
    let fw = l.framework.as_ref().map(|f| f.id.as_str());
    assert_eq!((fw, l.category), (Some("ssh-tunnel"), Category::Tunnel));
    assert!(
        l.framework
            .unwrap()
            .evidence
            .contains(&"forward: 8080:db:5432".to_string())
    );
    // Glued, with a bind address, and dynamic.
    for (port, argv) in [
        ("127.0.0.1:9000", &["ssh", "-L127.0.0.1:9000:h:80", "x"][..]),
        ("127.0.0.1:1080", &["ssh", "-D", "localhost:1080", "x"][..]),
        ("[::1]:9002", &["ssh", "-L", "[::1]:9002:h:80", "x"][..]),
    ] {
        let l = ssh(port, argv);
        assert_eq!(
            l.framework.map(|f| f.id),
            Some("ssh-tunnel".to_string()),
            "{argv:?}"
        );
    }
    // A forward for another port: this socket is something else (a control socket port).
    let l = ssh("127.0.0.1:7000", &["ssh", "-L", "8080:db:5432", "jump"]);
    assert!(l.framework.is_none());
    assert_ne!(l.category, Category::Tunnel);
}

#[test]
fn engine_proxy_row_takes_its_framework_from_the_image() {
    let mut proxy = process(900, 1, "docker-proxy");
    proxy.uid = Some(0);
    let mut r = raw(vec![socket("0.0.0.0:5432", &[900], 0)], vec![proxy]);
    r.containers = Some(vec![container(
        "4f2a9c1e0b7d4f2a9c1e0b7d",
        "db",
        "postgres:16.4",
        "0.0.0.0",
        5432,
    )]);
    let l = &run(&r, &Rules::builtin()).listeners[0];
    let fw = l.framework.as_ref().unwrap();
    assert_eq!(
        (fw.id.as_str(), fw.version.as_deref()),
        ("postgres", Some("16.4"))
    );
}

#[test]
fn stop_in_bulk_leaves_out_only_what_a_tool_started_in_a_project() {
    let t = projects();
    let web = t.path().join("shop/web");
    let mut claude = process(20, 1, "claude");
    claude.cwd = Some(web.clone());
    let helper = ["node", "node_modules/.bin/eslint-server.js"];
    let mut eslint = with_cmd(30, 20, "node", &helper);
    let mut mine = with_cmd(31, 1, "node", &["node", "server.js"]);
    let mut vite = with_cmd(32, 20, "node", &["node", "node_modules/.bin/vite"]);
    for p in [&mut eslint, &mut mine, &mut vite] {
        p.cwd = Some(web.clone());
    }
    let s = run(
        &raw(
            vec![
                socket("127.0.0.1:3555", &[30], 1000),
                socket("127.0.0.1:43117", &[30], 1000),
                socket("127.0.0.1:43118", &[31], 1000),
                socket("127.0.0.1:43119", &[32], 1000),
                socket("127.0.0.1:43200", &[20], 1000),
            ],
            vec![claude, eslint, mine, vite],
        ),
        &Rules::builtin(),
    );
    let got: Vec<_> = s
        .listeners
        .iter()
        .map(|l| (l.port, l.hidden_by_default, l.skip_in_bulk))
        .collect();
    let want = [
        (3555, false, false),
        (43117, false, true),
        (43118, false, false),
        (43119, false, false),
        (43200, true, false),
    ];
    assert_eq!(got, want);
}
