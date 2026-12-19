//! `--elevate`: run the same command again through `sudo`, `doas` or UAC (spec 5.1).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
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

/// What the elevated run must keep from the invoking user: their id, config file and state
/// directory. Root's own home would give other ones, and `doas` keeps no environment.
pub struct Invoker<'a> {
    pub uid: Option<u32>,
    pub config: Option<&'a Path>,
    pub state_dir: Option<&'a Path>,
}

/// Runs the command elevated and returns its exit code (`--elevate`).
pub fn rerun(args: &[OsString], who: &Invoker<'_>) -> Result<i32, CliError> {
    prepare(who);
    run(elevated_args(args, who))
}

/// The invoking user's config file: the one given (flag or `DEVPORTS_CONFIG`), else the
/// default location when it exists. Root's own home would give another one.
pub fn invoking_config(given: Option<&Path>) -> Option<PathBuf> {
    given
        .map(Path::to_path_buf)
        .or_else(|| devports_core::config::Config::default_path().filter(|p| p.exists()))
}

/// The state directory exists before root writes into it, so it stays the user's.
fn prepare(who: &Invoker<'_>) {
    if let Some(d) = who.state_dir {
        let _ = std::fs::create_dir_all(d);
    }
}

/// True for `--name` and `--name=value`.
fn is_flag(a: &OsString, name: &str) -> bool {
    let a = a.to_string_lossy();
    a == name || a.starts_with(&format!("{name}="))
}

/// The arguments of the elevated run: the original ones without `--elevate` and without an
/// earlier `--elevated-for` or `--state-dir`, with this user's id, config file and state
/// directory first, so they land before any subcommand arguments. A config file already
/// named in the arguments wins.
fn elevated_args(args: &[OsString], who: &Invoker<'_>) -> Vec<OsString> {
    let mut rest = Vec::new();
    let mut it = forwarded(args).into_iter();
    while let Some(a) = it.next() {
        if a == "--elevated-for" || a == "--state-dir" {
            it.next();
        } else if !is_flag(&a, "--elevated-for") && !is_flag(&a, "--state-dir") {
            rest.push(a);
        }
    }
    let mut front: Vec<OsString> = Vec::new();
    if let Some(c) = who
        .config
        .filter(|_| !rest.iter().any(|a| is_flag(a, "--config")))
    {
        front.extend([OsString::from("--config"), c.into()]);
    }
    if let Some(d) = who.state_dir {
        front.extend([OsString::from("--state-dir"), d.into()]);
    }
    // No uid (Windows): nothing to pass; ownership there is by SID.
    if let Some(u) = who.uid {
        front.extend([OsString::from("--elevated-for"), u.to_string().into()]);
    }
    front.extend(rest);
    front
}

/// The TUI's `e` (spec 4.12). Unix: this process is replaced by `sudo` (or `doas`), so nothing
/// of ours keeps reading the terminal while it asks for a password. It returns only on failure.
/// Windows: the elevated console is a new window; this one does not wait and exits.
pub fn rerun_tui(args: &[OsString], who: &Invoker<'_>) -> Result<i32, CliError> {
    prepare(who);
    let rest = elevated_args(args, who);
    let exe = current_exe()?;
    replace_with_elevated(&exe, &rest)
}

/// Which directory an elevated run hands back: the one in use (flag or platform default), but
/// never in a scripted run and never when not elevated.
pub fn give_back_dir(
    state_dir: Option<PathBuf>,
    scripted: bool,
    elevated: bool,
) -> Option<PathBuf> {
    state_dir.filter(|_| !scripted && elevated)
}

/// Files an elevated run left in the invoking user's state directory go back to the owner of
/// that directory, so the user's own runs can still write them. Only devports' own files, only
/// plain files with one link (never a link planted to reach another file).
#[cfg(unix)]
pub fn give_back(dir: &Path) {
    use std::os::unix::fs::MetadataExt;
    const OURS: [&str; 4] = ["actions.log", "ledger.json", "leases.json", "tui.log"];
    let Ok(owner) = std::fs::symlink_metadata(dir) else {
        return;
    };
    if !owner.is_dir() || owner.uid() == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let ours = OURS.iter().any(|o| name.starts_with(o));
        let Ok(m) = e.metadata() else { continue };
        if ours && m.is_file() && m.nlink() == 1 && m.uid() != owner.uid() {
            let _ = std::os::unix::fs::lchown(e.path(), Some(owner.uid()), Some(owner.gid()));
        }
    }
}

