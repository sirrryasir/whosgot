//! Help overlay (spec 4.7).

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::App;
use crate::theme::Role;
use crate::views::stop_dialog::centred;
use crate::views::{boxed, fit, put};

const LEFT: [(&str, &str); 21] = [
    ("Move", ""),
    ("  j k", "down, up"),
    ("  g G", "first, last"),
    ("  ctrl-d ctrl-u", "half page"),
    ("  h l", "fold, unfold group"),
    ("  tab", "table or details"),
    ("", ""),
    ("View", ""),
    ("  1 2 3", "flat, project, origin"),
    ("  v", "next view"),
    ("  a", "show hidden rows"),
    ("  s", "sort"),
    ("  /", "filter"),
    ("  f", "quick filters"),
    ("  esc", "clear filter, close"),
    ("", ""),
    ("Markers", ""),
    ("  !", "reachable from the network"),
    ("  DAGGER", "starter is gone (orphaned)"),
    ("  ?", "low-confidence label"),
    ("  RESTRICTED", "details hidden by the OS"),
];

const RIGHT: [(&str, &str); 17] = [
    ("Act on the row", ""),
    ("  enter", "details pane"),
    ("  x", "stop (asks first)"),
    ("  X", "stop, force preselected"),
    ("  o", "open in browser"),
    ("  y", "copy menu"),
    ("  space", "mark; x acts on marked"),
    ("  *", "mark all, again to clear"),
    ("", ""),
    ("Other", ""),
    ("  R", "refresh now"),
    ("  P", "pause or resume refresh"),
    ("  e", "restart elevated"),
    ("  m", "mouse on or off"),
    ("  ? q", "help, quit"),
    ("", ""),
    ("Mouse", ""),
];

pub fn size(area: Rect) -> Rect {
    centred(area, 94, 26)
}

pub fn render(app: &App, area: Rect, buf: &mut Buffer) {
    let t = app.theme;
    let r = size(area);
    let inner = boxed(buf, r, "Keys", t);
    let half = inner.width / 2;
    let sub = |s: &str| -> String {
        s.replace("DAGGER", t.orphan())
            .replace("RESTRICTED", t.restricted())
    };
    let mut line = |x: u16, i: usize, a: &str, b: &str| {
        let y = inner.y + 1 + i as u16;
        let head = b.is_empty() && !a.starts_with(' ') && !a.is_empty();
        let role = if head { Role::Accent } else { Role::Normal };
        let a = sub(a);
        let w = half.saturating_sub(2) as usize;
        let x1 = put(
            buf,
            x,
            y,
            &fit(&a, 18, t.ellipsis()),
            t.style(role),
            inner.right(),
        );
        let _ = x1;
        put(
            buf,
            x + 18,
            y,
            &fit(b, w.saturating_sub(18), t.ellipsis()),
            t.style(Role::Normal),
            inner.right(),
        );
    };
    for (i, (a, b)) in LEFT.iter().enumerate() {
        line(inner.x + 2, i, a, b);
    }
    for (i, (a, b)) in RIGHT.iter().enumerate() {
        line(inner.x + half, i, a, b);
    }
    let mouse = [
        "  click row, wheel, click header to sort,",
        "  double-click for details",
    ];
    for (i, m) in mouse.iter().enumerate() {
        put(
            buf,
            inner.x + half,
            inner.y + 1 + (RIGHT.len() + i) as u16,
            m,
            t.style(Role::Normal),
            inner.right(),
        );
    }
    put(
        buf,
        inner.x + 2,
        inner.bottom().saturating_sub(1),
        &format!(
            "Config: {}      Version {}",
            app.opts.config_path, app.opts.version
        ),
        t.style(Role::Muted),
        inner.right(),
    );
}
