//! Aligned text output (spec 5.1): colour only on a terminal, ASCII with `--ascii`.

use std::time::Duration;

use whosgot_core::schema::{ListenerDoc, ProcessDoc, ReasonDoc};

#[derive(Debug, Clone, Copy)]
pub struct Style {
    pub color: bool,
    pub ascii: bool,
}

impl Style {
    /// Marker after an origin whose starter is gone, as in the TUI (spec 4.8).
    pub fn orphan(&self) -> &'static str {
        if self.ascii { "~" } else { "\u{2020}" }
    }

    pub fn paint(&self, code: Option<&str>, text: &str) -> String {
        match (self.color, code) {
            (true, Some(c)) => format!("\u{1b}[{c}m{text}\u{1b}[0m"),
            _ => text.to_string(),
        }
    }

    pub fn state(&self, verdict: &str) -> Option<&'static str> {
        match verdict {
            "active" => Some("32"),
            "stale" => Some("33"),
            "idle" | "unknown" => Some("2"),
            _ => None,
        }
    }
}

/// `41m`, `5h 12m`, `3d 2h`.
pub fn duration(secs: u64) -> String {
    let (d, h, m) = (secs / 86400, secs % 86400 / 3600, secs % 3600 / 60);
    let part = |a: u64, au: &str, b: u64, bu: &str| {
        if b == 0 {
            format!("{a}{au}")
        } else {
            format!("{a}{au} {b}{bu}")
        }
    };
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{m}m"),
        3600..=86399 => part(h, "h", m, "m"),
        _ => part(d, "d", h, "h"),
    }
}

/// Seconds with one decimal under a minute, else the coarse form: `0.4s`, `2m`.
pub fn elapsed(d: Duration) -> String {
    if d.as_secs() < 60 {
        format!("{:.1}s", d.as_secs_f64())
    } else {
        duration(d.as_secs())
    }
}