/// Windows: the elevated run is the same account; nothing to give back.
#[cfg(not(unix))]
pub fn give_back(_dir: &Path) {}

fn current_exe() -> Result<std::path::PathBuf, CliError> {
    std::env::current_exe()
        .map_err(|e| CliError::unexpected(format!("cannot find this program to re-run it: {e}")))
}

#[cfg(unix)]
fn run(rest: Vec<OsString>) -> Result<i32, CliError> {
    let exe = current_exe()?;
    let status = launch(&exe, &rest)?;
    Ok(status.code().unwrap_or(1))
}

#[cfg(unix)]
fn elevator(tool: &str, exe: &std::path::Path, rest: &[OsString]) -> Command {
    let mut cmd = Command::new(tool);
    if tool == "sudo" {
        // Config, colour and terminal settings survive (spec 4.12, 4.9).
        cmd.arg("--preserve-env=DEVPORTS_CONFIG,NO_COLOR,CLICOLOR_FORCE,COLORTERM,TERM");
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

/// Exit code of the PowerShell wrapper when the UAC prompt was cancelled or refused
/// (`ERROR_CANCELLED`). devports itself never exits with it.
const UAC_CANCELLED: i32 = 1223;

/// The PowerShell line that starts devports through UAC. A cancelled or refused prompt makes
/// `Start-Process` fail, which the wrapper turns into `UAC_CANCELLED`.
#[cfg_attr(not(windows), allow(dead_code))]
fn runas_script(exe: &str, rest: &[OsString], wait: bool) -> String {
    let q = |s: &str| format!("'{}'", s.replace('\'', "''"));
    let list: Vec<String> = rest.iter().map(|a| q(&a.to_string_lossy())).collect();
    let mut start = format!(
        "Start-Process -FilePath {} -Verb RunAs -ErrorAction Stop",
        q(exe)
    );
    // An empty -ArgumentList is an error in PowerShell, which would read as a cancel.
    if !list.is_empty() {
        start.push_str(&format!(" -ArgumentList @({})", list.join(",")));
    }
    let body = if wait {
        format!("$p = {start} -Wait -PassThru; exit $p.ExitCode")
    } else {
        format!("{start}; exit 0")
    };
    format!("try {{ {body} }} catch {{ exit {UAC_CANCELLED} }}")
}

/// The elevated run's exit code, or what to tell the user when UAC said no.
#[cfg_attr(not(windows), allow(dead_code))]
fn uac_result(code: Option<i32>) -> Result<i32, CliError> {
    match code {
        Some(UAC_CANCELLED) => Err(CliError::new(
            crate::error::PERMISSION,
            "the UAC prompt was cancelled or refused; nothing ran elevated.",
        )),
        Some(c) => Ok(c),
        None => Ok(1),
    }
}

#[cfg(windows)]
fn runas(exe: &Path, rest: &[OsString], wait: bool) -> Result<i32, CliError> {
    let script = runas_script(&exe.to_string_lossy(), rest, wait);
    let st = Command::new("powershell")
        .args(["-NoProfile", "-Command", &script])
        .status()
        .map_err(|e| CliError::unexpected(format!("cannot start the UAC prompt: {e}")))?;
    uac_result(st.code())
}

/// Windows: the elevated TUI opens in its own console window and this one exits as soon as
/// UAC has started it. Both run for that moment only; this one has already left its screen
/// and stopped its engine, so it reads no keys and stops nothing, and the new one starts from
/// a fresh snapshot. A cancelled prompt leaves this one exiting with a message instead.
#[cfg(windows)]
fn replace_with_elevated(exe: &Path, rest: &[OsString]) -> Result<i32, CliError> {
    runas(exe, rest, false)
}

#[cfg(windows)]
fn run(rest: Vec<OsString>) -> Result<i32, CliError> {
    runas(&current_exe()?, &rest, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    fn who<'a>(uid: Option<u32>, config: Option<&'a Path>, state: Option<&'a Path>) -> Invoker<'a> {
        Invoker {
            uid,
            config,
            state_dir: state,
        }
    }

    #[test]
    fn elevated_args_replace_old_values_with_this_users() {
        let a = os(&[
            "devports",
            "--elevated-for",
            "1000",
            "--ascii",
            "--elevated-for=5",
            "--state-dir=/old",
        ]);
        let r = elevated_args(&a, &who(Some(1001), None, Some(Path::new("/s"))));
        assert_eq!(
            r,
            os(&["--state-dir", "/s", "--elevated-for", "1001", "--ascii"])
        );
    }

    #[test]
    fn elevated_args_drop_elevate_and_pass_the_config_once() {
        let p = Path::new("/home/me/.config/devports/config.toml");
        let r = elevated_args(&os(&["devports", "--elevate"]), &who(None, Some(p), None));
        assert_eq!(
            r,
            os(&["--config", "/home/me/.config/devports/config.toml"])
        );
        let given = os(&["devports", "--config=/x.toml"]);
        let r = elevated_args(&given, &who(Some(7), Some(p), None));
        assert_eq!(r, os(&["--elevated-for", "7", "--config=/x.toml"]));
    }

    #[test]
    fn rerun_args_come_before_the_subcommand() {
        let p = Path::new("/home/me/.config/devports/config.toml");
        let s = Path::new("/home/me/.local/state/devports");
        let r = elevated_args(
            &os(&["devports", "free", "3000", "--elevate"]),
            &who(Some(1000), Some(p), Some(s)),
        );
        assert_eq!(
            r,
            os(&[
                "--config",
                "/home/me/.config/devports/config.toml",
                "--state-dir",
                "/home/me/.local/state/devports",
                "--elevated-for",
                "1000",
                "free",
                "3000"
            ])
        );
        // One given already wins; none known adds nothing.
        let r = elevated_args(
            &os(&["devports", "--config", "/x.toml", "free", "3000"]),
            &who(None, Some(p), None),
        );
        assert_eq!(r, os(&["--config", "/x.toml", "free", "3000"]));
        let r = elevated_args(&os(&["devports", "free", "3000"]), &who(None, None, None));
        assert_eq!(r, os(&["free", "3000"]));
    }

    #[test]
    fn uac_script_turns_a_cancel_into_its_own_code() {
        let s = runas_script("C:\\d\\devports.exe", &os(&["free", "it's"]), true);
        assert!(s.starts_with("try { $p = Start-Process -FilePath 'C:\\d\\devports.exe' -Verb RunAs -ErrorAction Stop -ArgumentList @('free','it''s') -Wait -PassThru; exit $p.ExitCode }"), "{s}");
        assert!(s.ends_with("catch { exit 1223 }"), "{s}");
        // No arguments: no -ArgumentList at all.
        let s = runas_script("devports.exe", &[], false);
        assert!(
            !s.contains("ArgumentList") && s.contains("; exit 0 }"),
            "{s}"
        );
        let e = uac_result(Some(UAC_CANCELLED)).unwrap_err();
        assert_eq!(e.exit, crate::error::PERMISSION);
        assert!(e.message.contains("cancelled"));
        assert_eq!(uac_result(Some(3)).unwrap(), 3);
    }

    #[test]
    fn give_back_dir_covers_a_plain_sudo_run() {
        let d = || Some(PathBuf::from("/home/me/.local/state/devports"));
        assert_eq!(give_back_dir(d(), false, true), d());
        assert_eq!(give_back_dir(d(), false, false), None);
        assert_eq!(give_back_dir(d(), true, true), None);
        assert_eq!(give_back_dir(None, false, true), None);
    }

    #[cfg(unix)]
    #[test]
    fn give_back_touches_only_our_plain_files() {
        // Not root here: lchown to our own ids is a no-op that must not fail or follow links.
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("actions.log"), "x").unwrap();
        std::os::unix::fs::symlink("/etc/hostname", d.path().join("ledger.json")).unwrap();
        give_back(d.path());
        assert!(d.path().join("actions.log").exists());
    }
}
