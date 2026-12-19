mod common;

use std::time::Duration;

use common::*;
use crossterm::event::KeyCode;
use whosgot_core::model::{ListenerId, Snapshot};
use whosgot_core::stop::{StopOptions, UnitOutcome};
use whosgot_tui::{Command, Event};

fn h() -> H {
    H::new("laptop", (100, 30))
}

/// A copy of the listener with a new port and id, as a row that appeared.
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

fn without(snap: &Snapshot, port: u16) -> Snapshot {
    let mut s = snap.clone();
    s.listeners.retain(|l| l.port != port);
    s
}

#[test]
fn cursor_follows_listener_when_row_inserted_above() {
    let mut h = h();
    h.go_to(3210);
    let id = h.id_of(3210);
    assert_eq!(h.app.cursor_id(), Some(id.as_str()));
    let new = clone_as(&h.snap, 3000, 2999);
    h.apply(new);
    assert_eq!(h.app.cursor_id(), Some(id.as_str()));
    assert!(h.app.visible_ids()[0].starts_with("tcp:2999:"));
}

#[test]
fn gone_row_cannot_be_stopped() {
    let mut h = h();
    h.go_to(3210);
    let id = h.id_of(3210);
    let new = without(&h.snap, 3210);
    h.apply(new);
    // The row stays, marked gone, with the cursor on it.
    assert_eq!(h.app.cursor_id(), Some(id.as_str()));
    assert!(h.app.visible_ids().contains(&id));
    assert!(h.text().contains("3210"));
    assert!(h.key('x').is_empty());
    assert!(!h.app.dialog_open());
    assert!(h.key('o').is_empty());
    h.key(' ');
    assert!(h.app.marked().is_empty());
    // After 2 s it leaves and the cursor moves to the next row.
    h.tick(Duration::from_millis(2100));
    assert!(!h.app.visible_ids().contains(&id));
    assert!(
        h.app
            .cursor_id()
            .is_some_and(|c| c.starts_with("tcp:3211:"))
    );
}

#[test]
fn marks_survive_resort() {
    let mut h = h();
    h.go_to(3210);
    h.key(' ');
    h.go_to(3100);
    h.key(' ');
    let marked = h.app.marked();
    assert_eq!(marked.len(), 2);
    let before = h.app.visible_ids();
    h.keys("spsp");
    assert_ne!(
        before,
        h.app.visible_ids(),
        "port sort reversed changes the order"
    );
    assert_eq!(h.app.marked(), marked);
    h.keys("su");
    assert_eq!(h.app.marked(), marked);
    // x acts on all marked rows.
    let Some(Command::PlanStop(_, ids, _)) = h.key('x').into_iter().next() else {
        panic!("no plan request");
    };
    assert_eq!(ids.len(), 2);
}

#[test]
fn stop_dialog_freezes_target() {
    let mut h = h();
    h.go_to(3210);
    let id = h.id_of(3210);
    h.open_stop('x');
    assert_eq!(h.app.dialog_targets(), Some(vec![ListenerId(id.clone())]));
    // A row appears above, the cursor keys do nothing to the dialog.
    let new = clone_as(&h.snap, 3000, 2999);
    h.apply(new);
    h.key('j');
    assert_eq!(h.app.dialog_targets(), Some(vec![ListenerId(id.clone())]));
    let cmds = h.key('y');
    let Some(Command::ExecuteStop(plan)) = cmds.into_iter().next() else {
        panic!("y did not confirm");
    };
    assert_eq!(plan.units.len(), 1);
    assert_eq!(plan.units[0].target.0, id);
    assert!(!h.app.dialog_open());
    // The row shows `stopping` while the stop runs.
    assert!(h.text().contains("stopping"));
}

#[test]
fn changed_target_forces_new_confirmation() {
    let mut h = h();
    h.go_to(3210);
    let id = ListenerId(h.id_of(3210));
    h.open_stop('x');
    assert!(!h.app.dialog_changed());
    // The listener on 3210 is now a different process: the old id is gone.
    let mut new = without(&h.snap, 3210);
    let mut l = h.listener(3210);
    l.id = ListenerId("tcp:3210:99999:1".into());
    l.process = l
        .process
        .map(|k| whosgot_core::model::ProcKey { pid: 99999, ..k });
    new.listeners.push(l);
    let cmds = h.apply(new);
    assert!(matches!(cmds.first(), Some(Command::PlanStop(_, ids, _)) if ids == &vec![id.clone()]));
    assert!(h.app.dialog_changed());
    // `y` does nothing until the new plan is shown.
    assert!(h.key('y').is_empty());
    // The old listener is gone, so the new plan refuses and says so.
    h.plan(std::slice::from_ref(&id), &StopOptions::default());
    assert!(h.app.dialog_changed());
    assert!(h.text().contains("no longer present"), "{}", h.text());
    assert!(h.key('y').is_empty());
}

