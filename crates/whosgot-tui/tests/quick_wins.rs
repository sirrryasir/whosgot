//! The small fixes of the TUI study: what a filter says about hidden rows, the footer and the
//! header at every width, the selected row, results that name the port.

mod common;

use common::*;
use crossterm::event::KeyCode;
use ratatui::style::{Color, Modifier};
use whosgot_core::model::Snapshot;
use whosgot_core::stop::{StopReport, UnitOutcome};
use whosgot_tui::{Command, Event};

fn h() -> H {
    H::with("laptop", (100, 30), opts(), true)
}

fn footer(h: &H) -> String {
    h.text().lines().last().unwrap().to_string()
}

fn header(h: &H) -> String {
    h.text().lines().next().unwrap().to_string()
}

fn hide(s: &mut Snapshot, port: u16) {
    for l in s.listeners.iter_mut().filter(|l| l.port == port) {
        l.hidden_by_default = true;
    }
}

#[test]
fn a_hidden_match_is_not_reported_as_no_match() {
    let mut h = h();
    let mut s = h.snap.as_ref().clone();
    hide(&mut s, 3210);
    h.apply(s);
    h.key('/');
    h.keys("3210");
    let t = h.text();
    assert!(t.contains("1 hidden listener matches `3210`."), "{t}");
    // `a` is still a letter of the filter here.
    assert!(t.contains("Press enter, then a, to show it."), "{t}");
    assert!(!t.contains("No listeners match"), "{t}");
    h.code(KeyCode::Enter);
    assert!(h.text().contains("Press a to show it."), "{}", h.text());
    h.key('a');
    assert_eq!(h.app.visible_ids(), [h.id_of(3210)]);
    // Some rows match and some hidden ones do too: the header says so.
    h.key('a');
    h.code(KeyCode::Esc);
    h.key('/');
    h.keys("port:3210-3212");
    assert!(header(&h).contains("1 hidden match"), "{}", header(&h));
}

#[test]
fn a_filter_with_every_row_hidden_still_talks_about_the_filter() {
    let mut h = h();
    let mut s = h.snap.as_ref().clone();
    s.listeners
        .iter_mut()
        .for_each(|l| l.hidden_by_default = true);
    h.apply(s);
    h.key('/');
    h.keys("9999");
    assert!(
        h.text().contains("No listeners match `9999`"),
        "{}",
        h.text()
    );
}

#[test]
fn the_empty_state_says_what_hides_the_rows() {
    let mut h = h();
    let mut s = h.snap.as_ref().clone();
    s.listeners
        .iter_mut()
        .for_each(|l| l.hidden_by_default = true);
    h.apply(s);
    let t = h.text();
    // 11 rows that only a config can hide, and the scenario's own hidden rows.
    assert!(
        t.contains("16 listeners are hidden: 5 system or tool-internal, 11 by your config."),
        "{t}"
    );
}

#[test]
fn help_stays_in_the_footer_at_every_width() {
    for w in 40..=140 {
        for (name, warn) in [("laptop", false), ("laptop", true), ("restricted", false)] {
            let mut h = H::new(name, (w, 24));
            if warn {
                let mut s = h.snap.as_ref().clone();
                s.diagnostics.push(whosgot_core::raw::Diagnostic {
                    level: whosgot_core::raw::DiagLevel::Warn,
                    code: "x".into(),
                    message: "x".into(),
                    hint: None,
                });
                h.apply(s);
            }
            h.key('a');
            for view in ['1', '2'] {
                h.key(view);
                let f = footer(&h);
                assert!(f.contains("? all keys"), "{name} {w}: {f}");
                assert!(f.contains("/ find"), "{name} {w}: {f}");
            }
            h.code(KeyCode::Tab);
            assert!(
                footer(&h).contains("? all keys"),
                "{name} {w}: {}",
                footer(&h)
            );
        }
    }
}

