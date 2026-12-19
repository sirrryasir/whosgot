//! The two explicit actions that start a helper program (spec 4.10, 9.4): open a URL in the
//! browser and copy text with the platform clipboard tool. The CLI uses the same launcher.

use std::io::Write;
use std::process::{Command, Stdio};

/// The programs to try, in order, to open `url` (spec 3.5).
fn openers(url: &str, wsl: bool) -> Vec<(&'static str, Vec<&str>)> {
    if cfg!(target_os = "macos") {
        vec![("open", vec![url])]
    } else if cfg!(windows) {
        vec![("cmd", vec!["/c", "start", "", url])]
    } else if wsl {
        // The Windows browser: `wslview` first, else `explorer.exe <url>`.
        vec![("wslview", vec![url]), ("explorer.exe", vec![url])]
    } else {
        vec![("xdg-open", vec![url])]
    }
}

/// Opens an http(s) URL in the default browser. `Err` says why, for the user.
pub fn open_browser(url: &str, wsl: bool) -> Result<(), String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(format!("{url} is not a web address."));
    }
    for (prog, argv) in openers(url, wsl) {
        let started = Command::new(prog)
            .args(argv)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut child) = started {
            // Reap it off the UI thread; openers return at once.
            std::thread::spawn(move || child.wait());
            return Ok(());
        }
    }
    Err("Could not start a browser opener.".into())
}

/// What decides the clipboard tool.
pub(crate) struct ClipEnv {
    pub macos: bool,
    pub windows: bool,
    pub wsl: bool,
    pub wayland: bool,
    pub x11: bool,
    /// Over SSH the local tool would fill the remote machine's clipboard; OSC 52 alone it is.
    pub ssh: bool,
}

impl ClipEnv {
    fn current(wsl: bool) -> Self {
        let set = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
        Self {
            macos: cfg!(target_os = "macos"),
            windows: cfg!(windows),
            wsl,
            wayland: set("WAYLAND_DISPLAY"),
            x11: set("DISPLAY"),
            ssh: set("SSH_CONNECTION") || set("SSH_TTY"),
        }
    }
}

/// The platform clipboard tool, if one applies here.
pub(crate) fn clip_tool(e: &ClipEnv) -> Option<(&'static str, &'static [&'static str])> {
    if e.ssh {
        None
    } else if e.macos {
        Some(("pbcopy", &[]))
    } else if e.windows || e.wsl {
        Some(("clip.exe", &[]))
    } else if e.wayland {
        Some(("wl-copy", &[]))
    } else if e.x11 {
        Some(("xclip", &["-selection", "clipboard"]))
    } else {
        None
    }
}

/// The fallback behind OSC 52: some terminals ignore it, so the platform tool gets the text
/// too. Errors are ignored: OSC 52 may still have worked.
pub(crate) fn copy_with_tool(text: &str, wsl: bool) {
    let Some((prog, args)) = clip_tool(&ClipEnv::current(wsl)) else {
        return;
    };
    let child = Command::new(prog)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Ok(mut child) = child {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        std::thread::spawn(move || child.wait());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> ClipEnv {
        ClipEnv {
            macos: false,
            windows: false,
            wsl: false,
            wayland: false,
            x11: false,
            ssh: false,
        }
    }

    #[test]
    fn clipboard_tool_follows_the_platform() {
        assert_eq!(clip_tool(&env()), None);
        let name = |e: ClipEnv| clip_tool(&e).map(|t| t.0);
        assert_eq!(
            name(ClipEnv {
                macos: true,
                ..env()
            }),
            Some("pbcopy")
        );
        assert_eq!(
            name(ClipEnv {
                windows: true,
                ..env()
            }),
            Some("clip.exe")
        );
        assert_eq!(
            name(ClipEnv {
                wsl: true,
                x11: true,
                ..env()
            }),
            Some("clip.exe")
        );
        assert_eq!(
            name(ClipEnv {
                wayland: true,
                x11: true,
                ..env()
            }),
            Some("wl-copy")
        );
        assert_eq!(name(ClipEnv { x11: true, ..env() }), Some("xclip"));
        assert_eq!(
            name(ClipEnv {
                x11: true,
                ssh: true,
                ..env()
            }),
            None
        );
    }

    #[test]
    fn openers_use_the_windows_browser_under_wsl() {
        if cfg!(any(windows, target_os = "macos")) {
            return;
        }
        let names = |wsl| {
            openers("http://localhost:3000", wsl)
                .into_iter()
                .map(|o| o.0)
                .collect::<Vec<_>>()
        };
        assert_eq!(names(true), ["wslview", "explorer.exe"]);
        assert_eq!(names(false), ["xdg-open"]);
    }

    #[test]
    fn only_web_addresses_open() {
        assert!(open_browser("file:///etc/passwd", false).is_err());
    }
}
