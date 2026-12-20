# Filters

The same filter words work in the terminal screen (press `/`) and in commands with `--filter`.

```sh
whosgot ls --filter 'origin:claude is:stale up>2h'
```

Several words must all match. Put the filter in single quotes, because shells give `>` and `!` a meaning of their own.

## Words

| You write | It finds |
|---|---|
| `shop` | Anything with "shop" in its port, project, app, starter, container or command |
| `3000` or `3000-3999` | A port, or a range |
| `project:shop` | A project |
| `app:next` | An app or framework |
| `origin:claude` | What started it |
| `user:root` | The owner |
| `container:db` | A container |
| `pid:48811` | A process id |
| `proto:udp` | TCP or UDP |
| `bind:lan` | How far it can be reached |
| `cat:database` | A category |

`:` looks for a part of the text. `=` needs the exact text, as in `project=shop`.

## States

| You write | It finds |
|---|---|
| `is:active` `is:idle` `is:stale` | How much it is used |
| `is:exposed` | Ports other devices can reach |
| `is:orphaned` | Servers whose starter has ended |
| `is:container` | Ports from containers |
| `is:mine` | Your own programs |
| `is:restricted` | Rows with details the system hides |
| `is:hidden` | Rows that are normally hidden |
| `is:leased` | Ports on hold from `find-free --reserve` |

## Numbers

`up>2h`, `idle>30m` and `conn=0` compare how long it has run, how long it has been unused, and its open connections.

## Not

Put `!` in front to turn a word around:

```sh
whosgot ls --filter '!is:container cat:database'
```
