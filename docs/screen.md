# The terminal screen

Run `whosgot` without a command. It lists your dev ports by project and refreshes every two seconds.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/sirrryasir/whosgot/main/assets/screen-dark.png">
  <img alt="The whosgot screen: a list of ports by project on the left, and details of the selected port on the right" src="https://raw.githubusercontent.com/sirrryasir/whosgot/main/assets/screen-light.png">
</picture>

The left side lists the ports. The right side explains the selected one: who started it, who can reach it, which process holds it, and what a stop would do.

## Words in the note column

| Word | Meaning |
|---|---|
| `network` | Other devices can reach this port |
| `stale` | Nothing has used it for a long time |
| `orphan` | The program that started it has ended |
| `limited` | The system hides some of its details from you |

System services, editor helpers and similar noise are hidden. Press `a` to show them.

## The keys you use most

| Key | What it does |
|---|---|
| `/` | Find by port, name or project |
| `x` | Stop the selected port, after asking |
| `o` | Open it in your browser |
| `y` | Copy its address, port or command |
| `enter` | List everything you can do with the row |
| `?` | List every key |
| `q` | Quit |

## Moving around

| Key | What it does |
|---|---|
| `j` `k`, or the arrow keys | Down, up |
| `g` `G` | First, last |
| `ctrl-d` `ctrl-u` | Half a page down, up |
| `tab` | Scroll the details |

## Views, sorting and filters

| Key | What it does |
|---|---|
| `1` | List by project, then port |
| `2` | Group by project |
| `3` | Group by what started it |
| `v` | Next view |
| `h` `l` | Fold or unfold a group |
| `H` `L` | Fold or unfold all groups |
| `s` | Sort |
| `f` | Quick filters |
| `a` | Show or hide the hidden rows |

`/` understands the whole [filter language](filters.md), for example `is:stale up>2h`.

## Stopping several at once

Press `space` to mark a row, or `*` to mark all of them, then `x`. whosgot shows what it will stop and waits for `y`. [Stopping safely](stopping.md) explains the rest.

`X` asks to stop by force, without the gentle step first.

## Other keys

| Key | What it does |
|---|---|
| `p` | Ask the port for a web page once |
| `R` | Refresh now |
| `P` | Pause refreshing, or go on |
| `e` | Restart whosgot elevated, to see and stop more |
| `m` | Mouse on or off |

## Colours

The colours come from your terminal's theme. If they are hard to read, `NO_COLOR=1 whosgot` uses none, and `whosgot --ascii` avoids special characters.
