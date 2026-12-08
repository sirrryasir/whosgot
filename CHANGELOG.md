# Changelog

All notable changes are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project follows [Semantic Versioning](https://semver.org/).

## Unreleased

First version, 0.1.0.

### Added

- Terminal UI, CLI and MCP server in one binary for Linux, macOS and Windows.
- Listener discovery with project, framework, starter (origin), activity and exposure for each port.
- Container-published ports mapped to their containers through the Docker and Podman API.
- Stale and idle detection with the reasons for each verdict.
- Safe stop planning: a plan first, a grace period before force, a protected-process list, and refusal of other users' processes, the init process and ancestors of devports itself.
- `--json` output for every command, with a published JSON Schema (`devports schema`).
- MCP tools `list_listeners`, `port_status`, `find_free_port`, `wait_for_port`, `list_stale` and `doctor`.
- WSL support: WSL1 and WSL2 detection with distro and networking mode, exposure notes for NAT and mirrored mode, `devports open` through the Windows browser, and WSL-forwarded listeners labelled as tunnels on Windows.
- Release configuration for GitHub Releases (shell and PowerShell installers, MSI, Homebrew tap) and a Nix flake. Scoop, AUR and winget templates are in `packaging/`.
