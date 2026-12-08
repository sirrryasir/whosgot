//! Process corpus tests (spec 10.1, 10.2): every rule has a positive and a negative case,
//! accuracy stays above 90%, and no confident answer is wrong.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use devports_core::enrich::{framework, origin};
use devports_core::model::{
    Confidence, Container, ContainerId, EngineKind, FrameworkKind, OriginKind, ProcKey, Process,
    Project, ProjectId, ProjectSource, Restricted,
};
use devports_core::rules::{Rules, RulesFile};
use serde::Deserialize;

fn corpus_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/procs")
        .join(name)
}

#[derive(Deserialize)]
struct Proc {
    exe: Option<String>,
    #[serde(default)]
    argv: Vec<String>,
}

fn proc(pid: u32, ppid: Option<u32>, p: &Proc, title: Option<&str>) -> Process {
    let base = |s: &str| {
        s.replace('\\', "/")
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_string()
    };
    let name = p
        .exe
        .as_deref()
        .map(base)
        .or_else(|| p.argv.first().map(|a| base(a)))
        .unwrap_or_default();
    Process {
        key: ProcKey {
            pid,
            start_raw: u64::from(pid),
        },
        started_at: UNIX_EPOCH,
        ppid,
        name,
        title: title.map(Into::into),
        exe: p.exe.as_deref().map(PathBuf::from),
        exe_deleted: false,
        cmdline: Some(p.argv.clone()),
        cwd: None,
        cwd_deleted: false,
        user: Some("dev".into()),
        uid: None,
        pgid: None,
        sid: None,
        tty: None,
        env_markers: vec![],
        marker_values: vec![],
        cgroup: None,
        cpu_time: None,
        cpu_percent: None,
        rss_bytes: None,
        restricted: Restricted::default(),
    }
}

// ---------------------------------------------------------------- frameworks

#[derive(Deserialize)]
struct FwFile {
    case: Vec<FwCase>,
}

#[derive(Deserialize)]
struct FwCase {
    #[serde(default)]
    argv: Vec<String>,
    title: Option<String>,
    exe: Option<String>,
    image: Option<String>,
    #[serde(default)]
    deps: Vec<String>,
    #[serde(default)]
    files: Vec<String>,
    expect: String,
    #[serde(default)]
    not: Vec<String>,
    version: Option<String>,
    confidence: Option<Confidence>,
}

fn fw_cases() -> Vec<FwCase> {
    let text = fs::read_to_string(corpus_path("frameworks.toml")).unwrap();
    toml::from_str::<FwFile>(&text).unwrap().case
}

/// Runs one case; the temp dir holds the project the case describes.
fn run_fw(c: &FwCase, rules: &Rules) -> Option<devports_core::model::Framework> {
    let dir = tempfile::tempdir().unwrap();
    let project = (!c.deps.is_empty() || !c.files.is_empty()).then(|| {
        let node: serde_json::Map<String, serde_json::Value> = c
            .deps
            .iter()
            .map(|d| {
                let (n, v) = d
                    .rsplit_once('@')
                    .filter(|(n, _)| !n.is_empty())
                    .unwrap_or((d, "*"));
                (n.to_string(), serde_json::Value::String(v.to_string()))
            })
            .collect();
        fs::write(
            dir.path().join("package.json"),
            serde_json::json!({ "dependencies": node }).to_string(),
        )
        .unwrap();
        let req: String = c
            .deps
            .iter()
            .map(|d| format!("{}\n", d.replace('@', "==")))
            .collect();
        fs::write(dir.path().join("requirements.txt"), req).unwrap();
        for f in &c.files {
            let p = dir.path().join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "").unwrap();
        }
        Project {
            id: ProjectId(dir.path().to_string_lossy().into_owned()),
            name: "p".into(),
            root: dir.path().to_path_buf(),
            package_path: None,
            markers: vec![],
            vcs: None,
            source: ProjectSource::Cwd,
        }
    });
    let p = proc(
        10,
        Some(1),
        &Proc {
            exe: c.exe.clone(),
            argv: c.argv.clone(),
        },
        c.title.as_deref(),
    );
    framework::detect(&p, project.as_ref(), c.image.as_deref(), rules)
}

