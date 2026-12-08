//! `--elevate`: run the same command again through `sudo`, `doas` or UAC (spec 5.1).

use std::ffi::OsString;
use std::process::Command;

use crate::error::CliError;

/// The original arguments without `--elevate`.
fn forwarded(args: &[OsString]) -> Vec<OsString> {
    args.iter()
        .skip(1)
        .filter(|a| *a != "--elevate")
        .cloned()
        .collect()
}

/// Whether devports already runs with full rights.
pub fn already_elevated() -> bool {
    devports_sys::host_info().elevated
}

/// Runs the command elevated and returns its exit code.
pub fn rerun(args: &[OsString]) -> Result<i32, CliError> {
    run(forwarded(args))
}

/// The arguments of the elevated TUI: the original ones without `--elevate` and without an
/// earlier `--elevated-for`, then this user's id and, when known, this user's config file (root's
/// own home would give another one, and `doas` cannot keep `DEVPORTS_CONFIG`).
fn tui_args(
    args: &[OsString],
    uid: Option<u32>,
    config: Option<&std::path::Path>,
) -> Vec<OsString> {
    let mut rest = Vec::new();
    let mut it = forwarded(args).into_iter();
    while let Some(a) = it.next() {
        if a == "--elevated-for" {
            it.next();
        } else if !a.to_string_lossy().starts_with("--elevated-for=") {
            rest.push(a);
        }
    }
    rest.push("--elevated-for".into());
    rest.push(uid.unwrap_or(0).to_string().into());
    let has_config = rest
        .iter()
        .any(|a| a == "--config" || a.to_string_lossy().starts_with("--config="));
    if let Some(c) = config.filter(|_| !has_config) {
        rest.push("--config".into());
        rest.push(c.into());
    }
    rest
}

/// The TUI's `e` (spec 4.12). Unix: this process is replaced by `sudo` (or `doas`), so nothing
/// of ours keeps reading the terminal while it asks for a password. It returns only on failure.
/// Windows: the elevated console is a new window; this one does not wait and exits.
pub fn rerun_tui(
    args: &[OsString],
    uid: Option<u32>,
    config: Option<&std::path::Path>,
) -> Result<i32, CliError> {
    let rest = tui_args(args, uid, config);
    let exe = current_exe()?;
    replace_with_elevated(&exe, &rest)
}

fn current_exe() -> Result<std::path::PathBuf, CliError> {
    std::env::current_exe()
        .map_err(|e| CliError::unexpected(format!("cannot find this program to re-run it: {e}")))
}

fn run(rest: Vec<OsString>) -> Result<i32, CliError> {
    let exe = current_exe()?;
    let status = launch(&exe, &rest)?;
    Ok(status.code().unwrap_or(1))
}

#[cfg(unix)]
fn elevator(tool: &str, exe: &std::path::Path, rest: &[OsString]) -> Command {
    let mut cmd = Command::new(tool);
    if tool == "sudo" {
        // Config, colour and terminal settings survive (spec 4.12).
        cmd.arg("--preserve-env=DEVPORTS_CONFIG,NO_COLOR,COLORTERM,TERM");
    }
    cmd.arg("--").arg(exe).args(rest);
    cmd
}

#[cfg(unix)]
fn replace_with_elevated(exe: &std::path::Path, rest: &[OsString]) -> Result<i32, CliError> {
    use std::os::unix::process::CommandExt;
    for tool in ["sudo", "doas"] {
        let e = elevator(tool, exe, rest).exec();
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(CliError::unexpected(format!("cannot run {tool}: {e}")));
        }
    }
    Err(CliError::unexpected("neither sudo nor doas was found.")
        .hint("Run devports as root yourself."))
}

#[cfg(unix)]
fn launch(exe: &std::path::Path, rest: &[OsString]) -> Result<std::process::ExitStatus, CliError> {
    for tool in ["sudo", "doas"] {
        match elevator(tool, exe, rest).status() {
            Ok(s) => return Ok(s),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(CliError::unexpected(format!("cannot run {tool}: {e}"))),
        }
    }
    Err(CliError::unexpected("neither sudo nor doas was found.")
        .hint("Run devports as root yourself."))
}

#[cfg(windows)]
fn runas(exe: &std::path::Path, rest: &[OsString], wait: bool) -> Command {
    let q = |s: &str| format!("'{}'", s.replace('\'', "''"));
    let list: Vec<String> = rest.iter().map(|a| q(&a.to_string_lossy())).collect();
    let script = if wait {
        format!(
            "$p = Start-Process -FilePath {} -ArgumentList @({}) -Verb RunAs -Wait -PassThru; exit $p.ExitCode",
            q(&exe.to_string_lossy()),
            list.join(",")
        )
    } else {
        format!(
            "Start-Process -FilePath {} -ArgumentList @({}) -Verb RunAs",
            q(&exe.to_string_lossy()),
            list.join(",")
        )
    };
    let mut c = Command::new("powershell");
    c.args(["-NoProfile", "-Command", &script]);
    c
}

#[cfg(windows)]
fn replace_with_elevated(exe: &std::path::Path, rest: &[OsString]) -> Result<i32, CliError> {
    let st = runas(exe, rest, false)
        .status()
        .map_err(|e| CliError::unexpected(format!("cannot start the UAC prompt: {e}")))?;
    Ok(st.code().unwrap_or(1))
}

#[cfg(windows)]
fn launch(exe: &std::path::Path, rest: &[OsString]) -> Result<std::process::ExitStatus, CliError> {
    runas(exe, rest, true)
        .status()
        .map_err(|e| CliError::unexpected(format!("cannot start the UAC prompt: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    #[test]
    fn tui_args_replace_an_old_elevated_for_with_its_value() {
        let a = os(&[
            "devports",
            "--elevated-for",
            "1000",
            "--ascii",
            "--elevated-for=5",
        ]);
        let r = tui_args(&a, Some(1001), None);
        assert_eq!(r, os(&["--ascii", "--elevated-for", "1001"]));
    }

    #[test]
    fn tui_args_drop_elevate_and_pass_the_config_once() {
        let p = std::path::Path::new("/home/me/.config/devports/config.toml");
        let r = tui_args(&os(&["devports", "--elevate"]), None, Some(p));
        assert_eq!(
            r,
            os(&[
                "--elevated-for",
                "0",
                "--config",
                "/home/me/.config/devports/config.toml"
            ])
        );
        let given = os(&["devports", "--config=/x.toml"]);
        let r = tui_args(&given, Some(7), Some(p));
        assert_eq!(r, os(&["--config=/x.toml", "--elevated-for", "7"]));
    }
}
