//! What can confirm a stop, and what has to be on screen before it does.

mod common;

use common::*;
use crossterm::event::KeyCode;
use whosgot_core::stop::{StopReport, UnitOutcome};
use whosgot_tui::{Command, Event};

const SIZES: [(u16, u16); 3] = [(46, 12), (80, 24), (120, 35)];

/// Puts the cursor, marks and folds where a stop would take one or more rows.
type Case = (&'static str, fn(&mut H));

const CASES: [Case; 5] = [
    ("one process", |h| h.go_to(3210)),
    ("several processes", |h| h.go_to(3212)),
    ("marks", |h| {
        for port in [3212, 3000] {
            h.go_to(port);
            h.key(' ');
        }
    }),
    ("a group", |h| {
        h.keys("2");
        to_group(h, "shop-web");
    }),
    ("a folded group", |h| {
        h.keys("2");
        to_group(h, "shop-web");
        h.key('h');
    }),
];

fn to_group(h: &mut H, name: &str) {
    h.key('g');
    for _ in 0..40 {
        let (w, height) = h.app.size();
        let y = cursor_line(h);
        let buf = render_buf(&h.app, w, height);
        let row: String = (0..w).map(|x| buf[(x, y)].symbol()).collect();
        if h.app.cursor_id().is_none() && row.contains(&format!(" {name} ")) {
            return;
        }
        h.key('j');
    }
    panic!("no group {name}");
}

fn start(size: (u16, u16), case: fn(&mut H)) -> H {
    let mut h = H::with("laptop", size, opts(), true);
    case(&mut h);
    h
}

/// Sends a click and answers a plan request; nothing that acts may come out.
fn click_safely(h: &mut H, x: u16, y: u16, what: &str) {
    for c in h.app.handle(click(x, y)) {
        match c {
            Command::PlanStop(_, ids, o) => {
                h.plan(&ids, &o);
            }
            Command::ExecuteStop(_) | Command::Elevate => {
                panic!("{what}: a click at {x},{y} confirmed\n{}", h.text())
            }
            _ => {}
        }
    }
}

#[test]
fn stop_two_clicks_on_the_footer_confirm_nothing() {
    for size in SIZES {
        for (name, case) in CASES {
            let mut h = start(size, case);
            let fresh = h.text();
            let mut opened = 0;
            for x in 0..size.0 {
                click_safely(&mut h, x, size.1 - 1, name);
                let question = h.app.dialog_open();
                opened += usize::from(question);
                let before = h.text();
                click_safely(&mut h, x, size.1 - 1, name);
                if question {
                    assert_eq!(h.text(), before, "{name}: the question stays as it was");
                    h.code(KeyCode::Esc);
                } else if h.text() != fresh {
                    h = start(size, case);
                }
            }
            assert!(opened >= "x stop".len(), "{name} {size:?}");
        }
    }
}

#[test]
fn stop_clicks_anywhere_on_an_open_question_do_nothing() {
    // 3773 is refused, with `e` to restart elevated.
    let refused: Case = ("refused", |h| h.go_to(3773));
    for size in SIZES {
        for (name, case) in CASES.into_iter().chain([refused]) {
            let mut h = start(size, case);
            h.open_stop('x');
            let before = h.text();
            for y in 0..size.1 {
                for x in 0..size.0 {
                    click_safely(&mut h, x, y, name);
                    click_safely(&mut h, x, y, name);
                }
            }
            assert_eq!(h.text(), before, "{name} {size:?}");
        }
        let mut h = start(size, CASES[0].1);
        h.key('e');
        let before = h.text();
        assert!(before.contains("Restart whosgot"), "{before}");
        for y in 0..size.1 {
            for x in 0..size.0 {
                click_safely(&mut h, x, y, "elevate");
                click_safely(&mut h, x, y, "elevate");
            }
        }
        assert_eq!(h.text(), before);
    }
}

/// Lines of the question that say what will be stopped, as they must have been on screen.
fn named(h: &H) -> Vec<String> {
    h.text()
        .lines()
        .map(str::trim)
        .filter(|l| {
            let pid = l
                .split(' ')
                .next()
                .is_some_and(|w| w.parse::<u32>().is_ok());
            pid || l.starts_with("Stops container") || l.starts_with("Port ")
        })
        .map(Into::into)
        .collect()
}

#[test]
fn stop_is_confirmed_only_after_all_it_stops_was_on_screen() {
    for size in [(40, 8), (46, 12)] {
        for (case, want) in [
            (CASES[1].1, &["48790", "48801", "48811"][..]),
            (
                CASES[2].1,
                &[
                    "Port 3000",
                    "Stops container",
                    "Port 3212",
                    "48790",
                    "48811",
                ],
            ),
            (CASES[3].1, &["Port 3210", "47001", "Port 3212", "48811"]),
        ] {
            let mut h = start(size, case);
            h.open_stop('x');
            let mut seen = named(&h);
            let mut presses = 0;
            let plan = loop {
                let t = h.text();
                let label = if want.iter().all(|w| seen.iter().any(|l| l.contains(w))) {
                    "y stop them"
                } else {
                    "y read more"
                };
                assert_eq!(t.matches(label).count(), 2, "{size:?} {seen:?}\n{t}");
                h.tick(std::time::Duration::from_secs(1));
                let cmds = h.key('y');
                presses += 1;
                assert!(presses < 60, "{t}");
                match cmds.into_iter().next() {
                    Some(Command::ExecuteStop(p)) => break p,
                    Some(c) => panic!("{c:?}"),
                    None => seen.extend(named(&h)),
                }
            };
            assert!(presses > 1 && !plan.units.is_empty());
            for w in want {
                assert!(seen.iter().any(|l| l.contains(w)), "{w}: {seen:?}");
            }
        }
    }
}

#[test]
fn stop_a_jump_to_the_end_does_not_count_as_reading() {
    let mut h = start((40, 8), CASES[1].1);
    h.open_stop('x');
    h.code(KeyCode::End);
    assert!(h.key('y').is_empty());
    assert!(
        !h.text().contains("48811") && h.text().contains("read more"),
        "{}",
        h.text()
    );
    // Reading it, then making the window another size, starts over.
    for _ in 0..30 {
        h.key('j');
    }
    assert!(h.text().contains("y stop them"), "{}", h.text());
    h.app.handle(Event::Resize(41, 8));
    assert!(h.key('y').is_empty());
    assert!(h.app.dialog_open());
}

#[test]
fn stop_one_process_that_fits_needs_one_key() {
    for size in [(80, 24), (120, 35)] {
        let mut h = start(size, CASES[0].1);
        h.open_stop('x');
        assert!(h.text().contains("y stop it"), "{}", h.text());
        assert!(matches!(h.key('y').as_slice(), [Command::ExecuteStop(_)]));
    }
}

#[test]
fn stop_question_on_a_small_screen_starts_with_what_it_stops() {
    for (size, case, name) in [
        ((40, 8), CASES[1].1, "Next.js 16"),
        ((46, 12), CASES[1].1, "Next.js 16"),
        ((40, 8), (|h| h.go_to(5433)) as fn(&mut H), "PostgreSQL 16"),
    ] {
        let mut h = start(size, case);
        h.open_stop('x');
        let t = h.text();
        let lines: Vec<&str> = t.lines().collect();
        assert!(lines[2].contains("Stop ") && lines[3].contains(name), "{t}");
        let keys = lines[3..lines.len() - 1]
            .iter()
            .filter(|l| l.contains("esc keep") || l.contains("at once") || l.contains("only what"));
        assert!(keys.count() <= 2, "{t}");
    }
}

#[test]
fn stop_pages_never_jump_past_a_line() {
    for size in [(40, 8), (46, 12), (80, 24)] {
        // Everything on screen at once has every line; pages have to show the same ones.
        let mut h = start((104, 200), CASES[3].1);
        h.app.handle(Event::Resize(size.0, size.1));
        h.open_stop('x');
        let mut one_by_one = vec![h.text()];
        for _ in 0..60 {
            h.key('j');
            one_by_one.push(h.text());
        }
        h.code(KeyCode::Home);
        let mut pages = h.text();
        for _ in 0..60 {
            h.code(KeyCode::PageDown);
            pages.push_str(&h.text());
        }
        for l in one_by_one.iter().flat_map(|t| t.lines()) {
            if !l.contains("more line") && !l.contains("esc keep") {
                assert!(pages.contains(l), "{size:?}: {l}\n{pages}");
            }
        }
    }
}

#[test]
fn stop_question_keeps_yes_and_no_in_a_narrow_footer() {
    // A container of a compose project has `c` after them.
    for w in 40..=80 {
        for port in [3000, 3212, 3773] {
            let mut h = H::with("laptop", (w, 24), opts(), true);
            h.go_to(port);
            h.open_stop('x');
            let t = h.text();
            let f = t.lines().last().unwrap();
            assert!(f.contains("esc "), "{w}: {f}");
            assert!(port == 3773 || f.contains("y stop"), "{w}: {f}");
        }
    }
}

#[test]
fn stop_counts_only_the_marks_it_would_take() {
    let mut h = start((120, 35), CASES[0].1);
    h.go_to(3212);
    h.key(' ');
    h.keys("/9000");
    h.code(KeyCode::Enter);
    let t = h.text();
    let (head, foot) = (t.lines().next().unwrap(), t.lines().last().unwrap());
    assert!(head.contains("1 marked not shown"), "{head}");
    assert!(
        foot.contains("x stop ") && !foot.contains("marked"),
        "{foot}"
    );
    // Both a shown and a hidden one.
    h.key(' ');
    let t = h.text();
    let (head, foot) = (t.lines().next().unwrap(), t.lines().last().unwrap());
    assert!(head.contains("1 marked   1 marked not shown"), "{head}");
    assert!(foot.contains("x stop 1 marked"), "{foot}");
    let cmds = h.key('x');
    let [Command::PlanStop(_, ids, _)] = cmds.as_slice() else {
        panic!("{cmds:?}");
    };
    assert_eq!(ids.len(), 1);
    // Without the filter it is two, and nothing is missing.
    h.code(KeyCode::Esc);
    h.code(KeyCode::Esc);
    let t = h.text();
    assert!(
        t.contains("x stop 2 marked") && !t.contains("not shown"),
        "{t}"
    );
}

#[test]
fn the_action_list_closes_when_its_row_goes() {
    for (port, open) in [(3210, KeyCode::Enter), (3211, KeyCode::Char('y'))] {
        let mut h = start((120, 35), CASES[0].1);
        h.go_to(port);
        h.code(open);
        assert!(h.text().contains(&format!(" {port}")));
        let mut s = h.snap.as_ref().clone();
        s.listeners.retain(|l| l.port != port);
        h.apply(s);
        let t = h.text();
        assert!(
            t.contains(&format!("{port} is no longer listening.")),
            "{t}"
        );
        assert!(
            !t.contains("What to do with") && !t.contains("Copy from"),
            "{t}"
        );
        h.tick(std::time::Duration::from_secs(3));
        assert!(!h.text().contains("What to do with"));
    }
    // A group whose rows have all gone.
    let mut h = start((120, 35), CASES[3].1);
    h.code(KeyCode::Enter);
    assert!(h.text().contains("What to do with shop-web"));
    let mut s = h.snap.as_ref().clone();
    s.listeners.retain(|l| ![3210, 3212].contains(&l.port));
    h.apply(s);
    h.tick(std::time::Duration::from_secs(3));
    let t = h.text();
    assert!(!t.contains("What to do with"), "{t}");
    assert!(t.contains("This group is no longer in the list."), "{t}");
}

#[test]
fn stop_of_a_container_whose_port_was_not_checked_says_container() {
    for (port, want) in [
        (
            5433,
            "Port 5433: The container is gone, but the port could not be checked.",
        ),
        (
            3210,
            "Port 3210: The processes exited, but the port could not be checked.",
        ),
    ] {
        let mut h = start((120, 35), CASES[0].1);
        h.go_to(port);
        h.open_stop('x');
        let Some(Command::ExecuteStop(plan)) = h.key('y').pop() else {
            panic!("no stop");
        };
        let report = StopReport {
            units: vec![UnitOutcome::Unknown],
            free: vec![vec![]],
            log_error: None,
        };
        h.app.handle(Event::StopFinished(plan, report));
        assert_eq!(h.app.status_text(), Some(want));
    }
}

#[test]
fn the_key_list_says_what_view_one_is() {
    let mut h = start((120, 35), CASES[0].1);
    h.key('?');
    let t = h.text();
    assert!(t.contains("list by project, then port"), "{t}");
}

/// Presses keys one by one, answers plan requests, and returns what would act on the machine.
fn press(h: &mut H, keys: &str) -> Vec<String> {
    let mut acts = Vec::new();
    for c in keys.chars() {
        h.tick(std::time::Duration::from_secs(1));
        for cmd in h.key(c) {
            match cmd {
                Command::PlanStop(_, ids, o) => drop(h.plan(&ids, &o)),
                Command::ExecuteStop(_) => acts.push(format!("{c} stopped")),
                Command::Elevate => acts.push(format!("{c} elevated")),
                _ => {}
            }
        }
    }
    acts
}

#[test]
fn stop_no_key_acts_while_the_terminal_is_too_small() {
    let none: Vec<String> = Vec::new();
    for small in [(39, 24), (80, 7)] {
        let shrink = |h: &mut H| {
            h.app.handle(Event::Resize(small.0, small.1));
            assert!(h.text().contains("too small"), "{}", h.text());
        };
        // Asked there, for one row and for all of them.
        for keys in ["xyyyy", "*xyyyyyyyyyy", "Xyyyy", "eyy"] {
            let mut h = start((80, 24), CASES[0].1);
            shrink(&mut h);
            assert_eq!(press(&mut h, keys), none, "{small:?} {keys}");
            h.app.handle(Event::Resize(80, 24));
            assert!(!h.app.dialog_open(), "nothing was opened unseen");
            assert!(h.app.marked().is_empty());
        }
        // Open and read before the window got small.
        for (keys, title) in [("x", "Stop 3210?"), ("e", "Restart whosgot")] {
            let mut h = start((80, 24), CASES[0].1);
            assert_eq!(press(&mut h, keys), none);
            shrink(&mut h);
            assert_eq!(press(&mut h, "yyyyfyy"), none, "{small:?} {title}");
            // Back at a size that shows it, it is asked as before.
            h.app.handle(Event::Resize(80, 24));
            assert!(h.text().contains(title), "{}", h.text());
            // `esc` closes it also where it cannot be seen.
            shrink(&mut h);
            h.code(KeyCode::Esc);
            h.app.handle(Event::Resize(80, 24));
            assert!(!h.text().contains(title), "{}", h.text());
        }
        // A click opens nothing either, and the ways out work.
        let mut h = start((80, 24), CASES[0].1);
        shrink(&mut h);
        for x in 0..small.0 {
            assert!(h.app.handle(click(x, small.1 - 1)).is_empty());
        }
        assert_eq!(h.key('q'), [Command::Quit]);
        h.app.handle(Event::Resize(80, 24));
        h.keys("?");
        shrink(&mut h);
        assert_eq!(h.key('q'), [Command::Quit]);
    }
}

#[test]
fn stop_holding_y_reads_but_does_not_confirm() {
    let ms = std::time::Duration::from_millis;
    let mut h = start((46, 12), CASES[0].1);
    h.open_stop('x');
    assert!(h.text().contains("y read on"), "{}", h.text());
    assert!(h.key('y').is_empty());
    assert!(h.text().contains("y stop it"), "{}", h.text());
    // Held: a first pause of up to 660 ms, then a repeat every few milliseconds.
    h.tick(ms(660));
    assert!(h.key('y').is_empty(), "the first repeat");
    for _ in 0..200 {
        h.tick(ms(30));
        assert!(h.key('y').is_empty());
    }
    assert!(h.app.dialog_open());
    // Let go and pressed again.
    h.tick(ms(800));
    assert!(matches!(h.key('y').as_slice(), [Command::ExecuteStop(_)]));
}

#[test]
fn stop_labels_say_marked_when_marked_rows_are_what_stops() {
    let mut h = start((120, 35), CASES[0].1);
    let me = tui_caller();
    let hint = |l| whosgot_tui::stop_hint(&h.engine, &h.snap, l, &me, &me);
    let hints = h.snap.listeners.iter().map(|l| (l.id.clone(), hint(l)));
    let hints = hints.collect();
    h.app.handle(Event::StopHints(hints));
    assert!(h.text().contains("x stops the process"), "{}", h.text());
    h.go_to(3212);
    h.key(' ');
    h.go_to(3210);
    let t = h.text();
    assert!(t.contains("x stop 1 marked   o open   y copy"), "{t}");
    assert!(t.contains("stop     x stops the 1 marked"), "{t}");
    h.code(KeyCode::Enter);
    let t = h.text();
    assert!(t.contains("stop the 1 marked (asks first)"), "{t}");
    assert!(t.contains("force the 1 marked (asks first)"), "{t}");
    let cmds = h.key('X');
    assert!(
        matches!(cmds.as_slice(), [Command::PlanStop(_, ids, o)]
            if o.force && ids.len() == 1 && ids[0].0.contains(":3212:")),
        "{cmds:?}"
    );
    h.code(KeyCode::Esc);
    // The same on a group, also one the marked row is not in.
    h.keys("2");
    to_group(&mut h, "shop");
    assert!(
        h.text().contains("x stop 1 marked   h fold"),
        "{}",
        h.text()
    );
    h.code(KeyCode::Enter);
    let t = h.text();
    assert!(t.contains("stop the 1 marked (asks first)"), "{t}");
    assert!(!t.contains("all of them"), "{t}");
    // A mark that the filter hides is not taken, so the row itself is named.
    h.code(KeyCode::Esc);
    h.keys("1/3210");
    h.code(KeyCode::Enter);
    h.code(KeyCode::Enter);
    assert!(h.text().contains("stop it (asks first)"), "{}", h.text());
}