#[test]
fn footer_keys_are_bold_and_labels_are_not() {
    let h = h();
    let buf = render_buf(&h.app, 100, 30);
    let x = footer(&h).find("x stop").unwrap() as u16;
    assert!(buf[(x, 29)].modifier.contains(Modifier::BOLD));
    assert!(buf[(x + 2, 29)].modifier.is_empty());
}

#[test]
fn the_elevation_note_sits_beside_the_hints() {
    let mut h = H::new("restricted", (100, 30));
    h.key('a');
    let f = footer(&h);
    assert!(f.contains("x stop") && f.contains("? all keys"), "{f}");
    assert!(f.ends_with("partly hidden by the OS (e)"), "{f}");
    // The row itself says it too.
    h.go_to(4000);
    let t = h.text();
    assert!(t.contains("The OS hides which process"), "{t}");
}

#[test]
fn the_exposed_count_is_the_last_to_leave_the_header() {
    for w in 40..=140 {
        let mut h = H::new("laptop", (w, 24));
        h.key('a');
        let t = header(&h);
        assert!(
            t.contains("5 on network") || t.contains("5 open to network"),
            "{w}: {t}"
        );
        assert!(!t.contains('\u{2026}'), "{w}: {t}");
    }
    // Nothing to say is not said.
    let t = header(&H::new("orphans", (120, 24)));
    assert!(!t.contains("network") && !t.contains(" 0 "), "{t}");
}

/// Modifiers and colours of one screen row, without repeats.
fn looks(h: &H, w: u16, y: u16) -> Vec<(Color, Modifier)> {
    let buf = render_buf(&h.app, w, 30);
    let mut v: Vec<_> = (0..w)
        .map(|x| (buf[(x, y)].fg, buf[(x, y)].modifier))
        .collect();
    v.dedup();
    v
}

const BAR: (Color, Modifier) = (Color::Blue, Modifier::BOLD.union(Modifier::REVERSED));

#[test]
fn the_selected_row_has_one_style() {
    let mut h = h();
    // 3211 is open to the network (red), 3212 is in use (green) and gets marked (bold).
    h.go_to(3212);
    h.key(' ');
    for port in [3211, 3212] {
        h.go_to(port);
        let y = cursor_line(&h);
        assert_eq!(looks(&h, 100, y), [BAR]);
    }
    for view in ['2', '3'] {
        h.keys(&format!("{view}g"));
        assert_eq!(looks(&h, 100, 3), [BAR]);
    }
}

#[test]
fn a_gone_row_under_the_cursor_still_looks_gone() {
    let mut h = h();
    h.go_to(3100);
    let mut s = h.snap.as_ref().clone();
    s.listeners.retain(|l| l.port != 3100);
    h.apply(s);
    let want = BAR.1 | Modifier::CROSSED_OUT;
    let y = cursor_line(&h);
    assert_eq!(looks(&h, 100, y), [(Color::Blue, want)]);
}

#[test]
fn only_rules_and_quiet_dots_are_dim() {
    let dim = |h: &H, what: &str| {
        let (w, hh) = h.app.size();
        let buf = render_buf(&h.app, w, hh);
        for y in 0..hh {
            let text: String = (0..w)
                .filter(|x| {
                    let c = &buf[(*x, y)];
                    c.modifier.contains(Modifier::DIM) || c.fg == Color::DarkGray
                })
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect();
            let odd = text.trim_matches(|c| "-\u{2500}\u{2502}\u{25cb} ".contains(c));
            assert!(odd.is_empty(), "{what}, row {y}: {odd}");
        }
    };
    for (name, color) in [
        ("laptop", true),
        ("laptop", false),
        ("restricted", true),
        ("orphans", true),
    ] {
        let o = whosgot_tui::TuiOptions { color, ..opts() };
        let mut h = H::with(name, (140, 40), o, true);
        dim(&h, name);
        h.keys("a2");
        dim(&h, name);
        for menu in ['?', 's', 'f', 'y', 'e'] {
            h.key(menu);
            dim(&h, name);
            h.code(KeyCode::Esc);
        }
        h.key('1');
        h.open_stop('x');
        dim(&h, name);
    }
}

