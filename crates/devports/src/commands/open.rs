//! `devports open <port>` (spec 5.3): open the listener's URL in the default browser.

use std::process::{Command, Stdio};

use devports_core::engine::Depth;
use devports_core::model::Protocol;

use super::{Ctx, Outcome, observe};
use crate::cli::OpenArgs;
use crate::error::{CliError, NOTHING, UNEXPECTED};
use crate::http_probe;

pub fn run(ctx: &Ctx, args: &OpenArgs) -> Outcome {
    let path = args.path.clone().unwrap_or_default();
    let path = if path.is_empty() || path.starts_with('/') {
        path
    } else {
        format!("/{path}")
    };
    if !path.is_empty()
        && (!http_probe::valid_path(&path) || path.contains(['&', '|', '^', '<', '>', '"', '%']))
    {
        return Err(CliError::usage(format!(
            "--path {path:?} has characters a URL here cannot carry."
        )));
    }
    let host = args.host.clone().unwrap_or_else(|| "localhost".into());
    if host.contains(|c: char| {
        !(c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'))
    }) {
        return Err(CliError::usage(format!(
            "--host {host:?} is not a host name or address."
        )));
    }
    let config = ctx.config_lenient();
    let mut engine = ctx.engine(config)?;
    let snap = observe(&mut engine, Depth::Full)?;
    let Some(l) = snap
        .listeners
        .iter()
        .find(|l| l.port == args.port && l.protocol == Protocol::Tcp)
    else {
        return Err(CliError::new(
            NOTHING,
            format!("Nothing listens on port {}.", args.port),
        ));
    };
    if l.url.is_none() && !args.force {
        return Err(CliError::new(
            UNEXPECTED,
            format!(
                "The listener on port {} has no URL (it is not a web server).",
                args.port
            ),
        )
        .hint("Use --force to open http://localhost anyway."));
    }
    let https = args.https || l.url.as_deref().is_some_and(|u| u.starts_with("https:"));
    let url = format!(
        "{}://{host}:{}{path}",
        if https { "https" } else { "http" },
        args.port
    );
    if args.print {
        println!("{url}");
        return Ok(0);
    }
    launch(&url, snap.host.wsl.is_some())?;
    ctx.note(&format!("Opened {url}"));
    Ok(0)
}

fn launch(url: &str, wsl: bool) -> Result<(), CliError> {
    let attempts: Vec<(&str, Vec<&str>)> = if cfg!(target_os = "macos") {
        vec![("open", vec![url])]
    } else if cfg!(windows) {
        vec![("cmd", vec!["/c", "start", "", url])]
    } else if wsl {
        vec![
            ("wslview", vec![url]),
            ("cmd.exe", vec!["/c", "start", "", url]),
        ]
    } else {
        vec![("xdg-open", vec![url])]
    };
    for (prog, argv) in &attempts {
        let started = Command::new(prog)
            .args(argv)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if started.is_ok() {
            return Ok(());
        }
    }
    Err(
        CliError::new(UNEXPECTED, "Could not start a browser opener.")
            .hint(format!("Open {url} yourself, or use --print.")),
    )
}
