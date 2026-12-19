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
                assert!(f.contains("? help"), "{name} {w}: {f}");
                assert!(f.contains("/ filter"), "{name} {w}: {f}");
            }
            h.code(KeyCode::Enter);
            h.code(KeyCode::Tab);
            assert!(footer(&h).contains("? help"), "{name} {w}: {}", footer(&h));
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
    assert!(f.contains("x stop") && f.contains("q quit"), "{f}");
    assert!(f.ends_with("partly hidden by the OS (e)"), "{f}");
    // The row itself says it too.
    h.go_to(4000);
    h.code(KeyCode::Enter);
    let t = h.text();
    assert!(t.contains("the OS hides which process"), "{t}");
}

#[test]
fn the_exposed_count_is_the_last_to_leave_the_header() {
    for w in 40..=140 {
        let mut h = H::new("laptop", (w, 24));
        h.key('a');
        let t = header(&h);
        assert!(
            t.contains("exposed") || t.contains("open to network"),
            "{w}: {t}"
        );
        assert!(!t.contains('\u{2026}'), "{w}: {t}");
    }
    assert!(header(&h()).contains("5 open to network"));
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

#[test]
fn the_selected_row_has_one_style() {
    let mut h = h();
    // 3211 is open to the network (yellow), 3212 is active (green) and gets marked (bold).
    h.go_to(3212);
    h.key(' ');
    for port in [3211, 3212] {
        h.go_to(port);
        let y = h.text().lines().position(|l| l.starts_with(" >")).unwrap() as u16;
        assert_eq!(looks(&h, 100, y), [(Color::Reset, Modifier::REVERSED)]);
    }
    for view in ['2', '3'] {
        h.keys(&format!("{view}g"));
        assert_eq!(looks(&h, 100, 3), [(Color::Reset, Modifier::REVERSED)]);
    }
}

#[test]
fn a_gone_row_under_the_cursor_still_looks_gone() {
    let mut h = h();
    h.go_to(3100);
    let mut s = h.snap.as_ref().clone();
    s.listeners.retain(|l| l.port != 3100);
    h.apply(s);
    let y = h.text().lines().position(|l| l.starts_with(" >")).unwrap() as u16;
    let want = Modifier::REVERSED | Modifier::CROSSED_OUT;
    assert_eq!(looks(&h, 100, y), [(Color::Reset, want)]);
}

#[test]
fn only_rules_and_empty_values_are_dim() {
    let dim = |h: &H, what: &str| {
        let (w, hh) = h.app.size();
        let buf = render_buf(&h.app, w, hh);
        for y in 0..hh {
            let text: String = (0..w)
                .filter(|x| buf[(*x, y)].modifier.contains(Modifier::DIM))
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect();
            let odd = text.trim_matches(|c| "-\u{2500}\u{2502} ".contains(c));
            assert!(odd.is_empty(), "{what}, row {y}: {odd}");
        }
    };
    for name in ["laptop", "restricted", "orphans"] {
        let mut h = H::with(name, (140, 40), opts(), true);
        dim(&h, name);
        h.keys("a2");
        h.code(KeyCode::Enter);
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
    let h = H::with("laptop", (140, 30), opts(), true);
    let t = h.text();
    let lines: Vec<Vec<char>> = t
        .lines()
        .skip(2)
        .take(12)
        .map(|l| l.chars().collect())
        .collect();
    let head: String = lines[0].iter().collect();
    for title in ["CONN", "PID"] {
        let end = head.find(title).unwrap() + title.len();
        for l in &lines {
            assert!(
                l[end - 1] != ' ' && l[end] == ' ' && l[end + 1] == ' ',
                "{title}\n{t}"
            );
        }
    }
}

#[test]
fn text_cut_at_the_right_edge_ends_in_an_ellipsis() {
    for w in 40..=60 {
        let h = H::with("laptop", (w, 24), opts(), true);
        let t = h.text();
        let row = t.lines().find(|l| l.contains("5433")).unwrap();
        assert!(row.contains('\u{2026}'), "{w}: {row}");
        assert!(row.chars().count() < w as usize, "{w}: {row}");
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
fn every_line_of_help_can_be_reached_at_any_size() {
    for (w, height) in [(40, 8), (60, 20), (80, 24), (99, 30), (100, 24), (140, 40)] {
        let mut h = H::new("laptop", (w, height));
        h.key('?');
        let mut seen = h.text();
        for _ in 0..60 {
            h.key('j');
            seen.push_str(&h.text());
        }
        for line in [
            "down, up",
            "stop (asks first)",
            "help, quit",
            "open to the",
            "details hidden",
            "Config: ",
            "Version 0.1.0",
        ] {
            assert!(seen.contains(line), "{w}x{height}: {line}\n{}", h.text());
        }
        // Past the end it stays, so one step up shows.
        let end = h.text();
        assert_eq!(
            end.contains("j k scroll"),
            h.key('k').is_empty() && h.text() != end
        );
        h.key('G');
        assert_eq!(h.text(), end);
        // Other keys do nothing here, and `?` closes it.
        assert!(h.key('x').is_empty());
        h.key('?');
        assert!(!h.text().contains(" Keys "), "{}", h.text());
    }
}

#[test]
fn help_on_a_small_terminal_is_one_column_without_cut_text() {
    let mut h = H::new("laptop", (80, 24));
    h.key('?');
    let first = h.text();
    for _ in 0..60 {
        let t = h.text();
        for l in t.lines() {
            // The lines of the box; the table behind it may be cut.
            let Some((_, rest)) = l.split_once(['\u{2502}', '\u{250c}', '\u{2514}']) else {
                continue;
            };
            let Some((inside, _)) = rest.rsplit_once(['\u{2502}', '\u{2510}', '\u{2518}']) else {
                panic!("the box is open: {l}");
            };
            assert!(!inside.contains('\u{2026}'), "cut: {inside}\n{t}");
        }
        h.key('j');
    }
    insta::assert_snapshot!(first);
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
    assert!(t.contains("e  restart whosgot elevated"), "{t}");
    // `y` signals nothing here.
    assert!(h.key('y').is_empty());
    h.key('e');
    assert!(h.text().contains("Restart elevated"), "{}", h.text());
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
