//! Configuration (spec 8). Unknown keys and type errors are diagnostics, not failures: a faulty
//! section falls back to its defaults. Only a file that is not TOML at all is an error.

use std::path::{Path, PathBuf};
use std::time::Duration;

use directories::BaseDirs;
use serde::{Deserialize, Deserializer};

use crate::error::ConfigError;
use crate::filter;
use crate::model::{Category, FrameworkKind, OriginKind};
use crate::raw::{DiagLevel, Diagnostic};
use crate::rules::{FrameworkRule, Match, OriginRule, Rules, RulesFile};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct Config {
    pub general: General,
    /// Owned by the TUI; carried untyped until it reads them.
    pub ui: toml::Table,
    pub theme: toml::Table,
    pub keys: toml::Table,
    pub hide: Visibility,
    pub show: Visibility,
    pub stale: Stale,
    pub stop: Stop,
    pub protect: Protect,
    pub exposure: Exposure,
    pub find_free: FindFree,
    pub containers: Containers,
    pub mcp: Mcp,
    pub log: Log,
    #[serde(rename = "project")]
    pub projects: Vec<ProjectRule>,
    pub project_markers: ProjectMarkers,
    #[serde(rename = "framework")]
    pub frameworks: Vec<UserFramework>,
    #[serde(rename = "origin")]
    pub origins: Vec<UserOrigin>,
    /// Built-in rules plus the user's `[[framework]]` and `[[origin]]` rules.
    #[serde(skip)]
    pub rules: Rules,
    /// Problems found while loading: unknown keys, type errors, bad filters or rules.
    #[serde(skip)]
    pub diagnostics: Vec<Diagnostic>,
    /// Some `[protect]` entry or the whole section could not be read. User protections are
    /// then incomplete, so stop planning must refuse every stop while this is set (fail
    /// closed, like `Rules::builtin_error`).
    #[serde(skip)]
    pub protect_invalid: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            general: General::default(),
            ui: toml::Table::new(),
            theme: toml::Table::new(),
            keys: toml::Table::new(),
            hide: Visibility::default(),
            show: Visibility::default(),
            stale: Stale::default(),
            stop: Stop::default(),
            protect: Protect::default(),
            exposure: Exposure::default(),
            find_free: FindFree::default(),
            containers: Containers::default(),
            mcp: Mcp::default(),
            log: Log::default(),
            projects: Vec::new(),
            project_markers: ProjectMarkers::default(),
            frameworks: Vec::new(),
            origins: Vec::new(),
            rules: Rules::builtin(),
            diagnostics: Vec::new(),
            protect_invalid: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct General {
    #[serde(with = "humantime_serde")]
    pub refresh: Duration,
    pub default_view: String,
    pub show_hidden: bool,
    pub show_udp: String,
    pub redact: bool,
    pub confirm: bool,
}

impl Default for General {
    fn default() -> Self {
        Self {
            refresh: Duration::from_secs(2),
            default_view: "flat".into(),
            show_hidden: false,
            show_udp: "project".into(),
            redact: true,
            confirm: true,
        }
    }
}

/// `[hide]` and `[show]`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Visibility {
    pub ports: Vec<u16>,
    pub processes: Vec<String>,
    pub categories: Vec<Category>,
    pub filters: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct Stale {
    #[serde(with = "humantime_serde")]
    pub idle_after: Duration,
    #[serde(with = "humantime_serde")]
    pub stale_after: Duration,
    pub cpu_floor_percent: f32,
    /// Filter queries; matching rows stop at `Idle`.
    pub never_stale: Vec<String>,
}

impl Default for Stale {
    fn default() -> Self {
        Self {
            idle_after: Duration::from_secs(30 * 60),
            stale_after: Duration::from_secs(8 * 3600),
            cpu_floor_percent: 0.5,
            never_stale: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct Stop {
    #[serde(with = "humantime_serde")]
    pub grace: Duration,
    #[serde(with = "humantime_serde")]
    pub container_grace: Duration,
    pub signal: String,
    pub tree: String,
    #[serde(with = "humantime_serde")]
    pub wait_free: Duration,
    pub many_threshold: u32,
}

impl Default for Stop {
    fn default() -> Self {
        Self {
            grace: Duration::from_secs(5),
            container_grace: Duration::from_secs(10),
            signal: "TERM".into(),
            tree: "auto".into(),
            wait_free: Duration::from_secs(2),
            many_threshold: 10,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Protect {
    pub processes: Vec<String>,
    pub filters: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct Exposure {
    pub trusted_interfaces: Vec<String>,
    pub trusted_networks: Vec<String>,
    pub warn_on: String,
}

impl Default for Exposure {
    fn default() -> Self {
        Self {
            trusted_interfaces: Vec::new(),
            trusted_networks: Vec::new(),
            warn_on: "lan".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct FindFree {
    pub range: String,
    pub avoid: Vec<u16>,
    #[serde(with = "humantime_serde")]
    pub lease: Duration,
}

impl Default for FindFree {
    fn default() -> Self {
        Self {
            range: "3000-9999".into(),
            avoid: Vec::new(),
            lease: Duration::from_secs(120),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct Containers {
    pub enabled: bool,
    #[serde(with = "humantime_serde")]
    pub timeout: Duration,
    pub endpoints: Vec<String>,
}

impl Default for Containers {
    fn default() -> Self {
        Self {
            enabled: true,
            timeout: Duration::from_millis(250),
            endpoints: Vec::new(),
        }
    }
}

/// How far an MCP caller may stop things (spec 7.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpScope {
    None,
    Mine,
    Project,
    User,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct Mcp {
    pub allow_stop: McpScope,
    pub read_only: bool,
    pub max_stops_per_minute: u32,
    #[serde(with = "humantime_serde")]
    pub sample_interval: Duration,
}

impl Default for Mcp {
    fn default() -> Self {
        Self {
            allow_stop: McpScope::Mine,
            read_only: false,
            max_stops_per_minute: 10,
            sample_interval: Duration::from_secs(30),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct Log {
    pub level: String,
}

impl Default for Log {
    fn default() -> Self {
        Self {
            level: "warn".into(),
        }
    }
}

/// `[[project]]` (spec 8.2): name a process's project, or ignore a directory tree.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ProjectRule {
    pub name: Option<String>,
    #[serde(rename = "match")]
    pub matcher: ProjectMatch,
    pub root: Option<PathBuf>,
    pub ignore: bool,
}

/// Every given field must hit. Text fields are case-sensitive substrings, or regexes when
/// wrapped in slashes (`/legacy-.*\.jar/`); a plain `cwd` is a path prefix.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ProjectMatch {
    pub cmdline: Option<Pattern>,
    pub exe: Option<Pattern>,
    pub cwd: Option<Pattern>,
    pub port: Option<u16>,
    pub container: Option<Pattern>,
}

/// A `[[project]]` match value: plain text, or a regex when wrapped in slashes. The regex is
/// compiled once, when the config is read.
#[derive(Debug, Clone)]
pub struct Pattern {
    pub text: String,
    re: Option<regex::Regex>,
    error: Option<String>,
}

impl PartialEq for Pattern {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text
    }
}

impl<'de> Deserialize<'de> for Pattern {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d).map(Pattern::new)
    }
}

impl Pattern {
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let (re, error) = match regex_body(&text).map(regex::Regex::new) {
            Some(Ok(r)) => (Some(r), None),
            Some(Err(e)) => (None, Some(format!("bad regex: {e}"))),
            None => (None, None),
        };
        Self { text, re, error }
    }

    /// Why the pattern cannot be used: a bad regex, or nothing to match (`""`, `//`).
    pub fn problem(&self) -> Option<String> {
        if self.text.trim().is_empty() || regex_body(&self.text).is_some_and(str::is_empty) {
            return Some("empty pattern".into());
        }
        self.error.clone()
    }

    /// Substring, or regex. A broken regex matches nothing.
    pub fn matches(&self, have: &str) -> bool {
        match (&self.re, regex_body(&self.text)) {
            (Some(re), _) => re.is_match(have),
            (None, Some(_)) => false,
            (None, None) => have.contains(&self.text),
        }
    }

    /// Path prefix, or regex on the path text.
    pub fn matches_path(&self, have: &Path) -> bool {
        if regex_body(&self.text).is_some() {
            return self.matches(&have.to_string_lossy());
        }
        have.starts_with(&self.text)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ProjectMarkers {
    pub add: Vec<String>,
}

/// Top-level sections of the config file (spec 8.2).
const SECTIONS: &[&str] = &[
    "general",
    "ui",
    "theme",
    "keys",
    "hide",
    "show",
    "stale",
    "stop",
    "protect",
    "exposure",
    "find_free",
    "containers",
    "mcp",
    "log",
    "project",
    "project_markers",
    "framework",
    "origin",
];

/// Edits (insert, delete, substitute, swap neighbours) between two short ASCII names.
fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<u8>, Vec<u8>) = (a.bytes().collect(), b.bytes().collect());
    let mut d: Vec<Vec<usize>> = (0..=a.len())
        .map(|i| (0..=b.len()).map(|j| if i == 0 { j } else { i }).collect())
        .collect();
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

/// The pattern inside `/.../`, if the value is slash-wrapped.
pub fn regex_body(s: &str) -> Option<&str> {
    s.strip_prefix('/')?.strip_suffix('/')
}

/// A string or a list of strings.
fn one_or_many<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum M {
        One(String),
        Many(Vec<String>),
    }
    Ok(match M::deserialize(d)? {
        M::One(s) => vec![s],
        M::Many(v) => v,
    })
}

/// `[[framework]]` as spec 8.2 writes it: `match = { exe = "gatewayd", argv = ["serve"] }`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct UserFramework {
    pub id: String,
    pub name: String,
    pub kind: FrameworkKind,
    #[serde(default)]
    pub category: Option<Category>,
    #[serde(rename = "match", default)]
    pub matcher: UserFrameworkMatch,
    /// URL template with `{port}`.
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct UserFrameworkMatch {
    #[serde(deserialize_with = "one_or_many")]
    pub exe: Vec<String>,
    /// One token sequence that must appear in argv.
    #[serde(deserialize_with = "one_or_many")]
    pub argv: Vec<String>,
    #[serde(deserialize_with = "one_or_many")]
    pub title_prefix: Vec<String>,
    #[serde(deserialize_with = "one_or_many")]
    pub path_contains: Vec<String>,
    #[serde(deserialize_with = "one_or_many")]
    pub image: Vec<String>,
    #[serde(deserialize_with = "one_or_many")]
    pub deps: Vec<String>,
}

/// `[[origin]]`: `match = { env = [...], ancestor = [...] }`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct UserOrigin {
    pub id: String,
    pub name: String,
    pub kind: OriginKind,
    #[serde(rename = "match", default)]
    pub matcher: UserOriginMatch,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct UserOriginMatch {
    #[serde(deserialize_with = "one_or_many")]
    pub env: Vec<String>,
    #[serde(deserialize_with = "one_or_many")]
    pub weak_env: Vec<String>,
    /// Executable names of the process or an ancestor.
    #[serde(deserialize_with = "one_or_many")]
    pub ancestor: Vec<String>,
    #[serde(deserialize_with = "one_or_many")]
    pub label: Vec<String>,
}

impl UserFramework {
    fn to_rule(&self) -> FrameworkRule {
        let m = &self.matcher;
        FrameworkRule {
            id: self.id.clone(),
            name: self.name.clone(),
            kind: self.kind,
            category: self.category,
            matcher: Match {
                exe: m.exe.clone(),
                title_prefix: m.title_prefix.clone(),
                argv: if m.argv.is_empty() {
                    Vec::new()
                } else {
                    vec![m.argv.clone()]
                },
                path_contains: m.path_contains.clone(),
                image: m.image.clone(),
                deps: m.deps.clone(),
            },
            require_dep: Vec::new(),
            version_from: "none".into(),
            https_flags: Vec::new(),
            url: self.url.as_ref().map(|_| true),
            url_template: self.url.clone(),
            // Both given: the executable must run with that argv.
            exe_with_argv: !m.exe.is_empty() && !m.argv.is_empty(),
            exe_needs_file: Vec::new(),
            confidence: None,
        }
    }
}

impl UserOrigin {
    fn to_rule(&self) -> OriginRule {
        let m = &self.matcher;
        OriginRule {
            id: self.id.clone(),
            name: self.name.clone(),
            kind: self.kind,
            boundary: false,
            shell: false,
            generic: false,
            parent_only: false,
            confirmed: true,
            tool: false,
            exe: m.ancestor.clone(),
            argv0: Vec::new(),
            argv_contains: Vec::new(),
            env: m.env.clone(),
            weak_env: m.weak_env.clone(),
            env_all: Vec::new(),
            label: m.label.clone(),
        }
    }
}

fn warn(code: &str, message: String) -> Diagnostic {
    Diagnostic {
        code: code.into(),
        level: DiagLevel::Warn,
        message,
        hint: Some("Run `devports config` to see the file in use.".into()),
    }
}

/// Deserialises and reports every ignored (unknown) key.
fn typed(v: toml::Value, unknown: &mut Vec<String>) -> Result<Config, toml::de::Error> {
    serde_ignored::deserialize(v, |p| unknown.push(p.to_string()))
}

impl Config {
    /// `path`, else the default location. An explicit path must be readable; a missing
    /// default file means built-in defaults.
    pub fn load(path: Option<&Path>) -> Result<Self, ConfigError> {
        let path = match path {
            Some(p) => p.to_path_buf(),
            None => match Self::default_path() {
                Some(p) if p.exists() => p,
                _ => return Ok(Self::default()),
            },
        };
        let text = std::fs::read_to_string(&path).map_err(|e| ConfigError::Read {
            path: path.display().to_string(),
            msg: e.to_string(),
        })?;
        Self::from_toml(&text, &path.display().to_string())
    }

    pub fn from_toml(text: &str, what: &str) -> Result<Self, ConfigError> {
        let mut table: toml::Table = toml::from_str(text).map_err(|e| ConfigError::Parse {
            what: what.into(),
            msg: e.to_string(),
        })?;
        let mut diags = Vec::new();
        let mut unknown = Vec::new();
        let mut bad_sections: Vec<String> = Vec::new();
        let mut cfg = match typed(toml::Value::Table(table.clone()), &mut unknown) {
            Ok(c) => c,
            Err(_) => {
                // Parse the text again for an error with a line and column.
                let first = toml::from_str::<Config>(text).err().map(|e| e.to_string());
                let bad: Vec<String> = table
                    .iter()
                    .filter(|(k, v)| {
                        let one = toml::Table::from_iter([((*k).clone(), (*v).clone())]);
                        typed(toml::Value::Table(one), &mut Vec::new()).is_err()
                    })
                    .map(|(k, _)| k.clone())
                    .collect();
                for (i, k) in bad.iter().enumerate() {
                    let detail = match (&first, i) {
                        (Some(f), 0) => f.clone(),
                        _ => "wrong type".into(),
                    };
                    diags.push(warn(
                        "config.invalid",
                        format!("{what}: section [{k}] uses defaults: {detail}"),
                    ));
                    table.remove(k);
                }
                bad_sections = bad;
                unknown.clear();
                typed(toml::Value::Table(table), &mut unknown).map_err(|e| ConfigError::Parse {
                    what: what.into(),
                    msg: e.to_string(),
                })?
            }
        };
        for k in &unknown {
            let message = if k.contains('.') {
                format!("{what}: unknown key {k} is ignored")
            } else {
                format!("{what}: unknown section or key [{k}] is ignored")
            };
            diags.push(warn("config.unknown_key", message));
        }

        // Fail closed: broken protections block stops; a broken MCP section allows none.
        // A misspelt key under [protect], or a misspelt [protect] itself, is a protection the
        // user thinks they have.
        let misspelt = |section: &str, max: usize| {
            unknown.iter().any(|k| {
                let top = k.split('.').next().unwrap_or(k);
                // A near miss counts only when `section` is its nearest known name: `projects`
                // is a typo of `project`, not of `protect`. A tie stays fail closed.
                let d = edit_distance(top, section);
                top == section
                    || (!SECTIONS.contains(&top)
                        && d <= max
                        && SECTIONS
                            .iter()
                            .all(|s| *s == section || edit_distance(top, s) >= d))
            })
        };
        let mut protect_bad = bad_sections.iter().any(|k| k == "protect") || misspelt("protect", 2);
        // Same for [mcp]: a typo must not leave the agent with the default scope.
        if bad_sections.iter().any(|k| k == "mcp") || misspelt("mcp", 1) {
            cfg.mcp.allow_stop = McpScope::None;
            cfg.mcp.read_only = true;
        }
        if cfg.protect.processes.iter().any(|p| p.trim().is_empty())
            || cfg.protect.filters.iter().any(|q| q.trim().is_empty())
        {
            protect_bad = true;
            diags.push(warn(
                "config.invalid",
                format!("{what}: [protect] has an empty entry"),
            ));
        }
        for (list, protect) in [
            (&mut cfg.hide.filters, false),
            (&mut cfg.show.filters, false),
            (&mut cfg.stale.never_stale, false),
            (&mut cfg.protect.filters, true),
        ] {
            list.retain(|q| match filter::parse(q) {
                Ok(_) => true,
                Err(e) => {
                    protect_bad |= protect;
                    diags.push(warn(
                        "config.filter",
                        format!("{what}: filter {q:?} is ignored: {e}"),
                    ));
                    false
                }
            });
        }

        cfg.protect_invalid = protect_bad;

        cfg.projects.retain(|r| {
            let m = &r.matcher;
            let mut bad: Vec<String> = [&m.cmdline, &m.exe, &m.cwd, &m.container]
                .into_iter()
                .flatten()
                .filter_map(Pattern::problem)
                .collect();
            if r.name.as_deref().is_some_and(|n| n.trim().is_empty()) {
                bad.push("empty name".into());
            }
            for e in &bad {
                diags.push(warn(
                    "config.invalid",
                    format!("{what}: a [[project]] rule is skipped: {e}"),
                ));
            }
            bad.is_empty()
        });

        let mut rules = Rules::builtin();
        let user = RulesFile {
            frameworks: cfg.frameworks.iter().map(UserFramework::to_rule).collect(),
            origins: cfg.origins.iter().map(UserOrigin::to_rule).collect(),
        };
        if let Err(e) = rules.merge_user(user) {
            diags.push(warn(
                "config.rules",
                format!("{what}: custom rules are ignored: {e}"),
            ));
        }
        cfg.rules = rules;
        cfg.diagnostics = diags;
        Ok(cfg)
    }

    /// `DEVPORTS_CONFIG`, else the platform location (spec 8.1). XDG first on every Unix.
    pub fn default_path() -> Option<PathBuf> {
        if let Some(p) = std::env::var_os("DEVPORTS_CONFIG").filter(|p| !p.is_empty()) {
            return Some(PathBuf::from(p));
        }
        let base = BaseDirs::new()?;
        let file = |dir: &Path| dir.join("devports").join("config.toml");
        if cfg!(target_os = "macos") {
            if let Some(x) = std::env::var_os("XDG_CONFIG_HOME").filter(|p| !p.is_empty()) {
                return Some(file(Path::new(&x)));
            }
            let xdg = file(&base.home_dir().join(".config"));
            if xdg.exists() {
                return Some(xdg);
            }
        }
        Some(file(base.config_dir()))
    }

    /// Ledger, leases and logs (spec 8.1).
    pub fn default_state_dir() -> Option<PathBuf> {
        let base = BaseDirs::new()?;
        Some(if cfg!(windows) {
            base.data_local_dir().join("devports")
        } else if cfg!(target_os = "macos") {
            base.data_dir().join("devports").join("state")
        } else {
            base.state_dir()
                .map_or_else(|| base.home_dir().join(".local/state"), Path::to_path_buf)
                .join("devports")
        })
    }
}