#[test]
fn numbers_end_in_the_same_column_and_columns_do_not_touch() {
    let mut h = H::with("laptop", (140, 30), opts(), true);
    h.keys("sp");
    let t = h.text();
    let lines: Vec<Vec<char>> = t
        .lines()
        .skip(2)
        .take(12)
        .map(|l| l.chars().collect())
        .collect();
    let head: String = lines[0].iter().collect();
    // The sorted column has its mark after the title.
    for title in ["PORT", "UP"] {
        let end = head.find(title).unwrap() + title.len();
        let end = end + usize::from(title == "PORT");
        for l in &lines {
            assert!(
                l[end - 1] != ' ' && l[end] == ' ' && l[end + 1] == ' ',
                "{title}\n{t}"
            );
        }
    }
}

#[test]
fn a_name_too_long_for_its_column_ends_in_an_ellipsis() {
    for w in 40..=200 {
        let mut h = H::with("laptop", (w, 24), opts(), true);
        let mut s = h.snap.as_ref().clone();
        for p in &mut s.projects {
            p.name = "a-project-with-a-name-that-never-ends".into();
        }
        h.apply(s);
        let t = h.text();
        let mut rows = t.lines().skip(3);
        let row = rows.find(|l| l.contains(" 3100 ")).unwrap();
        assert!(row.contains('\u{2026}'), "{w}: {row}");
        assert!(row.chars().count() <= w as usize, "{w}: {row}");
    }
}

#[test]
fn a_node_server_without_a_framework_shows_its_script() {
    let mut h = h();
    let mut s = h.snap.as_ref().clone();
    let l = s.listeners.iter_mut().find(|l| l.port == 3773).unwrap();
    l.framework = None;
    let key = l.process.unwrap();
    let p = s.processes.iter_mut().find(|p| p.key == key).unwrap();
    p.name = "node-MainThread".into();
    p.cmdline = Some(vec!["node".into(), "server.js".into()]);
    h.apply(s);
    let t = h.text();
    assert!(t.contains("node server.js"), "{t}");
    assert!(!t.contains("MainThread"), "{t}");
}

#[test]
fn every_key_can_be_reached_at_any_size() {
    for (w, height) in [(40, 8), (60, 20), (80, 24), (104, 30), (105, 24), (140, 40)] {
        let mut h = H::new("laptop", (w, height));
        h.key('?');
        let mut seen = h.text();
        for _ in 0..60 {
            h.code(KeyCode::Down);
            seen.push_str(&h.text());
        }
        for line in [
            "down, up",
            "stop (asks first)",
            "quit",
            "other devices can",
            "the OS hides some",
            "Config: ",
            "Version 0.1.0",
        ] {
            assert!(seen.contains(line), "{w}x{height}: {line}\n{}", h.text());
        }
        // Past the end it stays, so one step up shows.
        let end = h.text();
        h.code(KeyCode::Up);
        h.code(KeyCode::End);
        assert_eq!(h.text(), end);
        h.code(KeyCode::Esc);
        assert!(!h.text().contains("Find a key"), "{}", h.text());
    }
}

#[test]
fn the_key_list_filters_while_typing_and_runs_a_key() {
    let mut h = h();
    h.keys("?gro");
    let t = h.text();
    assert!(
        t.contains("group by project") && !t.contains("pause"),
        "{t}"
    );
    h.code(KeyCode::Enter);
    let t = h.text();
    assert!(!t.contains("Find a key") && t.contains("5 ports"), "{t}");
    // `x` from the list still asks first.
    h.keys("1?stop (asks");
    assert!(matches!(
        h.code(KeyCode::Enter).as_slice(),
        [Command::PlanStop(..)]
    ));
    h.code(KeyCode::Esc);
    // A line that only explains something, and no line at all, run nothing.
    for text in ["version", "zzz"] {
        h.keys(&format!("?{text}"));
        assert!(h.code(KeyCode::Enter).is_empty());
        assert!(h.text().contains("Find a key"));
        h.code(KeyCode::Esc);
    }
}

