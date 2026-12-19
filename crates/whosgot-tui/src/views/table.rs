//! The list (spec 4.2), the screen layout (spec 4.1) and the geometry the mouse handler shares.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use crate::app::{App, Modal};
use crate::state::{Item, Row, SortKey, State, ViewMode, notes, starter, up_label};
use crate::theme::{Role, Theme};
use crate::views::{fill, fit, grouped, put, width};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Col {
    Project,
    Port,
    App,
    Starter,
    Up,
    Note,
}

impl Col {
    fn title(self) -> &'static str {
        match self {
            Col::Project => "PROJECT",
            Col::Port => "PORT",
            Col::App => "APP",
            Col::Starter => "STARTED BY",
            Col::Up => "UP",
            Col::Note => "NOTE",
        }
    }

    /// Numbers line up on their last digit, under a heading on the same side.
    fn right(self) -> bool {
        matches!(self, Col::Port | Col::Up)
    }

    fn sort_key(self) -> SortKey {
        match self {
            Col::Project => SortKey::Project,
            Col::Port => SortKey::Port,
            Col::App => SortKey::App,
            Col::Starter => SortKey::Origin,
            Col::Up => SortKey::Uptime,
            Col::Note => SortKey::State,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Placed {
    pub col: Col,
    pub x: u16,
    pub w: u16,
}

impl Placed {
    /// Where `text` starts in this column.
    fn text_x(&self, text: &str) -> u16 {
        let pad = if self.col.right() {
            self.w.saturating_sub(width(text) as u16)
        } else {
            0
        };
        self.x + pad
    }
}

pub struct Layout {
    /// Between the header and the footer, a blank line from each.
    pub body: Rect,
    /// Column heads and rows; zero high when the panel takes the whole body.
    pub list: Rect,
    pub rows: Rect,
    /// Where the panel's text goes.
    pub panel: Option<Rect>,
    /// The line between the list and the panel.
    pub rule: Option<Rect>,
}

/// From this width the panel sits beside the list.
const BESIDE_FROM: u16 = 105;
const LIST_MAX: u16 = 88;
/// The narrowest panel beside the list, with the rule and its two blank cells.
const PANEL_MIN: u16 = 45;
/// The list keeps its heads and three rows above a panel that needs room.
const LIST_KEEPS: u16 = 4;

/// The layout of a screen. `need` is the height a question or menu in the panel asks for: a
/// panel below the list grows for it, and takes the whole body when the list would be too low.
pub fn layout(size: (u16, u16), empty: bool, need: Option<&dyn Fn(u16) -> usize>) -> Layout {
    let (w, h) = size;
    let body = Rect::new(0, 2, w, h.saturating_sub(4));
    let split = |list: Rect, panel: Option<Rect>, rule: Option<Rect>| Layout {
        body,
        list,
        rows: Rect::new(
            list.x,
            list.y + 1,
            list.width,
            list.height.saturating_sub(1),
        ),
        panel,
        rule,
    };
    let inset = |r: Rect| Rect::new(r.x + 1, r.y, r.width.saturating_sub(2), r.height);
    if empty && need.is_none() {
        return split(body, None, None);
    }
    if w >= BESIDE_FROM {
        let lw = (w - PANEL_MIN).min(LIST_MAX);
        return split(
            Rect { width: lw, ..body },
            Some(Rect::new(lw + 3, body.y, w - lw - 3, body.height)),
            Some(Rect::new(lw + 1, body.y, 1, body.height)),
        );
    }
    let mut high = if body.height < 7 {
        0
    } else {
        (body.height / 3).clamp(3, 16)
    };
    if let Some(need) = need {
        let want = u16::try_from(need(w.saturating_sub(2)) + 1).unwrap_or(u16::MAX);
        high = high.max(want);
        if empty || high > body.height.saturating_sub(LIST_KEEPS) {
            return split(Rect { height: 0, ..body }, Some(inset(body)), None);
        }
    }
    if high == 0 {
        return split(body, None, None);
    }
    let y = body.bottom() - high;
    split(
        Rect {
            height: body.height - high,
            ..body
        },
        Some(inset(Rect::new(0, y + 1, w, high - 1))),
        Some(Rect::new(0, y, w, 1)),
    )
}

/// The layout now, with room for an open question or menu.
pub fn layout_of(app: &App) -> Layout {
    let empty = app.items.is_empty();
    if matches!(app.modal, Modal::None) {
        return layout(app.size, empty, None);
    }
    let need = |w: u16| match &app.modal {
        // The list of keys keeps its size while typing narrows it.
        Modal::Help { .. } => crate::views::help::content(app, "", 0, w as usize).height(),
        _ => crate::views::modal_content(app, w as usize, usize::MAX).map_or(0, |c| c.height()),
    };
    layout(app.size, empty, Some(&need))
}

/// Rows the list shows when no question is open.
pub fn rows_height(app: &App) -> usize {
    layout(app.size, app.items.is_empty(), None).rows.height as usize
}

/// The first item on screen: `app.scroll`, moved when the list is lower than usual so that the
/// cursor row stays in view.
fn first_item(app: &App, height: u16) -> usize {
    let below = (app.cursor_idx + 1).saturating_sub((height as usize).max(1));
    app.scroll.max(below)
}

pub fn columns(w: u16) -> Vec<Placed> {
    // State dot, then the columns; numbers and the column after them keep two cells apart.
    let mut cols: Vec<(Col, u16, u16)> = Vec::new();
    let (project, app, note);
    if w < 60 {
        let free = w.saturating_sub(21);
        project = (free / 2).min(16);
        app = free - project;
        note = 8;
        cols.extend([
            (Col::Project, 3, project),
            (Col::Port, 0, 6),
            (Col::App, 2, app),
            (Col::Note, 1, note),
        ]);
    } else {
        let wide = w >= 74;
        let free = w - if wide { 33 } else { 21 };
        // The note first: it says what is wrong. Then the names.
        let spare = free.saturating_sub(13 + if wide { 19 } else { 18 } + 8);
        note = 8 + spare.min(6);
        let spare = spare.saturating_sub(6);
        project = 13 + spare.div_ceil(2).min(11);
        app = (free - note - project).min(34);
        cols.extend([
            (Col::Project, 3, project),
            (Col::Port, 0, 6),
            (Col::App, 2, app),
        ]);
        if wide {
            cols.push((Col::Starter, 1, 11));
        }
        cols.extend([(Col::Up, 1, 7), (Col::Note, 2, note)]);
    }
    let mut x = 0;
    cols.into_iter()
        .map(|(col, gap, w)| {
            let p = Placed { col, x: x + gap, w };
            x = p.x + w;
            p
        })
        .collect()
}

pub enum Hit {
    Head(SortKey),
    Item(usize),
    Panel,
    Footer,
    None,
}

pub fn hit(app: &App, x: u16, y: u16) -> Hit {
    let lay = layout_of(app);
    let at = (x, y).into();
    if y + 1 == app.size.1 {
        return Hit::Footer;
    }
    if lay.panel.is_some_and(|d| d.contains(at)) {
        return Hit::Panel;
    }
    if !app.items.is_empty() && lay.list.contains(at) && y == lay.list.y {
        return columns(lay.list.width)
            .iter()
            .find(|p| x >= p.x && x < p.x + p.w)
            .map_or(Hit::None, |p| Hit::Head(p.col.sort_key()));
    }
    if lay.rows.contains(at) {
        let i = first_item(app, lay.rows.height) + (y - lay.rows.y) as usize;
        if matches!(app.items.get(i), Some(Item::Row(_) | Item::Group(_))) {
            return Hit::Item(i);
        }
    }
    Hit::None
}

/// The project column of the row at `idx`: the name on the first row of a block (`lead`) and
/// where it changes, the worktree on every row that is in one.
fn project_text(app: &App, idx: usize, r: &Row, lead: bool) -> String {
    let name_of = |r: &Row| r.doc.project.as_ref().map(|p| p.name.clone());
    let Some(p) = &r.doc.project else {
        let say = app.ledger() && lead;
        return if say { "(no project)" } else { "" }.into();
    };
    let above = idx.checked_sub(1).and_then(|i| match &app.items[i] {
        Item::Row(id) => app.rows.get(id).and_then(name_of),
        // The header of the project view has the name.
        Item::Group(g) if app.view == ViewMode::Project => Some(g.name.clone()),
        _ => None,
    });
    let blocks = app.ledger() || app.view == ViewMode::Project;
    let again = blocks && !(lead && app.ledger()) && above.as_ref() == Some(&p.name);
    // An npm scope would read as a worktree.
    let mut s = if again {
        String::new()
    } else {
        p.name.trim_start_matches('@').to_string()
    };
    if let Some(w) = p.vcs.as_ref().and_then(|v| v.worktree.as_ref()) {
        s.push_str(&format!("@{w}"));
    }
    s
}

/// The app without `(container)`: STARTED BY says it. What changes the meaning of the port
/// number comes after it and is never cut.
fn app_text(r: &Row, w: usize, t: Theme) -> String {
    let d = &r.doc;
    let name = match (&d.framework, &d.container) {
        (Some(_), Some(_)) => crate::state::framework_label(d),
        _ => crate::state::app_label(d),
    };
    let mut end = String::new();
    if d.protocol == "udp" {
        end.push_str(" (udp)");
    }
    if r.merged > 0 {
        end.push_str(&format!(
            " +{}",
            crate::state::plural(r.merged, "port", "ports")
        ));
    }
    let room = w.saturating_sub(width(&end));
    // Better a whole name than the whole word after it.
    let name = match name.strip_suffix(" (container)") {
        Some(short) if width(&name) > room => short.to_string(),
        _ => name,
    };
    format!("{}{end}", fit(&name, room, t.ellipsis()))
}

/// The words of the NOTE column that fit `w`: the worst first, and a count of the others.
fn note_text(r: &Row, w: usize) -> Vec<(String, Role)> {
    let all = notes(r);
    let Some((first, role)) = all.first() else {
        return Vec::new();
    };
    let whole: Vec<&str> = all.iter().map(|n| n.0).collect();
    if width(&whole.join(", ")) <= w {
        let mut v: Vec<(String, Role)> = Vec::new();
        for (i, (word, role)) in all.iter().enumerate() {
            if i > 0 {
                v.push((", ".into(), Role::Normal));
            }
            v.push(((*word).into(), *role));
        }
        return v;
    }
    vec![
        ((*first).into(), *role),
        (format!(" +{}", all.len() - 1), Role::Normal),
    ]
}

/// Char positions of the first subsequence match of `needle` (lowercase) in `text`.
fn match_positions(needle: &str, text: &str) -> Option<Vec<usize>> {
    let mut want = needle.chars().peekable();
    let mut at = Vec::new();
    for (i, c) in text.chars().enumerate() {
        let Some(n) = want.peek() else { break };
        if c.to_lowercase().eq(std::iter::once(*n)) {
            at.push(i);
            want.next();
        }
    }
    (want.peek().is_none() && !at.is_empty()).then_some(at)
}

/// Marks the characters of a shown cell that a fuzzy filter word matched (spec 4.6).
fn underline_matches(app: &App, text: &str, x: u16, y: u16, style: Style, buf: &mut Buffer) {
    let Some(q) = &app.filter.query else { return };
    let mut mark = style.patch(app.theme.style(Role::Match));
    if style.add_modifier.contains(Modifier::REVERSED) {
        mark.fg = style.fg;
    }
    for word in q.fuzzy_words() {
        let Some(at) = match_positions(word, text) else {
            continue;
        };
        let mut cx = x;
        for (i, c) in text.chars().enumerate() {
            let w = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0) as u16;
            if at.contains(&i)
                && let Some(cell) = buf.cell_mut((cx, y))
            {
                cell.set_style(mark);
            }
            cx += w;
        }
    }
}

pub fn render(app: &App, lay: &Layout, buf: &mut Buffer) {
    let t = app.theme;
    if lay.list.height == 0 {
        return;
    }
    let cols = columns(lay.list.width);
    let right = lay.list.right();
    for p in &cols {
        let mut title = p.col.title().to_string();
        // The order the list opens with needs no mark.
        if p.col.sort_key() == app.sort.0 && app.sort != (SortKey::Project, false) {
            title.push_str(if app.sort.1 { "v" } else { "^" });
        }
        let title = fit(&title, p.w as usize, t.ellipsis());
        let x = p.text_x(&title);
        put(buf, x, lay.list.y, &title, t.style(Role::Accent), right);
    }
    let first = first_item(app, lay.rows.height);
    let shown = app.items.iter().enumerate().skip(first);
    for (n, (idx, item)) in shown.take(lay.rows.height as usize).enumerate() {
        let y = lay.rows.y + n as u16;
        let at_cursor = idx == app.cursor_idx;
        match item {
            Item::Gap => {}
            Item::Group(g) => grouped::render_header(app, g, y, lay.list, at_cursor, buf),
            Item::Row(id) => {
                let Some(r) = app.rows.get(id) else { continue };
                let lead = n == 0 || idx == 0 || app.items[idx - 1] == Item::Gap;
                render_row(app, r, (idx, lead), &cols, y, lay.list, buf);
            }
        }
    }
}

fn render_row(
    app: &App,
    r: &Row,
    (idx, lead): (usize, bool),
    cols: &[Placed],
    y: u16,
    list: Rect,
    buf: &mut Buffer,
) {
    let t = app.theme;
    let right = list.right();
    let at_cursor = idx == app.cursor_idx;
    let marked = app.marks.contains(&r.doc.id);
    let mut base = if at_cursor {
        t.style(Role::Selected)
    } else {
        Style::default()
    };
    if r.is_gone() {
        // It cannot be stopped any more: that stays visible under the cursor.
        base = base.patch(t.style(Role::Gone));
    } else if marked && !at_cursor {
        base = base.patch(t.style(Role::Marked));
    }
    fill(buf, Rect::new(list.x, y, list.width, 1), base);
    // The cursor row has one style, so every cell reads the same on any palette.
    let style = |role: Role| {
        if at_cursor {
            base
        } else {
            base.patch(t.style(role))
        }
    };
    let mark = if marked {
        "*"
    } else if r.new_until.is_some() {
        "+"
    } else {
        ""
    };
    put(buf, list.x, y, mark, style(Role::New), right);
    if !r.is_gone() {
        let state = State::of(r);
        put(buf, list.x + 1, y, t.dot(state), style(state.role()), right);
    }
    for p in cols {
        let w = p.w as usize;
        let staged = app.staging && !r.is_gone() && r.stopping.is_none();
        let (text, role) = match p.col {
            Col::Project if staged => (if lead { t.ellipsis() } else { "" }.into(), Role::Normal),
            Col::App | Col::Starter | Col::Note if staged => (t.loading().into(), Role::Normal),
            Col::Project => (project_text(app, idx, r, lead), Role::Strong),
            Col::Port => (r.doc.port.to_string(), Role::Port),
            Col::App => (app_text(r, w, t), Role::Normal),
            Col::Starter => (starter(&r.doc), Role::Normal),
            Col::Up => (up_label(&r.doc), Role::Normal),
            Col::Note => {
                let mut x = p.x;
                for (word, role) in note_text(r, w) {
                    let room = (p.x + p.w).saturating_sub(x) as usize;
                    let word = fit(&word, room, t.ellipsis());
                    x = put(buf, x, y, &word, style(role), right);
                }
                continue;
            }
        };
        let text = fit(&text, w, t.ellipsis());
        let x = p.text_x(&text);
        put(buf, x, y, &text, style(role), right);
        if p.col != Col::Up {
            underline_matches(app, &text, x, y, style(role), buf);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_match_positions() {
        assert_eq!(match_positions("shp", "Shop"), Some(vec![0, 1, 3]));
        assert_eq!(match_positions("321", "3210"), Some(vec![0, 1, 2]));
        assert_eq!(match_positions("xyz", "shop"), None);
    }

    #[test]
    fn columns_never_touch_or_leave_the_list() {
        for w in 40..=104 {
            let cols = columns(w);
            for c in cols.windows(2) {
                let gap = u16::from(c[1].col != Col::Port);
                assert!(c[1].x >= c[0].x + c[0].w + gap, "{w}: {c:?}");
            }
            let last = cols.last().unwrap();
            assert!(last.x + last.w <= w, "{w}: {last:?}");
            assert!(last.w >= "network".len() as u16, "{w}: {last:?}");
        }
    }

    #[test]
    fn the_panel_is_beside_the_list_from_105_columns() {
        for w in 40..=240 {
            let l = layout((w, 35), false, None);
            let panel = l.panel.unwrap();
            assert_eq!(panel.x > 1, w >= 105, "{w}");
            assert!(l.list.width <= 88 || w < 105);
            assert!(panel.right() <= w);
        }
        // Below, the list keeps more than half; a question may take everything.
        let l = layout((80, 24), false, None);
        assert_eq!((l.list.height, l.panel.unwrap().height), (14, 5));
        let l = layout((80, 24), false, Some(&|_| 12));
        assert_eq!((l.list.height, l.panel.unwrap().height), (7, 12));
        let l = layout((46, 12), false, Some(&|_| 12));
        assert_eq!((l.list.height, l.panel.unwrap().height), (0, 8));
    }
}