#[test]
fn builtin_rules_are_valid() {
    let r = Rules::try_builtin().unwrap();
    assert!(r.frameworks.len() > 60 && r.origins.len() > 40 && !r.protected.is_empty());
    let ids: BTreeSet<_> = r.frameworks.iter().map(|f| &f.id).collect();
    assert_eq!(ids.len(), r.frameworks.len(), "framework ids are unique");
    let ids: BTreeSet<_> = r.origins.iter().map(|f| &f.id).collect();
    assert_eq!(ids.len(), r.origins.len(), "origin ids are unique");
    assert!(
        r.tool_internal
            .iter()
            .any(|t| t.names.iter().any(|n| n == "rust-analyzer"))
    );
    assert!(r.is_protected("sshd") && r.is_protected("explorer.exe"));
    assert!(r.env_marker_names().contains(&"CLAUDECODE".to_string()));
}

#[test]
fn every_framework_rule_has_positive_and_negative_corpus_entry() {
    let cases = fw_cases();
    for r in &Rules::builtin().frameworks {
        assert!(
            cases.iter().any(|c| c.expect == r.id),
            "no positive case for {}",
            r.id
        );
        assert!(
            cases.iter().any(|c| c.not.contains(&r.id)),
            "no negative case for {}",
            r.id
        );
    }
}

#[test]
fn framework_corpus_accuracy_at_least_90_percent_and_no_confident_wrong_label() {
    let rules = Rules::builtin();
    let cases = fw_cases();
    let mut right = 0;
    for c in &cases {
        let got = run_fw(c, &rules);
        let id = got.as_ref().map_or("none", |f| f.id.as_str());
        let ok = id == c.expect
            && c.version
                .as_ref()
                .is_none_or(|v| got.as_ref().and_then(|f| f.version.as_ref()) == Some(v))
            && c.confidence
                .is_none_or(|w| got.as_ref().map(|f| f.confidence) == Some(w));
        if ok {
            right += 1;
        } else {
            eprintln!(
                "MISS {:?} {:?}: expected {} got {:?}",
                c.argv, c.exe, c.expect, got
            );
        }
        assert!(
            !c.not.iter().any(|n| n == id),
            "{:?} matched forbidden rule {id}",
            c.argv
        );
        if id != c.expect {
            assert!(
                got.as_ref().is_none_or(|f| f.confidence == Confidence::Low),
                "confident wrong label {id} for {:?}, expected {}",
                c.argv,
                c.expect
            );
        }
    }
    assert!(
        right * 10 >= cases.len() * 9,
        "{right}/{} correct",
        cases.len()
    );
}

fn one(c: FwCase) -> devports_core::model::Framework {
    run_fw(&c, &Rules::builtin()).unwrap()
}
fn fw(argv: &[&str]) -> FwCase {
    FwCase {
        argv: argv.iter().map(|s| s.to_string()).collect(),
        title: None,
        exe: None,
        image: None,
        deps: vec![],
        files: vec![],
        expect: String::new(),
        not: vec![],
        version: None,
        confidence: None,
    }
}

#[test]
fn nextjs_from_title_with_version() {
    let f = one(FwCase {
        title: Some("next-server (v16.0.3)".into()),
        ..fw(&["next-server (v16.0.3)"])
    });
    assert_eq!(
        (f.name.as_str(), f.version.as_deref(), f.confidence),
        ("Next.js", Some("16.0.3"), Confidence::High)
    );
    assert_eq!(f.kind, FrameworkKind::WebDevServer);
}

