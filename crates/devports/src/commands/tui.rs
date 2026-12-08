//! No arguments on a terminal: the interactive port manager (spec section 4).

use devports_tui::{Exit, HttpProbe, ProbeReply, TuiOptions, ViewMode, color_from_env};

use super::{Ctx, Outcome};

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
    // A broken file must not drop the [protect] list silently: the fallback refuses every
    // stop, and the reason is shown inside the UI rather than before the alternate screen.
    let (config, config_error) = ctx.config_or_fallback();
    let ui = &config.ui;
    let ascii = ctx.g.ascii
        || match ui.get("ascii").and_then(toml::Value::as_str) {
            Some("always") => true,
            Some("never") => false,
            _ => !utf8_locale(),
        };
    // The TUI runs on a terminal only; the rules are the CLI's (spec 4.9).
    let color = color_from_env(ctx.g.color.flag(), true);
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
        config_error,
        log_path: ctx.state_dir().map(|d| d.join("tui.log")),
    };
    // Stops run on their own engine, so the list keeps refreshing during a grace period.
    let stopper = ctx.engine(config.clone())?;
    let engine = ctx.engine(config)?;
    match devports_tui::run(engine, stopper, opts).map_err(crate::error::CliError::unexpected)? {
        Exit::Quit => Ok(0),
        Exit::Signal(sig) => Ok(128 + sig),
        // The terminal is back to normal: run again with elevated rights and wait for it.
        Exit::Elevate => {
            let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
            // The invoking user's config file and state directory, wherever they came from
            // (flag, env or default): config, theme, ledger and leases stay theirs (spec 4.12).
            let config = crate::elevate::invoking_config(ctx.g.config.as_deref());
            let state = ctx.state_dir();
            crate::elevate::rerun_tui(
                &args,
                &crate::elevate::Invoker {
                    uid: devports_sys::host_info().uid,
                    config: config.as_deref(),
                    state_dir: state.as_deref(),
                },
            )
        }
    }
}
