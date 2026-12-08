//! `devports ls` (spec 5.3), and the listing printer `stale` shares.

use devports_core::engine::Depth;
use devports_core::schema::SnapshotDoc;

use super::{Ctx, Outcome, Selection, View, observe_view, select};
use crate::cli::{GroupBy, LsArgs, ShapeArgs};
use crate::error::CliError;
use crate::output::fields;
use crate::output::human::{self, Cell, table};
use crate::output::json;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Ls,
    Stale,
}

pub fn run(ctx: &Ctx, args: &LsArgs) -> Outcome {
    let config = ctx.config_lenient();
    let sel = Selection::parse(&args.filter, &[])?;
    let include_hidden = ctx.include_hidden(&config, &sel);
    let mut engine = ctx.engine(config.clone())?;
    let v = observe_view(ctx, &mut engine, Depth::Full, &config, ctx.g.json)?;
    let idx = select(&v, &sel, include_hidden, &args.shape);
    print_listing(ctx, &v, &sel, &idx, &args.shape, include_hidden, Mode::Ls)?;
    Ok(0)
}

/// The snapshot document narrowed to the listeners shown; the summary still describes the
/// whole machine, with `shown` set to what is printed.
pub fn narrowed(v: &View, idx: &[usize]) -> SnapshotDoc {
    let mut doc = v.doc.clone();
    doc.listeners = idx.iter().map(|&i| doc.listeners[i].clone()).collect();
    doc.summary.shown = doc.listeners.len() as u32;
    doc
}

pub fn print_listing(
    ctx: &Ctx,
    v: &View,
    sel: &Selection,
    idx: &[usize],
    shape: &ShapeArgs,
    include_hidden: bool,
    mode: Mode,
) -> Result<(), CliError> {
    if ctx.g.json {
        json::print(&narrowed(v, idx));
        return Ok(());
    }
    if let Some(list) = &shape.fields {
        let names = fields::parse(list)?;
        let mut out = String::new();
        for &i in idx {
            out.push_str(&fields::row(&v.doc.listeners[i], &names));
            out.push('\n');
        }
        print!("{out}");
        return Ok(());
    }
    let st = &ctx.style;
    let group = shape.group.unwrap_or(GroupBy::None);
    let row = |i: usize, grouped: bool| -> Vec<Cell> {
        let d = &v.doc.listeners[i];
        let l = &v.snap.listeners[i];
        let state = Cell(d.staleness.verdict.clone(), st.state(&d.staleness.verdict));
        let mut c = vec![Cell(human::port(d), None)];
        match mode {
            Mode::Ls => {
                let bind = if l.exposure.warn {
                    format!("{} !", human::bind(d))
                } else {
                    human::bind(d).to_string()
                };
                c.push(Cell(bind, l.exposure.warn.then_some("31")));
                if !grouped {
                    c.push(human::project(d).into());
                }
                c.extend([
                    human::app(d).into(),
                    human::origin(d, st).into(),
                    human::up(d).into(),
                    state,
                    human::conn(d).into(),
                ]);
                if !grouped {
                    c.push(human::pid(d).into());
                }
            }
            Mode::Stale => {
                if !grouped {
                    c.push(human::project(d).into());
                }
                c.extend([
                    human::app(d).into(),
                    human::origin(d, st).into(),
                    human::up(d).into(),
                    d.staleness
                        .idle_secs
                        .map_or_else(|| "-".into(), human::duration)
                        .into(),
                    human::reasons(d).into(),
                ]);
            }
        }
        c
    };
    let right: &[usize] = match (mode, group == GroupBy::None) {
        (Mode::Ls, true) => &[7],
        (Mode::Ls, false) => &[6],
        _ => &[],
    };
    let mut text = String::new();
    if group == GroupBy::None {
        let headers: &[&str] = match mode {
            Mode::Ls => &[
                "PORT", "BIND", "PROJECT", "APP", "ORIGIN", "UP", "STATE", "CONN", "PID",
            ],
            Mode::Stale => &["PORT", "PROJECT", "APP", "ORIGIN", "UP", "IDLE", "REASON"],
        };
        let rows: Vec<Vec<Cell>> = idx.iter().map(|&i| row(i, false)).collect();
        if !rows.is_empty() {
            text = table(Some(headers), &rows, right, st);
        }
    } else {
        let key = |i: usize| -> (String, String) {
            let d = &v.doc.listeners[i];
            match (group, &d.project) {
                (GroupBy::Project, Some(p)) => (p.name.clone(), tilde(&p.root)),
                (GroupBy::Project, None) => ("~".into(), "(no project)".into()),
                _ => {
                    let o = d.origin.id.clone().unwrap_or_else(|| d.origin.kind.clone());
                    (o, String::new())
                }
            }
        };
        let mut keys: Vec<(String, String)> = idx.iter().map(|&i| key(i)).collect();
        keys.sort();
        keys.dedup();
        let rows: Vec<(usize, Vec<Cell>)> = idx.iter().map(|&i| (i, row(i, true))).collect();
        // One column layout for every group, so ports line up down the page.
        let all: Vec<Vec<Cell>> = rows
            .iter()
            .map(|(_, r)| r.iter().map(|c| Cell(c.0.clone(), c.1)).collect())
            .collect();
        let body = table(None, &all, right, st);
        let lines: Vec<&str> = body.lines().collect();
        for (gk, gd) in &keys {
            let title = if gd.is_empty() {
                gk.clone()
            } else {
                format!("{}  {gd}", if gk == "~" { "" } else { gk })
                    .trim()
                    .to_string()
            };
            text.push_str(&format!("{title}\n"));
            for (n, (i, _)) in rows.iter().enumerate() {
                if key(*i) == (gk.clone(), gd.clone()) {
                    text.push_str(&format!("  {}\n", lines[n]));
                }
            }
        }
    }
    print!("{text}");
    summary(ctx, v, sel, idx, include_hidden, mode);
    Ok(())
}

