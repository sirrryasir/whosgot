mod common;
use std::time::{Duration, UNIX_EPOCH};

use common::*;
use tempfile::TempDir;
use whosgot_core::config::{Config, McpScope};
use whosgot_core::engine::{Caller, CallerKind, Depth};
use whosgot_core::model::Snapshot;
use whosgot_core::raw::RawSnapshot;
use whosgot_core::rules::Rules;
use whosgot_core::stop::{RefusalCode, StopOptions, StopPlan, UnitKind};
use whosgot_core::testing::FakeClock;

fn caller(kind: CallerKind, force: bool, elevated: bool) -> Caller {
    Caller {
        kind,
        elevated,
        force,
    }
}

fn mcp(scope: McpScope, session: Option<u32>) -> CallerKind {
    CallerKind::Mcp {
        session: session.map(key),
        scope,
        project: None,
        server: None,
    }
}

/// The 9.6 table, column by column. TUI has no `--force`; restarted elevated (4.5 `e`,
/// 4.12) it may stop other users' processes.
fn expected(code: RefusalCode, kind: &CallerKind, force: bool, elevated: bool) -> bool {
    let cli = matches!(kind, CallerKind::Cli);
    let tui = matches!(kind, CallerKind::Tui);
    match code {
        RefusalCode::RulesUnavailable
        | RefusalCode::UnknownOwner
        | RefusalCode::SelfProcess
        | RefusalCode::Init
        | RefusalCode::Boundary
        | RefusalCode::OutOfScope
        | RefusalCode::TooMany => false,
        RefusalCode::Critical
        | RefusalCode::Protected
        | RefusalCode::ServiceManaged
        | RefusalCode::SystemPort => cli && force,
        RefusalCode::OtherUser => elevated && ((cli && force) || tui),
        RefusalCode::NeedsElevation => (cli || tui) && elevated,
    }
}

#[test]
fn refusal_table_matches_spec() {
    let names: Vec<&str> = RefusalCode::ALL.iter().map(|c| c.as_str()).collect();
    for spec in [
        "self",
        "init",
        "critical",
        "protected",
        "service-managed",
        "system-port",
        "other-user",
        "needs-elevation",
        "out-of-scope",
        "unknown-owner",
        "too-many",
    ] {
        assert!(names.contains(&spec), "missing code {spec}");
    }
    let kinds = [
        CallerKind::Tui,
        CallerKind::Cli,
        mcp(McpScope::User, Some(1)),
    ];
    for code in RefusalCode::ALL {
        for kind in &kinds {
            for force in [false, true] {
                for elevated in [false, true] {
                    let c = caller(kind.clone(), force, elevated);
                    assert_eq!(
                        code.overridable_by(&c, force),
                        expected(code, kind, force, elevated),
                        "{code} {kind:?} force={force} elevated={elevated}"
                    );
                }
            }
        }
    }
}

fn clock() -> FakeClock {
    FakeClock::new(UNIX_EPOCH + Duration::from_secs(1000))
}

fn plan_with(r: RawSnapshot, cfg: Config, ports: &[u16], c: &Caller) -> (Snapshot, StopPlan) {
    let dir = TempDir::new().unwrap();
    let mut e = stop_engine_cfg(vec![r.clone()], &clock(), dir.path(), actuator_for(&r), cfg);
    let (snap, _) = e.refresh(Depth::Fast).unwrap();
    let targets: Vec<_> = ports.iter().map(|p| lid(&snap, *p)).collect();
    let plan = e.plan_stop(&snap, &targets, &StopOptions::default(), c);
    ((*snap).clone(), plan)
}

fn code(plan: &StopPlan) -> Option<RefusalCode> {
    plan.units[0].refusal.as_ref().map(|r| r.code)
}

fn one(holder: whosgot_core::raw::RawProcess, port: u16, uid: u32) -> RawSnapshot {
    raw(
        vec![socket(&format!("127.0.0.1:{port}"), &[holder.pid], uid)],
        vec![login_shell(100, 1), holder],
    )
}

#[test]
fn critical_holder_needs_cli_force() {
    let r = one(sproc(200, 100, "Xorg", &["Xorg", ":1"], None), 2222, 1000);
    let (_, p) = plan_with(
        r.clone(),
        Config::default(),
        &[2222],
        &cli_caller(false, false),
    );
    assert_eq!(code(&p), Some(RefusalCode::Critical));
    let (_, p) = plan_with(
        r.clone(),
        Config::default(),
        &[2222],
        &cli_caller(true, false),
    );
    assert_eq!(code(&p), None);
    assert_eq!(p.units[0].overridden, [RefusalCode::Critical]);
    let m = caller(mcp(McpScope::User, None), true, true);
    let (_, p) = plan_with(r, Config::default(), &[2222], &m);
    assert_eq!(code(&p), Some(RefusalCode::Critical));
}

