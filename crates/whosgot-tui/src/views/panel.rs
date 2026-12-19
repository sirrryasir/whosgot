//! Styled text for the panel beside or below the list: lines that scroll, and keys that stay.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::theme::{Role, Theme};
use crate::views::{fill, fit, put, width};

pub type Seg = (String, Role);
pub type Line = Vec<Seg>;

pub fn seg(text: impl Into<String>, role: Role) -> Seg {
    (text.into(), role)
}

pub fn line(text: impl Into<String>, role: Role) -> Line {
    vec![seg(text, role)]
}

pub fn line_width(l: &Line) -> usize {
    l.iter().map(|s| width(&s.0)).sum()
}

/// Draws `l` from `x`, cut before `limit` with an ellipsis.
pub fn draw_line(buf: &mut Buffer, x: u16, y: u16, l: &Line, limit: u16, t: Theme) -> u16 {
    let mut x = x;
    for (text, role) in l {
        let room = limit.saturating_sub(x) as usize;
        x = put(
            buf,
            x,
            y,
            &fit(text, room, t.ellipsis()),
            t.style(*role),
            limit,
        );
    }
    x
}

/// `s` broken at spaces into lines of at most `w` cells; a longer word is broken too, so no
/// part of a path or a command line is lost.
pub fn wrap(s: &str, w: usize) -> Vec<String> {
    let w = w.max(1);
    let mut out = Vec::new();
    let mut cur = String::new();
    for word in s.split(' ') {
        if !cur.is_empty() && width(&cur) + 1 + width(word) > w {
            out.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        for c in word.chars() {
            if width(&cur) + width(c.encode_utf8(&mut [0; 4])) > w {
                out.push(std::mem::take(&mut cur));
            }
            cur.push(c);
        }
    }
    out.push(cur);
    out
}

/// Key hints in as few lines as fit, three spaces apart.
pub fn flow(keys: &[(&str, String)], w: usize) -> Vec<Line> {
    let mut out: Vec<Line> = vec![Vec::new()];
    for (key, label) in keys {
        let need = width(key) + 1 + width(label);
        if let Some(l) = out.last_mut() {
            if !l.is_empty() && line_width(l) + 3 + need > w {
                out.push(Vec::new());
            } else if !l.is_empty() {
                l.push(seg("   ", Role::Normal));
            }
        }
        if let Some(l) = out.last_mut() {
            l.push(seg(*key, Role::Key));
            l.push(seg(format!(" {label}"), Role::Normal));
        }
    }
    out
}

/// What the panel shows: `head` and `keys` stay on screen, `text` between them scrolls.
#[derive(Default, Clone, PartialEq)]
pub struct Content {
    pub head: Vec<Line>,
    pub text: Vec<Line>,
    pub keys: Vec<Line>,
    pub scroll: usize,
    /// The chosen line of a list: drawn as a bar and kept in view.
    pub at: Option<usize>,
    /// Something else on screen says that there is more.
    pub quiet: bool,
    /// The first lines of the text that must have been on screen before the question is answered.
    pub must_see: usize,
}

/// Below this height a question has no blank lines at all.
const LOW: usize = 12;

/// How the lines of a `Content` share a panel.
struct Split {
    text: usize,
    keys: usize,
    count: bool,
}

impl Content {
    fn keys_height(&self) -> usize {
        match self.keys.len() {
            0 => 0,
            n => n + 1,
        }
    }

    /// Lines needed to show everything.
    pub fn height(&self) -> usize {
        self.head.len() + self.text.len() + self.keys_height()
    }

    /// A question that does not fit `h` starts its text right under the title.
    pub fn tighten(mut self, h: usize) -> Self {
        if self.height() <= h {
            return self;
        }
        let (mut i, must) = (0, self.must_see);
        self.text.retain(|l| {
            let keep = line_width(l) > 0 || (i > 0 && h >= LOW);
            self.must_see -= usize::from(!keep && i < must);
            i += 1;
            keep
        });
        self
    }

    /// The head without its blank lines when not everything fits.
    fn head_lines(&self, h: usize) -> impl Iterator<Item = &Line> {
        let tight = self.height() > h;
        self.head.iter().filter(move |l| !tight || !l.is_empty())
    }

    /// When not everything fits, one line counts the rest, and the keys keep one line if
    /// more of them would leave the text too little room to scroll in.
    fn split(&self, h: usize) -> Split {
        if self.height() <= h {
            return Split {
                text: self.text.len(),
                keys: self.keys.len(),
                count: false,
            };
        }
        let count = !self.quiet;
        let free = h.saturating_sub(self.head_lines(h).count() + usize::from(count));
        let keys = match self.keys.len() {
            // What a question is about matters more than its other keys.
            n if self.must_see > 0 && free + 1 < 4 * n => n.min(1 + usize::from(free >= 7)),
            n if free >= n + 2 => n,
            n => n.min(1),
        };
        Split {
            text: free.saturating_sub(keys),
            keys,
            count,
        }
    }

    pub fn max_scroll(&self, h: usize) -> usize {
        self.text.len().saturating_sub(self.split(h).text)
    }

    /// The first line of the text on screen.
    fn top(&self, h: usize) -> usize {
        let room = self.split(h).text;
        let s = match self.at {
            Some(at) if at >= room => at + 1 - room,
            Some(_) => 0,
            None => self.scroll,
        };
        s.min(self.max_scroll(h))
    }

    /// The lines of the text on screen: the first one and the one after the last.
    pub fn window(&self, h: usize) -> (usize, usize) {
        let top = self.top(h);
        (top, (top + self.split(h).text).min(self.text.len()))
    }

    /// Lines of text below the last one on screen.
    pub fn below(&self, h: usize) -> usize {
        self.max_scroll(h) - self.top(h)
    }

    /// Draws into `r`; `more` names the keys that scroll, for the line that counts the rest.
    pub fn render(&self, r: Rect, more: &str, buf: &mut Buffer, t: Theme) {
        fill(buf, r, ratatui::style::Style::default());
        let h = r.height as usize;
        let (split, top) = (self.split(h), self.top(h));
        let mut y = r.y;
        for l in self.head_lines(h).take(h) {
            draw_line(buf, r.x, y, l, r.right(), t);
            y += 1;
        }
        for (i, l) in self.text.iter().enumerate().skip(top).take(split.text) {
            if self.at == Some(i) {
                let plain: String = l.iter().map(|s| s.0.as_str()).collect();
                let style = t.style(Role::Selected);
                fill(buf, Rect::new(r.x, y, r.width, 1), style);
                let text = fit(&plain, r.width as usize, t.ellipsis());
                put(buf, r.x, y, &text, style, r.right());
            } else {
                draw_line(buf, r.x, y, l, r.right(), t);
            }
            y += 1;
        }
        if split.count && y < r.bottom() {
            let s = match self.below(h) {
                0 => format!("The end: {more}"),
                1 => format!("1 more line: {more}"),
                n => format!("{n} more lines: {more}"),
            };
            draw_line(buf, r.x, y, &line(s, Role::Accent), r.right(), t);
        }
        y += 1;
        for k in self.keys.iter().take(split.keys) {
            if y < r.bottom() {
                draw_line(buf, r.x, y, k, r.right(), t);
            }
            y += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(c: &Content, h: u16) -> String {
        let r = Rect::new(0, 0, 30, h);
        let mut buf = Buffer::empty(r);
        let t = Theme {
            color: false,
            ascii: true,
        };
        c.render(r, "j k", &mut buf, t);
        (0..h)
            .map(|y| (0..30).map(|x| buf[(x, y)].symbol()).collect::<String>() + "\n")
            .collect()
    }

    #[test]
    fn wrapping_loses_nothing() {
        assert_eq!(wrap("a bb ccc", 4), ["a bb", "ccc"]);
        assert_eq!(wrap("/a/long/path x", 6), ["/a/lon", "g/path", "x"]);
        assert_eq!(wrap("", 6), [""]);
    }

    #[test]
    fn title_and_keys_stay_on_screen_and_all_text_can_be_reached() {
        let mut c = Content {
            head: vec![line("Stop?", Role::Alert)],
            text: (0..9)
                .map(|i| line(format!("line {i}"), Role::Normal))
                .collect(),
            keys: vec![line("y stop", Role::Key), line("f force", Role::Key)],
            ..Content::default()
        };
        for h in 4..=15 {
            c.scroll = 0;
            let mut seen = shown(&c, h);
            assert!(
                seen.contains("Stop?") && seen.contains("y stop"),
                "{h}\n{seen}"
            );
            assert_eq!(seen.contains("more line"), h < 13, "{h}\n{seen}");
            for s in 1..=c.max_scroll(h as usize) {
                c.scroll = s;
                seen.push_str(&shown(&c, h));
            }
            assert!((0..9).all(|i| seen.contains(&format!("line {i}"))), "{h}");
            assert_eq!(c.below(h as usize), 0);
        }
    }
}
