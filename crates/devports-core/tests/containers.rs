mod common;
use common::*;
use devports_core::model::{Category, ListenerSource, OriginKind};
use devports_core::probe::{Probe, Want};
use devports_core::rules::Rules;
use devports_core::testing::FakeProbe;

#[test]
fn docker_proxy_holder_gets_container() {
    let mut proxy = process(900, 1, "docker-proxy");
    proxy.uid = Some(0);
    proxy.user = Some("root".into());
    let mut r = raw(vec![socket("0.0.0.0:3000", &[900], 0)], vec![proxy]);
    r.containers = Some(vec![container(
        "4f2a9c1e0b7d4f2a9c1e0b7d",
        "shop-web-1",
        "shop-web:dev",
        "0.0.0.0",
        3000,
    )]);
    let s = run(&r, &Rules::builtin());
    assert_eq!(s.listeners.len(), 1);
    let l = &s.listeners[0];
    assert_eq!(l.container.as_ref().unwrap().0, "4f2a9c1e0b7d4f2a9c1e0b7d");
    assert_eq!(l.source, ListenerSource::Both);
    assert_eq!(l.category, Category::Container);
    assert_eq!(l.origin.kind, OriginKind::Container);
    assert_eq!(s.containers.len(), 1);
    assert!(s.diagnostics.is_empty());
}

#[test]
fn user_process_on_published_port_emits_port_conflict() {
    let mut r = raw(
        vec![socket("0.0.0.0:3000", &[10], 1000)],
        vec![process(10, 1, "node")],
    );
    r.containers = Some(vec![container(
        "4f2a9c1e0b7d4f2a9c1e0b7d",
        "shop-web-1",
        "shop-web:dev",
        "0.0.0.0",
        3000,
    )]);
    let s = run(&r, &Rules::builtin());
    assert_eq!(s.listeners.len(), 1, "no synthesised row beside the OS one");
    assert!(s.listeners[0].container.is_none());
    let d: Vec<_> = s
        .diagnostics
        .iter()
        .filter(|d| d.code == "port.conflict")
        .collect();
    assert_eq!(d.len(), 1);
    assert!(d[0].message.contains("3000"), "{}", d[0].message);
}

#[test]
fn engine_only_port_synthesised() {
    let raw = FakeProbe::from_scenario(scenario("docker-userland-proxy-off"))
        .unwrap()
        .observe(&Want::all())
        .unwrap();
    let s = run(&raw, &Rules::builtin());
    let l9000 = s.listeners.iter().find(|l| l.port == 9000).unwrap();
    assert_eq!(l9000.source, ListenerSource::Engine);
    assert_eq!(l9000.process, None);
    assert_eq!(l9000.id.0, "tcp:9000:c:5e6f7a8b");
    assert_eq!(l9000.category, Category::Container);
    assert_eq!(l9000.origin.id.as_deref(), Some("compose"));

    let pg = s.listeners.iter().find(|l| l.port == 5433).unwrap();
    assert_eq!(pg.framework.as_ref().unwrap().id, "postgres");
    assert_eq!(pg.binds[0].address.to_string(), "127.0.0.1");
    assert!(s.listeners.iter().any(|l| l.port == 5173));
}

#[test]
fn owner_unknown_socket_takes_container_id() {
    // Laptop: Docker-published 5433 shows as a root socket with no holder.
    let raw = FakeProbe::from_scenario(scenario("laptop"))
        .unwrap()
        .observe(&Want::all())
        .unwrap();
    let s = run(&raw, &Rules::builtin());
    let l = s.listeners.iter().find(|l| l.port == 5433).unwrap();
    assert_eq!(l.id.0, "tcp:5433:c:9b1f4e7a");
    assert_eq!(l.source, ListenerSource::Both);
    assert_eq!(l.framework.as_ref().unwrap().id, "postgres");
    assert_eq!(l.origin.id.as_deref(), Some("compose"));
    assert_eq!(s.containers.len(), 4);
}

#[test]
fn host_network_container_found_by_cgroup() {
    let mut p = process(10, 1, "node");
    p.cgroup = Some("/system.slice/docker-4f2a9c1e0b7d4f2a9c1e0b7d.scope".into());
    let mut r = raw(vec![socket("0.0.0.0:8080", &[10], 1000)], vec![p]);
    let mut c = container(
        "4f2a9c1e0b7d4f2a9c1e0b7d",
        "hostnet",
        "node:22",
        "0.0.0.0",
        1,
    );
    c.ports.clear();
    r.containers = Some(vec![c]);
    let s = run(&r, &Rules::builtin());
    assert_eq!(
        s.listeners[0].container.as_ref().map(|c| c.0.as_str()),
        Some("4f2a9c1e0b7d4f2a9c1e0b7d")
    );
}
#[test]
fn wildcard_publish_beside_a_v6_loopback_listener_is_no_conflict() {
    let mut r = raw(
        vec![socket("[::1]:3000", &[10], 1000)],
        vec![process(10, 1, "node")],
    );
    r.containers = Some(vec![container(
        "4f2a9c1e0b7d4f2a9c1e0b7d",
        "shop-web-1",
        "shop-web:dev",
        "0.0.0.0",
        3000,
    )]);
    let s = run(&r, &Rules::builtin());
    assert!(s.diagnostics.iter().all(|d| d.code != "port.conflict"));
    let os = s.listeners.iter().find(|l| l.process.is_some()).unwrap();
    assert!(os.container.is_none());
    // The publish has no OS socket of its own family: an engine row.
    assert!(
        s.listeners
            .iter()
            .any(|l| l.source == ListenerSource::Engine && l.port == 3000)
    );
}

#[test]
fn ssh_with_unreadable_cmdline_is_neither_attached_nor_a_conflict() {
    let mut ssh = process(10, 1, "ssh");
    ssh.cmdline = None;
    let mut r = raw(vec![socket("127.0.0.1:3000", &[10], 1000)], vec![ssh]);
    r.containers = Some(vec![container(
        "4f2a9c1e0b7d4f2a9c1e0b7d",
        "web",
        "web:dev",
        "127.0.0.1",
        3000,
    )]);
    let s = run(&r, &Rules::builtin());
    assert!(s.diagnostics.iter().all(|d| d.code != "port.conflict"));
    assert!(s.listeners[0].container.is_none());

    // With a Lima command line it is an engine forward.
    let mut lima = process(10, 1, "ssh");
    lima.cmdline = Some(vec![
        "ssh".into(),
        "-F".into(),
        "/home/dev/.lima/default/ssh.config".into(),
    ]);
    r.processes = vec![lima];
    let s = run(&r, &Rules::builtin());
    assert!(s.listeners[0].container.is_some());
}

#[test]
fn host_network_container_row_is_from_both_sources() {
    let mut p = process(10, 1, "node");
    p.cgroup = Some("/system.slice/docker-4f2a9c1e0b7d4f2a9c1e0b7d.scope".into());
    let mut r = raw(vec![socket("0.0.0.0:8080", &[10], 1000)], vec![p]);
    let mut c = container(
        "4f2a9c1e0b7d4f2a9c1e0b7d",
        "hostnet",
        "node:22",
        "0.0.0.0",
        1,
    );
    c.ports.clear();
    r.containers = Some(vec![c]);
    let s = run(&r, &Rules::builtin());
    assert_eq!(s.listeners[0].source, ListenerSource::Both);
}