#[test]
fn enter_lists_what_can_be_done_and_runs_the_choice() {
    let mut h = h();
    h.go_to(3210);
    h.code(KeyCode::Enter);
    assert!(h.text().contains("What to do with 3210"), "{}", h.text());
    // The first line is stop: enter on it opens the question and confirms nothing.
    assert!(matches!(
        h.code(KeyCode::Enter).as_slice(),
        [Command::PlanStop(..)]
    ));
    assert!(h.app.dialog_open());
    h.code(KeyCode::Enter);
    assert!(!h.app.dialog_open(), "enter cancels");
    // Arrows reach the others, a letter runs at once.
    h.code(KeyCode::Enter);
    h.code(KeyCode::Down);
    h.key('j');
    assert!(matches!(
        h.code(KeyCode::Enter).as_slice(),
        [Command::Open(_)]
    ));
    h.code(KeyCode::Enter);
    assert!(matches!(h.key('o').as_slice(), [Command::Open(_)]));
}

/// Stops the marked rows (or the one under the cursor) with these outcomes.
fn finish(h: &mut H, outcomes: &[UnitOutcome]) -> String {
    h.open_stop('x');
    let plan = match h.key('y').pop() {
        Some(Command::ExecuteStop(p)) => p,
        c => panic!("no stop: {c:?}"),
    };
    assert_eq!(plan.units.len(), outcomes.len());
    let report = StopReport {
        units: outcomes.to_vec(),
        free: plan.units.iter().map(|u| u.ports.clone()).collect(),
        log_error: None,
    };
    h.app.handle(Event::StopFinished(plan, report));
    h.app.status_text().unwrap_or_default().to_string()
}

#[test]
fn stop_results_name_the_ports() {
    let mut h = h();
    h.go_to(3210);
    let m = finish(&mut h, &[UnitOutcome::Stopped]);
    assert_eq!(m, "Stopped 3210. The port is free.");
    for port in [3210, 3212] {
        h.go_to(port);
        h.key(' ');
    }
    let m = finish(&mut h, &[UnitOutcome::Stopped, UnitOutcome::AlreadyGone]);
    assert_eq!(m, "Stopped 3210, 3212. The ports are free.");
}

#[test]
fn stopping_several_says_the_total_first() {
    let mut h = H::with("laptop", (80, 24), opts(), true);
    for port in [3210, 3212, 3000] {
        h.go_to(port);
        h.key(' ');
    }
    h.open_stop('x');
    let t = h.text();
    let at = |s: &str| t.find(s).unwrap_or_else(|| panic!("{s}\n{t}"));
    assert!(
        at("Stops 3 ports (3000, 3210, 3212), 4 processes, 1 container") < at("Port 3000"),
        "{t}"
    );
    assert!(!t.contains("Total:"));
}

#[test]
fn a_refusal_for_a_hidden_process_offers_elevation() {
    let mut h = H::new("restricted", (100, 30));
    h.key('a');
    h.go_to(4000);
    h.open_stop('x');
    let t = h.text();
    assert!(
        t.contains("cannot see which process holds port 4000"),
        "{t}"
    );
    assert!(t.contains("e restart whosgot elevated"), "{t}");
    // `y` signals nothing here.
    assert!(h.key('y').is_empty());
    h.key('e');
    assert!(h.text().contains("Restart whosgot"), "{}", h.text());
    assert_eq!(h.key('y'), [Command::Elevate]);
}

#[test]
fn a_refusal_offers_no_elevation_when_that_cannot_help() {
    let mut h = H::new("restricted", (100, 30));
    h.key('a');
    h.go_to(4000);
    let cmds = h.key('x');
    let Some(Command::PlanStop(_, ids, o)) = cmds.into_iter().next() else {
        panic!("no plan request");
    };
    // The listener went away before the plan was made.
    let mut s = h.snap.as_ref().clone();
    s.listeners.retain(|l| l.port != 4000);
    h.apply(s);
    h.plan(&ids, &o);
    assert!(h.text().contains("no longer present"), "{}", h.text());
    assert!(
        !h.text().contains("restart whosgot elevated"),
        "{}",
        h.text()
    );
    h.code(KeyCode::Esc);
    // Already elevated.
    let mut h = H::new("restricted", (100, 30));
    let mut s = h.snap.as_ref().clone();
    s.host.elevated = true;
    h.apply(s);
    h.key('a');
    h.go_to(4000);
    h.open_stop('x');
    assert!(
        !h.text().contains("restart whosgot elevated"),
        "{}",
        h.text()
    );
}

