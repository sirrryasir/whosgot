# Coding agents

Coding agents start servers, guess ports and leave things running. `whosgot mcp` is a local MCP server that lets an agent look before it starts something.

## Set it up

Claude Code:

```sh
claude mcp add whosgot -- whosgot mcp
```

Gemini CLI:

```sh
gemini mcp add whosgot whosgot mcp
```

Codex, in `~/.codex/config.toml`:

```toml
[mcp_servers.whosgot]
command = "whosgot"
args = ["mcp"]
```

Cursor, in `.cursor/mcp.json`:

```json
{
  "mcpServers": {
    "whosgot": { "command": "whosgot", "args": ["mcp"] }
  }
}
```

For VS Code and other clients, print the right lines with `whosgot mcp config vscode` or `whosgot mcp config generic`. whosgot prints them and never edits another program's files.

## What the agent can do

| Tool | What it is for |
|---|---|
| `port_status` | Find out who has a port after `address already in use` |
| `find_free_port` | Get a free port, and hold it for a short time so another agent does not take it |
| `wait_for_port` | Wait until a server is up |
| `list_listeners` | See the ports that are in use |
| `list_stale` | Find servers nobody seems to use |
| `doctor` | See what whosgot can read on this machine |

All of them only read. An agent cannot stop anything through MCP in this version.

## See what your agents left behind

```sh
whosgot ls --origin agent          # everything agents started
whosgot ls --origin claude-code    # only Claude Code
whosgot stale                      # what nobody uses any more
```

whosgot recognises Claude Code, Codex, Cursor, Gemini CLI, Aider, opencode, Amp, Goose, Copilot CLI, Cline and Windsurf. You can [add your own](settings.md#teach-it-your-own-tools).
