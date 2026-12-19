//! The main table (spec 4.2) and its geometry, which the mouse handler shares.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use crate::app::App;
use crate::state::{
    Item, Row, SortKey, ViewMode, bind_label, conn_label, origin_label, owner_label, port_label,
    project_label, state_label, up_label,
};
use crate::theme::Role;
use crate::views::{fill, fit, grouped, put};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Col {
    Port,
    Bind,
    Project,
    App,
    Origin,
    Up,
    State,
    Conn,
    Pid,
    User,
}

impl Col {
    fn title(self) -> &'static str {
        match self {
            Col::Port => "PORT",
            Col::Bind => "BIND",
            Col::Project => "PROJECT",
            Col::App => "APP",
            Col::Origin => "ORIGIN",
            Col::Up => "UP",
            Col::State => "STATE",
            Col::Conn => "CONN",
            Col::Pid => "PID",
            Col::User => "USER",
        }
    }

    fn fixed(self) -> u16 {
        match self {
            Col::Port => 9,
            Col::Bind => 8,
            Col::Origin => 14,
            Col::Up => 7,
            Col::State => 8,
            Col::Conn => 5,
            Col::Pid => 7,
            Col::User => 8,
            Col::Project | Col::App => 0,
        }
    }

    /// Numbers line up on their last digit, under a heading on the same side.
    fn right(self) -> bool {
        matches!(self, Col::Conn | Col::Pid)
    }

    fn sort_key(self) -> Option<SortKey> {
        Some(match self {
            Col::Port => SortKey::Port,
            Col::Bind => SortKey::Exposure,
            Col::Project => SortKey::Project,
            Col::App => SortKey::App,
            Col::Origin => SortKey::Origin,
            Col::Up => SortKey::Uptime,
            Col::State => SortKey::State,
            Col::Conn => SortKey::Conn,
            Col::Pid | Col::User => return None,
        })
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
            self.w.saturating_sub(crate::views::width(text) as u16)
        } else {
            0
        };
        self.x + pad
    }
}

pub struct Layout {
    /// Between the two rules.
    pub body: Rect,
    /// Table part of the body (column heads and rows).
    pub table: Rect,
    pub heads_y: u16,
    pub rows: Rect,
    pub details: Option<Rect>,
}

const SIDE_PANE: u16 = 62;
const FLEX_MIN: u16 = 12;
/// Between two columns.
const GAP: u16 = 2;

pub fn layout(size: (u16, u16), details_open: bool) -> Layout {
    let (w, h) = size;
    let body = Rect::new(0, 2, w, h.saturating_sub(4));
    let mut table = body;
    let mut details = None;
    if details_open {
        if w >= 140 {
            details = Some(Rect::new(w - SIDE_PANE, body.y, SIDE_PANE, body.height));
            table.width = w - SIDE_PANE;
        } else {
            let dh = 12.min(body.height / 2);
            details = Some(Rect::new(0, body.bottom() - dh, w, dh));
            table.height = body.height - dh;
        }
    }
    let rows = Rect::new(
        table.x,
        table.y + 1,
        table.width,
        table.height.saturating_sub(1),
    );
    Layout {
        body,
        table,
        heads_y: table.y,
        rows,
        details,
    }
}

pub fn rows_height(app: &App) -> usize {
    layout(app.size, app.details_open && !app.items.is_empty())
        .rows
        .height as usize
}