#[test]
fn stop_mark_all_leaves_out_an_agents_helper_unless_all_rows_are_shown() {
    let mut h = h();
    let mut s = h.snap.as_ref().clone();
    let l = s.listeners.iter_mut().find(|l| l.port == 46363).unwrap();
    l.skip_in_bulk = true;
    h.apply(s);
    let planned = |h: &mut H| {
        let Some(Command::PlanStop(_, ids, _)) = h.key('x').into_iter().next() else {
            panic!("no plan request");
        };
        h.code(KeyCode::Esc);
        (ids.len(), ids.iter().any(|i| i.0.contains(":46363:")))
    };
    h.key('*');
    assert_eq!(planned(&mut h), (10, false));
    let m = h.app.status_text().unwrap_or_default().to_string();
    assert!(m.starts_with("Left out 1 listener"), "{m}");
    // By hand it joins the others.
    h.go_to(46363);
    h.key(' ');
    assert_eq!(planned(&mut h), (11, true));
    h.keys("**a*");
    assert!(planned(&mut h).1);
}

/// The laptop with a language server that claude started in shop-web, and nothing else of
/// claude's session on screen in the origin view when `alone`.
fn with_tool_row(alone: bool) -> H {
    let mut h = h();
    let mut s = h.snap.as_ref().clone();
    let mut l = h.listener(3212);
    l.port = 43117;
    l.id.0 = "tcp:43117:49900:1".into();
    l.skip_in_bulk = true;
    if alone {
        s.listeners.retain(|l| l.port != 3212);
    }
    s.listeners.push(l);
    h.apply(s);
    h
}

/// Puts the cursor on the header of the group that holds `port` and presses `x`.
fn stop_group_of(h: &mut H, port: u16) -> Option<Vec<String>> {
    h.go_to(port);
    for _ in 0..60 {
        if h.app.cursor_id().is_none() {
            break;
        }
        h.key('k');
    }
    assert!(h.app.cursor_id().is_none(), "on a group header");
    match h.key('x').into_iter().next() {
        Some(Command::PlanStop(_, ids, _)) => Some(ids.into_iter().map(|i| i.0).collect()),
        Some(c) => panic!("{c:?}"),
        None => None,
    }
}

#[test]
fn stop_group_leaves_out_an_agents_helper_unless_all_rows_are_shown() {
    for view in ['2', '3'] {
        let mut h = with_tool_row(false);
        h.key(view);
        let ids = stop_group_of(&mut h, 3212).expect("a plan");
        let has = |ids: &[String], p: &str| ids.iter().any(|i| i.contains(p));
        assert!(
            has(&ids, ":3212:") && !has(&ids, ":43117:"),
            "{view} {ids:?}"
        );
        let m = h.app.status_text().unwrap_or_default().to_string();
        assert!(m.starts_with("Left out 1 listener a tool started."), "{m}");
        h.code(KeyCode::Esc);
        // With all rows shown the group is everything in it.
        h.key('a');
        let ids = stop_group_of(&mut h, 3212).expect("a plan");
        assert!(
            has(&ids, ":3212:") && has(&ids, ":43117:"),
            "{view} {ids:?}"
        );
    }
}

#[test]
fn stop_group_of_only_helpers_opens_no_dialog() {
    let mut h = with_tool_row(true);
    h.key('3');
    assert_eq!(stop_group_of(&mut h, 43117), None);
    assert!(!h.app.dialog_open());
    let m = h.app.status_text().unwrap_or_default().to_string();
    assert!(m.contains("a tool started"), "{m}");
    h.key('a');
    assert!(stop_group_of(&mut h, 43117).is_some());
}

