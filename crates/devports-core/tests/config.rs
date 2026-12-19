use std::path::Path;
use std::time::Duration;

use devports_core::config::Config;
use devports_core::error::ConfigError;
use tempfile::TempDir;

/// Spec 8.2, verbatim.
const FULL: &str = r##"# ~/.config/devports/config.toml

[general]
refresh = "2s"                 # TUI and watch interval; minimum "250ms"
default_view = "project"       # "flat" | "project" | "origin"
show_hidden = false            # start with system and tool-internal rows visible
show_udp = "project"           # "never" | "project" (only when the process has a project) | "always"
redact = true                  # command-line redaction in human and JSON output
confirm = true                 # cannot be set to false for the TUI; applies to CLI on a terminal

[ui]
mouse = true
ascii = "auto"                 # "auto" | "always" | "never"
details = "auto"               # "auto" | "bottom" | "right" | "hidden"
columns = ["port", "bind", "project", "app", "origin", "up", "state", "conn", "pid"]
sort = "port"
time_format = "24h"
home_as_tilde = true

[theme]
base = "ansi"                  # "ansi" (16 colours, follows the terminal) | "truecolor"
# Override any semantic role from 4.9. Values: ANSI colour names, "#rrggbb" (truecolor), plus modifiers.
warn = { fg = "yellow" }
alert = { fg = "red", bold = true }
stale = { dim = true }
selected = { reverse = true }
accent = { fg = "cyan" }

[keys]
# action = key or list of keys. Unlisted actions keep their defaults (4.10).
stop = "x"
stop_force = "X"
open = "o"
filter = "/"
quit = ["q", "ctrl-c"]

[hide]
# Rows matching any rule are hidden by default (still shown with `a` / --all).
ports = [5353, 631]
processes = ["Spotify", "Dropbox", "rapportd", "ControlCenter"]
categories = ["system", "tool-internal"]
filters = ["user:root -is:container"]

[show]
# Rows matching any rule are always shown, overriding [hide] and the category defaults.
ports = [11434]
filters = ["app:ollama"]

[stale]
idle_after = "30m"
stale_after = "8h"
cpu_floor_percent = 0.5
never_stale = ["cat:database", "is:container", "project:shop"]   # filter queries

[stop]
grace = "5s"
container_grace = "10s"
signal = "TERM"                # first signal on Unix
tree = "auto"                  # "auto" (9.6) | "listener-only"
wait_free = "2s"
many_threshold = 10

[protect]
# Added to the built-in protected list (9.6). Entries are process names, exe paths or filter queries.
processes = ["postgres", "tailscaled", "syncthing"]
filters = ["project:infra", "port:8384"]
# Built-in protections cannot be removed here. Use --force per command where allowed.

[exposure]
trusted_interfaces = ["tailscale0"]        # binds on these do not warn
trusted_networks = ["192.168.1.0/24"]      # wildcard binds do not warn while only these are attached
warn_on = "lan"                            # "vpn" | "lan" | "public" | "never"

[find_free]
range = "3000-9999"
avoid = [3306, 5432, 6379, 8080]           # never suggested
lease = "2m"

[containers]
enabled = true
timeout = "250ms"
endpoints = []                              # extra sockets, e.g. ["unix:///home/dev/.lima/default/sock/docker.sock"]

[mcp]
allow_stop = "mine"            # "none" | "mine" | "project" | "user"
read_only = false
max_stops_per_minute = 10
sample_interval = "30s"

[log]
level = "warn"                 # file log in the state directory; "off" | "error" | "warn" | "info" | "debug"

# Custom project rule: give a name to processes that have no usable cwd, or override detection.
[[project]]
name = "legacy-api"
match = { cmdline = "legacy-api.jar" }      # any of: cmdline, exe, cwd, port, container (substring or /regex/)
root = "/home/dev/work/legacy-api"

[[project]]
match = { cwd = "/home/dev/scratch" }
ignore = true                               # never treat this directory tree as a project

# Extra project markers.
[project_markers]
add = ["WORKSPACE", "dune-project"]

# Custom framework rule. Same shape as the built-in rules (devports config rules).
[[framework]]
id = "internal-gateway"
name = "Gateway"
kind = "backend"                            # web-dev-server | backend | database | cache | proxy | tool | notebook | other
match = { exe = "gatewayd", argv = ["serve"] }
url = "https://localhost:{port}/admin"

# Custom origin rule.
[[origin]]
id = "my-agent"
name = "My Agent"
kind = "agent"                              # agent | ide | terminal | multiplexer | service | ci
match = { env = ["MY_AGENT_SESSION"], ancestor = ["my-agent"] }
"##;