#[test]
fn vite_excluded_when_sveltekit_dep_present() {
    let argv = ["node", "/p/node_modules/.bin/vite", "dev"];
    let svelte = one(FwCase {
        deps: vec!["@sveltejs/kit@2.5.0".into()],
        ..fw(&argv)
    });
    assert_eq!(svelte.id, "sveltekit");
    assert_eq!(one(fw(&argv)).id, "vite");
}

#[test]
fn uvicorn_labelled_fastapi_with_dep() {
    let argv = ["/v/bin/python", "/v/bin/uvicorn", "app:app"];
    let with = one(FwCase {
        deps: vec!["fastapi==0.111.0".into()],
        ..fw(&argv)
    });
    assert_eq!(
        (with.name.as_str(), with.id.as_str()),
        ("FastAPI", "fastapi")
    );
    assert_eq!(one(fw(&argv)).name, "Uvicorn");
}

#[test]
fn postgres_from_image_tag() {
    let f = one(FwCase {
        image: Some("postgres:16".into()),
        ..fw(&[])
    });
    assert_eq!(
        (f.id.as_str(), f.version.as_deref(), f.kind),
        ("postgres", Some("16"), FrameworkKind::Database)
    );
}

#[test]
fn version_from_node_modules_beats_range() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("package.json"),
        r#"{"dependencies":{"next":"^15.0.0"}}"#,
    )
    .unwrap();
    let nm = dir.path().join("node_modules/next");
    fs::create_dir_all(&nm).unwrap();
    fs::write(nm.join("package.json"), r#"{"version":"15.1.2"}"#).unwrap();
    let project = Project {
        id: ProjectId("p".into()),
        name: "p".into(),
        root: dir.path().to_path_buf(),
        package_path: None,
        markers: vec![],
        vcs: None,
        source: ProjectSource::Cwd,
    };
    let p = proc(
        10,
        Some(1),
        &Proc {
            exe: None,
            argv: vec!["node".into(), "/p/.bin/next".into(), "dev".into()],
        },
        None,
    );
    let f = framework::detect(&p, Some(&project), None, &Rules::builtin()).unwrap();
    assert_eq!(f.version.as_deref(), Some("15.1.2"));
}

#[test]
fn url_guess_follows_kind_and_flags() {
    let rules = Rules::builtin();
    let next = one(FwCase {
        title: Some("next-server (v16.0.3)".into()),
        ..fw(&["next-server"])
    });
    let p = proc(
        10,
        Some(1),
        &Proc {
            exe: None,
            argv: vec!["next".into(), "dev".into(), "--experimental-https".into()],
        },
        None,
    );
    assert_eq!(
        framework::guess_url(3000, true, Some(&next), Some(&p), &rules).as_deref(),
        Some("https://localhost:3000")
    );
    assert_eq!(
        framework::guess_url(3000, true, None, None, &rules).as_deref(),
        Some("http://localhost:3000")
    );
    let pg = one(FwCase {
        image: Some("postgres:16".into()),
        ..fw(&[])
    });
    assert_eq!(
        framework::guess_url(5432, true, Some(&pg), None, &rules),
        None
    );
    assert_eq!(framework::guess_url(5353, false, None, None, &rules), None);
}