pub struct Cell(pub String, pub Option<&'static str>);

impl From<String> for Cell {
    fn from(s: String) -> Self {
        Cell(s, None)
    }
}

/// Columns padded to the widest cell, three spaces apart. `right` lists right-aligned columns.
/// The last column is never padded.
pub fn table(headers: Option<&[&str]>, rows: &[Vec<Cell>], right: &[usize], st: &Style) -> String {
    let cols = headers.map_or_else(|| rows.first().map_or(0, Vec::len), <[&str]>::len);
    let mut width = vec![0usize; cols];
    let len = |s: &str| s.chars().count();
    for (i, h) in headers.unwrap_or_default().iter().enumerate() {
        width[i] = len(h);
    }
    for r in rows {
        for (i, c) in r.iter().enumerate() {
            width[i] = width[i].max(len(&c.0));
        }
    }
    let line = |cells: Vec<(&str, Option<&str>)>| {
        let mut out = String::new();
        for (i, (text, code)) in cells.iter().enumerate() {
            let pad = width[i].saturating_sub(len(text));
            let last = i + 1 == cells.len();
            if i > 0 {
                out.push_str("   ");
            }
            if right.contains(&i) {
                out.push_str(&" ".repeat(pad));
            }
            out.push_str(&st.paint(*code, text));
            if !right.contains(&i) && !last {
                out.push_str(&" ".repeat(pad));
            }
        }
        out.push('\n');
        out
    };
    let mut s = String::new();
    if let Some(h) = headers {
        s.push_str(&line(h.iter().map(|h| (*h, None)).collect()));
    }
    for r in rows {
        s.push_str(&line(r.iter().map(|c| (c.0.as_str(), c.1)).collect()));
    }
    s
}

/// `Next.js 16`, `api (container)`, or the process label.
pub fn app(d: &ListenerDoc) -> String {
    let base = d.framework.as_ref().map(|f| {
        let major = f.version.as_deref().and_then(|v| v.split('.').next());
        major.map_or_else(|| f.name.clone(), |m| format!("{} {m}", f.name))
    });
    match (&d.container, base) {
        (Some(_), Some(b)) => format!("{b} (container)"),
        (Some(c), None) => format!(
            "{} (container)",
            c.compose
                .as_ref()
                .map_or(c.name.as_str(), |k| k.service.as_str())
        ),
        (None, Some(b)) => b,
        (None, None) => d
            .process
            .as_ref()
            .map_or_else(|| "-".into(), ProcessDoc::label),
    }
}

pub fn bind(d: &ListenerDoc) -> &str {
    match (d.exposure.wildcard, d.exposure.level.as_str()) {
        (true, _) => "all",
        (_, "loopback") => "local",
        (_, "lan") => "LAN",
        (_, "vpn") => "VPN",
        (_, l) => l,
    }
}

pub fn origin(d: &ListenerDoc, st: &Style) -> String {
    let id = d.origin.id.clone().unwrap_or_else(|| d.origin.kind.clone());
    if d.origin.orphaned {
        format!("{id} {}", st.orphan())
    } else {
        id
    }
}

pub fn project(d: &ListenerDoc) -> String {
    d.project
        .as_ref()
        .map_or_else(|| "-".into(), |p| p.display_name.clone())
}

pub fn up(d: &ListenerDoc) -> String {
    d.uptime_secs.map_or_else(|| "-".into(), duration)
}

pub fn conn(d: &ListenerDoc) -> String {
    d.activity
        .connections
        .map_or_else(|| "-".into(), |c| c.to_string())
}

pub fn pid(d: &ListenerDoc) -> String {
    d.process
        .as_ref()
        .map_or_else(|| "-".into(), |p| p.pid.to_string())
}

pub fn port(d: &ListenerDoc) -> String {
    if d.protocol == "udp" {
        format!("{}/udp", d.port)
    } else {
        d.port.to_string()
    }
}

/// One reason in words.
pub fn reason(r: &ReasonDoc) -> String {
    let span = r
        .detail
        .as_deref()
        .and_then(|s| humantime::parse_duration(s).ok())
        .map(|d| duration(d.as_secs()));
    match (r.code.as_str(), span) {
        ("no-connections", Some(s)) => format!("no connections for {s}"),
        ("no-connections", None) => "no connections".into(),
        ("no-cpu", Some(s)) => format!("no CPU use for {s}"),
        ("no-cpu", None) => "no CPU use".into(),
        ("orphaned", _) => "starter session ended".into(),
        ("cwd-deleted", _) => "working directory deleted".into(),
        ("worktree-gone", _) => "worktree gone".into(),
        ("exe-deleted", _) => "executable deleted".into(),
        ("low-lifetime-cpu", _) => "almost no CPU in its lifetime".into(),
        (c, _) => c.replace('-', " "),
    }
}

pub fn reasons(d: &ListenerDoc) -> String {
    let parts: Vec<String> = d.staleness.reasons.iter().map(reason).collect();
    if parts.is_empty() {
        "-".into()
    } else {
        parts.join("; ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_are_coarse() {
        assert_eq!(duration(5), "5s");
        assert_eq!(duration(41 * 60), "41m");
        assert_eq!(duration(5 * 3600 + 12 * 60), "5h 12m");
        assert_eq!(duration(2 * 3600), "2h");
        assert_eq!(duration(3 * 86400 + 2 * 3600 + 5), "3d 2h");
    }

    #[test]
    fn table_aligns_and_right_aligns() {
        let st = Style {
            color: false,
            ascii: true,
        };
        let rows = vec![
            vec![
                Cell("1".into(), None),
                Cell("9".into(), None),
                Cell("x".into(), None),
            ],
            vec![
                Cell("100".into(), None),
                Cell("10".into(), None),
                Cell("yy".into(), None),
            ],
        ];
        let t = table(Some(&["A", "BB", "C"]), &rows, &[1], &st);
        assert_eq!(t, "A     BB   C\n1      9   x\n100   10   yy\n");
    }
}