fn load(text: &str) -> Config {
    let dir = TempDir::new().unwrap();
    let p = dir.path().join("config.toml");
    std::fs::write(&p, text).unwrap();
    Config::load(Some(&p)).unwrap()
}

#[test]
fn full_example_parses() {
    let c = load(FULL);
    assert!(c.diagnostics.is_empty(), "{:?}", c.diagnostics);
    assert_eq!(c.general.refresh, Duration::from_secs(2));
    assert_eq!(c.stale.idle_after, Duration::from_secs(30 * 60));
    assert_eq!(c.stale.stale_after, Duration::from_secs(8 * 3600));
    assert_eq!(c.stale.never_stale.len(), 3);
    assert_eq!(c.hide.ports, [5353, 631]);
    assert_eq!(c.hide.filters, ["user:root -is:container"]);
    assert_eq!(c.show.ports, [11434]);
    assert_eq!(c.protect.processes, ["postgres", "tailscaled", "syncthing"]);
    assert_eq!(c.exposure.trusted_interfaces, ["tailscale0"]);
    assert_eq!(c.find_free.avoid, [3306, 5432, 6379, 8080]);
    assert_eq!(c.find_free.lease, Duration::from_secs(120));
    assert_eq!(c.containers.timeout, Duration::from_millis(250));
    assert_eq!(c.stop.grace, Duration::from_secs(5));
    assert_eq!(c.projects.len(), 2);
    assert_eq!(c.project_markers.add, ["WORKSPACE", "dune-project"]);
    let fw = c.rules.framework("internal-gateway").unwrap();
    assert_eq!(fw.matcher.exe, ["gatewayd"]);
    assert_eq!(fw.matcher.argv, [vec!["serve".to_string()]]);
    assert!(c.rules.origins.iter().any(|r| r.id == "my-agent"));
    assert!(c.rules.framework("postgres").is_some(), "built-ins kept");
    assert!(
        c.rules
            .env_marker_names()
            .contains(&"MY_AGENT_SESSION".to_string())
    );
}

#[test]
fn unknown_keys_warn_not_fail() {
    let c = load("[general]\nrefresh = \"5s\"\nwobble = 1\n\n[bogus]\nx = 1\n");
    assert_eq!(c.general.refresh, Duration::from_secs(5));
    let msgs: Vec<&str> = c
        .diagnostics
        .iter()
        .filter(|d| d.code == "config.unknown_key")
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(msgs.len(), 2, "{msgs:?}");
    assert!(msgs.iter().any(|m| m.contains("general.wobble")));
    assert!(msgs.iter().any(|m| m.contains("bogus")));
}

#[test]
fn type_error_falls_back_for_that_section() {
    let c = load("[stale]\nidle_after = 5\n\n[find_free]\navoid = [1234]\n");
    assert_eq!(c.stale.idle_after, Duration::from_secs(30 * 60), "default");
    assert_eq!(c.find_free.avoid, [1234], "other sections kept");
    let d = c
        .diagnostics
        .iter()
        .find(|d| d.code == "config.invalid")
        .unwrap();
    assert!(d.message.contains("stale"), "{}", d.message);
    assert!(d.message.contains("line 2"), "{}", d.message);
}

#[test]
fn bad_filter_and_bad_rule_are_diagnostics() {
    let c = load(
        "[hide]\nfilters = [\"is:nope\"]\n\n[[framework]]\nid = \"x\"\nname = \"X\"\nkind = \"tool\"\nmatch = {}\n",
    );
    assert!(c.diagnostics.iter().any(|d| d.code == "config.filter"));
    assert!(c.diagnostics.iter().any(|d| d.code == "config.rules"));
    assert!(c.rules.framework("x").is_none());
    assert!(c.rules.framework("postgres").is_some());
}

#[test]
fn syntax_error_is_an_error() {
    let dir = TempDir::new().unwrap();
    let p = dir.path().join("config.toml");
    std::fs::write(&p, "[general\n").unwrap();
    assert!(matches!(
        Config::load(Some(&p)),
        Err(ConfigError::Parse { .. })
    ));
}

#[test]
fn explicit_missing_file_is_an_error() {
    assert!(Config::load(Some(Path::new("/nonexistent/devports.toml"))).is_err());
}

#[test]
fn default_path_names_config_toml() {
    if let Some(p) = Config::default_path() {
        assert!(p.ends_with("devports/config.toml"), "{}", p.display());
    }
}

