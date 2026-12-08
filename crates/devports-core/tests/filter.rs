mod common;
use std::time::Duration;

use common::*;
use devports_core::filter::{self, Query};
use devports_core::model::{
    Category, Confidence, ExposureLevel, Framework, FrameworkKind, Listener, Project, ProjectId,
    ProjectSource, Protocol, Snapshot, Verdict,
};
use devports_core::rules::Rules;

const HOUR: Duration = Duration::from_secs(3600);

/// 3210: shop Next.js from Claude, stale, up 3h. 5433: shop-db-1 container.
/// 5353: root UDP, hidden system, on the LAN.
fn snap() -> Snapshot {
    let mut node = process(48811, 1, "node");
    node.started_at = Some(UNIX + Duration::from_secs(1000) - 3 * HOUR);
    node.cmdline = Some(vec!["node".into(), "next-server".into()]);
    let mut udp = socket("0.0.0.0:5353", &[], 0);
    udp.protocol = Protocol::Udp;
    let mut r = raw(
        vec![
            socket("127.0.0.1:3210", &[48811], 1000),
            socket("127.0.0.1:5433", &[], 0),
            udp,
        ],
        vec![node],
    );
    r.containers = Some(vec![container(
        "9b1f4e7a20c39b1f4e7a20c3",
        "shop-db-1",
        "postgres:16",
        "127.0.0.1",
        5433,
    )]);
    let mut s = run(&r, &Rules::builtin());
    s.projects.push(Project {
        id: ProjectId("/home/dev/Dev/shop".into()),
        name: "shop".into(),
        root: "/home/dev/Dev/shop".into(),
        package_path: None,
        markers: vec![],
        vcs: None,
        source: ProjectSource::Cwd,
    });
    let l = by_port(&mut s, 3210);
    l.project = Some(ProjectId("/home/dev/Dev/shop".into()));
    l.framework = Some(Framework {
        id: "nextjs".into(),
        name: "Next.js".into(),
        version: Some("16".into()),
        kind: FrameworkKind::WebDevServer,
        evidence: vec![],
        confidence: Confidence::High,
    });
    l.origin.id = Some("claude-code".into());
    l.origin.name = Some("Claude Code".into());
    l.origin.orphaned = true;
    l.staleness.verdict = Verdict::Stale;
    l.staleness.idle_for = Some(3 * HOUR);
    l.activity.connections = Some(4);
    let u = by_port(&mut s, 5353);
    u.exposure.level = ExposureLevel::Lan;
    u.category = Category::System;
    u.hidden_by_default = true;
    s
}

const UNIX: std::time::SystemTime = std::time::UNIX_EPOCH;

fn by_port(s: &mut Snapshot, port: u16) -> &mut Listener {
    s.listeners.iter_mut().find(|l| l.port == port).unwrap()
}

fn ports(q: &str) -> Vec<u16> {
    let s = snap();
    let q: Query = filter::parse(q).unwrap_or_else(|e| panic!("{q}: {e}"));
    s.listeners
        .iter()
        .filter(|l| q.matches(l, &s))
        .map(|l| l.port)
        .collect()
}

#[test]
fn spec_examples() {
    assert_eq!(ports("origin:claude is:stale up>2h"), [3210]);
    assert_eq!(ports("origin:claude is:stale up>4h"), Vec::<u16>::new());
    assert_eq!(ports("port:3000-3999"), [3210]);
    assert_eq!(ports("3000-3999"), [3210]);
    assert_eq!(ports("3210"), [3210]);
    assert_eq!(ports(":5433"), [5433]);
    assert_eq!(ports("!is:container"), [3210, 5353]);
    assert_eq!(ports("-is:container"), [3210, 5353]);
    assert_eq!(ports("is:container"), [5433]);
    assert_eq!(ports("project:SHO"), [3210]);
    assert_eq!(ports("project=sho"), Vec::<u16>::new());
    assert_eq!(ports("project=shop"), [3210]);
    assert_eq!(ports("app:next"), [3210]);
    assert_eq!(ports("user:root"), [5433, 5353]);
    assert_eq!(ports("container:db"), [5433]);
    assert_eq!(ports("pid:48811"), [3210]);
    assert_eq!(ports("proto:udp"), [5353]);
    assert_eq!(ports("bind:lan"), [5353]);
    assert_eq!(ports("cat:system"), [5353]);
    assert_eq!(ports("cat:container"), [5433]);
    assert_eq!(ports("idle>30m"), [3210]);
    assert_eq!(ports("conn>3"), [3210]);
    assert_eq!(ports("conn=0"), [5433, 5353]);
    assert_eq!(ports("is:orphaned"), [3210]);
    assert_eq!(ports("is:exposed"), [5353]);
    assert_eq!(ports("is:hidden"), [5353]);
    assert_eq!(ports("is:restricted"), [5433, 5353]);
    assert_eq!(ports("is:mine"), [3210]);
    assert_eq!(ports("is:leased"), Vec::<u16>::new());
    assert_eq!(ports("is:idle is:active"), Vec::<u16>::new());
    assert_eq!(ports(""), [3210, 5433, 5353]);
}

#[test]
fn bare_word_is_fuzzy() {
    assert_eq!(
        ports("shp"),
        [3210, 5433],
        "project shop, container shop-db-1"
    );
    assert_eq!(ports("nxt"), [3210], "app or command line");
    assert_eq!(ports("claude"), [3210]);
    assert_eq!(ports("zzz"), Vec::<u16>::new());
}

#[test]
fn names_hidden_rows() {
    assert!(filter::parse("is:hidden").unwrap().names_hidden());
    assert!(filter::parse("cat:system").unwrap().names_hidden());
    assert!(!filter::parse("shop -cat:system").unwrap().names_hidden());
}

#[test]
fn errors_carry_position() {
    let e = filter::parse("foo:bar").unwrap_err();
    assert_eq!(e.pos, 0);
    let e = filter::parse("shop is:nope").unwrap_err();
    assert_eq!(e.pos, 5);
    let e = filter::parse("shop up>soon").unwrap_err();
    assert_eq!(e.pos, 5);
    let e = filter::parse("port:9-3").unwrap_err();
    assert_eq!(e.pos, 0);
    assert!(filter::parse("project:").is_err());
    assert!(filter::parse("-").is_err());
    assert!(e.to_string().contains("0"));
}

#[test]
fn digit_led_word_is_fuzzy_not_an_error() {
    assert!(filter::parse("8080abc").is_ok());
    assert_eq!(ports("3210x"), Vec::<u16>::new());
    assert_eq!(ports("32shop"), Vec::<u16>::new());
    assert!(
        filter::parse("9-3").is_err(),
        "a reversed range is still an error"
    );
}