#[test]
fn merge_user_rejects_empty_and_replaces_by_id() {
    let mut rules = Rules::builtin();
    let n = rules.frameworks.len();
    let bad = |toml: &str| {
        let mut r = Rules::builtin();
        let f: RulesFile = toml::from_str(toml).unwrap();
        (r.merge_user(f).is_err(), r.frameworks.len())
    };
    let head = "[[framework]]\nid = \"x\"\nname = \"X\"\nkind = \"tool\"\n";
    assert!(bad(&format!("{head}match = {{ argv = [[\"x\", \"\"]] }}")).0);
    assert!(bad(&format!("{head}match = {{ exe = [\"\"] }}")).0);
    assert!(bad(&format!("{head}match = {{ argv = [[]] }}")).0);
    assert!(bad(&format!("{head}match = {{}}")).0);
    assert!(
        bad("[[framework]]\nid = \"\"\nname = \"X\"\nkind = \"tool\"\nmatch = { exe = [\"x\"] }").0
    );
    assert!(
        bad("[[framework]]\nid = \"x\"\nname = \" \"\nkind = \"tool\"\nmatch = { exe = [\"x\"] }")
            .0
    );
    assert!(bad("[[origin]]\nid = \"o\"\nname = \"O\"\nkind = \"agent\"\nexe = [\"\"]").0);
    assert!(bad("[[origin]]\nid = \"o\"\nname = \"O\"\nkind = \"agent\"").0);

    let ok: RulesFile = toml::from_str(&format!("{head}match = {{ exe = [\"x\"] }}\n[[framework]]\nid = \"vite\"\nname = \"Vite+\"\nkind = \"tool\"\nmatch = {{ exe = [\"vite\"] }}")).unwrap();
    rules.merge_user(ok).unwrap();
    assert_eq!(rules.frameworks.len(), n + 1, "x added, vite replaced");
    assert_eq!(rules.framework("vite").unwrap().name, "Vite+");
}

// ------------------------------------------------------------------- origins

#[derive(Deserialize)]
struct OrFile {
    case: Vec<OrCase>,
}

#[derive(Deserialize)]
struct CaseContainer {
    engine: String,
    labels: Vec<String>,
}

/// `"NAME"` or `["NAME", "value"]`.
#[derive(Deserialize, Clone, Debug)]
#[serde(untagged)]
enum EnvEntry {
    Name(String),
    Pair(String, String),
}

#[derive(Deserialize)]
struct OrCase {
    #[serde(default)]
    holder: Option<Proc>,
    #[serde(default)]
    chain: Vec<Proc>,
    #[serde(default)]
    env: Vec<EnvEntry>,
    cgroup: Option<String>,
    container: Option<CaseContainer>,
    expect: String,
    #[serde(default)]
    not: Vec<String>,
    kind: Option<OriginKind>,
    confidence: Option<Confidence>,
    via: Option<Vec<String>>,
    alive: Option<bool>,
    orphaned: Option<bool>,
}

fn or_cases() -> Vec<OrCase> {
    let text = fs::read_to_string(corpus_path("origins.toml")).unwrap();
    toml::from_str::<OrFile>(&text).unwrap().case
}

fn run_or(c: &OrCase, rules: &Rules) -> devports_core::model::Origin {
    let n = c.chain.len() as u32;
    let procs: Vec<Process> = c
        .chain
        .iter()
        .enumerate()
        .map(|(i, p)| {
            proc(
                101 + i as u32,
                Some(if i as u32 + 1 < n { 102 + i as u32 } else { 1 }),
                p,
                None,
            )
        })
        .collect();
    let default_holder = Proc {
        exe: Some("/usr/bin/node".into()),
        argv: vec!["node".into(), "server.js".into()],
    };
    let mut holder = proc(
        100,
        Some(if n > 0 { 101 } else { 1 }),
        c.holder.as_ref().unwrap_or(&default_holder),
        None,
    );
    for e in &c.env {
        match e {
            EnvEntry::Name(n) => holder.env_markers.push(n.clone()),
            EnvEntry::Pair(n, v) => {
                holder.env_markers.push(n.clone());
                holder.marker_values.push((n.clone(), v.clone()));
            }
        }
    }
    holder.cgroup = c.cgroup.clone();
    let refs: Vec<&Process> = procs.iter().collect();
    let container = c.container.as_ref().map(|k| Container {
        id: ContainerId("abc".into()),
        engine: if k.engine == "podman" {
            EngineKind::Podman
        } else {
            EngineKind::Docker
        },
        endpoint: String::new(),
        name: "web".into(),
        image: "img".into(),
        state: "running".into(),
        created_at: UNIX_EPOCH,
        started_at: None,
        compose: None,
        ports: vec![],
        labels_subset: k
            .labels
            .iter()
            .map(|l| (l.clone(), String::new()))
            .collect(),
        restart_policy: None,
    });
    origin::detect(
        &refs,
        &holder,
        holder.cgroup.as_deref(),
        container.as_ref(),
        rules,
    )
}

