//! WSL detection (spec 3.5).

use devports_core::raw::WslInfo;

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
    let mirrored = std::process::Command::new("wslinfo")
        .arg("--networking-mode")
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "mirrored");
    Some(WslInfo {
        version: version_of(&text),
        mirrored,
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
}