#[test]
fn stop_result_calls_only_checked_ports_free() {
    let mut h = two_ports();
    h.go_to(3773);
    h.open_stop('x');
    let Some(Command::ExecuteStop(plan)) = h.key('y').pop() else {
        panic!("no stop");
    };
    let report = StopReport {
        units: vec![UnitOutcome::Stopped],
        free: vec![vec![3773]],
        log_error: None,
    };
    h.app.handle(Event::StopFinished(plan, report));
    assert_eq!(
        h.app.status_text(),
        Some("Stopped 3773. The port is free. 43117 still has another listener.")
    );
}

/// The laptop where the server on 3773 also holds 43117.
fn two_ports() -> H {
    let mut h = h();
    let mut s = h.snap.as_ref().clone();
    let mut l = h.listener(3773);
    l.port = 43117;
    l.id.0 = l.id.0.replace(":3773:", ":43117:");
    s.listeners.push(l);
    h.apply(s);
    h
}

#[test]
fn stop_totals_and_results_name_every_port_that_goes_away() {
    // One process with two ports, then one container with two.
    for (port, total, done) in [
        (
            3773,
            "Stops 2 ports (3773, 43117), 1 process",
            "Stopped 3773, 43117.",
        ),
        (
            9000,
            "Stops 2 ports (9000, 9001), 1 container",
            "Stopped 9000, 9001.",
        ),
    ] {
        let mut h = two_ports();
        h.go_to(port);
        h.open_stop('x');
        let t = h.text();
        assert!(t.contains(total), "{t}");
        h.code(KeyCode::Esc);
        let m = finish(&mut h, &[UnitOutcome::Stopped]);
        assert_eq!(m, format!("{done} The ports are free."));
        // With another row marked too.
        let mut h = two_ports();
        for p in [port, 3210] {
            h.go_to(p);
            h.key(' ');
        }
        h.open_stop('x');
        assert!(h.text().contains("Stops 3 ports ("), "{}", h.text());
    }
}

#[test]
fn a_refusal_on_a_tiny_terminal_starts_with_the_reason() {
    for (name, port, reason) in [
        ("restricted", 4000, "whosgot cannot see"),
        ("laptop", 41055, "claude (pid 48102) is a shell"),
    ] {
        let mut h = H::new(name, (40, 10));
        h.key('a');
        h.go_to(port);
        h.open_stop('x');
        assert!(h.text().contains(reason), "{}", h.text());
    }
}

