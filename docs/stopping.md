# Stopping safely

`whosgot stop 3000` makes a plan, shows it to you, asks, and only then acts. In the terminal screen, `x` does the same.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/sirrryasir/whosgot/main/assets/stop-dark.png">
  <img alt="The stop question for port 3210. It names the process that will end and offers y to stop it or esc to keep it" src="https://raw.githubusercontent.com/sirrryasir/whosgot/main/assets/stop-light.png">
</picture>

To see the plan without doing anything:

```sh
whosgot stop 3000 --dry-run
```

## What happens

1. whosgot looks again. If the port changed hands since the plan was made, it stops nothing.
2. It asks the program to exit. On Linux and macOS that is the signal `SIGTERM`. On Windows it asks the process to close.
3. It waits 5 seconds, or 10 for a container.
4. If the program is still there, it is ended by force.
5. It checks that the port is free, and tells you if something took it again.

A dev server is often a small family of processes, such as `npm`, then `node`, then `next-server`. The plan includes the whole family and lists every process. `--only-listener` limits it to the one that holds the port.

Containers are stopped through Docker or Podman. Their processes are never signalled.

## What it refuses

| What | Why | Can you override it? |
|---|---|---|
| whosgot itself, and the shell or terminal it runs in | It would cut off its own branch | No |
| The init process | The system would go down | No |
| A port with no known owner | There is nothing to signal | No |
| Critical programs such as `systemd`, `sshd`, `dockerd` and your desktop session | You would lose your session or connection | `--force`, and you type the port number to confirm |
| Anything in your own `[protect]` list | You asked for it | `--force` |
| A system service | Its manager may start it again | `--force` |
| A port below 1024 held by a system account | It belongs to the system, not to a project | `--force` |
| Another user's program | It is not yours | `--elevate` together with `--force` |
| More than 10 at once | It is probably a mistake | `--many` |

It also stops nothing at all when its built-in rules or your `[protect]` list cannot be read.

In the terminal screen, a mouse click never confirms a stop. Only the keyboard does.

## Useful options

| Option | What it does |
|---|---|
| `--dry-run` | Show the plan and do nothing |
| `--yes` | Do not ask. Needed in scripts |
| `--grace 15s` | Wait longer before using force |
| `--now` | Skip the gentle step |
| `--compose-project` | Stop the container's whole compose project |

## Protect your own programs

Add them to the [config file](settings.md):

```toml
[protect]
processes = ["postgres", "syncthing"]
filters = ["project:infra"]
```

## See what was stopped

`whosgot log` lists every stop that whosgot carried out on this machine.
