//! Fix round 1: port grouping, elevation, suspend and signals, a dead engine, the HTTP probe,
//! staged first paint, refusal wording and stale plans.

mod common;

use std::time::Duration;

use common::*;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
use whosgot_core::engine::{Caller, CallerKind};
use whosgot_core::model::{ListenerId, ServiceManager, ServiceUnit, Snapshot, Uid};
use whosgot_core::stop::{Refusal, RefusalCode, StopOptions, StopReport, UnitOutcome};
use whosgot_tui::{Command, Event, HttpProbe, ProbeReply, TuiOptions};

fn h() -> H {
    H::new("laptop", (100, 30))
}

fn clone_as(snap: &Snapshot, from: u16, port: u16) -> Snapshot {
    let mut s = snap.clone();
    let mut l = s
        .listeners
        .iter()
        .find(|l| l.port == from)
        .cloned()
        .expect("listener");
    l.port = port;
    l.id = ListenerId(format!("tcp:{port}:c:feedbeef"));
    s.listeners.push(l);
    s
}

fn ports(h: &H) -> Vec<u16> {
    h.app
        .visible_ids()
        .iter()
        .map(|id| id.split(':').nth(1).expect("port").parse().expect("number"))
        .collect()
}

fn ctrl(c: char) -> Event {
    Event::Key(KeyEvent {
        code: KeyCode::Char(c),
        modifiers: KeyModifiers::CONTROL,
        kind: KeyEventKind::Press,
        state: KeyEventState::NONE,
    })
}

/// Port 3773 belongs to another user.
fn other_user(h: &mut H) {
    let mut s = h.snap.as_ref().clone();
    for p in &mut s.processes {
        if p.key.pid == 2400 {
            p.uid = Some(Uid("1001".into()));
            p.user = Some("postgres".into());
        }
    }
    for l in &mut s.listeners {
        if l.port == 3773 {
            l.owner_uid = Some(Uid("1001".into()));
        }
    }
    h.apply(s);
}

fn last_line(h: &H) -> String {
    h.text().lines().last().unwrap_or_default().to_string()
}

// ------------------------------------------------------------------ 1: +N

#[test]
fn one_process_with_several_ports_is_one_row() {
    let mut h = h();
    let s = clone_as(&clone_as(&h.snap, 3100, 3101), 3100, 41234);
    h.apply(s);
    let p = ports(&h);
    assert!(
        p.contains(&3100) && !p.contains(&3101) && !p.contains(&41234),
        "{p:?}"
    );
    let t = h.text();
    assert!(t.contains("+2 ports"), "{t}");
    // Only that row has a count.
    assert_eq!(t.matches(" ports").count(), 2, "{t}");
}

#[test]
fn l_expands_and_h_collapses_the_extra_ports() {
    let mut h = h();
    let s = clone_as(&clone_as(&h.snap, 3100, 3101), 3100, 41234);
    h.apply(s);
    h.go_to(3100);
    h.key('l');
    let p = ports(&h);
    let at = p.iter().position(|x| *x == 3100).expect("3100");
    assert_eq!(&p[at..at + 3], &[3100, 3101, 41234], "{p:?}");
    // From an expanded member, `h` collapses and the cursor lands on the main row.
    h.go_to(41234);
    h.key('h');
    assert!(!ports(&h).contains(&41234));
    assert_eq!(h.app.cursor_id(), Some(h.id_of(3100).as_str()));
}

#[test]
fn the_main_row_is_the_lowest_port_that_is_not_ephemeral() {
    let mut h = h();
    let s = clone_as(&clone_as(&h.snap, 3100, 3101), 3100, 41234);
    h.apply(s);
    // Descending order puts the ephemeral port first, yet it stays folded into 3100.
    h.keys("spsp");
    let p = ports(&h);
    assert!(
        p.contains(&3100) && !p.contains(&41234) && !p.contains(&3101),
        "{p:?}"
    );
}

// ------------------------------------------------------------------ 2: elevation