fn tilde(p: &str) -> String {
    short_home(p, std::env::var("HOME").ok().as_deref())
}

/// Home shortened to `~`, only on a path boundary: `/home/me2` stays as it is.
fn short_home(p: &str, home: Option<&str>) -> String {
    let home = home
        .map(|h| h.trim_end_matches('/'))
        .filter(|h| !h.is_empty());
    match home.and_then(|h| p.strip_prefix(h)) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{rest}"),
        _ => p.to_string(),
    }
}

/// On stderr when stdout is not a terminal, so pipes get rows only.
fn summary(ctx: &Ctx, v: &View, sel: &Selection, idx: &[usize], include_hidden: bool, mode: Mode) {
    if ctx.g.quiet {
        return;
    }
    let n = idx.len();
    let plural =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut parts = Vec::new();
    match mode {
        Mode::Ls => {
            parts.push(format!("{}.", plural(n, "listener", "listeners")));
            let hidden = (0..v.snap.listeners.len())
                .filter(|&i| {
                    v.snap.listeners[i].hidden_by_default
                        && sel.matches(&v.snap.listeners[i], &v.doc.listeners[i], &v.snap)
                })
                .count();
            if !include_hidden && hidden > 0 {
                parts.push(format!("{hidden} hidden (use --all)."));
            }
            let stale = idx
                .iter()
                .filter(|&&i| v.doc.listeners[i].staleness.verdict == "stale")
                .count();
            if stale > 0 {
                parts.push(format!("{stale} stale."));
            }
            let exposed = idx
                .iter()
                .filter(|&&i| v.snap.listeners[i].exposure.warn)
                .count();
            if exposed > 0 {
                parts.push(format!("{exposed} reachable beyond this machine (!)."));
            }
        }
        Mode::Stale => {
            if n == 0 {
                parts.push("No stale listeners.".into());
            } else {
                parts.push(format!(
                    "{}.",
                    plural(n, "stale listener", "stale listeners")
                ));
                parts.push(format!(
                    "Stop {} with: devports stale --kill",
                    if n == 1 { "it" } else { "them" }
                ));
            }
        }
    }
    let line = parts.join(" ");
    if ctx.out_tty {
        println!("\n{line}");
    } else {
        eprintln!("{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::short_home;

    #[test]
    fn home_shortens_only_on_a_path_boundary() {
        assert_eq!(short_home("/home/me/Dev/x", Some("/home/me")), "~/Dev/x");
        assert_eq!(short_home("/home/me", Some("/home/me/")), "~");
        assert_eq!(short_home("/home/me2/x", Some("/home/me")), "/home/me2/x");
        assert_eq!(short_home("/x", Some("")), "/x");
        assert_eq!(short_home("/x", None), "/x");
    }
}
