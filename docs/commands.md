# Commands

`whosgot --help` lists every command, and `whosgot <command> --help` every option. This page shows what they are for.

## Who has a port?

```sh
whosgot 3000
```

This only looks. It is short for `whosgot who 3000`.

```text
3212/tcp  Next.js 16.0.3  shop-web@fix-cart  active
  URL        http://localhost:3212
  Bind       127.0.0.1:3212 (loopback only)
  Process    48811 next-server, user dev, up 1h 16m (since 2026-12-08T13:00:00Z)
  Command    node node_modules/.bin/next dev -p 3212
  Project    /home/dev/Dev/shop/.worktrees/fix-cart (branch fix/cart-total)
  Origin     Claude Code, session running (ancestor claude (pid 48102)), confidence high
  Activity   3 connections, idle 0s
  Stop       whosgot stop 3212   (signals 3 processes: 48790, 48801, 48811)
```

## List ports

```sh
whosgot ls                       # every dev port
whosgot ls --project .           # the project of this folder
whosgot ls --port 3000-3999      # a range
whosgot ls --origin agent        # started by a coding agent
whosgot ls --all                 # also system and tool ports
whosgot ls --filter 'up>2h'      # the filter language
```

Sort with `--sort` and group with `--group project` or `--group origin`. The [filter language](filters.md) has its own page.

## Stop things

```sh
whosgot stop 3000                # show the plan, ask, stop
whosgot stop 3000 5173           # several ports
whosgot kill --project . -n      # everything in this project, plan only
whosgot stale --kill             # servers nobody seems to use
```

`stop` takes ports. `kill` takes a filter or `--pid`. Both follow the rules in [Stopping safely](stopping.md).

## Find forgotten servers

```sh
whosgot stale                    # with the reasons
whosgot stale --idle             # also the ones that are only idle
whosgot stale --older-than 1d
```

A port is idle after 30 minutes without use and stale after 8 hours. A server also counts as stale when its folder was deleted, or when the program that started it has ended and it is idle. Databases, services and containers that restart by themselves are never called stale.

whosgot has no background service. It only knows about the time it has seen, and says `unknown` when it has not watched for long enough.

## Get a free port

```sh
whosgot find-free                # the lowest free one from 3000 to 9999
whosgot find-free --near 3000    # the closest one
whosgot find-free --count 3 --contiguous
whosgot find-free --reserve 5m   # hold it for five minutes
```

A hold is a note for other whosgot users and agents. It does not stop another program from taking the port. `whosgot leases` lists the holds.

## Wait for a port

```sh
whosgot wait 3000                # until something listens
whosgot wait 3000 --http /health # until that page answers
whosgot wait 3000 --free         # until it is free again
```

It gives up after 30 seconds unless you set `--timeout`. `--https` works too, and does not check the certificate.

## Everything else

| Command | What it does |
|---|---|
| `whosgot open 3000` | Open the port in your browser |
| `whosgot doctor` | Say what whosgot can and cannot see here |
| `whosgot config` | Show, check or create the [config file](settings.md) |
| `whosgot mcp` | Run the server for [coding agents](agents.md) |
| `whosgot log` | List the stops that were carried out |
| `whosgot schema` | Print the [JSON Schema](scripts.md) |
| `whosgot completions zsh` | Print a completion script |
| `whosgot man` | Print the man page |

## Options that work everywhere

| Option | What it does |
|---|---|
| `--json` | Output for scripts |
| `--all` | Include hidden rows |
| `--elevate` | Run again through `sudo`, `doas` or the Windows prompt |
| `--no-containers` | Do not ask Docker or Podman |
| `--no-redact` | Show tokens and passwords in command lines. They are hidden by default |
| `--color never` | No colours. `NO_COLOR` works too |
