mod common;

use common::*;
use insta::assert_snapshot;
use whosgot_tui::{App, Event, TuiOptions, color_enabled};

fn flat(w: u16, h: u16) -> H {
    H::new("laptop", (w, h))
}

fn shop(w: u16, h: u16) -> H {
    H::with("laptop", (w, h), opts(), true)
}

#[test]
fn list_46x12() {
    assert_snapshot!(shop(46, 12).text());
}

#[test]
fn list_60x20() {
    assert_snapshot!(shop(60, 20).text());
}

#[test]
fn list_80x24() {
    assert_snapshot!(shop(80, 24).text());
}

#[test]
fn list_120x35() {
    assert_snapshot!(shop(120, 35).text());
}

#[test]
fn list_200x50() {
    let mut h = shop(200, 50);
    h.go_to(3210);
    assert_snapshot!(h.text());
}

#[test]
fn stop_question_at_every_size() {
    for (w, hh) in [(46, 12), (80, 24), (120, 35)] {
        let mut h = shop(w, hh);
        h.go_to(3210);
        h.open_stop('x');
        assert_snapshot!(format!("stop_{w}x{hh}"), h.text());
    }
}

#[test]
fn actions_of_a_row_and_of_a_group() {
    let mut h = shop(120, 35);
    h.go_to(3210);
    h.code(crossterm::event::KeyCode::Enter);
    let row = h.text();
    h.code(crossterm::event::KeyCode::Esc);
    h.keys("2g");
    h.code(crossterm::event::KeyCode::Enter);
    let group = h.text();
    assert_snapshot!(format!("{row}\n{group}"));
}

#[test]
fn too_small_39x7() {
    assert_snapshot!(flat(39, 7).text());
}

#[test]
fn grouped_by_project() {
    let mut h = H::with("laptop", (100, 30), opts(), true);
    h.key('2');
    // Fold shop-ml so the folded header with its worst state shows.
    h.keys("gjjjjjjjjjjjj");
    assert_snapshot!(h.text());
}

#[test]
fn grouped_by_origin() {
    let mut h = H::with("laptop", (100, 30), opts(), true);
    h.key('3');
    assert_snapshot!(h.text());
}

#[test]
fn details_below() {
    let mut h = H::with("laptop", (100, 30), opts(), true);
    h.go_to(3212);
    assert_snapshot!(h.text());
}

#[test]
fn details_right_of_the_table() {
    let mut h = H::with("laptop", (140, 40), opts(), true);
    h.go_to(3211);
    assert_snapshot!(h.text());
}

#[test]
fn details_of_a_stale_orphan() {
    let h = H::new("orphans", (120, 35));
    assert_snapshot!(h.text());
}

#[test]
fn stop_dialog_process() {
    let mut h = H::with("laptop", (100, 30), opts(), true);
    h.go_to(3210);
    h.open_stop('x');
    assert_snapshot!(h.text());
}

#[test]
fn stop_dialog_container() {
    let mut h = H::with("laptop", (100, 30), opts(), true);
    h.go_to(5433);
    h.open_stop('x');
    assert_snapshot!(h.text());
}

#[test]
fn stop_dialog_multi() {
    let mut h = H::with("laptop", (100, 40), opts(), true);
    h.go_to(3210);
    h.key(' ');
    h.go_to(3212);
    h.key(' ');
    h.go_to(3000);
    h.key(' ');
    h.open_stop('x');
    assert_snapshot!(h.text());
}

#[test]
fn stop_dialog_refusal() {
    let mut h = H::new("restricted", (100, 30));
    h.key('a');
    h.go_to(4000);
    h.open_stop('x');
    assert_snapshot!(h.text());
}

#[test]
fn stop_dialog_boundary_refusal() {
    let mut h = flat(100, 30);
    h.key('a');
    h.go_to(41055);
    h.open_stop('x');
    assert_snapshot!(h.text());
}

#[test]
fn stop_dialog_waiting_for_plan() {
    let mut h = flat(100, 30);
    h.go_to(3210);
    h.key('x');
    assert_snapshot!(h.text());
}

#[test]
fn filter_line_while_typing() {
    let mut h = flat(100, 30);
    h.key('/');
    h.keys("origin:claude is:stale");
    assert_snapshot!(h.text());
}

#[test]
fn quick_filter_menu() {
    let mut h = flat(100, 30);
    h.key('f');
    assert_snapshot!(h.text());
}

#[test]
fn sort_menu() {
    let mut h = flat(100, 30);
    h.key('s');
    assert_snapshot!(h.text());
}

