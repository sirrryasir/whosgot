//! `devports mcp` (spec 5.3, 7): the MCP server on stdio, and the snippets that register it.

use devports_core::config::{Config, McpScope};
use devports_mcp::McpOptions;

use super::{Ctx, Outcome};
use crate::cli::{McpArgs, McpClient, McpCmd, StopScope};
use crate::error::CliError;

pub fn run(ctx: &Ctx, args: &McpArgs) -> Outcome {
    match &args.cmd {
        Some(McpCmd::Config { client }) => {
            println!("{}", snippet(*client));
            Ok(0)
        }
        Some(McpCmd::Tools) => {
            let tools = serde_json::to_string_pretty(&devports_mcp::tools_json())
                .map_err(CliError::unexpected)?;
            println!("{tools}");
            Ok(0)
        }
        None => serve(ctx, args),
    }
}

fn serve(ctx: &Ctx, args: &McpArgs) -> Outcome {
    // A config that cannot be read must not widen what an agent may do: fail closed.
    let (config, broken) = match Config::load(ctx.g.config.as_deref()) {
        Ok(c) => (c, false),
        Err(e) => {
            eprintln!("devports: warning: {e}; serving read-only with defaults.");
            (Config::default(), true)
        }
    };
    let mut opts = McpOptions::from_config(&config);
    if broken {
        opts.read_only = true;
        opts.allow_stop = McpScope::None;
    }
    opts.read_only |= args.read_only;
    if let Some(s) = args.allow_stop {
        opts.allow_stop = match s {
            StopScope::None => McpScope::None,
            StopScope::Mine => McpScope::Mine,
            StopScope::Project => McpScope::Project,
            StopScope::User => McpScope::User,
        };
    }
    let engine = ctx.engine(config)?;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(CliError::unexpected)?;
    // stdout belongs to the protocol; everything else goes to stderr.
    rt.block_on(devports_mcp::serve(engine, opts))
        .map_err(CliError::unexpected)?;
    Ok(0)
}

/// What to paste or run for each client. devports never edits another tool's files.
fn snippet(client: McpClient) -> &'static str {
    match client {
        McpClient::ClaudeCode => "claude mcp add devports -- devports mcp",
        McpClient::Codex => {
            "# Add to ~/.codex/config.toml\n[mcp_servers.devports]\ncommand = \"devports\"\nargs = [\"mcp\"]"
        }
        McpClient::Cursor => {
            "// Add to .cursor/mcp.json (project) or ~/.cursor/mcp.json (all projects)\n{\n  \"mcpServers\": {\n    \"devports\": { \"command\": \"devports\", \"args\": [\"mcp\"] }\n  }\n}"
        }
        McpClient::Gemini => "gemini mcp add devports devports mcp",
        McpClient::Vscode => {
            "// Add to .vscode/mcp.json\n{\n  \"servers\": {\n    \"devports\": { \"type\": \"stdio\", \"command\": \"devports\", \"args\": [\"mcp\"] }\n  }\n}"
        }
        McpClient::Generic => {
            "Command: devports\nArguments: mcp\nTransport: stdio\nAdd --read-only to leave out tools that change anything."
        }
    }
}
