//! The command line (spec 5.1 and 5.3), built with clap derive.

use std::path::PathBuf;
use std::time::Duration;

use clap::{ArgAction, Args, Parser, Subcommand, ValueEnum};

pub fn duration(s: &str) -> Result<Duration, String> {
    humantime::parse_duration(s).map_err(|e| format!("not a duration ({e}); use 500ms, 5s or 2m"))
}

const EXAMPLES: &str = "\
Examples:
  whosgot                        # live view of every dev server
  whosgot 3000                   # what holds port 3000 (same as `whosgot who 3000`)
  whosgot stop 3000              # stop it, after showing what will be signalled
  whosgot ls --origin agent      # only servers started by coding agents
  whosgot find-free --near 3000  # the closest free port";

const LS_EXAMPLES: &str = "\
Examples:
  whosgot ls --project .                      # the project of this directory
  whosgot ls --port 3000-3999                 # a range of ports
  whosgot ls --filter 'origin:claude up>2h'   # the query language of the TUI filter
  whosgot ls --all --json                     # everything, for scripts";

const WHO_EXAMPLES: &str = "\
Examples:
  whosgot who 3000                     # or just: whosgot 3000
  whosgot who 3000 5432                # several ports
  whosgot who 3000 --probe             # also ask the server for GET /
  whosgot who 3000 --fields pid,app    # plain values, for scripts";

const STOP_EXAMPLES: &str = "\
Examples:
  whosgot stop 3000             # show the plan, ask, then stop
  whosgot stop 3000 --dry-run   # only show the plan
  whosgot stop 3000 5173 --yes  # two ports, without asking
  whosgot stop 3000 --now       # skip the graceful step";

#[derive(Parser, Debug)]
#[command(
    name = "whosgot",
    version,
    about = "See what holds your local dev ports, and stop it safely",
    disable_help_subcommand = true,
    after_help = EXAMPLES
)]
pub struct Cli {
    #[command(flatten)]
    pub global: Global,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Args, Debug, Clone)]