#[test]
fn unparsable_protect_filter_fails_closed() {
    let c = load("[protect]\nfilters = [\"project:infra bogus:x\"]\n");
    assert!(c.protect_invalid);
    assert!(c.diagnostics.iter().any(|d| d.code == "config.filter"));
}

#[test]
fn wrong_type_protect_section_fails_closed() {
    let c = load("[protect]\nprocesses = \"postgres\"\n");
    assert!(c.protect_invalid);
    assert!(c.diagnostics.iter().any(|d| d.code == "config.invalid"));
}

#[test]
fn misspelt_protect_key_fails_closed() {
    let c = load("[protect]\nproceses = [\"postgres\"]\n");
    assert!(c.protect_invalid);
}

#[test]
fn valid_protect_is_not_invalid() {
    assert!(!load(FULL).protect_invalid);
    assert!(!Config::default().protect_invalid);
}

#[test]
fn broken_mcp_section_allows_no_stops() {
    use devports_core::config::McpScope;
    let c = load("[mcp]\nallow_stop = \"everything\"\n");
    assert_eq!(c.mcp.allow_stop, McpScope::None);
    assert!(c.mcp.read_only);
    assert_eq!(Config::default().mcp.allow_stop, McpScope::Mine);
}

#[test]
fn projects_typo_is_not_read_as_a_protect_typo() {
    let c = load("[[projects]]\nname = \"a\"\n");
    assert!(!c.protect_invalid);
    assert!(c.diagnostics.iter().any(|d| d.code == "config.unknown_key"));
    // A real protect typo still fails closed.
    assert!(load("[protec]\nprocesses = [\"x\"]\n").protect_invalid);
}

#[test]
fn misspelt_mcp_key_is_restrictive() {
    use devports_core::config::McpScope;
    let c = load("[mcp]\nallow_stoop = \"none\"\n");
    assert_eq!(c.mcp.allow_stop, McpScope::None);
    assert!(c.mcp.read_only);
    assert!(c.diagnostics.iter().any(|d| d.code == "config.unknown_key"));
}

#[test]
fn invalid_project_regex_skips_rule() {
    let c = load(
        "[[project]]\nname = \"a\"\nmatch = { cmdline = \"/legacy-(/\" }\n\n[[project]]\nname = \"b\"\nmatch = { cmdline = \"/b.*/\" }\n",
    );
    assert_eq!(c.projects.len(), 1);
    assert_eq!(c.projects[0].name.as_deref(), Some("b"));
    let d = c
        .diagnostics
        .iter()
        .find(|d| d.code == "config.invalid")
        .unwrap();
    assert!(d.message.contains("regex"), "{}", d.message);
}
#[test]
fn every_unknown_section_warns_and_misspelt_mcp_or_protect_fail_closed() {
    use devports_core::config::McpScope;
    let c = load("[mpc]\nallow_stop = \"user\"\n\n[colours]\nx = 1\n");
    let unknown: Vec<&str> = c
        .diagnostics
        .iter()
        .filter(|d| d.code == "config.unknown_key")
        .map(|d| d.message.as_str())
        .collect();
    assert!(unknown.iter().any(|m| m.contains("[mpc]")), "{unknown:?}");
    assert!(
        unknown.iter().any(|m| m.contains("[colours]")),
        "{unknown:?}"
    );
    assert_eq!(c.mcp.allow_stop, McpScope::None);
    assert!(c.mcp.read_only && !c.protect_invalid);

    let c = load("[protcet]\nprocesses = [\"postgres\"]\n");
    assert!(c.protect_invalid);
    // A typo inside a known section that only looks like `protect` is not a protection.
    let c = load("[[project]]\nname = \"a\"\nmatch = { port = 1 }\nroott = \"/x\"\n");
    assert!(!c.protect_invalid);
    assert_eq!(c.mcp.allow_stop, McpScope::Mine);
}

#[test]
fn empty_protect_entry_fails_closed() {
    assert!(load("[protect]\nprocesses = [\"\"]\n").protect_invalid);
    assert!(load("[protect]\nfilters = [\" \"]\n").protect_invalid);
}

#[test]
fn empty_project_pattern_or_name_skips_the_rule() {
    for text in [
        "[[project]]\nname = \"a\"\nmatch = { cmdline = \"//\" }\n",
        "[[project]]\nname = \"a\"\nmatch = { exe = \"\" }\n",
        "[[project]]\nname = \" \"\nmatch = { port = 3000 }\n",
    ] {
        let c = load(text);
        assert!(c.projects.is_empty(), "{text}");
        assert!(
            c.diagnostics.iter().any(|d| d.code == "config.invalid"),
            "{text}"
        );
    }
}