#[test]
fn broken_builtin_rules_refuse_every_stop() {
    let r = one(sproc(200, 100, "node", &["node", "a.js"], None), 3000, 1000);
    let cfg = Config {
        rules: Rules::fail_closed("bad rules"),
        ..Config::default()
    };
    let (_, p) = plan_with(r, cfg, &[3000], &cli_caller(true, true));
    assert_eq!(code(&p), Some(RefusalCode::RulesUnavailable));
}

#[test]
fn user_protect_list_is_honoured() {
    let r = one(sproc(200, 100, "postgres", &["postgres"], None), 5432, 1000);
    let mut cfg = Config::default();
    cfg.protect.processes = vec!["postgres".into()];
    let (_, p) = plan_with(r.clone(), cfg.clone(), &[5432], &cli_caller(false, false));
    assert_eq!(code(&p), Some(RefusalCode::Protected));
    let (_, p) = plan_with(r.clone(), cfg.clone(), &[5432], &cli_caller(true, false));
    assert_eq!(code(&p), None);

    let mut cfg = Config::default();
    cfg.protect.filters = vec!["port:5432".into()];
    let (_, p) = plan_with(r, cfg, &[5432], &cli_caller(false, false));
    assert_eq!(code(&p), Some(RefusalCode::Protected));
}

#[test]
fn service_managed_names_the_unit() {
    let mut h = sproc(200, 1, "myapp", &["/usr/bin/myapp"], Some(200));
    h.cgroup = Some("0::/system.slice/myapp.service".into());
    let r = raw(vec![socket("127.0.0.1:8080", &[200], 1000)], vec![h]);
    let (_, p) = plan_with(
        r.clone(),
        Config::default(),
        &[8080],
        &cli_caller(false, false),
    );
    let u = &p.units[0];
    assert_eq!(u.kind, UnitKind::ServiceManaged);
    let refusal = u.refusal.as_ref().unwrap();
    assert_eq!(refusal.code, RefusalCode::ServiceManaged);
    assert!(
        refusal.message.contains("myapp.service"),
        "{}",
        refusal.message
    );
    assert!(
        refusal.message.contains("systemctl stop"),
        "{}",
        refusal.message
    );

    let (_, p) = plan_with(r, Config::default(), &[8080], &cli_caller(true, false));
    let u = &p.units[0];
    assert_eq!(u.refusal, None);
    assert_eq!(u.processes, [key(200)]);
    assert!(!u.warnings.is_empty());
}

#[test]
fn other_user_on_system_port_needs_force_and_elevation() {
    let mut h = sproc(200, 1, "nginx", &["nginx"], Some(200));
    h.uid = Some(33);
    h.user = Some("www-data".into());
    let r = raw(vec![socket("0.0.0.0:80", &[200], 33)], vec![h]);
    let (_, p) = plan_with(
        r.clone(),
        Config::default(),
        &[80],
        &cli_caller(false, false),
    );
    assert_eq!(code(&p), Some(RefusalCode::SystemPort));
    let (_, p) = plan_with(
        r.clone(),
        Config::default(),
        &[80],
        &cli_caller(true, false),
    );
    assert_eq!(code(&p), Some(RefusalCode::OtherUser));
    let (_, p) = plan_with(r, Config::default(), &[80], &cli_caller(true, true));
    assert_eq!(code(&p), None);
    let mut over = p.units[0].overridden.clone();
    over.sort();
    assert_eq!(over, [RefusalCode::SystemPort, RefusalCode::OtherUser]);
}

#[test]
fn mcp_scope_limits_targets() {
    // claude (agent session 150) > sh -c > node :3000
    let r = raw(
        vec![socket("127.0.0.1:3000", &[160], 1000)],
        vec![
            login_shell(100, 1),
            sproc(150, 100, "claude", &["claude"], None),
            sproc(155, 150, "sh", &["sh", "-c", "node a.js"], None),
            sproc(160, 155, "node", &["node", "a.js"], None),
        ],
    );
    let run = |scope, session| {
        let (_, p) = plan_with(
            r.clone(),
            Config::default(),
            &[3000],
            &caller(mcp(scope, session), false, false),
        );
        code(&p)
    };
    assert_eq!(run(McpScope::Mine, Some(150)), None);
    assert_eq!(
        run(McpScope::Mine, Some(999)),
        Some(RefusalCode::OutOfScope)
    );
    assert_eq!(
        run(McpScope::None, Some(150)),
        Some(RefusalCode::OutOfScope)
    );
    assert_eq!(run(McpScope::User, None), None);
    let (_, p) = plan_with(
        r,
        Config::default(),
        &[3000],
        &caller(mcp(McpScope::Mine, Some(150)), false, false),
    );
    assert_eq!(
        p.units[0].processes,
        [key(155), key(160)],
        "the agent is a boundary"
    );
}

