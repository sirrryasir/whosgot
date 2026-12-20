# Settings

whosgot works without a config file. To change something, create one:

```sh
whosgot config init    # write a file with every default, commented out
whosgot config edit    # open it in $EDITOR
whosgot config check   # look for mistakes
```

## Where it is

| System | Config file |
|---|---|
| Linux | `~/.config/whosgot/config.toml` |
| macOS | `~/.config/whosgot/config.toml` if it exists, otherwise `~/Library/Application Support/whosgot/config.toml` |
| Windows | `%APPDATA%\whosgot\config.toml` |

`whosgot config path` prints the one in use. `--config` and the variable `WHOSGOT_CONFIG` choose another file.

## Screen

```toml
[general]
refresh = "2s"            # how often the screen updates
default_view = "flat"     # "flat", "project" or "origin"
show_hidden = false       # start with the hidden rows visible
redact = true             # hide tokens and passwords in command lines

[ui]
mouse = true
ascii = "auto"            # "always" avoids special characters
```

## Hide or always show rows

```toml
[hide]
ports = [5353]
processes = ["Spotify"]
filters = ["user:root !is:container"]

[show]
ports = [11434]
filters = ["app:ollama"]
```

`[show]` wins over `[hide]`. The `filters` use the [filter language](filters.md).

## Stopping

```toml
[stop]
grace = "5s"              # wait before force
container_grace = "10s"
signal = "TERM"           # "TERM", "INT" or "HUP"
wait_free = "2s"          # wait for the port to become free
many_threshold = 10       # more than this needs --many

[protect]
processes = ["postgres"]
filters = ["project:infra", "port:8384"]
```

If the `[protect]` part has a mistake, whosgot refuses every stop until it is fixed.

## Idle and stale

```toml
[stale]
idle_after = "30m"
stale_after = "8h"
never_stale = ["project:shop"]
```

## Network warnings

```toml
[exposure]
warn_on = "lan"                        # "vpn", "lan", "public" or "never"
trusted_interfaces = ["tailscale0"]
trusted_networks = ["192.168.1.0/24"]
```

## Free ports

```toml
[find_free]
range = "3000-9999"
avoid = [5432, 8080]      # never suggest these
lease = "2m"              # how long --reserve holds a port
```

## Containers

```toml
[containers]
enabled = true
timeout = "250ms"
endpoints = []            # extra Docker or Podman sockets
```

## Teach it your own tools

Name a project that whosgot cannot recognise, or ignore a folder:

```toml
[[project]]
name = "legacy-api"
match = { cmdline = "legacy-api.jar" }
root = "/home/dev/work/legacy-api"

[[project]]
match = { cwd = "/home/dev/scratch" }
ignore = true
```

Add a framework or a program that starts servers:

```toml
[[framework]]
id = "internal-gateway"
name = "Gateway"
kind = "backend"
match = { exe = "gatewayd", argv = ["serve"] }
url = "https://localhost:{port}/admin"

[[origin]]
id = "my-agent"
name = "My Agent"
kind = "agent"
match = { ancestor = ["my-agent"] }
```

`whosgot config rules` prints the built-in rules, which are good examples to copy from.
