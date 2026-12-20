//! `whosgot config path|show|init|edit|check|rules` (spec 5.3, 8).

use std::path::PathBuf;

use whosgot_core::config::Config;
use whosgot_core::raw::DiagLevel;
use whosgot_core::rules::{BUILTIN_FRAMEWORKS, BUILTIN_ORIGINS, BUILTIN_PROTECTED};

use super::{Ctx, Outcome};
use crate::cli::ConfigCmd;
use crate::error::{CliError, UNEXPECTED, USAGE};
use crate::output::json;

/// Every default that does something in this version, uncommented. `show` merges the user's file over it; `init` comments it out.
const DEFAULTS: &str = include_str!("default_config.toml");

fn path_in_use(ctx: &Ctx) -> Option<PathBuf> {
    ctx.g.config.clone().or_else(Config::default_path)
}

pub fn run(ctx: &Ctx, cmd: &ConfigCmd) -> Outcome {
    match cmd {
        ConfigCmd::Path => path(ctx),
        ConfigCmd::Show => show(ctx),
        ConfigCmd::Init => init(ctx).map(|()| 0),
        ConfigCmd::Edit => edit(ctx),
        ConfigCmd::Check => check(ctx),
        ConfigCmd::Rules => {
            for (name, text) in [
                ("frameworks.toml", BUILTIN_FRAMEWORKS),
                ("origins.toml", BUILTIN_ORIGINS),
                ("protected.toml", BUILTIN_PROTECTED),
            ] {
                println!(
                    "# Built-in {name}. Copy what you want to change into your config.\n{text}"
                );
            }
            Ok(0)
        }
    }
}

fn path(ctx: &Ctx) -> Outcome {
    let cfg = path_in_use(ctx);
    let state = ctx.state_dir();
    let exists = cfg.as_ref().is_some_and(|p| p.exists());
    if ctx.g.json {
        json::print(&json::with_header(serde_json::json!({
            "config": cfg,
            "config_exists": exists,
            "state_dir": state,
        })));
        return Ok(0);
    }
    match &cfg {
        Some(p) if exists => println!("{}", p.display()),
        Some(p) => println!(
            "{} (not created yet; built-in defaults in use)",
            p.display()
        ),
        None => println!("(no config location on this system)"),
    }
    if let Some(s) = state {
        println!("{}", s.display());
    }
    Ok(0)
}

/// Tables merge key by key; anything else in the file replaces the default.
fn merge(base: &mut toml::Table, over: toml::Table) {
    for (k, v) in over {
        match (base.get_mut(&k), v) {
            (Some(toml::Value::Table(b)), toml::Value::Table(o)) => merge(b, o),
            (_, v) => {
                base.insert(k, v);
            }
        }
    }
}

fn show(ctx: &Ctx) -> Outcome {
    let cfg = ctx.config_strict()?;
    let mut table: toml::Table = toml::from_str(DEFAULTS).map_err(CliError::unexpected)?;
    if let Some(p) = path_in_use(ctx).filter(|p| p.exists()) {
        let text = std::fs::read_to_string(&p).map_err(CliError::unexpected)?;
        let user: toml::Table = toml::from_str(&text).map_err(CliError::unexpected)?;
        merge(&mut table, user);
    }
    if ctx.g.json {
        json::print(&json::with_header(serde_json::json!({ "config": table })));
    } else {
        print!(
            "{}",
            toml::to_string_pretty(&table).map_err(CliError::unexpected)?
        );
    }
    for d in &cfg.diagnostics {
        ctx.note(&format!("whosgot: {}: {}", d.code, d.message));
    }
    Ok(0)
}

fn template() -> String {
    let mut out = String::from(
        "# whosgot config. Everything here is a default; uncomment a line to change it.\n# Run `whosgot config show` for the effective values.\n\n",
    );
    for line in DEFAULTS.lines() {
        if line.is_empty() || line.starts_with('[') {
            out.push_str(line);
        } else {
            out.push_str("# ");
            out.push_str(line);
        }
        out.push('\n');
    }
    out
}

fn init(ctx: &Ctx) -> Result<(), CliError> {
    let Some(p) = path_in_use(ctx) else {
        return Err(CliError::unexpected("no config location on this system"));
    };
    if p.exists() {
        return Err(CliError::new(
            UNEXPECTED,
            format!("{} already exists; it was not changed.", p.display()),
        ));
    }
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| CliError::unexpected(format!("cannot create {}: {e}", dir.display())))?;
    }
    std::fs::write(&p, template())
        .map_err(|e| CliError::unexpected(format!("cannot write {}: {e}", p.display())))?;
    println!("Wrote {}", p.display());
    Ok(())
}

fn edit(ctx: &Ctx) -> Outcome {
    let Some(p) = path_in_use(ctx) else {
        return Err(CliError::unexpected("no config location on this system"));
    };
    if !p.exists() {
        init(ctx)?;
    }
    let editor = ["VISUAL", "EDITOR"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|s| !s.trim().is_empty()))
        .ok_or_else(|| {
            CliError::new(USAGE, "Neither $VISUAL nor $EDITOR is set.")
                .hint(format!("Edit {} yourself.", p.display()))
        })?;
    let mut words = editor.split_whitespace();
    let prog = words.next().unwrap_or("vi");
    let status = std::process::Command::new(prog)
        .args(words)
        .arg(&p)
        .status()
        .map_err(|e| CliError::unexpected(format!("cannot start {prog}: {e}")))?;
    Ok(status.code().unwrap_or(UNEXPECTED))
}

fn check(ctx: &Ctx) -> Outcome {
    let cfg = ctx.config_strict()?;
    let problems: Vec<_> = cfg
        .diagnostics
        .iter()
        .filter(|d| d.level != DiagLevel::Info)
        .collect();
    for d in &problems {
        eprintln!("whosgot: {}: {}", d.code, d.message);
    }
    if ctx.g.json {
        json::print(&json::with_header(serde_json::json!({
            "ok": true,
            "problems": problems.iter().map(|d| serde_json::json!({"code": d.code, "message": d.message})).collect::<Vec<_>>(),
        })));
    } else {
        let at = path_in_use(ctx).filter(|p| p.exists());
        println!(
            "{}",
            at.map_or_else(
                || "No config file; built-in defaults in use.".to_string(),
                |p| format!("{} is valid.", p.display())
            )
        );
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_template_matches_the_built_in_defaults() {
        let c = Config::from_toml(DEFAULTS, "template").unwrap();
        assert!(c.diagnostics.is_empty(), "{:?}", c.diagnostics);
        let d = Config::default();
        assert_eq!(c.general, d.general);
        assert_eq!(c.stale, d.stale);
        assert_eq!(c.stop, d.stop);
        assert_eq!(c.protect, d.protect);
        assert_eq!(c.exposure, d.exposure);
        assert_eq!(c.find_free, d.find_free);
        assert_eq!(c.containers, d.containers);
        assert_eq!(c.mcp, d.mcp);
        assert_eq!(c.log, d.log);
    }

    #[test]
    fn the_init_file_parses_to_defaults() {
        let c = Config::from_toml(&template(), "init").unwrap();
        assert!(c.diagnostics.is_empty());
        assert_eq!(c.stop, Config::default().stop);
    }
}
