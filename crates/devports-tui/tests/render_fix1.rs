//! Snapshots for the screens added in fix round 1.

mod common;

use common::*;
use devports_core::model::{ListenerId, ServiceManager, ServiceUnit};
use devports_tui::{Event, HttpProbe, ProbeReply, TuiOptions};
use insta::assert_snapshot;

fn flat() -> H {
    H::new("laptop", (100, 30))
}

#[test]
fn elevate_question() {
    let mut h = flat();
    h.key('e');
    // Windows asks to restart as administrator, Unix with sudo.
    let mut s = insta::Settings::clone_current();
    if cfg!(windows) {
        s.set_snapshot_suffix("windows");
    }
    s.bind(|| assert_snapshot!(h.text()));
}

#[test]
fn first_paint_shows_ellipses() {
    let mut h = flat();
    h.app.handle(Event::Staging(true));
    assert_snapshot!(h.text());
}

#[test]
fn first_paint_ascii_shows_dots() {
    let opts = TuiOptions {
        ascii: true,
        ..opts()
    };
    let mut h = H::with("laptop", (100, 30), opts, false);
    h.app.handle(Event::Staging(true));
    assert_snapshot!(h.text());
}

#[test]
fn grouped_ports_in_flat_view() {
    let mut h = flat();
    let mut s = h.snap.as_ref().clone();
    let mut l = s
        .listeners
        .iter()
        .find(|l| l.port == 3100)
        .cloned()
        .expect("3100");
    l.port = 41234;
    l.id = ListenerId("tcp:41234:c:feedbeef".into());
    s.listeners.push(l);
    h.apply(s);
    assert_snapshot!(h.text());
}

#[test]
fn service_managed_refusal() {
    let mut h = flat();
    let mut s = h.snap.as_ref().clone();
    for l in &mut s.listeners {
        if l.port == 3773 {
            l.service = Some(ServiceUnit {
                manager: ServiceManager::Systemd,
                unit: "postgresql.service".into(),
                user_scope: false,
            });
        }
    }
    h.apply(s);
    h.go_to(3773);
    h.open_stop('x');
    assert_snapshot!(h.text());
}

#[test]
fn footer_counts_warnings() {
    let mut h = flat();
    let mut s = h.snap.as_ref().clone();
    s.diagnostics.push(devports_core::raw::Diagnostic {
        code: "docker-unreachable".into(),
        level: devports_core::raw::DiagLevel::Warn,
        message: "Docker is not running.".into(),
        hint: None,
    });
    h.apply(s);
    assert_snapshot!(h.text());
}

#[test]
fn details_with_probe_answer() {
    let opts = TuiOptions {
        http_probe: Some(HttpProbe::new(|_| Err("unused".into()))),
        ..opts()
    };
    let mut h = H::with("laptop", (100, 30), opts, false);
    h.go_to(3210);
    let id = h.id_of(3210);
    h.key('p');
    h.app.handle(Event::Probed(
        id,
        Ok(ProbeReply {
            status: 200,
            server: Some("Next.js".into()),
            title: Some("Shop".into()),
        }),
    ));
    h.code(crossterm::event::KeyCode::Enter);
    assert_snapshot!(h.text());
}