#[test]
fn expired_plan_is_planned_again() {
    let mut h = h();
    h.go_to(3210);
    h.open_stop('x');
    // The next snapshot is later than the plan's 60 s lifetime.
    let mut later = h.snap.as_ref().clone();
    later.taken_at += Duration::from_secs(61);
    let cmds = h.apply(later);
    assert!(matches!(cmds.first(), Some(Command::PlanStop(..))));
    assert!(h.key('y').is_empty());
    // The new plan arrives; the dialog says the target changed and `y` confirms it again.
    let Some(Command::PlanStop(_, ids, o)) = cmds.into_iter().next() else {
        panic!("no re-plan");
    };
    h.plan(&ids, &o);
    assert!(
        h.text().contains("This changed since you were asked"),
        "{}",
        h.text()
    );
    assert!(matches!(h.key('y').first(), Some(Command::ExecuteStop(_))));
}

#[test]
fn stale_plan_outcome_reopens_the_dialog() {
    let mut h = h();
    h.go_to(3210);
    h.open_stop('x');
    let Some(Command::ExecuteStop(plan)) = h.key('y').into_iter().next() else {
        panic!("no execute");
    };
    let report = whosgot_core::stop::StopReport {
        units: vec![UnitOutcome::StalePlan],
        free: Vec::new(),
        log_error: None,
    };
    let cmds = h.app.handle(Event::StopFinished(plan, report));
    assert!(matches!(cmds.first(), Some(Command::PlanStop(..))));
    assert!(h.app.dialog_open() && h.app.dialog_changed());
    assert!(h.key('y').is_empty());
}

#[test]
fn three_keys_to_stop() {
    let mut h = h();
    let first = h.key('j');
    assert!(first.is_empty());
    let cmds = h.open_stop('x');
    assert!(cmds.is_empty());
    let cmds = h.key('y');
    assert!(matches!(cmds.as_slice(), [Command::ExecuteStop(_)]));
}

#[test]
fn unchanged_snapshot_triggers_no_redraw() {
    let mut h = h();
    assert!(h.app.take_dirty());
    assert!(!h.app.take_dirty());
    let same = h.snap.as_ref().clone();
    h.apply(same);
    assert!(!h.app.take_dirty(), "same snapshot, nothing to draw");
    h.tick(Duration::from_secs(1));
    assert!(!h.app.take_dirty());
    // A changed connection count does redraw.
    let mut busier = h.snap.as_ref().clone();
    busier.listeners[2].activity.connections = Some(9);
    let id = busier.listeners[2].id.clone();
    let delta = whosgot_core::model::SnapshotDelta {
        changed: vec![id],
        ..Default::default()
    };
    h.app.apply_snapshot(std::sync::Arc::new(busier), delta);
    assert!(h.app.take_dirty());
}

#[test]
fn details_pane_redraws_when_the_selected_rows_cpu_changes() {
    let mut h = h();
    h.go_to(3210);
    let id = h.app.cursor_id().unwrap().to_string();
    let pid = h
        .snap
        .listeners
        .iter()
        .find(|l| l.id.0 == id)
        .and_then(|l| l.process)
        .unwrap()
        .pid;
    let mut hotter = h.snap.as_ref().clone();
    let busy = |s: &mut whosgot_core::model::Snapshot, pct| {
        for p in s.processes.iter_mut().filter(|p| p.key.pid == pid) {
            p.cpu_percent = Some(pct);
        }
    };
    busy(&mut hotter, 42.0);
    h.apply(hotter.clone());
    h.app.take_dirty();
    busy(&mut hotter, 43.0);
    h.apply(hotter);
    assert!(h.app.take_dirty(), "the details pane shows the new CPU");
    // Another row's CPU is not on screen.
    let mut other = h.snap.as_ref().clone();
    for p in other.processes.iter_mut().filter(|p| p.key.pid != pid) {
        p.cpu_percent = Some(77.0);
    }
    h.apply(other);
    assert!(!h.app.take_dirty());
}