#[test]
fn e_asks_first_and_y_requests_the_restart() {
    let mut h = h();
    assert!(h.key('e').is_empty());
    assert!(h.text().contains("Restart whosgot"), "{}", h.text());
    assert!(h.key('n').is_empty());
    assert!(!h.text().contains("Restart whosgot"));
    h.key('e');
    assert_eq!(h.key('y'), vec![Command::Elevate]);
}

#[test]
fn e_when_already_elevated_says_so() {
    let mut h = h();
    let mut s = h.snap.as_ref().clone();
    s.host.elevated = true;
    h.apply(s);
    assert!(h.key('e').is_empty());
    assert!(
        h.app
            .status_text()
            .is_some_and(|t| t.contains("already elevated"))
    );
}

#[test]
fn e_in_a_refusal_dialog_leads_to_the_same_question() {
    let mut h = h();
    other_user(&mut h);
    h.go_to(3773);
    h.open_stop('x');
    assert!(
        h.text().contains("e restart whosgot elevated"),
        "{}",
        h.text()
    );
    h.key('e');
    assert!(!h.app.dialog_open());
    assert!(h.text().contains("Restart whosgot"));
    assert_eq!(h.key('y'), vec![Command::Elevate]);
}

#[test]
fn elevated_tui_stops_other_users_but_never_a_boundary_process() {
    let mut h = h();
    other_user(&mut h);
    h.key('a');
    let elevated = Caller {
        kind: CallerKind::Tui,
        elevated: true,
        force: false,
    };
    let other = ListenerId(h.id_of(3773));
    let plan = h.engine.plan_stop(
        &h.snap,
        std::slice::from_ref(&other),
        &StopOptions::default(),
        &elevated,
    );
    assert!(plan.units.iter().all(|u| u.refusal.is_none()), "{plan:?}");
    // Not elevated: refused as another user's.
    let plain = h
        .engine
        .plan_stop(&h.snap, &[other], &StopOptions::default(), &tui_caller());
    assert!(plain.units.iter().any(|u| {
        u.refusal
            .as_ref()
            .is_some_and(|r| r.code == RefusalCode::OtherUser)
    }));
    // The claude process on 41055 is a boundary: elevation changes nothing.
    let boundary = ListenerId(h.id_of(41055));
    let plan = h
        .engine
        .plan_stop(&h.snap, &[boundary], &StopOptions::default(), &elevated);
    assert!(plan.units.iter().all(|u| {
        u.refusal
            .as_ref()
            .is_some_and(|r| r.code == RefusalCode::Boundary)
    }));
    // The dialog of the elevated plan offers `y stop`.
    h.go_to(3773);
    h.key('x');
    h.plan_as(
        &[ListenerId(h.id_of(3773))],
        &StopOptions::default(),
        &elevated,
    );
    assert!(h.text().contains("y stop"), "{}", h.text());
}

// ------------------------------------------------------------------ 3: suspend and signals

#[test]
fn ctrl_z_suspends_from_anywhere() {
    let mut h = h();
    assert_eq!(h.app.handle(ctrl('z')), vec![Command::Suspend]);
    h.key('/');
    assert_eq!(h.app.handle(ctrl('z')), vec![Command::Suspend]);
    h.code(KeyCode::Esc);
    h.open_stop('x');
    assert_eq!(h.app.handle(ctrl('z')), vec![Command::Suspend]);
    assert!(
        h.app.dialog_open(),
        "suspending leaves the dialog as it was"
    );
}

#[test]
fn a_termination_signal_quits() {
    let mut h = h();
    assert_eq!(h.app.handle(Event::Signal(15)), vec![Command::Quit]);
}

// ------------------------------------------------------------------ 4: dead engine