#[test]
fn empty_state_lines_are_whole_at_46_columns() {
    let mut h = H::new("laptop", (46, 24));
    let mut s = h.snap.as_ref().clone();
    s.listeners
        .iter_mut()
        .for_each(|l| l.hidden_by_default = true);
    h.apply(s);
    let words = |h: &H| {
        let t = h.text();
        let body: Vec<&str> = t.lines().skip(2).take(20).collect();
        assert!(!body.join("").contains('\u{2026}'), "{t}");
        body.join(" ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let t = words(&h);
    assert!(t.contains("11 by your config."), "{t}");
    assert!(t.contains("They appear here as they start."), "{t}");
    h.keys("/shop-that-is-not-here");
    let t = words(&h);
    assert!(t.contains("esc clears the filter."), "{t}");
}

#[test]
fn the_empty_state_fits_a_small_terminal() {
    for (w, height) in [(46, 10), (40, 8), (40, 9), (46, 24)] {
        let mut h = H::new("laptop", (w, height));
        let mut s = h.snap.as_ref().clone();
        s.listeners
            .iter_mut()
            .for_each(|l| l.hidden_by_default = true);
        h.apply(s);
        let t = h.text();
        let lines: Vec<&str> = t.lines().collect();
        let end = lines.len() - 2;
        assert!(
            lines[2..end]
                .iter()
                .any(|l| l.contains("Press a to show them.")),
            "{w}x{height}\n{t}"
        );
        for l in [lines[0], lines[1], lines[end], lines[end + 1]] {
            for word in ["listening", "Waiting", "They", "config", "Press"] {
                assert!(!l.contains(word), "{w}x{height}: {l}\n{t}");
            }
        }
        assert_eq!(t.contains("Waiting for new"), height == 24, "{t}");
    }
}

type Ask = (&'static str, fn(&mut H) -> Vec<Command>);

/// Presses, clicks and menu choices that stop the group whose header is under the cursor.
const GROUP_STOPS: [Ask; 6] = [
    ("x", |h| h.key('x')),
    ("X", |h| h.key('X')),
    ("enter, x", |h| {
        h.code(KeyCode::Enter);
        h.key('x')
    }),
    ("enter, enter", |h| {
        h.code(KeyCode::Enter);
        h.code(KeyCode::Enter)
    }),
    ("? and typing", |h| {
        h.keys("?stop (asks");
        h.code(KeyCode::Enter)
    }),
    ("a click on the footer", |h| {
        let x = footer(h).find("x stop").unwrap() as u16;
        h.app.handle(click(x, 29))
    }),
];

#[test]
fn stop_group_leaves_out_an_agents_helper_whichever_way_it_is_asked() {
    for (how, ask) in GROUP_STOPS {
        for view in ['2', '3'] {
            let mut h = with_tool_row(false);
            h.key(view);
            // Moves to the header; the question it opens is closed again.
            stop_group_of(&mut h, 3212);
            h.code(KeyCode::Esc);
            h.tick(std::time::Duration::from_secs(7));
            let cmds = ask(&mut h);
            let [Command::PlanStop(_, ids, _)] = cmds.as_slice() else {
                panic!("{how}: {cmds:?}");
            };
            let has = |p: &str| ids.iter().any(|i| i.0.contains(p));
            assert!(has(":3212:") && !has(":43117:"), "{how}, view {view}");
            let f = footer(&h);
            assert!(f.contains("Left out 1 listener a tool started."), "{f}");
        }
    }
}

#[test]
fn blocks_have_a_blank_line_between_them_that_the_cursor_skips() {
    let mut h = h();
    let t = h.text();
    let at = |s: &str| t.lines().position(|l| l.contains(s)).unwrap();
    assert_eq!(at(" 3000 ") - at("docs-site "), 2, "{t}");
    // Every step lands on a row, down and up again.
    let ids = h.app.visible_ids();
    h.key('g');
    for id in &ids {
        assert_eq!(h.app.cursor_id(), Some(id.as_str()));
        h.key('j');
    }
    for id in ids.iter().rev() {
        assert_eq!(h.app.cursor_id(), Some(id.as_str()));
        h.key('k');
    }
    // A click on the blank line does nothing.
    h.app.handle(click(5, 4));
    assert_eq!(h.app.cursor_id(), Some(ids[0].as_str()));
    // Other orders have no blocks, so every row names its project.
    h.keys("sp");
    let t = h.text();
    assert_eq!(t.matches(" shop-web ").count(), 1, "{t}");
    assert!(t.contains("shop-web@fix-cart"), "{t}");
}

#[test]
fn the_cursor_starts_on_the_first_row_although_projects_arrive_later() {
    let start = |early_key: bool| {
        let (_, plain, delta) = snapshot("laptop");
        let mut app = whosgot_tui::App::new(opts());
        app.handle(Event::Resize(100, 30));
        app.handle(Event::Staging(true));
        app.handle(Event::Snapshot(plain.clone(), delta.clone()));
        if early_key {
            app.handle(key(KeyCode::Down));
        }
        let before = app.cursor_id().unwrap().to_string();
        app.handle(Event::Snapshot(with_projects(&plain), delta));
        app.handle(Event::Staging(false));
        let first = app.visible_ids()[0].clone();
        (before, app.cursor_id().unwrap().to_string(), first)
    };
    let (_, now, first) = start(false);
    assert_eq!(now, first);
    // Once a key was used the cursor stays with its row.
    let (before, now, _) = start(true);
    assert_eq!(now, before);
}

#[test]
fn the_question_is_asked_beside_or_below_the_row_it_is_about() {
    for (w, height) in [(80, 24), (104, 30), (105, 30), (200, 50)] {
        let mut h = H::with("laptop", (w, height), opts(), true);
        h.go_to(3210);
        h.open_stop('x');
        let t = h.text();
        let buf = render_buf(&h.app, w, height);
        let y = cursor_line(&h);
        let row: String = (0..w).map(|x| buf[(x, y)].symbol()).collect();
        assert!(row.contains("3210") && t.contains("Stop 3210?"), "{t}");
        assert!(t.contains("47001"), "what is ended is on screen\n{t}");
    }
}

#[test]
fn every_process_of_a_stop_can_be_read_on_a_tiny_terminal() {
    let mut h = H::with("laptop", (40, 8), opts(), true);
    h.go_to(3212);
    h.open_stop('x');
    let mut seen = String::new();
    for _ in 0..30 {
        let t = h.text();
        assert!(
            t.contains("Stop 3212?") && t.contains("esc keep them"),
            "{t}"
        );
        seen.push_str(&t);
        h.key('j');
    }
    for pid in ["48790", "48801", "48811"] {
        assert!(seen.contains(pid), "{pid}\n{seen}");
    }
}

#[test]
fn quitting_says_what_was_stopped() {
    let mut h = h();
    assert_eq!(h.app.farewell(), None);
    h.go_to(3210);
    finish(&mut h, &[UnitOutcome::Unknown]);
    assert_eq!(h.app.farewell(), None);
    finish(&mut h, &[UnitOutcome::Stopped]);
    h.go_to(9000);
    finish(&mut h, &[UnitOutcome::Stopped]);
    assert_eq!(
        h.app.farewell().unwrap(),
        // The container holds both of its ports.
        "Stopped 3210 (Next.js 16), 9000 and 9001 (MinIO)."
    );
}

fn luminance(c: u32) -> f64 {
    let part = |shift: u32| {
        let v = f64::from(c >> shift & 0xff) / 255.0;
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0)
}

fn contrast(a: u32, b: u32) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[test]
fn text_contrast_is_enough_on_a_dark_and_a_light_palette() {
    // Background, text, red, green, yellow, blue, cyan, bright black.
    const DARK: [u32; 8] = [
        0x1a120e, 0xf0dfd8, 0xeca9a3, 0xa3eca9, 0xecdaa3, 0xa3c1ec, 0xa3e6ec, 0xb6a8a1,
    ];
    const LIGHT: [u32; 8] = [
        0xffffff, 0x1f2328, 0xcf222e, 0x116329, 0x4d2d00, 0x0969da, 0x1b7c83, 0x57606a,
    ];
    let colour = |c: Color, p: &[u32; 8]| match c {
        Color::Reset => p[1],
        Color::Red => p[2],
        Color::Green => p[3],
        Color::Yellow => p[4],
        Color::Blue => p[5],
        Color::Cyan => p[6],
        Color::DarkGray => p[7],
        c => panic!("{c:?} is not one of the colours in use"),
    };
    for color in [true, false] {
        let o = whosgot_tui::TuiOptions { color, ..opts() };
        let mut h = H::with("laptop", (120, 35), o, true);
        h.go_to(3210);
        let mut screens = vec![render_buf(&h.app, 120, 35)];
        h.open_stop('x');
        screens.push(render_buf(&h.app, 120, 35));
        h.code(KeyCode::Esc);
        h.keys("*?s");
        screens.push(render_buf(&h.app, 120, 35));
        for (buf, p) in screens.iter().flat_map(|b| [(b, &DARK), (b, &LIGHT)]) {
            for c in buf.content.iter().filter(|c| c.symbol() != " ") {
                assert_eq!(c.bg, Color::Reset, "the terminal's own background");
                // Reversed swaps the two, which leaves the ratio as it is.
                let r = contrast(colour(c.fg, p), p[0]);
                assert!(r >= 4.5, "{:?} {r:.1}", c);
            }
        }
    }
}