#[test]
fn refusal_dialog_has_no_confirm_key() {
    let mut h = h();
    h.key('a');
    h.go_to(41055);
    h.open_stop('x');
    assert!(h.app.dialog_open());
    assert!(h.key('y').is_empty(), "a refused plan cannot be confirmed");
    assert!(h.app.dialog_open());
    let t = h.text();
    assert!(t.contains("Cannot stop 41055"), "{t}");
    assert!(!t.contains("y stop"), "{t}");
    h.key('n');
    assert!(!h.app.dialog_open());
}

#[test]
fn force_key_plans_again_and_still_needs_y() {
    let mut h = h();
    h.go_to(3210);
    h.open_stop('x');
    let cmds = h.key('f');
    let Some(Command::PlanStop(_, ids, o)) = cmds.into_iter().next() else {
        panic!("no re-plan");
    };
    assert!(o.force);
    assert!(h.key('y').is_empty(), "waiting for the new plan");
    h.plan(&ids, &o);
    assert!(h.text().contains("(SIGKILL)"));
    assert!(matches!(h.key('y').first(), Some(Command::ExecuteStop(p)) if p.options.force));
}

#[test]
fn big_x_opens_with_force_preselected_and_enter_cancels() {
    let mut h = h();
    h.go_to(3210);
    let cmds = h.key('X');
    assert!(matches!(&cmds[..], [Command::PlanStop(_, _, o)] if o.force));
    h.code(KeyCode::Enter);
    assert!(!h.app.dialog_open());
}

#[test]
fn filter_narrows_and_escape_clears() {
    let mut h = h();
    let all = h.app.visible_ids().len();
    h.key('/');
    h.keys("origin:claude");
    h.code(KeyCode::Enter);
    let narrowed = h.app.visible_ids();
    assert_eq!(narrowed.len(), 2, "{narrowed:?}");
    assert!(h.text().contains("2 of 11 ports"));
    h.code(KeyCode::Esc);
    assert_eq!(h.app.visible_ids().len(), all);
    // A filter that names hidden rows includes them.
    h.key('/');
    h.keys("is:hidden");
    assert_eq!(h.app.visible_ids().len(), 2);
}

#[test]
fn quick_filter_and_bad_query() {
    let mut h = h();
    h.keys("fs");
    assert_eq!(h.app.filter_text(), "is:stale");
    h.keys("f0");
    assert_eq!(h.app.filter_text(), "");
    h.key('/');
    h.keys("is:bogus");
    assert!(h.text().contains("filter error"), "{}", h.text());
}

#[test]
fn live_sorts_hold_still_between_user_actions() {
    let mut h = h();
    h.keys("sc");
    let before = h.app.visible_ids();
    let mut busier = h.snap.as_ref().clone();
    for l in &mut busier.listeners {
        l.activity.connections = Some(100 - u32::from(l.port % 100));
    }
    h.apply(busier);
    assert_eq!(h.app.visible_ids(), before, "no re-sort on a tick");
    h.tick(Duration::from_secs(11));
    assert_ne!(h.app.visible_ids(), before, "re-sorts after 10 s");
}

#[test]
fn mouse_click_selects_header_sorts_and_double_click_opens_the_actions() {
    let mut h = h();
    // Row area starts at y = 3; the third row is 3100.
    h.app.handle(click(10, 5));
    assert!(
        h.app
            .cursor_id()
            .is_some_and(|c| c.starts_with("tcp:3100:"))
    );
    // A click on PORT sorts by it, the next one reverses that.
    let before = h.app.visible_ids();
    let t = h.text();
    let port = t.lines().nth(2).unwrap().find("PORT").unwrap() as u16;
    h.app.handle(click(port, 2));
    h.app.handle(click(port, 2));
    assert_ne!(
        before,
        h.app.visible_ids(),
        "clicking PORT reverses the sort"
    );
    h.tick(Duration::from_secs(1));
    h.app.handle(click(10, 5));
    h.app.handle(click(10, 5));
    assert!(h.text().contains("What to do with"), "{}", h.text());
}

#[test]
fn grouped_views_fold_and_stop_a_group() {
    let mut h = H::with("laptop", (100, 30), opts(), true);
    h.key('2');
    assert!(h.text().contains("shop-web"));
    // Cursor on the first group header: x plans every listener of the group.
    h.keys("gjj");
    let cmds = h.key('x');
    let Some(Command::PlanStop(_, ids, _)) = cmds.into_iter().next() else {
        panic!("no plan");
    };
    assert_eq!(ids.len(), 5, "the shop group has five listeners: {ids:?}");
    h.key('n');
    // Folding keeps the group header.
    h.key('h');
    let t = h.text();
    assert!(t.contains("5 ports, network"), "{t}");
    h.key('3');
    assert!(h.text().contains("Claude Code"));
}