#[test]
fn every_origin_rule_has_positive_and_negative_corpus_entry() {
    let cases = or_cases();
    for r in &Rules::builtin().origins {
        let pos = cases
            .iter()
            .any(|c| c.expect == r.id || (r.shell && r.exe.contains(&c.expect)));
        assert!(pos, "no positive case for {}", r.id);
        assert!(
            cases.iter().any(|c| c.not.contains(&r.id)),
            "no negative case for {}",
            r.id
        );
    }
}

#[test]
fn origin_corpus_accuracy_at_least_90_percent() {
    let rules = Rules::builtin();
    let cases = or_cases();
    let mut right = 0;
    for c in &cases {
        let o = run_or(c, &rules);
        let id = o.id.clone().unwrap_or_else(|| "none".into());
        let mut ok = id == c.expect
            && c.kind.is_none_or(|k| o.kind == k)
            && c.confidence.is_none_or(|w| o.confidence == w)
            && c.via.as_ref().is_none_or(|v| &o.via == v)
            && c.alive
                .is_none_or(|a| o.session.as_ref().map(|s| s.alive) == Some(a))
            && c.orphaned.is_none_or(|w| o.orphaned == w);
        ok &= !c.not.contains(&id);
        if ok {
            right += 1;
        } else {
            eprintln!(
                "MISS expected {} got {:?}/{:?}/{:?} via {:?} for {:?} env {:?}",
                c.expect,
                o.id,
                o.kind,
                o.confidence,
                o.via,
                c.chain.iter().map(|p| p.exe.clone()).collect::<Vec<_>>(),
                c.env
            );
        }
    }
    assert!(
        right * 10 >= cases.len() * 9,
        "{right}/{} correct",
        cases.len()
    );
}

#[test]
fn claude_code_orphan_from_env_only() {
    let c = OrCase {
        holder: None,
        chain: vec![],
        env: vec![EnvEntry::Name("CLAUDECODE".into())],
        cgroup: None,
        container: None,
        expect: String::new(),
        not: vec![],
        kind: None,
        confidence: None,
        via: None,
        alive: None,
        orphaned: None,
    };
    let o = run_or(&c, &Rules::builtin());
    assert_eq!(
        (o.kind, o.id.as_deref(), o.confidence),
        (OriginKind::Agent, Some("claude-code"), Confidence::Medium)
    );
    assert_eq!(o.session.map(|s| s.alive), Some(false));
    assert!(o.orphaned);
}

#[test]
fn agent_beats_ide_and_terminal_goes_to_via() {
    let p = |e: &str, a: &[&str]| Proc {
        exe: Some(e.into()),
        argv: a.iter().map(|s| s.to_string()).collect(),
    };
    let c = OrCase {
        holder: None,
        chain: vec![
            p("/home/u/.local/bin/claude", &["claude"]),
            p("/usr/bin/zsh", &["zsh"]),
            p("/usr/bin/tmux", &["tmux: server"]),
            p("/usr/bin/kitty", &["kitty"]),
        ],
        env: vec![],
        cgroup: None,
        container: None,
        expect: String::new(),
        not: vec![],
        kind: None,
        confidence: None,
        via: None,
        alive: None,
        orphaned: None,
    };
    let o = run_or(&c, &Rules::builtin());
    assert_eq!(
        (o.kind, o.id.as_deref()),
        (OriginKind::Agent, Some("claude-code"))
    );
    assert_eq!(o.via, ["zsh", "tmux", "kitty"]);
    assert_eq!(
        o.confidence,
        Confidence::High,
        "ancestor matched by executable path"
    );
    assert!(o.session.is_some_and(|s| s.alive) && !o.orphaned);
    assert_eq!(o.chain.len(), 1);
}

