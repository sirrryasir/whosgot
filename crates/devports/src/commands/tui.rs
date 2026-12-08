//! No arguments on a terminal: the interactive port manager (spec section 4).

use devports_tui::{Exit, HttpProbe, ProbeReply, TuiOptions, ViewMode, color_enabled};

use super::{Ctx, Outcome};
use crate::cli::ColorWhen;

/// UTF-8 unless the locale says otherwise (spec 4.8).
fn utf8_locale() -> bool {
    if cfg!(windows) {
        return true;
    }
    let loc = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()));
    loc.is_none_or(|v| {
        let v = v.to_lowercase();
        v.contains("utf-8") || v.contains("utf8")
    })
}

/// `p`: the same one-request probe `who --probe` makes (spec 3.8).
fn http_probe() -> HttpProbe {
    HttpProbe::new(|port| {
        let addrs = crate::http_probe::addresses(None, port)?;
        crate::http_probe::get(&addrs, "/", false)
            .map(|r| ProbeReply {
                status: r.status,
                server: r.server,
                title: r.title,
            })
            .map_err(|e| e.to_string())
    })
}

pub fn run(ctx: &Ctx) -> Outcome {
    let config = ctx.config_lenient();
    let ui = &config.ui;
    let ascii = ctx.g.ascii
        || match ui.get("ascii").and_then(toml::Value::as_str) {
            Some("always") => true,
            Some("never") => false,
            _ => !utf8_locale(),
        };
    let flag = match ctx.g.color {
        ColorWhen::Always => Some(true),
        ColorWhen::Never => Some(false),
        ColorWhen::Auto => None,
    };
    let env = |k: &str| std::env::var(k).ok();
    let color = color_enabled(
        flag,
        env("NO_COLOR").as_deref(),
        env("TERM").as_deref(),
        env("CLICOLOR_FORCE").as_deref(),
    );
    let opts = TuiOptions {
        ascii,
        color,
        mouse: ui
            .get("mouse")
            .and_then(toml::Value::as_bool)
            .unwrap_or(true),
        redact: !ctx.g.no_redact && config.general.redact,
        show_hidden: ctx.g.all || config.general.show_hidden,
        view: match config.general.default_view.as_str() {
            "project" => ViewMode::Project,
            "origin" => ViewMode::Origin,
            _ => ViewMode::Flat,
        },
        refresh: config.general.refresh,
        grace: config.stop.grace,
        container_grace: config.stop.container_grace,
        home: std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .ok(),
        config_path: devports_core::config::Config::default_path()
            .map_or_else(|| "(none)".into(), |p| p.display().to_string()),
        version: env!("CARGO_PKG_VERSION").into(),
        http_probe: Some(http_probe()),
    };
    let engine = ctx.engine(config)?;
    match devports_tui::run(engine, opts).map_err(crate::error::CliError::unexpected)? {
        Exit::Quit => Ok(0),
        Exit::Signal(sig) => Ok(128 + sig),
        // The terminal is back to normal: run again with elevated rights and wait for it.
        Exit::Elevate => {
            let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
            // The invoking user's file, wherever it came from (flag, env or default).
            let config =
                ctx.g.config.clone().or_else(|| {
                    devports_core::config::Config::default_path().filter(|p| p.exists())
                });
            crate::elevate::rerun_tui(&args, devports_sys::host_info().uid, config.as_deref())
        }
    }
}
