<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/sirrryasir/whosgot/main/assets/banner-dark.png">
    <img alt="whosgot: see which program has your port, and stop it safely" src="https://raw.githubusercontent.com/sirrryasir/whosgot/main/assets/banner-light.png" width="100%">
  </picture>
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#use-it">Use it</a> ·
  <a href="#coding-agents">Coding agents</a> ·
  <a href="#stopping-safely">Stopping safely</a> ·
  <a href="https://github.com/sirrryasir/whosgot/blob/main/CONTRIBUTING.md">Contribute</a>
</p>

<p align="center">
  <a href="https://crates.io/crates/whosgot"><img alt="Version on crates.io" src="https://img.shields.io/crates/v/whosgot?style=flat-square&color=0a0a0a"></a>
  <a href="https://github.com/sirrryasir/whosgot/actions/workflows/ci.yml"><img alt="CI status" src="https://img.shields.io/github/actions/workflow/status/sirrryasir/whosgot/ci.yml?branch=main&style=flat-square"></a>
  <a href="#licence"><img alt="Licence: MIT or Apache 2.0" src="https://img.shields.io/crates/l/whosgot?style=flat-square&color=0a0a0a"></a>
</p>

Your dev server says `address already in use`. whosgot tells you which program has the port, which project it belongs to, what started it, and whether anyone is still using it. Then you can stop it.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/sirrryasir/whosgot/main/assets/screen-dark.png">
    <img alt="The whosgot terminal screen. Ports are listed by project on the left. On the right, port 3210 is a Next.js server that Claude Code started in a session that has ended." src="https://raw.githubusercontent.com/sirrryasir/whosgot/main/assets/screen-light.png" width="100%">
  </picture>
</p>

- Ports are grouped by project, with the framework, the git worktree and the container behind each one.
- You see what started a server: VS Code, Claude Code, tmux, Docker Compose, systemd and others.
- `orphan` marks a server whose agent session has ended. `network` marks a port that other machines can reach.
- The same binary is a terminal screen, a command line with `--json`, and an MCP server for coding agents.
- It runs on Linux, macOS and Windows, and has no telemetry.

## Install

```sh
# Linux and macOS: puts the binary in ~/.local/bin
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/sirrryasir/whosgot/releases/latest/download/whosgot-installer.sh | sh

# Windows (PowerShell)
powershell -ExecutionPolicy Bypass -c "irm https://github.com/sirrryasir/whosgot/releases/latest/download/whosgot-installer.ps1 | iex"

# Homebrew (macOS and Linux)
brew install sirrryasir/tap/whosgot

# From crates.io, with Rust 1.95 or newer
cargo install whosgot --locked
```

