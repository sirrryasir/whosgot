# Changelog

All notable changes are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project follows [Semantic Versioning](https://semver.org/).

## 0.1.1 - 2026-12-20

### Fixed

- Commands end quietly when the reader closes the pipe, as in `whosgot ls --all | head`. They crashed with an error message.
- `whosgot version` shows the commit for installs from crates.io and Nix. It said `unknown`.
- `whosgot config init` and `whosgot config show` leave out five settings that have no effect yet: `general.confirm`, `general.show_udp`, `stop.tree`, `mcp.max_stops_per_minute` and `log.level`.
- The help for `whosgot wait --https` no longer says the option is missing.

### Added

- Documentation in `docs/` and at <https://whosgot.yaasir.dev>, where you can also try whosgot in the browser.
- Shorter install commands: `https://whosgot.yaasir.dev/install.sh` and `install.ps1` forward to the installers of the newest release.

## 0.1.0 - 2026-12-20

The first version.

### Added

- Terminal UI, CLI and MCP server in one binary for Linux, macOS and Windows.
- `whosgot 3000` says what holds a port; `whosgot stop 3000` stops it.
- Listener discovery with project, framework, starter (origin), activity and exposure for each port.
- Container-published ports mapped to their containers through the Docker and Podman API.
- Stale and idle detection with the reasons for each verdict.
- Safe stop planning: a plan first, a grace period before force, a protected-process list, and refusal of other users' processes, the init process and ancestors of whosgot itself.
- `--json` output for every command, with a published JSON Schema (`whosgot schema`).
- MCP tools `list_listeners`, `port_status`, `find_free_port`, `wait_for_port`, `list_stale` and `doctor`.
- WSL support: WSL1 and WSL2 detection with distro and networking mode, exposure notes for NAT and mirrored mode, `whosgot open` through the Windows browser, and WSL-forwarded listeners labelled as tunnels on Windows.
- Archives for eight targets, shell and PowerShell installers, an MSI, a Homebrew tap, an AUR package, `cargo install whosgot` and a Nix flake. Archives contain the man page, shell completions and the licences of the bundled libraries.

### Known limits

- The binaries are not signed, so macOS and Windows may warn about a browser download. The README says how to check a file and open it.
- The MCP server only reads. It cannot stop anything yet.
- On FreeBSD whosgot builds from source and lists ports, but refuses every stop.