pub struct Global {
    /// Machine output, schema v1
    #[arg(long, global = true)]
    pub json: bool,
    /// Colour control; NO_COLOR is respected
    #[arg(long, global = true, value_enum, default_value_t = ColorWhen::Auto, value_name = "when")]
    pub color: ColorWhen,
    /// ASCII markers and lines
    #[arg(long, global = true)]
    pub ascii: bool,
    /// Include rows hidden by default (system, tool-internal, UDP noise)
    #[arg(short, long, global = true)]
    pub all: bool,
    /// Do not contact container engines
    #[arg(long, global = true)]
    pub no_containers: bool,
    /// Config file
    #[arg(long, global = true, env = "WHOSGOT_CONFIG", value_name = "path")]
    pub config: Option<PathBuf>,
    /// Do not redact secrets in command lines
    #[arg(long, global = true)]
    pub no_redact: bool,
    /// Re-run the command through sudo, doas or UAC
    #[arg(long, global = true)]
    pub elevate: bool,
    /// Set by --elevate and the TUI's restart: the id of the invoking user
    #[arg(long, global = true, hide = true, value_name = "uid")]
    pub elevated_for: Option<u32>,
    /// Set by --elevate and the TUI's restart: the invoking user's state directory (ledger,
    /// leases, actions.log), so an elevated run does not use root's own
    #[arg(long, global = true, hide = true, value_name = "path")]
    pub state_dir: Option<PathBuf>,
    /// Only results, no notes
    #[arg(short, long, global = true)]
    pub quiet: bool,
    /// Diagnostics and timings on stderr
    #[arg(short, long, global = true, action = ArgAction::Count)]
    pub verbose: u8,
    #[cfg(feature = "fake-probe")]
    #[arg(long, global = true, hide = true, value_name = "file")]
    pub scenario: Option<PathBuf>,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorWhen {
    Auto,
    Always,
    Never,
}

impl ColorWhen {
    /// `None` for auto: the environment and the terminal decide (spec 4.9).
    pub fn flag(self) -> Option<bool> {
        match self {
            ColorWhen::Auto => None,
            ColorWhen::Always => Some(true),
            ColorWhen::Never => Some(false),
        }
    }
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtoArg {
    Tcp,
    Udp,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtoBoth {
    Tcp,
    Udp,
    Both,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateArg {
    Active,
    Idle,
    Stale,
    Unknown,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Port,
    Pid,
    Project,
    App,
    Origin,
    Up,
    State,
    Conn,
    Exposure,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupBy {
    Project,
    Origin,
    None,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignalArg {
    #[value(name = "TERM", alias = "term")]
    Term,
    #[value(name = "INT", alias = "int")]
    Int,
    #[value(name = "HUP", alias = "hup")]
    Hup,
}

/// Filter flags (spec 5.1). Combined with AND; a repeated flag is ORed within itself.
#[derive(Args, Debug, Clone, Default)]
pub struct FilterArgs {
    /// Ports and ranges, for example 3000,3210-3219
    #[arg(short, long, value_delimiter = ',', value_name = "list")]
    pub port: Vec<String>,
    /// Project name or path; `.` is the project of the current directory
    #[arg(long, value_name = "name-or-path")]
    pub project: Vec<String>,
    /// Framework id, for example nextjs
    #[arg(long, value_name = "id")]
    pub framework: Vec<String>,
    /// Origin id or kind, for example claude-code or agent
    #[arg(long, value_name = "id-or-kind")]
    pub origin: Vec<String>,
    /// loopback, host, lan, vpn or public; that level or wider, `=level` for exact
    #[arg(long, value_delimiter = ',', value_name = "level")]
    pub exposure: Vec<String>,
    /// tcp or udp
    #[arg(long, value_delimiter = ',', value_enum)]
    pub proto: Vec<ProtoArg>,
    /// active, idle, stale or unknown
    #[arg(long, value_delimiter = ',', value_enum)]
    pub state: Vec<StateArg>,
    /// Category id, for example database
    #[arg(long, value_delimiter = ',', value_name = "id")]
    pub category: Vec<String>,
    /// Owner name
    #[arg(long, value_name = "name")]
    pub user: Vec<String>,
    /// Container name
    #[arg(long, value_name = "name")]
    pub container: Vec<String>,
    /// Only listeners whose starter has gone
    #[arg(long)]
    pub orphaned: bool,
    /// Only listeners owned by the current user
    #[arg(long)]
    pub mine: bool,
    /// Only rows with fields the OS hid from us
    #[arg(long)]
    pub restricted: bool,
    /// The filter query language, for example 'origin:claude is:stale up>2h'
    #[arg(long, value_name = "query")]
    pub filter: Option<String>,
}

/// Output shaping for `ls`, `stale` and `who`.
#[derive(Args, Debug, Clone, Default)]
pub struct ShapeArgs {
    /// Sort key
    #[arg(long, value_enum)]
    pub sort: Option<SortKey>,
    /// Reverse the order
    #[arg(long)]
    pub reverse: bool,
    /// Plain tab-separated values without a header, for awk and cut
    #[arg(long, value_name = "list")]
    pub fields: Option<String>,
    /// Group rows
    #[arg(long, value_enum)]
    pub group: Option<GroupBy>,
}

/// Flags shared by `stop`, `kill` and `stale --kill`.
#[derive(Args, Debug, Clone, Default)]
pub struct StopArgs {
    /// Do not ask; required when stdin is not a terminal
    #[arg(short = 'y', long)]
    pub yes: bool,
    /// Print the plan and exit 0 without doing it
    #[arg(short = 'n', long)]
    pub dry_run: bool,
    /// Wait before force; default 5s, containers 10s
    #[arg(long, value_parser = duration, value_name = "duration")]
    pub grace: Option<Duration>,
    /// First signal on Unix
    #[arg(long, value_enum, value_name = "signal")]
    pub signal: Option<SignalArg>,
    /// Skip the graceful step
    #[arg(long)]
    pub now: bool,
    /// Signal only the process holding the socket
    #[arg(long)]
    pub only_listener: bool,
    /// For a container: stop its whole compose project
    #[arg(long)]
    pub compose_project: bool,
    /// Allow targets that policy protects
    #[arg(long)]
    pub force: bool,
    /// After stopping, wait until a bind on the port succeeds; default 2s
    #[arg(long, value_parser = duration, value_name = "duration")]
    pub wait_free: Option<Duration>,
    /// Allow more stop units than the configured threshold
    #[arg(long)]
    pub many: bool,
}

#[derive(Args, Debug, Clone)]
pub struct LsArgs {
    #[command(flatten)]
    pub filter: FilterArgs,
    #[command(flatten)]
    pub shape: ShapeArgs,
}

#[derive(Args, Debug, Clone)]
pub struct WhoArgs {
    /// Ports to explain
    #[arg(required = true, value_parser = clap::value_parser!(u16).range(1..))]
    pub ports: Vec<u16>,
    /// Add an HTTP line (GET / on loopback)
    #[arg(long)]
    pub probe: bool,
    /// tcp or udp; default both
    #[arg(long, value_enum)]
    pub proto: Option<ProtoArg>,
    #[command(flatten)]
    pub shape: ShapeArgs,
}

#[derive(Args, Debug, Clone)]
pub struct StopPortsArgs {
    /// Ports to stop
    #[arg(required = true, value_parser = clap::value_parser!(u16).range(1..))]
    pub ports: Vec<u16>,
    /// tcp or udp; default both
    #[arg(long, value_enum)]
    pub proto: Option<ProtoArg>,
    #[command(flatten)]
    pub stop: StopArgs,
}

#[derive(Args, Debug, Clone)]
pub struct KillArgs {
    #[command(flatten)]
    pub filter: FilterArgs,
    /// Stop the listener of this process id
    #[arg(long, value_name = "pid")]
    pub pid: Vec<u32>,
    #[command(flatten)]
    pub stop: StopArgs,
}

#[derive(Args, Debug, Clone)]
pub struct StaleArgs {
    #[command(flatten)]
    pub filter: FilterArgs,
    #[command(flatten)]
    pub shape: ShapeArgs,
    /// Include idle listeners
    #[arg(long)]
    pub idle: bool,
    /// Only those idle for at least this long
    #[arg(long, value_parser = duration, value_name = "duration")]
    pub older_than: Option<Duration>,
    /// Take two samples this far apart before deciding
    #[arg(long, value_parser = duration, value_name = "duration")]
    pub sample: Option<Duration>,
    /// Plan and confirm a stop for everything listed
    #[arg(long)]
    pub kill: bool,
    /// Exit 3 when nothing is stale
    #[arg(long)]
    pub exit_code: bool,
    #[command(flatten)]
    pub stop: StopArgs,
}

#[derive(Args, Debug, Clone)]
pub struct WaitArgs {
    /// Ports to wait for
    #[arg(required = true, value_parser = clap::value_parser!(u16).range(1..))]
    pub ports: Vec<u16>,
    /// Give up after this long
    #[arg(long, default_value = "30s", value_parser = duration, value_name = "duration")]
    pub timeout: Duration,
    /// Wait for the port to become free instead
    #[arg(long)]
    pub free: bool,
    /// Also wait until an HTTP GET returns an accepted status
    #[arg(long, num_args = 0..=1, default_missing_value = "/", value_name = "path")]
    pub http: Option<String>,
    /// Required status for --http: 200 or 2xx; default under 500
    #[arg(long, value_name = "code-or-class")]
    pub status: Option<String>,
    /// Use HTTPS for the check; the certificate is not verified
    #[arg(long)]
    pub https: bool,
    /// Address to check; default tries 127.0.0.1 then ::1
    #[arg(long, value_name = "addr")]
    pub host: Option<String>,
    /// Fail at once if this process exits while waiting
    #[arg(long, value_name = "pid")]
    pub pid: Option<u32>,
    /// Poll interval
    #[arg(long, default_value = "100ms", value_parser = duration, value_name = "duration")]
    pub interval: Duration,
}

#[derive(Args, Debug, Clone)]
pub struct FindFreeArgs {
    /// 3000-3999, or a single start port; default from the config (3000-9999)
    pub range: Option<String>,
    /// The closest free port at or above this one
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..), value_name = "port")]
    pub near: Option<u16>,
    /// Print this many ports, one per line
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u16).range(1..=1000))]
    pub count: u16,
    /// With --count: require a run of consecutive ports
    #[arg(long)]
    pub contiguous: bool,
    /// A random free port in the range instead of the lowest
    #[arg(long, conflicts_with = "contiguous")]
    pub random: bool,
    /// Record an advisory lease (max 1h); without a value, the config default
    #[arg(long, num_args = 0..=1, default_missing_value = "", value_name = "duration")]
    pub reserve: Option<String>,
    /// Lease label
    #[arg(long, value_name = "text")]
    pub label: Option<String>,
    /// tcp, udp or both
    #[arg(long, value_enum, default_value_t = ProtoBoth::Both)]
    pub proto: ProtoBoth,
}

