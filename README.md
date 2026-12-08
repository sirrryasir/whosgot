# devports

devports shows what is listening on your machine's ports, who started it, and lets you stop it safely. It is one binary with three faces: a terminal UI (`devports`), a scriptable CLI (`devports ls`, `--json`), and an MCP server for coding agents (`devports mcp`). It runs on Linux, macOS and Windows.

It is made for the moment a dev server says `address already in use`. It tells you which process holds the port, which project and tool started it (Next.js in `shop-web`, launched by Claude Code, for example), whether it is still being used, and who on the network can reach it.

## What it looks like

This is the terminal UI against the bundled `laptop` test scenario, a fake machine, so the output is the same every time:

```text
 devports   11 listeners   5 hidden   0 stale   5 exposed                         laptop   every 2s
────────────────────────────────────────────────────────────────────────────────────────────────────
   PORT^     BIND     PROJECT       APP             ORIGIN         UP       STATE    CONN  USER
 > 3000      all !    -             web (container) compose        -                     0 root
   3001      all !    -             api (container) compose        -                     0 root
   3100      local    -             Vite            vscode         1h 16m   active       1 dev
   3210      local    -             Next.js 16      claude-code †  1h 16m                0 dev
   3211      all !    -             Uvicorn         tmux           1h 16m                0 dev
   3212      local    -             Next.js 16      claude-code    1h 16m   active       3 dev
   3773      local    -             t3-server       systemd        1h 16m                0 dev
   5433      local    -             PostgreSQL 16 … compose        -                     0 root
   9000      all !    -             MinIO (contain… compose        -                     0 root
   9001      all !    -             MinIO (contain… compose        -                     0 root
   46363     local    -             Vite            vscode         1h 16m                0 dev
 / filter   x stop   enter details   o open   v view   s sort   a show all   ? help   q quit
```

`all !` means the port accepts connections from other machines. `local` means loopback only. The project column shows `-` in this capture, which is taken from the TUI test fixture. The `devports ls` output below, run from the repository root, fills it in.

## Install

Release builds are published on the [releases page](https://github.com/devports/devports/releases) once the first version is tagged.

```sh
# Linux and macOS
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/devports/devports/releases/latest/download/devports-installer.sh | sh

# Windows (PowerShell)
powershell -ExecutionPolicy Bypass -c "irm https://github.com/devports/devports/releases/latest/download/devports-installer.ps1 | iex"

# Homebrew
brew install devports/tap/devports

# Nix
nix run github:devports/devports
```

Windows users can also take the `.msi` from the release. Scoop, winget and AUR packages are planned from the same release; see `packaging/`.

To build from source you need Rust 1.95 or newer:

```sh
git clone https://github.com/devports/devports
cd devports
cargo install --path crates/devports
```

## Command line

Every command takes `--json` for machine output with a stable schema (`devports schema` prints it).

```text
$ devports ls
PORT    BIND    PROJECT      APP                         ORIGIN          UP       STATE     CONN   PID
3100    local   shop-web     Vite                        vscode          1h 16m   active       1   50010
3210    local   shop-web     Next.js 16                  claude-code †   1h 16m   unknown      0   47001
3211    all !   shop-api     Uvicorn                     tmux            1h 16m   unknown      0   51000
3212    local   shop-web     Next.js 16                  claude-code     1h 16m   active       3   48811
...
11 listeners. 5 hidden (use --all). 5 reachable beyond this machine (!).

$ devports who 3212
3212/tcp  Next.js 16.0.3  shop-web  active
  URL        http://localhost:3212
  Bind       127.0.0.1:3212 (loopback only)
  Process    48811 next-server, user dev, up 1h 16m (since 2026-12-08T13:00:00Z)
  Command    node node_modules/.bin/next dev -p 3212
  Tree       systemd 1 > kitty 1500 > zsh 1600 > claude 48102 > zsh 48760 > npm 48790 > node 48801 > next-server 48811
  Project    fixtures/projects/shop/.worktrees/fix-cart/web
  Origin     Claude Code, session running (ancestor claude (pid 48102)), confidence high
  Activity   3 connections, idle 0s
  Stop       devports free 3212   (signals 3 processes: 48790, 48801, 48811)

$ devports free 3212 --dry-run
Port 3212: Next.js 16, project shop-web, started 1h 16m ago by Claude Code.
This signals 3 processes:
  48790  npm run dev
  48801  node node_modules/.bin/next dev -p 3212
  48811  node node_modules/.bin/next dev -p 3212   holds port 3212
SIGTERM now, SIGKILL after 5s for any that remain.
```

Other commands: `stale` lists idle listeners with the reasons, `wait` blocks until a port is listening, `find-free` prints a free port, `kill` stops listeners chosen by a filter, `open` opens a listener's URL, `doctor` reports what devports can and cannot see on this machine, `config` shows and checks the config, and `completions` and `man` print shell completions and the man page.

The sample output above comes from the fake probe. To try it without touching your own machine, build with the `fake-probe` feature and point the hidden `--scenario` flag at a file from `fixtures/scenarios/`:

```sh
cargo run -p devports --features fake-probe -- --scenario fixtures/scenarios/laptop.toml ls
```

## MCP server for coding agents

`devports mcp` speaks the Model Context Protocol over stdio. In Claude Code:

```sh
claude mcp add devports -- devports mcp
```

`devports mcp config <client>` prints the setup for `claude-code`, `codex`, `cursor`, `gemini`, `vscode`, or `generic` for any other client. It only prints; it never edits another tool's files.

Version 0.1 has six tools, all read-only: `list_listeners`, `port_status`, `find_free_port`, `wait_for_port`, `list_stale` and `doctor`. An agent calls `find_free_port` before it starts a server instead of guessing a port, and `port_status` when it sees `address already in use`. `find_free_port` can hold the port for the caller for a short time so a second agent does not take it; the hold is advisory. Stopping processes through MCP is planned for 0.2. `devports mcp tools` prints every tool with its input schema.

## Safety model

devports can stop processes, so the rules for that are strict and tested.

- A stop is planned first. The plan lists every process it will signal and why, and `--dry-run` prints it without acting.
- It sends SIGTERM and waits for a grace period (5 seconds by default) before SIGKILL. On Windows it asks the process to close first.
- It refuses to stop the init process, itself or its own ancestors, other users' processes (unless you run it elevated and pass `--force`), and anything on the protected list, such as `sshd`, `systemd`, `dockerd` and your desktop session. You can add your own entries under `[protect]` in the config.
- Containers are stopped through the container engine, never by signalling `docker-proxy`.
- It stops nothing when its built-in rules cannot be loaded.
- Data the OS hides from you shows up as missing fields, with a note in `doctor`. It is not an error.
- Environment variable values are never read into output or stored. Command lines have tokens, passwords and secret URL parts redacted unless you pass `--no-redact`.
- It makes no network calls except to the local container engine socket and, only when you ask with `wait --http`, to a port on this machine.

## WSL

Inside WSL2 devports shows `WSL2 (Ubuntu)` in the header. In NAT mode a listener bound to every address is reachable from Windows through localhost forwarding but not from your LAN, so it is shown at the `host` level with a note. In mirrored mode the Windows interfaces apply and the Hyper-V firewall is noted. `devports open` uses `wslview` or `explorer.exe` so the page opens in your Windows browser. On Windows, listeners forwarded from WSL appear as `WSL port forward` and cannot be stopped from there. WSL1 is best effort.

## Development

See [CONTRIBUTING.md](CONTRIBUTING.md). Changes are listed in [CHANGELOG.md](CHANGELOG.md).

## Licence

MIT, see `LICENSE`.