#[test]
fn view_keys_and_help_and_menus_close_with_escape() {
    let mut h = h();
    for k in ['?', 's', 'f', 'y'] {
        h.key(k);
        h.code(KeyCode::Esc);
        assert!(!h.app.dialog_open());
        assert!(h.key('j').is_empty(), "back on the table after {k}");
    }
    // `q` closes a list instead of quitting. In the key list it is a letter like the others.
    h.key('s');
    assert!(h.key('q').is_empty());
    h.key('?');
    assert!(h.key('q').is_empty());
    h.code(KeyCode::Esc);
    assert!(matches!(h.key('q').as_slice(), [Command::Quit]));
}

#[test]
fn copy_menu_emits_text_and_open_emits_url() {
    let mut h = h();
    h.go_to(3210);
    let cmds = h.keys("yp");
    assert_eq!(cmds, vec![Command::Copy("3210".into())]);
    h.keys("yk");
    let cmds = h.keys("yk");
    assert_eq!(cmds, vec![Command::Copy("whosgot stop 3210".into())]);
    let cmds = h.key('o');
    assert!(matches!(cmds.as_slice(), [Command::Open(u)] if u.starts_with("http")));
}

#[test]
fn pause_mouse_and_refresh_become_commands() {
    let mut h = h();
    assert_eq!(h.key('P'), vec![Command::Pause(true)]);
    assert_eq!(h.key('m'), vec![Command::Mouse(false)]);
    assert_eq!(h.key('R'), vec![Command::Refresh]);
    assert_eq!(h.app.handle(Event::Focus(false)), vec![Command::Slow(true)]);
    assert_eq!(
        h.app.handle(Event::Focus(true)),
        vec![Command::Slow(false), Command::Refresh]
    );
}

#[test]
fn nothing_is_drawn_while_unfocused_and_focus_catches_up() {
    let mut h = h();
    h.app.take_dirty();
    h.app.handle(Event::Focus(false));
    h.app.handle(Event::Resize(120, 40));
    assert!(!h.app.take_dirty(), "drew while unfocused");
    h.app.handle(Event::Focus(true));
    assert!(h.app.take_dirty());
    // A key press means the terminal has focus, even without a focus report.
    h.app.handle(Event::Focus(false));
    h.key('j');
    assert!(h.app.take_dirty());
}

#[test]
fn stop_refused_and_explained_when_config_is_broken() {
    // The binary's fallback for an unreadable config: defaults with the protect list unknown.
    let opts = whosgot_tui::TuiOptions {
        config_error: Some("config.toml line 3: expected `=`".into()),
        ..opts()
    };
    let mut h = H::with("laptop", (120, 30), opts, false);
    let cfg = whosgot_core::config::Config {
        protect_invalid: true,
        ..Default::default()
    };
    h.engine = engine_with("laptop", cfg);
    assert!(h.text().contains("Config not used"), "{}", h.text());
    h.go_to(3210);
    h.open_stop('x');
    assert!(h.app.dialog_open());
    assert!(h.text().contains("could not be read"), "{}", h.text());
    let cmds = h.key('y');
    assert!(
        !cmds.iter().any(|c| matches!(c, Command::ExecuteStop(_))),
        "{cmds:?}"
    );
}

#[test]
fn a_footer_hint_runs_its_key_when_clicked() {
    let mut h = h();
    let text = h.text();
    let footer = text.lines().last().unwrap().to_string();
    let at = |hint: &str| footer.find(hint).unwrap() as u16 + 1;
    h.app.handle(click(at("? all keys"), 29));
    assert!(h.text().contains("Find a key"), "{}", h.text());
    h.code(KeyCode::Esc);
    let cmds = h.app.handle(click(at("x stop"), 29));
    assert!(matches!(cmds.as_slice(), [Command::PlanStop(..)]));
}

#[test]
fn details_pane_says_what_a_stop_would_do() {
    let mut h = h();
    h.go_to(3210);
    let me = tui_caller();
    let forced = whosgot_core::engine::Caller {
        force: true,
        ..me.clone()
    };
    let hints = h
        .snap
        .listeners
        .iter()
        .map(|l| {
            let hint = whosgot_tui::stop_hint(&h.engine, &h.snap, l, &me, &forced);
            (l.id.clone(), hint)
        })
        .collect();
    h.app.handle(Event::StopHints(hints));
    h.app.handle(Event::Resize(120, 35));
    let t = h.text();
    assert!(t.contains("x stops the process"), "{t}");
}