#[test]
fn too_many_units_need_many() {
    let r = raw(
        vec![
            socket("127.0.0.1:3000", &[200], 1000),
            socket("127.0.0.1:3001", &[201], 1000),
        ],
        vec![
            login_shell(100, 1),
            sproc(200, 100, "node", &["node", "a.js"], None),
            sproc(201, 100, "node", &["node", "b.js"], None),
        ],
    );
    let mut cfg = Config::default();
    cfg.stop.many_threshold = 1;
    let (_, p) = plan_with(r, cfg, &[3000, 3001], &cli_caller(false, false));
    assert!(
        p.units
            .iter()
            .all(|u| u.refusal.as_ref().map(|r| r.code) == Some(RefusalCode::TooMany))
    );
}

#[test]
fn unknown_owner_is_refused() {
    let r = raw(vec![socket("127.0.0.1:3000", &[], 0)], vec![]);
    let (_, p) = plan_with(r, Config::default(), &[3000], &cli_caller(true, true));
    assert_eq!(code(&p), Some(RefusalCode::UnknownOwner));
    let message = &p.units[0].refusal.as_ref().unwrap().message;
    assert!(message.contains("may belong to another user"), "{message}");
    assert!(p.units[0].processes.is_empty());
}

#[test]
fn schema_lists_every_refusal_code() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../schema/whosgot.v1.schema.json"
    );
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let listed: Vec<&str> = v["$defs"]["RefusalDoc"]["properties"]["code"]["enum"]
        .as_array()
        .expect("RefusalDoc.code enum")
        .iter()
        .map(|c| c.as_str().unwrap())
        .collect();
    let ours: Vec<&str> = RefusalCode::ALL.iter().map(|c| c.as_str()).collect();
    assert_eq!(listed, ours);
}

#[test]
fn invalid_protect_config_refuses_every_stop() {
    let r = one(sproc(200, 100, "node", &["node", "a.js"], None), 3000, 1000);
    let elevated_force = cli_caller(true, true);

    // Config loading found a bad [protect] entry.
    let cfg = Config::from_toml("[protect]\nfilters = [\"port:(\"]\n", "test").unwrap();
    assert!(cfg.protect_invalid);
    let (_, p) = plan_with(r.clone(), cfg, &[3000], &elevated_force);
    assert_eq!(code(&p), Some(RefusalCode::RulesUnavailable));
    assert!(
        p.units[0]
            .refusal
            .as_ref()
            .unwrap()
            .message
            .contains("[protect]")
    );

    // A filter that does not parse reaches the planner some other way: not silently dropped.
    let mut cfg = Config::default();
    cfg.protect.filters = vec!["port:(".into()];
    let (_, p) = plan_with(r.clone(), cfg, &[3000], &elevated_force);
    assert_eq!(code(&p), Some(RefusalCode::RulesUnavailable));

    let cfg = Config {
        protect_invalid: true,
        ..Config::default()
    };
    let (_, p) = plan_with(r, cfg, &[3000], &elevated_force);
    assert_eq!(code(&p), Some(RefusalCode::RulesUnavailable));
}

#[test]
fn boundary_holder_is_never_overridable() {
    let r = one(sproc(200, 100, "claude", &["claude"], None), 4000, 1000);
    for c in [
        cli_caller(true, true),
        caller(CallerKind::Tui, false, true),
        caller(mcp(McpScope::User, None), true, true),
    ] {
        let (_, p) = plan_with(r.clone(), Config::default(), &[4000], &c);
        assert_eq!(code(&p), Some(RefusalCode::Boundary), "{c:?}");
    }
}

#[test]
fn critical_boundaries_are_never_planned() {
    for (name, args) in [
        ("systemd", vec!["systemd", "--user"]),
        ("sshd", vec!["sshd", "-p", "2222"]),
        ("dockerd", vec!["dockerd"]),
    ] {
        let r = one(sproc(200, 100, name, &args, None), 8080, 1000);
        let (_, p) = plan_with(r, Config::default(), &[8080], &cli_caller(true, true));
        assert_eq!(code(&p), Some(RefusalCode::Boundary), "{name}");
    }
}

