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
    let exe = std::env::current_exe()
        .map_err(|e| CliError::unexpected(format!("cannot find this program to re-run it: {e}")))?;
    let rest = forwarded(args);
    let status = launch(&exe, &rest)?;
    Ok(status.code().unwrap_or(1))
}

#[cfg(unix)]
fn launch(exe: &std::path::Path, rest: &[OsString]) -> Result<std::process::ExitStatus, CliError> {
    for tool in ["sudo", "doas"] {
        match Command::new(tool).arg("--").arg(exe).args(rest).status() {
            Ok(s) => return Ok(s),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(CliError::unexpected(format!("cannot run {tool}: {e}"))),
        }
    }
    Err(CliError::unexpected("neither sudo nor doas was found.")
        .hint("Run devports as root yourself."))
}

#[cfg(windows)]
fn launch(exe: &std::path::Path, rest: &[OsString]) -> Result<std::process::ExitStatus, CliError> {
    let q = |s: &str| format!("'{}'", s.replace('\'', "''"));
    let list: Vec<String> = rest.iter().map(|a| q(&a.to_string_lossy())).collect();
    let script = format!(
        "$p = Start-Process -FilePath {} -ArgumentList @({}) -Verb RunAs -Wait -PassThru; exit $p.ExitCode",
        q(&exe.to_string_lossy()),
        list.join(",")
    );
    Command::new("powershell")
        .args(["-NoProfile", "-Command", &script])
        .status()
        .map_err(|e| CliError::unexpected(format!("cannot start the UAC prompt: {e}")))
}