The [releases page](https://github.com/sirrryasir/whosgot/releases) also has plain archives for Linux, macOS and Windows, and an `.msi` for Windows. With Nix, run `nix run github:sirrryasir/whosgot`. Packages for the AUR, Scoop and winget are planned.

The command is `whosgot`, written as one word. If you searched for `whogot` or `whos-got`, this is the tool you were looking for.

<details>
<summary>macOS or Windows warns about the download</summary>

The binaries are not signed. Signing certificates from Apple and Microsoft cost money every year, and this project does not pay for them. Your system may warn you when you download whosgot with a browser.

- **macOS** says it cannot verify the developer. Open System Settings, then Privacy & Security, and choose Open Anyway, or run `xattr -d com.apple.quarantine whosgot` on the file. The shell installer, Homebrew and `cargo install` do not normally trigger this warning.
- **Windows** may show "Windows protected your PC". Choose More info, then Run anyway. The `.msi` shows an unknown publisher when it asks for permission.

Before you skip a warning, you can check that the file was built by this repository's release workflow. With the [GitHub CLI](https://cli.github.com):

```sh
gh attestation verify whosgot-aarch64-apple-darwin.tar.gz --repo sirrryasir/whosgot
```

Each archive also has a `.sha256` file next to it.

</details>

## Use it

Run `whosgot` for the terminal screen. These keys do most of the work:

| Key | What it does |
|---|---|
| `/` | Find by port, project or app |
| `x` | Stop the selected port, after asking |
| `o` | Open it in your browser |
| `space` | Mark several rows |
| `a` | Show the hidden system and tool ports |
| `enter` | List everything you can do with the row |
| `?` | List every key |

The colours come from your terminal's theme. If they are hard to read, `NO_COLOR=1 whosgot` uses none.

### From the command line

```sh
whosgot 3000          # who has port 3000? This only looks
whosgot stop 3000     # stop it, after asking
whosgot ls            # every dev port
whosgot stale         # servers nobody seems to use, with the reasons
whosgot find-free     # print a free port
whosgot wait 3000     # wait until something listens there
```

Every command takes `--json`, with a stable schema that `whosgot schema` prints. `whosgot --help` lists the rest.

```text
$ whosgot who 3212
3212/tcp  Next.js 16.0.3  shop-web@fix-cart  active
  URL        http://localhost:3212
  Bind       127.0.0.1:3212 (loopback only)
  Process    48811 next-server, user dev, up 1h 16m (since 2026-12-08T13:00:00Z)
  Command    node node_modules/.bin/next dev -p 3212
  Tree       systemd 1 > kitty 1500 > zsh 1600 > claude 48102 > zsh 48760 > npm 48790 > node 48801 > next-server 48811
  Project    /home/dev/Dev/shop/.worktrees/fix-cart (branch fix/cart-total)
  Origin     Claude Code, session running (ancestor claude (pid 48102)), confidence high
  Activity   3 connections, idle 0s
  Stop       whosgot stop 3212   (signals 3 processes: 48790, 48801, 48811)
```

## Coding agents

Agents start servers, guess ports and leave things running. `whosgot mcp` is a local MCP server that lets them look first. In Claude Code:

```sh
claude mcp add whosgot -- whosgot mcp
```

For `codex`, `cursor`, `gemini`, `vscode` or any other client, `whosgot mcp config <client>` prints the setup. It never edits another tool's files.

| Tool | What the agent uses it for |
|---|---|
| `port_status` | Find out who has a port after `address already in use` |
| `find_free_port` | Get a free port instead of guessing, and hold it for a short time |
| `wait_for_port` | Wait until a server is up |
| `list_listeners` | See every dev port |
| `list_stale` | Find servers nobody seems to use |
| `doctor` | See what whosgot can and cannot read on this machine |

All six only read. An agent cannot stop anything through MCP in this version.

## Stopping safely

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/sirrryasir/whosgot/main/assets/stop-dark.png">
    <img alt="The stop question for port 3210. It names the process that will end, says it asks the process to exit first, and offers y to stop it or esc to keep it." src="https://raw.githubusercontent.com/sirrryasir/whosgot/main/assets/stop-light.png" width="100%">
  </picture>
</p>

- A stop is planned first. The plan lists every process it will signal and why, and `--dry-run` prints it without acting.
- It sends SIGTERM and waits for a grace period (5 seconds by default) before SIGKILL. On Windows it asks the process to close first.
- It refuses to stop the init process, itself or its own ancestors, other users' processes (unless you run it elevated and pass `--force`), and anything on the protected list, such as `sshd`, `systemd`, `dockerd` and your desktop session. You can add your own entries under `[protect]` in the config.
- Containers are stopped through the container engine, never by signalling `docker-proxy`.
- It stops nothing when its built-in rules cannot be loaded.
- Data the OS hides from you shows up as missing fields, with a note in `doctor`. It is not an error.
- Environment variable values are never read into output or stored. Command lines have tokens, passwords and secret URL parts redacted unless you pass `--no-redact`.
- It makes no network calls except to the local container engine socket and, only when you ask with `wait --http`, to a port on this machine.
- Stopping a whole project leaves out helpers that your editor or coding agent started, unless you ask for all of them.
- In the terminal screen only the keyboard can confirm a stop, never a mouse click.

## More

<details>
<summary>WSL</summary>

Inside WSL2 whosgot shows `WSL2 (Ubuntu)` in the header. In NAT mode a listener bound to every address is reachable from Windows through localhost forwarding but not from your LAN, so it is shown at the `host` level with a note. In mirrored mode the Windows interfaces apply and the Hyper-V firewall is noted. `whosgot open` uses `wslview` or `explorer.exe` so the page opens in your Windows browser. On Windows, listeners forwarded from WSL appear as `WSL port forward` and cannot be stopped from there. WSL1 is best effort.

</details>

<details>
<summary>Try it with a fake machine</summary>

This shows made-up ports, so nothing real can be stopped:

```sh
cargo run -p whosgot --features fake-probe -- --scenario fixtures/scenarios/laptop.toml
```

</details>

See [CONTRIBUTING.md](https://github.com/sirrryasir/whosgot/blob/main/CONTRIBUTING.md). Changes are listed in [CHANGELOG.md](https://github.com/sirrryasir/whosgot/blob/main/CHANGELOG.md). To report a security problem, follow [SECURITY.md](https://github.com/sirrryasir/whosgot/blob/main/SECURITY.md) instead of opening an issue.

## Licence

MIT, see `LICENSE`. Release archives include the licences of the libraries whosgot is built with.