#[derive(Args, Debug, Clone)]
pub struct OpenArgs {
    /// Port to open
    #[arg(value_parser = clap::value_parser!(u16).range(1..))]
    pub port: u16,
    /// Print the URL and open nothing
    #[arg(long)]
    pub print: bool,
    /// Use https
    #[arg(long)]
    pub https: bool,
    /// Path to open
    #[arg(long, value_name = "path")]
    pub path: Option<String>,
    /// Host name to use
    #[arg(long, value_name = "name")]
    pub host: Option<String>,
    /// Open even when the listener has no URL (a database)
    #[arg(long)]
    pub force: bool,
}

#[derive(Args, Debug, Clone)]
pub struct DoctorArgs {
    /// Print the full evidence trail for the origin of this process
    #[arg(long, value_name = "pid")]
    pub origin: Option<u32>,
    /// Print the project detection for this path
    #[arg(long, value_name = "path")]
    pub project: Option<PathBuf>,
}

#[derive(Subcommand, Debug, Clone)]
pub enum ConfigCmd {
    /// Print the config file in use and the state directory
    Path,
    /// Print the effective config as TOML
    Show,
    /// Write a commented default config if none exists
    Init,
    /// Open the config in $VISUAL or $EDITOR
    Edit,
    /// Validate the config
    Check,
    /// Print the built-in rules as TOML
    Rules,
}