#[test]
fn copy_menu() {
    let mut h = flat(100, 30);
    h.go_to(3210);
    h.key('y');
    assert_snapshot!(h.text());
}

#[test]
fn help_overlay() {
    let mut h = flat(100, 30);
    h.key('?');
    assert_snapshot!(h.text());
}

#[test]
fn empty_nothing_listening() {
    let h = H::new("empty", (100, 30));
    assert_snapshot!(h.text());
}

#[test]
fn empty_when_only_hidden_rows_exist() {
    let mut h = flat(100, 30);
    let mut all_hidden = h.snap.as_ref().clone();
    for l in &mut all_hidden.listeners {
        l.hidden_by_default = true;
    }
    h.apply(all_hidden);
    assert_snapshot!(h.text());
}

#[test]
fn stop_dialog_other_user_refusal() {
    use whosgot_core::model::Uid;
    let mut h = flat(100, 30);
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
    h.go_to(3773);
    h.open_stop('x');
    assert_snapshot!(h.text());
}

#[test]
fn empty_filter_matches_nothing() {
    let mut h = flat(100, 30);
    h.key('/');
    h.keys("origin:codex");
    assert_snapshot!(h.text());
}

#[test]
fn empty_probe_failed() {
    let mut app = App::new(opts());
    app.handle(Event::Resize(100, 30));
    app.handle(Event::EngineError("permission denied".into()));
    assert_snapshot!(text(&app, 100, 30));
}

#[test]
fn first_paint_before_any_snapshot() {
    let mut app = App::new(opts());
    app.handle(Event::Resize(100, 30));
    assert_snapshot!(text(&app, 100, 30));
}

#[test]
fn restricted_rows() {
    let mut h = H::new("restricted", (100, 30));
    h.key('a');
    assert_snapshot!(h.text());
}

#[test]
fn ascii_flat_and_grouped() {
    let o = TuiOptions {
        ascii: true,
        ..opts()
    };
    let mut h = H::with("laptop", (100, 30), o, true);
    h.go_to(3210);
    h.key('2');
    let grouped = h.text();
    assert!(grouped.is_ascii(), "{grouped}");
    h.key('1');
    h.open_stop('x');
    let dialog = h.text();
    assert!(dialog.is_ascii(), "{dialog}");
    assert_snapshot!(format!("{grouped}\n{dialog}"));
}

#[test]
fn colour_roles() {
    let mut h = H::with("laptop", (100, 30), opts(), true);
    h.go_to(3212);
    h.key(' ');
    let buf = render_buf(&h.app, 100, 30);
    assert!(has_colour(&buf));
    assert_snapshot!(format!(
        "{}\n{}",
        buf_text(&buf),
        style_dump(&buf, h.app.theme)
    ));
}

#[test]
fn no_color_leaves_only_modifiers() {
    // The rule the binary applies to its own colour option.
    assert!(!color_enabled(
        None,
        true,
        Some("1"),
        Some("xterm-256color"),
        None
    ));
    let o = TuiOptions {
        color: color_enabled(None, true, Some("1"), Some("xterm-256color"), None),
        ..opts()
    };
    let mut h = H::with("laptop", (100, 30), o, true);
    h.go_to(3212);
    h.key(' ');
    let buf = render_buf(&h.app, 100, 30);
    assert!(!has_colour(&buf), "NO_COLOR left a colour on screen");
    // The cursor row is still marked by reverse video and the state still has a word.
    let dump = style_dump(&buf, h.app.theme);
    assert!(dump.contains("selected"));
    assert!(buf_text(&buf).contains("network"));
    assert_snapshot!(dump);
}

#[test]
fn restricted_row_says_so() {
    let mut h = H::new("restricted", (100, 30));
    h.key('a');
    let t = h.text();
    assert!(t.contains("limited"), "{t}");
}

#[test]
fn filter_matches_are_underlined() {
    let mut h = H::with("laptop", (100, 30), opts(), true);
    h.key('/');
    for c in "shp".chars() {
        h.key(c);
    }
    let buf = render_buf(&h.app, 100, 30);
    let dump = style_dump(&buf, h.app.theme);
    assert!(dump.contains("match"), "{dump}");
    // `s`, `h` and `p` of the project name are marked, not the whole cell.
    let marked = (0..buf.area.width)
        .flat_map(|x| (2..buf.area.height).map(move |y| (x, y)))
        .filter(|p| {
            buf[*p]
                .modifier
                .contains(ratatui::style::Modifier::UNDERLINED)
        })
        .count();
    assert!(marked >= 3 && marked % 3 == 0, "{dump}");
}