#[test]
fn low_confidence_on_generic_name() {
    let c = OrCase {
        holder: None,
        chain: vec![Proc {
            exe: Some("/usr/bin/amp".into()),
            argv: vec!["amp".into()],
        }],
        env: vec![],
        cgroup: None,
        container: None,
        expect: String::new(),
        not: vec![],
        kind: None,
        confidence: None,
        via: None,
        alive: None,
        orphaned: None,
    };
    let o = run_or(&c, &Rules::builtin());
    assert_eq!(
        (o.id.as_deref(), o.confidence),
        (Some("amp"), Confidence::Low)
    );
}

#[test]
fn boundary_covers_interactive_shells_not_command_wrappers() {
    let rules = Rules::builtin();
    let b = |exe: &str, argv: &[&str]| {
        let p = Proc {
            exe: Some(exe.into()),
            argv: argv.iter().map(|s| s.to_string()).collect(),
        };
        origin::is_boundary(&proc(50, Some(1), &p, None), &rules)
    };
    assert!(
        b("/usr/bin/zsh", &["-zsh"])
            && b("/usr/bin/kitty", &["kitty"])
            && b("/usr/bin/claude", &["claude"])
    );
    assert!(
        b("/usr/bin/tmux", &["tmux: server"])
            && b("/usr/sbin/sshd", &["sshd"])
            && b("/usr/bin/dockerd", &["dockerd"])
    );
    assert!(
        !b("/bin/sh", &["sh", "-c", "next dev"])
            && !b("/usr/bin/node", &["node"])
            && !b("/usr/bin/npm", &["npm"])
    );
    let one = proc(
        1,
        None,
        &Proc {
            exe: None,
            argv: vec![],
        },
        None,
    );
    assert!(origin::is_boundary(&one, &rules));
}

#[test]
fn fail_closed_rules_keep_a_protected_minimum_and_expose_the_error() {
    let err = Rules::from_sources("rule = 3", "", "")
        .unwrap_err()
        .to_string();
    let r = Rules::fail_closed(&err);
    assert_eq!(r.builtin_error(), Some(err.as_str()));
    for n in ["systemd", "launchd", "sshd", "init", "Xorg", "explorer.exe"] {
        assert!(r.is_protected(n), "{n}");
    }
    assert_eq!(Rules::builtin().builtin_error(), None);
}

#[test]
fn shell_wrappers_are_not_interactive() {
    let rules = Rules::builtin();
    let b = |exe: &str, argv: &[&str]| {
        let p = Proc {
            exe: Some(exe.into()),
            argv: argv.iter().map(|s| s.to_string()).collect(),
        };
        origin::is_boundary(&proc(50, Some(1), &p, None), &rules)
    };
    assert!(b("/usr/bin/pwsh", &["pwsh", "-NoProfile"]));
    assert!(!b("/usr/bin/pwsh", &["pwsh", "-Command", "x"]));
    assert!(!b("/usr/bin/pwsh", &["pwsh", "-File", "x.ps1"]));
    assert!(!b(
        "C:\\Windows\\powershell.exe",
        &["powershell.exe", "-NonInteractive", "-c", "x"]
    ));
    assert!(b("C:\\Windows\\cmd.exe", &["cmd.exe"]));
    assert!(!b("C:\\Windows\\cmd.exe", &["cmd.exe", "/c", "x"]));
    assert!(!b("/bin/bash", &["bash", "-lc", "x"]) && !b("/bin/zsh", &["zsh", "-ic", "x"]));
    assert!(b("/bin/bash", &["bash", "--rcfile", "x"]) && b("/bin/bash", &["bash", "-norc"]));
    assert!(b("/bin/bash", &["bash", "-l"]));
    // Option values are skipped, not read as the end of the options.
    assert!(!b(
        "/usr/bin/pwsh",
        &["pwsh", "-ExecutionPolicy", "Bypass", "-File", "x.ps1"]
    ));
    assert!(b("/usr/bin/pwsh", &["pwsh", "-ExecutionPolicy", "Bypass"]));
    assert!(!b(
        "/usr/bin/pwsh",
        &["pwsh", "-NoProfile", "/home/dev/x.ps1"]
    ));
    assert!(b("/usr/bin/pwsh", &["pwsh", "-NoExit", "-Command", "x"]));
    assert!(b("C:\\Windows\\cmd.exe", &["cmd.exe", "/k", "x"]));
    assert!(!b("/bin/bash", &["bash", "-o", "pipefail", "-c", "x"]));
    assert!(!b("/bin/bash", &["bash", "--rcfile", "r", "-c", "x"]));
    assert!(b("/bin/bash", &["bash", "-o", "vi"]));
}

