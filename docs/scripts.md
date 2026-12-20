# Scripts and JSON

Every command takes `--json`. The output follows a published schema, and later versions only add fields to it.

```sh
whosgot ls --json
whosgot schema          # the JSON Schema
```

## Examples

```sh
# The ports of this project
whosgot ls --project . --json | jq '.listeners[].port'

# Plain columns, without jq
whosgot who 3000 --fields pid,app

# Start on a free port
PORT=$(whosgot find-free --near 3000) npm run dev

# Wait for the server before the tests
npm run dev & whosgot wait 3000 --http / && npm test

# Free a port without a question
whosgot stop 3000 --yes
```

Without a terminal, `stop` and `kill` need `--yes`. They still refuse everything on the [protected list](stopping.md).

## Exit codes

| Code | Meaning |
|---|---|
| 0 | It worked. For `stop`, the port is free, also when it was free before |
| 1 | Unexpected error |
| 2 | The command was written wrong |
| 3 | Nothing matched, for example `who` on a free port |
| 4 | Refused for safety |
| 5 | Not allowed. `--elevate` may help |
| 6 | Timed out |
| 7 | Some targets worked and some did not |
| 8 | Docker or Podman was needed and did not answer |
| 9 | No free port in the range |
| 130 | Interrupted with ctrl-c |

With `--json`, an error also prints a document with the code, the message and a hint.