pub fn columns(width: u16, grouped: bool, show_user: bool) -> Vec<Placed> {
    let x0: u16 = if grouped { 5 } else { 3 };
    let mut cols = vec![Col::Port, Col::Bind];
    if !grouped {
        cols.push(Col::Project);
    }
    cols.push(Col::App);
    if width >= 60 {
        cols.extend([Col::Origin, Col::Up, Col::State, Col::Conn]);
        if width >= 120 {
            cols.push(Col::Pid);
        }
        if width >= 140 || show_user {
            cols.push(Col::User);
        }
    }
    let need = |cols: &[Col]| {
        let flex = cols
            .iter()
            .filter(|c| matches!(c, Col::Project | Col::App))
            .count() as u16;
        x0 + cols.iter().map(|c| c.fixed()).sum::<u16>()
            + flex * FLEX_MIN
            + cols.len().saturating_sub(1) as u16 * GAP
            + 1
    };
    for drop in [
        Col::User,
        Col::Conn,
        Col::Pid,
        Col::State,
        Col::Origin,
        Col::Up,
    ] {
        if need(&cols) <= width {
            break;
        }
        cols.retain(|c| *c != drop);
    }
    let flex = cols
        .iter()
        .filter(|c| matches!(c, Col::Project | Col::App))
        .count() as u16;
    let extra = width.saturating_sub(need(&cols));
    // Too narrow even for the last columns: the text ones shrink, so their end stays on screen.
    let flex_min = FLEX_MIN.saturating_sub(need(&cols).saturating_sub(width).div_ceil(flex.max(1)));
    let mut x = x0;
    cols.into_iter()
        .map(|col| {
            // The app column gets two thirds of the spare room when both are shown.
            let w = if col == Col::App {
                (flex_min + if flex == 2 { extra - extra / 3 } else { extra }).min(40)
            } else if col == Col::Project {
                (flex_min + extra / 3).min(28)
            } else {
                col.fixed()
            };
            let p = Placed { col, x, w };
            x += w + GAP;
            p
        })
        .collect()
}

fn show_user(app: &App) -> bool {
    app.rows.values().any(|r| {
        r.shown
            && !r.is_gone()
            && r.doc
                .owner
                .as_ref()
                .is_some_and(|o| o.user.is_some() && o.user != app.host.user)
    })
}

pub fn cols_for(app: &App, width: u16) -> Vec<Placed> {
    columns(width, app.view != ViewMode::Flat, show_user(app))
}

pub enum Hit {
    Head(SortKey),
    Item(usize),
    Details,
    Footer,
    None,
}

pub fn hit(app: &App, x: u16, y: u16) -> Hit {
    let lay = layout(app.size, app.details_open && !app.items.is_empty());
    if y + 1 == app.size.1 {
        return Hit::Footer;
    }
    if lay.details.is_some_and(|d| d.contains((x, y).into())) {
        return Hit::Details;
    }
    if y == lay.heads_y {
        return cols_for(app, lay.table.width)
            .iter()
            .find(|p| x >= p.x && x < p.x + p.w)
            .and_then(|p| p.col.sort_key())
            .map_or(Hit::None, Hit::Head);
    }
    if lay.rows.contains((x, y).into()) {
        let i = app.scroll + (y - lay.rows.y) as usize;
        if i < app.items.len() {
            return Hit::Item(i);
        }
    }
    Hit::None
}

fn cell(app: &App, r: &Row, col: Col) -> (String, Role) {
    let d = &r.doc;
    let t = &app.theme;
    match col {
        Col::Port => (port_label(d, r.merged), Role::Normal),
        Col::Project | Col::App | Col::Origin | Col::State
            if app.staging && !r.is_gone() && r.stopping.is_none() =>
        {
            (t.loading().to_string(), Role::Muted)
        }
        Col::Bind => {
            let b = bind_label(d);
            let bang = if r.exposed() { " !" } else { "" };
            let role = match b {
                "public" => Role::Alert,
                "LAN" | "vpn" | "all" if r.exposed() => Role::Warn,
                _ => Role::Normal,
            };
            (format!("{b}{bang}"), role)
        }
        Col::Project => (project_label(d), Role::Normal),
        Col::App => {
            let mut s = crate::state::app_label(d);
            if app.view != ViewMode::Flat
                && let Some(w) = d
                    .project
                    .as_ref()
                    .and_then(|p| p.vcs.as_ref()?.worktree.clone())
            {
                s.push_str(&format!(" @{w}"));
            }
            if r.restricted() {
                s.push_str(&format!(" {}", t.restricted()));
            }
            (s, Role::Normal)
        }
        Col::Origin => {
            let role = if d.origin.confidence == "low" {
                Role::Warn
            } else {
                Role::Normal
            };
            (origin_label(d, t.orphan()), role)
        }
        Col::Up => (up_label(d), Role::Normal),
        Col::State => {
            if r.stopping.is_some() {
                return ("stopping".into(), Role::Warn);
            }
            let s = state_label(d);
            let role = match s {
                "active" => Role::Ok,
                "idle" => Role::Warn,
                "stale" => Role::Stale,
                _ => Role::Normal,
            };
            (s.to_string(), role)
        }
        Col::Conn => (conn_label(d), Role::Normal),
        Col::Pid => (
            d.process
                .as_ref()
                .map_or_else(|| "-".into(), |p| p.pid.to_string()),
            Role::Normal,
        ),
        Col::User => (owner_label(d), Role::Normal),
    }
}