#[test]
fn marker_values_are_never_serialised() {
    use devports_core::model::Process as P;
    let mut p: P = proc(
        7,
        Some(1),
        &Proc {
            exe: None,
            argv: vec!["x".into()],
        },
        None,
    );
    p.env_markers = vec!["TERM_PROGRAM".into()];
    p.marker_values = vec![("TERM_PROGRAM".into(), "secret-value-123".into())];
    let json = serde_json::to_string(&p).unwrap();
    assert!(
        json.contains("TERM_PROGRAM")
            && !json.contains("secret-value-123")
            && !json.contains("marker_values")
    );
}

/// Cases for the VS Code forks, weak CI markers and confidence caps must all be exact, not
/// only inside the corpus' 90 percent.
#[test]
fn fork_ci_and_confidence_cases_are_exact() {
    let rules = Rules::builtin();
    let strict = |c: &OrCase| {
        ["windsurf", "vscodium"].contains(&c.expect.as_str())
            || c.not.iter().any(|n| n == "ci" || n == "gemini-cli")
            || (c.expect == "codex" && !c.chain.is_empty())
    };
    let cases: Vec<OrCase> = or_cases().into_iter().filter(strict).collect();
    assert!(cases.len() >= 8, "{}", cases.len());
    for c in &cases {
        let o = run_or(c, &rules);
        let id = o.id.clone().unwrap_or_else(|| "none".into());
        assert_eq!(id, c.expect, "{:?}", c.env);
        assert!(c.confidence.is_none_or(|w| o.confidence == w), "{id}");
        assert!(!c.not.contains(&id));
    }
}
#[test]
fn fallback_protected_list_covers_the_builtin_file() {
    let file = Rules::try_builtin().unwrap().protected;
    let fallback = Rules::fail_closed("x").protected;
    for n in &file {
        assert!(
            fallback.contains(n),
            "{n} is missing from FALLBACK_PROTECTED"
        );
    }
}

#[test]
fn merge_user_replaces_tool_matchers_without_stale_or_duplicate_entries() {
    let mut rules = Rules::builtin();
    let count = |r: &Rules, name: &str| {
        r.tool_internal
            .iter()
            .filter(|t| t.names.iter().any(|n| n == name))
            .count()
    };
    assert_eq!(count(&rules, "code"), 1);
    let n = rules.tool_internal.len();
    // Replacing vscode with a non-tool rule drops its matcher.
    let f: RulesFile = toml::from_str(
        "[[origin]]\nid = \"vscode\"\nname = \"VS Code\"\nkind = \"ide\"\nexe = [\"code\"]",
    )
    .unwrap();
    rules.merge_user(f).unwrap();
    assert_eq!(count(&rules, "code"), 0);
    assert_eq!(rules.tool_internal.len(), n - 1);
    // The same tool rule twice is one matcher.
    let tool =
        "[[origin]]\nid = \"t\"\nname = \"T\"\nkind = \"agent\"\ntool = true\nexe = [\"tooly\"]\n";
    let f: RulesFile = toml::from_str(&format!("{tool}{tool}")).unwrap();
    rules.merge_user(f).unwrap();
    let f: RulesFile = toml::from_str(tool).unwrap();
    rules.merge_user(f).unwrap();
    assert_eq!(count(&rules, "tooly"), 1);
}