#[test]
fn a_probe_error_shows_in_the_footer_while_rows_stay() {
    let mut h = h();
    h.app
        .handle(Event::EngineError("netlink was refused".into()));
    let t = h.text();
    assert!(last_line(&h).contains("netlink was refused"), "{t}");
    assert!(t.contains("3210"), "rows stay on screen");
    // The next good snapshot clears it.
    let s = h.snap.as_ref().clone();
    h.apply(s);
    assert!(!last_line(&h).contains("netlink"));
}

#[test]
fn warn_diagnostics_are_counted_in_the_footer() {
    let mut h = h();
    let mut s = h.snap.as_ref().clone();
    s.diagnostics.push(whosgot_core::raw::Diagnostic {
        code: "docker-unreachable".into(),
        level: whosgot_core::raw::DiagLevel::Warn,
        message: "Docker is not running.".into(),
        hint: None,
    });
    h.apply(s);
    assert!(last_line(&h).contains("1 warning"), "{}", last_line(&h));
}

#[test]
fn a_row_does_not_stay_stopping_when_no_answer_comes() {
    let mut h = h();
    h.go_to(3210);
    h.open_stop('x');
    h.key('y');
    assert!(h.text().contains("stopping"));
    h.tick(Duration::from_secs(60));
    let t = h.text();
    assert!(!t.contains("stopping"), "{t}");
    assert!(
        h.app.status_text().is_some_and(|s| s.contains("3210")),
        "{:?}",
        h.app.status_text()
    );
}

// ------------------------------------------------------------------ 5: HTTP probe

fn probing(reply: Result<ProbeReply, String>) -> H {
    let opts = TuiOptions {
        http_probe: Some(HttpProbe::new(move |_| reply.clone())),
        ..opts()
    };
    H::with("laptop", (100, 30), opts, false)
}

#[test]
fn p_probes_the_row_and_shows_the_answer_in_details() {
    let mut h = probing(Ok(ProbeReply {
        status: 200,
        server: Some("nginx".into()),
        title: Some("Shop \u{1b}[31mdev".into()),
    }));
    h.go_to(3210);
    let id = h.id_of(3210);
    assert_eq!(h.key('p'), vec![Command::Probe(id.clone(), 3210)]);
    assert!(h.app.status_text().is_some_and(|s| s.contains("Probing")));
    h.app.handle(Event::Probed(
        id,
        Ok(ProbeReply {
            status: 200,
            server: Some("nginx".into()),
            title: Some("Shop \u{1b}[31mdev".into()),
        }),
    ));
    assert!(h.app.status_text().is_some_and(|s| s.contains("200")));
    h.app.handle(Event::Resize(120, 35));
    let t = h.text();
    assert!(
        t.contains("http ") && t.contains("200") && t.contains("nginx"),
        "{t}"
    );
    assert!(!t.contains('\u{1b}'), "server text is sanitized");
}

#[test]
fn a_failed_probe_says_so() {
    let mut h = probing(Err("connection refused".into()));
    h.go_to(3210);
    let id = h.id_of(3210);
    h.key('p');
    h.app
        .handle(Event::Probed(id, Err("connection refused".into())));
    assert!(
        h.app
            .status_text()
            .is_some_and(|s| s.contains("no HTTP answer")),
        "{:?}",
        h.app.status_text()
    );
}

#[test]
fn p_without_a_probe_function_is_explained() {
    let mut h = h();
    h.go_to(3210);
    assert!(h.key('p').is_empty());
    assert!(
        h.app
            .status_text()
            .is_some_and(|s| s.contains("not available"))
    );
}

// ------------------------------------------------------------------ 6: staged first paint

#[test]
fn unloaded_cells_show_an_ellipsis_and_then_the_value() {
    let mut h = h();
    h.app.handle(Event::Staging(true));
    let line = h
        .text()
        .lines()
        .find(|l| l.contains("3210"))
        .expect("row")
        .to_string();
    assert!(line.contains('\u{2026}'), "{line}");
    assert!(!line.contains("Next.js"), "{line}");
    h.app.handle(Event::Staging(false));
    let line = h
        .text()
        .lines()
        .find(|l| l.contains("3210"))
        .expect("row")
        .to_string();
    assert!(
        !line.contains('\u{2026}') && line.contains("Next.js"),
        "{line}"
    );
}