#[test]
fn elevated_tui_may_stop_other_users() {
    let mut h = sproc(200, 100, "node", &["node", "a.js"], None);
    h.uid = Some(1001);
    h.user = Some("other".into());
    let r = one(h, 3000, 1001);
    let (_, p) = plan_with(
        r.clone(),
        Config::default(),
        &[3000],
        &caller(CallerKind::Tui, false, false),
    );
    assert_eq!(code(&p), Some(RefusalCode::OtherUser));
    let (_, p) = plan_with(
        r,
        Config::default(),
        &[3000],
        &caller(CallerKind::Tui, false, true),
    );
    assert_eq!(code(&p), None);
    assert_eq!(p.units[0].overridden, [RefusalCode::OtherUser]);
}

/// Windows as whosgot-sys reports it: no uids anywhere, ownership by SID.
fn windows(holder: whosgot_core::raw::RawProcess, port: u16) -> RawSnapshot {
    let mut r = raw(
        vec![socket(&format!("127.0.0.1:{port}"), &[holder.pid], 0)],
        vec![win_proc(100, 1, "pwsh", &["pwsh"], ME_SID), holder],
    );
    r.host = windows_host();
    r.sockets[0].uid = None;
    r
}

#[test]
fn windows_ownership_compares_sids() {
    let mine = windows(win_proc(200, 100, "node", &["node", "a.js"], ME_SID), 3000);
    let (_, p) = plan_with(mine, Config::default(), &[3000], &cli_caller(false, false));
    assert_eq!(code(&p), None);
    assert_eq!(p.units[0].processes, [key(200)]);

    let theirs = windows(
        win_proc(200, 100, "node", &["node", "a.js"], "S-1-5-21-9-9-9-1001"),
        3000,
    );
    let (_, p) = plan_with(
        theirs,
        Config::default(),
        &[3000],
        &cli_caller(false, false),
    );
    assert_eq!(code(&p), Some(RefusalCode::OtherUser));

    // Owner unknown: fail closed.
    let mut unknown = win_proc(200, 100, "node", &["node", "a.js"], ME_SID);
    unknown.user = None;
    let (_, p) = plan_with(
        windows(unknown, 3000),
        Config::default(),
        &[3000],
        &cli_caller(false, false),
    );
    assert_eq!(code(&p), Some(RefusalCode::OtherUser));

    let system = windows(win_proc(200, 100, "httpd", &["httpd"], "S-1-5-18"), 80);
    let (_, p) = plan_with(system, Config::default(), &[80], &cli_caller(false, false));
    assert_eq!(code(&p), Some(RefusalCode::SystemPort));
}

#[test]
fn stop_wslrelay_listener_is_boundary_never_overridden_and_labelled_wsl_tunnel() {
    use whosgot_core::model::{Category, OriginKind};
    let r = one(
        sproc(200, 100, "wslrelay.exe", &["wslrelay.exe"], None),
        3000,
        1000,
    );
    for (force, elevated) in [(false, false), (true, true)] {
        let (snap, p) = plan_with(
            r.clone(),
            Config::default(),
            &[3000],
            &cli_caller(force, elevated),
        );
        assert_eq!(code(&p), Some(RefusalCode::Boundary), "force={force}");
        assert!(p.units[0].overridden.is_empty());
        let l = snap.listeners.iter().find(|l| l.port == 3000).unwrap();
        assert_eq!(l.category, Category::Tunnel);
        assert_eq!(l.origin.kind, OriginKind::Service);
        assert_eq!(l.origin.id.as_deref(), Some("wsl"));
    }
}

#[test]
fn stop_critical_and_boundary_unit_reports_the_hard_refusal() {
    // dockerd is on the protected list (critical) and is the Docker boundary.
    let r = one(sproc(200, 100, "dockerd", &["dockerd"], None), 2375, 1000);
    for (force, elevated) in [(false, false), (true, true)] {
        let (_, p) = plan_with(
            r.clone(),
            Config::default(),
            &[2375],
            &cli_caller(force, elevated),
        );
        let c = code(&p).unwrap();
        assert_eq!(c, RefusalCode::Boundary, "force={force}");
        // The CLI prints "--force overrides this rule." only when this is true.
        assert!(!c.overridable_by(&cli_caller(true, true), true));
    }
}

