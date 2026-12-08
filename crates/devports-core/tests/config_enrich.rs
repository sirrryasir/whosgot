//! Config sections applied by enrichers: `[[project]]`, `[project_markers]`, `[exposure]`.
mod common;
use common::*;
use devports_core::config::Config;
use devports_core::model::{ExposureLevel, ProjectSource};
use devports_core::raw::InterfaceKind;
use devports_core::rules::Rules;
use tempfile::TempDir;

fn cfg(text: &str) -> Config {
    let c = Config::from_toml(text, "test").unwrap();
    assert!(c.diagnostics.is_empty(), "{:?}", c.diagnostics);
    c
}

#[test]
fn project_rule_names_and_ignores() {
    let mut java = process(10, 1, "java");
    java.cmdline = Some(vec!["java".into(), "-jar".into(), "legacy-api.jar".into()]);
    let mut scratch = process(11, 1, "node");
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("package.json"), r#"{"name":"toy"}"#).unwrap();
    scratch.cwd = Some(tmp.path().to_path_buf());
    let r = raw(
        vec![
            socket("127.0.0.1:8080", &[10], 1000),
            socket("127.0.0.1:3000", &[11], 1000),
        ],
        vec![java, scratch],
    );
    // Without rules the scratch directory is a project.
    let s = run(&r, &Rules::builtin());
    assert!(
        s.listeners
            .iter()
            .any(|l| l.port == 3000 && l.project.is_some())
    );

    let text = format!(
        "[[project]]\nname = \"legacy-api\"\nmatch = {{ cmdline = \"legacy-api.jar\" }}\nroot = \"/home/dev/work/legacy-api\"\n\n[[project]]\nmatch = {{ cwd = {:?} }}\nignore = true\n",
        tmp.path().display().to_string()
    );
    let c = cfg(&text);
    let s = run_cfg(&r, &Rules::builtin(), &c);
    let l8080 = s.listeners.iter().find(|l| l.port == 8080).unwrap();
    let p = s
        .projects
        .iter()
        .find(|p| Some(&p.id) == l8080.project.as_ref())
        .unwrap();
    assert_eq!(p.name, "legacy-api");
    assert_eq!(p.source, ProjectSource::Config);
    assert!(
        s.listeners
            .iter()
            .any(|l| l.port == 3000 && l.project.is_none())
    );
}

#[test]
fn project_markers_add_extra_markers() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("bazel-ws");
    std::fs::create_dir_all(root.join("svc")).unwrap();
    std::fs::write(root.join("WORKSPACE"), "").unwrap();
    let mut p = process(10, 1, "server");
    p.cwd = Some(root.join("svc"));
    let r = raw(vec![socket("127.0.0.1:9000", &[10], 1000)], vec![p]);
    assert!(run(&r, &Rules::builtin()).listeners[0].project.is_none());
    let c = cfg("[project_markers]\nadd = [\"WORKSPACE\"]\n");
    let s = run_cfg(&r, &Rules::builtin(), &c);
    assert_eq!(s.projects[0].name, "bazel-ws");
}

#[test]
fn trusted_interfaces_and_networks_silence_warnings() {
    let mut r = raw(
        vec![socket("0.0.0.0:3000", &[10], 1000)],
        vec![process(10, 1, "node")],
    );
    r.interfaces = vec![
        iface("lo", &["127.0.0.1"], Some(InterfaceKind::Loopback)),
        iface("wlan0", &["192.168.1.20"], Some(InterfaceKind::Wifi)),
    ];
    let warn = |c: &Config| {
        run_cfg(&r, &Rules::builtin(), c).listeners[0]
            .exposure
            .clone()
    };
    let e = warn(&Config::default());
    assert_eq!(e.level, ExposureLevel::Lan);
    assert!(e.warn, "LAN warns by default");
    assert!(!warn(&cfg("[exposure]\ntrusted_interfaces = [\"wlan0\"]\n")).warn);
    assert!(
        !warn(&cfg(
            "[exposure]\ntrusted_networks = [\"192.168.1.0/24\"]\n"
        ))
        .warn
    );
    assert!(warn(&cfg("[exposure]\ntrusted_networks = [\"10.0.0.0/8\"]\n")).warn);
    assert!(!warn(&cfg("[exposure]\nwarn_on = \"public\"\n")).warn);
    assert!(!warn(&cfg("[exposure]\nwarn_on = \"never\"\n")).warn);
}

#[test]
fn project_rule_regex_and_substring() {
    let mut java = process(10, 1, "java");
    java.cmdline = Some(vec![
        "java".into(),
        "-jar".into(),
        "legacy-api-2.jar".into(),
    ]);
    let r = raw(vec![socket("127.0.0.1:8080", &[10], 1000)], vec![java]);
    let name = |text: &str| {
        let s = run_cfg(&r, &Rules::builtin(), &cfg(text));
        let id = s.listeners[0].project.clone();
        s.projects
            .iter()
            .find(|p| Some(&p.id) == id.as_ref())
            .map(|p| p.name.clone())
    };
    let rule = |m: &str| {
        format!(
            "[[project]]\nname = \"legacy\"\nmatch = {{ cmdline = {m:?} }}\nroot = \"/w/legacy\"\n"
        )
    };
    assert_eq!(
        name(&rule("/legacy-api-\\d+\\.jar/")).as_deref(),
        Some("legacy")
    );
    assert_eq!(
        name(&rule("/^legacy/")),
        None,
        "anchored regex: cmdline starts with java"
    );
    assert_eq!(name(&rule("api-2.jar")).as_deref(), Some("legacy"));
    assert_eq!(name(&rule("api-\\d")), None, "plain values are not regexes");
}
#[test]
fn project_rule_cwd_takes_a_regex_or_a_prefix() {
    let mut node = process(10, 1, "node");
    node.cwd = Some("/srv/scratch/run-42/app".into());
    let r = raw(vec![socket("127.0.0.1:3000", &[10], 1000)], vec![node]);
    let named = |m: &str| {
        let text =
            format!("[[project]]\nname = \"s\"\nmatch = {{ cwd = {m:?} }}\nroot = \"/w/s\"\n");
        let s = run_cfg(&r, &Rules::builtin(), &cfg(&text));
        s.listeners[0].project.is_some()
    };
    assert!(named("/run-\\d+/"));
    assert!(!named("/run-[a-z]+/"));
    assert!(named("/srv/scratch"));
    assert!(
        !named("/srv/scr"),
        "a plain cwd is a path prefix by component"
    );
}