fn row_role(r: &Row) -> Role {
    if r.is_gone() {
        Role::Gone
    } else {
        Role::Normal
    }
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
    let cols = cols_for(app, lay.table.width);
    let right = lay.table.right();
    // Column heads.
    for p in &cols {
        let mut title = p.col.title().to_string();
        if p.col.sort_key() == Some(app.sort.0) {
            let up = if app.sort.1 { "v" } else { "^" };
            title = format!("{title}{up}");
        }
        let title = fit(&title, p.w as usize, t.ellipsis());
        put(
            buf,
            lay.table.x + p.text_x(&title),
            lay.heads_y,
            &title,
            t.style(Role::Normal),
            right,
        );
    }
    for (n, item) in app
        .items
        .iter()
        .skip(app.scroll)
        .take(lay.rows.height as usize)
        .enumerate()
    {
        let y = lay.rows.y + n as u16;
        let idx = app.scroll + n;
        let at_cursor = idx == app.cursor_idx;
        match item {
            Item::Group(g) => grouped::render_header(app, g, y, lay.table, at_cursor, buf),
            Item::Row(id) => {
                let Some(r) = app.rows.get(id) else { continue };
                let mut base = t.style(row_role(r));
                if app.marks.contains(id) {
                    base = base.patch(t.style(Role::Marked));
                }
                let line = match (at_cursor, r.is_gone()) {
                    (true, false) => t.style(Role::Selected),
                    // A gone row cannot be stopped: that stays visible under the cursor.
                    (true, true) => t.style(Role::Selected).add_modifier(Modifier::CROSSED_OUT),
                    _ => Style::default(),
                };
                fill(buf, Rect::new(lay.table.x, y, lay.table.width, 1), line);
                if at_cursor {
                    put(buf, 1, y, ">", line, right);
                }
                let mark = if app.marks.contains(id) {
                    Some(("*", Role::Marked))
                } else if r.new_until.is_some() {
                    Some(("+", Role::New))
                } else {
                    None
                };
                if let Some((m, role)) = mark {
                    let style = if at_cursor { line } else { t.style(role) };
                    put(buf, 2, y, m, style, right);
                }
                for p in &cols {
                    let (text, role) = cell(app, r, p.col);
                    // The cursor row has one style, so every cell reads the same on any palette.
                    let style = match role {
                        _ if at_cursor => line,
                        _ if text == "-" => base.patch(t.style(Role::Muted)),
                        Role::Normal => base,
                        _ => base.patch(t.style(role)),
                    };
                    let text = fit(&text, p.w as usize, t.ellipsis());
                    let x = lay.table.x + p.text_x(&text);
                    put(buf, x, y, &text, style, right);
                    if matches!(p.col, Col::Port | Col::Project | Col::App | Col::Origin) {
                        underline_matches(app, &text, x, y, style, buf);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::match_positions;

    #[test]
    fn fuzzy_match_positions() {
        assert_eq!(match_positions("shp", "Shop"), Some(vec![0, 1, 3]));
        assert_eq!(match_positions("321", "3210"), Some(vec![0, 1, 2]));
        assert_eq!(match_positions("xyz", "shop"), None);
    }
}