#[test]
fn ascii_ellipsis_is_a_dot() {
    let opts = TuiOptions {
        ascii: true,
        ..opts()
    };
    let mut h = H::with("laptop", (100, 30), opts, false);
    h.app.handle(Event::Staging(true));
    let line = h
        .text()
        .lines()
        .find(|l| l.contains("3210"))
        .expect("row")
        .to_string();
    assert!(!line.contains('\u{2026}') && line.contains(" . "), "{line}");
}

#[test]
fn unknown_state_and_connections_are_blank() {
    let mut h = H::new("restricted", (100, 30));
    h.key('a');
    let t = h.text();
    let line = t.lines().find(|l| l.contains("4000")).expect("row");
    assert!(!line.trim_end().ends_with('-'), "{line}");
}

// ------------------------------------------------------------------ 7: refusal wording

#[test]
fn no_refusal_in_the_tui_mentions_a_cli_flag() {
    let mut h = h();
    other_user(&mut h);
    h.go_to(3773);
    h.open_stop('x');
    let t = h.text();
    assert!(!t.contains("--"), "{t}");
    // An outcome from the executor is reworded too.
    h.key('n');
    h.go_to(3210);
    h.open_stop('x');
    let Some(Command::ExecuteStop(plan)) = h.key('y').into_iter().next() else {
        panic!("no execute");
    };
    let report = StopReport {
        units: vec![UnitOutcome::Refused(Refusal {
            code: RefusalCode::NeedsElevation,
            message: "The system refused to signal next-server. Re-run with --elevate.".into(),
        })],
        free: Vec::new(),
        log_error: None,
    };
    h.app.handle(Event::StopFinished(plan, report));
    let s = h.app.status_text().expect("status").to_string();
    assert!(!s.contains("--"), "{s}");
    assert!(s.contains("elevated"), "{s}");
}

#[test]
fn a_service_managed_refusal_offers_the_stop_command_to_copy() {
    let mut h = h();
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
    let t = h.text();
    assert!(
        t.contains("Use: sudo systemctl stop postgresql.service"),
        "{t}"
    );
    assert!(!t.contains("--"), "{t}");
    assert_eq!(
        h.key('y'),
        vec![Command::Copy(
            "sudo systemctl stop postgresql.service".into()
        )]
    );
}

// ------------------------------------------------------------------ 8: stale plans

#[test]
fn a_plan_for_an_older_request_is_ignored() {
    let mut h = h();
    h.go_to(3210);
    let ids = vec![ListenerId(h.id_of(3210))];
    let first_cmds = h.key('x');
    let Some(Command::PlanStop(first, ..)) = first_cmds.into_iter().next() else {
        panic!("no plan request");
    };
    let old = h
        .engine
        .plan_stop(&h.snap, &ids, &StopOptions::default(), &tui_caller());
    h.app
        .handle(Event::Planned(first, old.clone(), h.snap.clone()));
    // `f` plans again; the first answer arrives a second time, late.
    let Some(Command::PlanStop(second, ..)) = h.key('f').into_iter().next() else {
        panic!("no second request");
    };
    assert!(second > first);
    h.app.handle(Event::Planned(first, old, h.snap.clone()));
    assert!(
        h.key('y').is_empty(),
        "the late answer must not make the dialog confirmable"
    );
    let forced = StopOptions {
        force: true,
        ..StopOptions::default()
    };
    let new = h.engine.plan_stop(&h.snap, &ids, &forced, &tui_caller());
    h.app.handle(Event::Planned(second, new, h.snap.clone()));
    let Some(Command::ExecuteStop(plan)) = h.key('y').into_iter().next() else {
        panic!("the current plan is confirmable");
    };
    assert!(
        plan.options.force,
        "the executed plan is the answer to the latest request"
    );
}