#[test]
fn stop_elevated_for_counts_the_users_processes_not_roots() {
    // whosgot runs as root (sudo) on behalf of uid 1000: the job on 3000 is the user's, the
    // node on 3001 is root's.
    let g = Some(200);
    let mut admin = sproc(300, 1, "node", &["node", "admin.js"], Some(300));
    admin.uid = Some(0);
    admin.user = Some("root".into());
    let mut r = raw(
        vec![
            socket("127.0.0.1:3000", &[201], 1000),
            socket("127.0.0.1:3001", &[300], 0),
        ],
        vec![
            login_shell(100, 1),
            sproc(200, 100, "npm", &["npm", "run", "dev"], g),
            sproc(201, 200, "node", &["node", "server.js"], g),
            admin,
        ],
    );
    r.host.uid = Some(0);
    r.host.user = Some("root".into());
    r.host.elevated = true;
    let c = clock();
    let dir = TempDir::new().unwrap();
    let plan = |acting_for: Option<u32>, port: u16| {
        let mut e = stop_engine_cfg(
            vec![r.clone()],
            &c,
            dir.path(),
            actuator_for(&r),
            Config::default(),
        )
        .with_acting_for(acting_for);
        let (snap, _) = e.refresh(Depth::Fast).unwrap();
        e.plan_stop(
            &snap,
            &[lid(&snap, port)],
            &StopOptions::default(),
            &cli_caller(false, true),
        )
    };

    // Without it, root is "me": the user's job is someone else's.
    assert_eq!(code(&plan(None, 3000)), Some(RefusalCode::OtherUser));

    // With it, the user's job is theirs and stops as its process group.
    let p = plan(Some(1000), 3000);
    assert_eq!(p.units[0].refusal, None);
    assert_eq!(p.units[0].kind, UnitKind::ProcessGroup);
    // Root's own process does not become the user's: it still needs --force.
    assert_eq!(code(&plan(Some(1000), 3001)), Some(RefusalCode::OtherUser));

    // Windows owns by SID: a uid there is ignored, nothing widens.
    let mut w = r.clone();
    w.host = windows_host();
    let mut e = stop_engine_cfg(
        vec![w.clone()],
        &c,
        dir.path(),
        actuator_for(&w),
        Config::default(),
    )
    .with_acting_for(Some(1000));
    let (snap, _) = e.refresh(Depth::Fast).unwrap();
    let p = e.plan_stop(
        &snap,
        &[lid(&snap, 3000)],
        &StopOptions::default(),
        &cli_caller(false, true),
    );
    assert_eq!(code(&p), Some(RefusalCode::OtherUser));
}

#[test]
fn stop_desktop_app_unit_is_not_service_managed() {
    // A dev server in a terminal the desktop started as a transient app unit: the terminal's
    // unit is not a service, so the server stops like any other process.
    for unit in [
        "app-org.kde.konsole@0a1b2c3d.service",
        "app-gnome-kitty-4242.service",
    ] {
        let mut h = sproc(200, 100, "node", &["node", "server.js"], Some(200));
        h.cgroup = Some(format!(
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/{unit}"
        ));
        let r = raw(
            vec![socket("127.0.0.1:3000", &[200], 1000)],
            vec![login_shell(100, 1), h],
        );
        let (_, p) = plan_with(r, Config::default(), &[3000], &cli_caller(false, false));
        let u = &p.units[0];
        assert_ne!(u.kind, UnitKind::ServiceManaged, "{unit}");
        assert_eq!(u.refusal, None, "{unit}");
        assert_eq!(u.service, None, "{unit}");
    }
}

#[test]
fn stop_system_unit_named_app_is_still_service_managed() {
    let mut h = sproc(200, 1, "api", &["/usr/bin/api"], Some(200));
    h.cgroup = Some("0::/system.slice/app-api.service".into());
    let r = raw(vec![socket("127.0.0.1:8080", &[200], 1000)], vec![h]);
    let (_, p) = plan_with(r, Config::default(), &[8080], &cli_caller(false, false));
    assert_eq!(p.units[0].kind, UnitKind::ServiceManaged);
}

#[test]
fn stop_service_commands_name_the_launchd_domain() {
    use whosgot_core::model::{ServiceManager, ServiceUnit};
    use whosgot_core::stop::stop_command;
    let unit = |manager, user_scope| ServiceUnit {
        manager,
        unit: "com.example.web".into(),
        user_scope,
    };
    assert_eq!(
        stop_command(&unit(ServiceManager::Launchd, true), Some(501)),
        "launchctl bootout gui/501/com.example.web"
    );
    assert_eq!(
        stop_command(&unit(ServiceManager::Launchd, true), None),
        "launchctl bootout gui/$(id -u)/com.example.web"
    );
    assert_eq!(
        stop_command(&unit(ServiceManager::Launchd, false), Some(501)),
        "sudo launchctl bootout system/com.example.web"
    );
    assert_eq!(
        stop_command(&unit(ServiceManager::Systemd, true), Some(1000)),
        "systemctl --user stop com.example.web"
    );
}