#[derive(Args, Debug, Clone)]
pub struct McpArgs {
    /// Do not register tools that change anything
    #[arg(long)]
    pub read_only: bool,
    /// Stop scope (7.4); default from config, which defaults to mine
    #[arg(long, value_enum, value_name = "scope")]
    pub allow_stop: Option<StopScope>,
    #[command(subcommand)]
    pub cmd: Option<McpCmd>,
}

#[derive(Subcommand, Debug, Clone)]
pub enum McpCmd {
    /// Print the snippet or command that registers the server with a client
    Config { client: McpClient },
    /// Print the tool list with schemas, for inspection
    Tools,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpClient {
    ClaudeCode,
    Codex,
    Cursor,
    Gemini,
    Vscode,
    Generic,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopScope {
    None,
    Mine,
    Project,
    User,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    Bash,
    Zsh,
    Fish,
    Powershell,
    Elvish,
    Nushell,
}

#[derive(Subcommand, Debug)]
pub enum LeasesCmd {
    /// Remove the lease on a port
    Release {
        #[arg(value_parser = clap::value_parser!(u16).range(1..))]
        port: u16,
    },
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// List listeners
    #[command(alias = "list", after_help = LS_EXAMPLES)]
    Ls(LsArgs),
    /// Explain what holds a port
    #[command(after_help = WHO_EXAMPLES)]
    Who(WhoArgs),
    /// Stop whatever holds these ports
    #[command(visible_alias = "free", after_help = STOP_EXAMPLES)]
    Stop(StopPortsArgs),
    /// Stop listeners chosen by filter or by pid
    Kill(KillArgs),
    /// List idle and stale listeners with reasons
    Stale(StaleArgs),
    /// Block until a port is listening
    Wait(WaitArgs),
    /// Print a free port
    #[command(name = "find-free", alias = "next-free")]
    FindFree(FindFreeArgs),
    /// List port leases, or release one
    Leases {
        #[command(subcommand)]
        cmd: Option<LeasesCmd>,
    },
    /// Open the listener's URL in the default browser
    Open(OpenArgs),
    /// Report what whosgot can and cannot see on this machine
    Doctor(DoctorArgs),
    /// Run the MCP server on stdio
    Mcp(McpArgs),
    /// Show, check and initialise the config
    Config {
        #[command(subcommand)]
        cmd: ConfigCmd,
    },
    /// Print a shell completion script
    Completions { shell: Shell },
    /// Print the JSON Schema for --json output
    Schema {
        #[arg(long, default_value_t = 1)]
        version: u32,
    },
    /// Print the man page
    Man,
    /// Print the action log
    Log,
    /// Print version details
    Version,
    /// Internal: send CTRL_BREAK to a console process (Windows)
    #[command(name = "__ctrl", hide = true)]
    Ctrl {
        pid: u32,
        /// Every process of the stop unit; the break is refused if anything else shares the console.
        unit: Vec<u32>,
    },
}
