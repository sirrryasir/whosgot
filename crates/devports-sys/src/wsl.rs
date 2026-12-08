//! WSL detection (spec 3.5).

use devports_core::raw::{WslInfo, WslNetworking};

/// Pure decision from the three signals.
fn is_wsl(interop_exists: bool, version_text: &str, distro_env: bool) -> bool {
    interop_exists || version_text.to_ascii_lowercase().contains("microsoft") || distro_env
}

fn version_of(version_text: &str) -> u8 {
    let t = version_text.to_ascii_lowercase();
    if t.contains("wsl2") || t.contains("microsoft-standard") {
        2
    } else {
        1
    }
}

/// Stdout of a successful run, or `None` when it fails or takes longer than `limit` (then it is killed).
fn output_within(mut cmd: std::process::Command, limit: std::time::Duration) -> Option<String> {
    use std::io::Read;
    use std::process::Stdio;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let start = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if start.elapsed() < limit => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let mut out = String::new();
    child.stdout.take()?.read_to_string(&mut out).ok()?;
    status.success().then_some(out)
}

/// `wslinfo --networking-mode` prints `nat`, `mirrored` (or `virtioproxy`, `none`); anything else, or no
/// output at all, is `Unknown`.
fn networking_of(output: Option<&str>) -> WslNetworking {
    match output.map(|o| o.trim().to_ascii_lowercase()).as_deref() {
        Some("nat") => WslNetworking::Nat,
        Some("mirrored") => WslNetworking::Mirrored,
        _ => WslNetworking::Unknown,
    }
}

pub(crate) fn detect() -> Option<WslInfo> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let text = std::fs::read_to_string("/proc/version").unwrap_or_default();
    let interop = std::path::Path::new("/proc/sys/fs/binfmt_misc/WSLInterop").exists();
    if !is_wsl(
        interop,
        &text,
        std::env::var_os("WSL_DISTRO_NAME").is_some(),
    ) {
        return None;
    }
    let mut cmd = std::process::Command::new("wslinfo");
    cmd.arg("--networking-mode");
    let mode = output_within(cmd, std::time::Duration::from_millis(500));
    Some(WslInfo {
        version: version_of(&text),
        distro: std::env::var("WSL_DISTRO_NAME")
            .ok()
            .filter(|d| !d.is_empty()),
        networking: networking_of(mode.as_deref()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_from_any_signal() {
        assert!(is_wsl(true, "", false));
        assert!(is_wsl(false, "Linux 5.15 microsoft-standard-WSL2", false));
        assert!(is_wsl(false, "", true));
        assert!(!is_wsl(false, "Linux 6.18 arch", false));
    }

    #[test]
    fn version_two_for_wsl2_kernels() {
        assert_eq!(version_of("5.15.90.1-microsoft-standard-WSL2"), 2);
        assert_eq!(version_of("4.4.0-19041-Microsoft"), 1);
    }

    #[test]
    fn networking_mode_from_wslinfo_output() {
        assert_eq!(networking_of(Some("nat\n")), WslNetworking::Nat);
        assert_eq!(networking_of(Some("Mirrored")), WslNetworking::Mirrored);
        assert_eq!(networking_of(Some("none")), WslNetworking::Unknown);
        assert_eq!(networking_of(None), WslNetworking::Unknown);
    }

    #[cfg(unix)]
    #[test]
    fn slow_or_failing_commands_give_none() {
        use std::process::Command;
        use std::time::{Duration, Instant};
        let mut ok = Command::new("echo");
        ok.arg("nat");
        assert_eq!(
            output_within(ok, Duration::from_secs(2))
                .as_deref()
                .map(str::trim),
            Some("nat")
        );
        let started = Instant::now();
        let mut slow = Command::new("sleep");
        slow.arg("5");
        assert_eq!(output_within(slow, Duration::from_millis(100)), None);
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(
            output_within(Command::new("false"), Duration::from_secs(2)),
            None
        );
        assert_eq!(
            output_within(Command::new("/no/such/bin"), Duration::from_secs(1)),
            None
        );
    }
}
