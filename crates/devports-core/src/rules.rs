//! Rule tables (spec 3.8, 3.9, 9.6). Built-in rules are TOML embedded at build time;
//! user rules arrive as a [`RulesFile`] and replace built-in rules with the same id.

use serde::Deserialize;

use crate::error::ConfigError;
use crate::model::{Category, Confidence, FrameworkKind, OriginKind};

/// The embedded rule file, for `devports config rules`.
pub const BUILTIN_FRAMEWORKS: &str = include_str!("../../../rules/frameworks.toml");
/// The embedded rule file, for `devports config rules`.
pub const BUILTIN_ORIGINS: &str = include_str!("../../../rules/origins.toml");
/// The embedded rule file, for `devports config rules`.
pub const BUILTIN_PROTECTED: &str = include_str!("../../../rules/protected.toml");

/// Matches a tool process (IDE, agent, browser, language server) by name or marker variable.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolMatcher {
    /// Lowercase process names or executable base names (equal, or followed by a space).
    pub names: Vec<String>,
    pub env_markers: Vec<String>,
}

/// What a framework rule looks at. Any field that hits counts, except that with
/// `exe_with_argv` the executable and the argv tokens must both hit.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Match {
    #[serde(default)]
    pub exe: Vec<String>,
    #[serde(default)]
    pub title_prefix: Vec<String>,
    /// Each entry is a token sequence that must appear in order in argv.
    #[serde(default)]
    pub argv: Vec<Vec<String>>,
    #[serde(default)]
    pub path_contains: Vec<String>,
    #[serde(default)]
    pub image: Vec<String>,
    /// A manifest dependency; alone it gives a Low confidence match.
    #[serde(default)]
    pub deps: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameworkRule {
    pub id: String,
    pub name: String,
    pub kind: FrameworkKind,
    /// Overrides the category (tunnels).
    #[serde(default)]
    pub category: Option<Category>,
    #[serde(rename = "match", default)]
    pub matcher: Match,
    /// At least one of these must be a dependency of the project, or the rule does not apply.
    #[serde(default)]
    pub require_dep: Vec<String>,
    /// Alternatives joined by `|`, first hit wins: `title`, `image_tag`, `none`, `dep:<name>`
    /// or `lock:<file>[:<package>]`.
    #[serde(default = "none_str")]
    pub version_from: String,
    #[serde(default)]
    pub https_flags: Vec<String>,
    /// `Some(false)`: never guess a URL. `Some(true)`: guess one even for a kind that has none.
    #[serde(default)]
    pub url: Option<bool>,
    /// URL with `{port}`, from user rules (spec 8.2).
    #[serde(default)]
    pub url_template: Option<String>,
    #[serde(default)]
    pub exe_with_argv: bool,
    /// Executable-name and title hits count only when one of these files exists in the project
    /// (`puma` is Rails only beside `config/application.rb`).
    #[serde(default)]
    pub exe_needs_file: Vec<String>,
    /// Ceiling when only the executable name or a dependency hit. Default High.
    #[serde(default)]
    pub confidence: Option<Confidence>,
}

fn none_str() -> String {
    "none".into()
}
fn yes() -> bool {
    true
}

/// A condition on one marker variable's value. Case-insensitive. A variable that was not
/// collected fails every condition.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvCond {
    pub name: String,
    #[serde(default)]
    pub equals: Option<String>,
    #[serde(default)]
    pub contains: Option<String>,
    #[serde(default)]
    pub not_contains: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OriginRule {
    pub id: String,
    pub name: String,
    pub kind: OriginKind,
    /// Stop planning and the tool walk never cross this process (spec 9.6).
    #[serde(default)]
    pub boundary: bool,
    /// Interactive shells only: a `-c` shell that is not a session leader does not match.
    #[serde(default)]
    pub shell: bool,
    /// The name is common; a name-only match is Low confidence.
    #[serde(default)]
    pub generic: bool,
    /// Matches only the immediate parent (init and service managers adopt everything).
    #[serde(default)]
    pub parent_only: bool,
    /// Marker names are from memory and not yet captured from the real tool (spec 13.4).
    #[serde(default = "yes")]
    pub confirmed: bool,
    /// Processes of this tool, and its agent markers, hide ports as tool-internal.
    #[serde(default)]
    pub tool: bool,
    #[serde(default)]
    pub exe: Vec<String>,
    #[serde(default)]
    pub argv0: Vec<String>,
    #[serde(default)]
    pub argv_contains: Vec<String>,
    #[serde(default)]
    pub env: Vec<String>,
    #[serde(default)]
    pub weak_env: Vec<String>,
    /// All conditions must hold: a strong marker that depends on values.
    #[serde(default)]
    pub env_all: Vec<EnvCond>,
    /// Container label key prefixes.
    #[serde(default)]
    pub label: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct RulesFile {
    #[serde(default, rename = "framework")]
    pub frameworks: Vec<FrameworkRule>,
    #[serde(default, rename = "origin")]
    pub origins: Vec<OriginRule>,
}

#[derive(Deserialize)]
struct Table<T, X = ()> {
    rule: Vec<T>,
    #[serde(default = "Vec::new")]
    tool: Vec<X>,
}

#[derive(Deserialize)]
struct ToolEntry {
    names: Vec<String>,
}

#[derive(Deserialize)]
struct ProtectedFile {
    name: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rules {
    pub frameworks: Vec<FrameworkRule>,
    pub origins: Vec<OriginRule>,
    pub tool_internal: Vec<ToolMatcher>,
    /// Lowercase names of critical system processes (spec 9.6).
    pub protected: Vec<String>,
    /// Set when the embedded rules failed to load. Stop planning must refuse while it is set.
    pub builtin_error: Option<String>,
}

/// What stays protected when the embedded list cannot be read: every name in
/// `rules/protected.toml` plus a few more (a test keeps it a superset).
const FALLBACK_PROTECTED: &[&str] = &[
    "init",
    "systemd",
    "systemd-logind",
    "launchd",
    "sshd",
    "sshd-session",
    "dockerd",
    "containerd",
    "com.docker.backend",
    "xorg",
    "xwayland",
    "wayland",
    "gnome-shell",
    "kwin_wayland",
    "kwin_x11",
    "mutter",
    "sway",
    "hyprland",
    "weston",
    "gdm",
    "sddm",
    "lightdm",
    "loginwindow",
    "windowserver",
    "explorer",
    "csrss",
    "lsass",
    "services",
    "svchost",
    "wininit",
    "winlogon",
];

fn parse<T: for<'de> Deserialize<'de>>(what: &str, text: &str) -> Result<T, ConfigError> {
    toml::from_str(text).map_err(|e| ConfigError::Parse {
        what: what.into(),
        msg: e.to_string(),
    })
}

fn bad(id: &str, msg: &str) -> ConfigError {
    ConfigError::Invalid {
        id: id.into(),
        msg: msg.into(),
    }
}

fn no_empty(id: &str, field: &str, v: &[String]) -> Result<(), ConfigError> {
    if v.iter().any(|s| s.trim().is_empty()) {
        return Err(bad(id, &format!("empty entry in {field}")));
    }
    Ok(())
}

fn check_id(id: &str, name: &str) -> Result<(), ConfigError> {
    if id.trim().is_empty() {
        return Err(bad("(no id)", "empty id"));
    }
    if name.trim().is_empty() {
        return Err(bad(id, "empty name"));
    }
    Ok(())
}

fn validate_framework(r: &FrameworkRule) -> Result<(), ConfigError> {
    check_id(&r.id, &r.name)?;
    let m = &r.matcher;
    for (f, v) in [
        ("exe", &m.exe),
        ("title_prefix", &m.title_prefix),
        ("path_contains", &m.path_contains),
        ("image", &m.image),
        ("deps", &m.deps),
        ("require_dep", &r.require_dep),
        ("exe_needs_file", &r.exe_needs_file),
        ("https_flags", &r.https_flags),
    ] {
        no_empty(&r.id, f, v)?;
    }
    for seq in &m.argv {
        if seq.is_empty() {
            return Err(bad(&r.id, "empty argv sequence"));
        }
        no_empty(&r.id, "argv", seq)?;
    }
    if m.exe.is_empty()
        && m.title_prefix.is_empty()
        && m.argv.is_empty()
        && m.path_contains.is_empty()
        && m.image.is_empty()
        && m.deps.is_empty()
    {
        return Err(bad(&r.id, "match has no patterns"));
    }
    let ok = r.version_from.split('|').all(|v| match v.split_once(':') {
        None => matches!(v, "title" | "image_tag" | "none"),
        Some(("dep", n)) => !n.is_empty(),
        Some(("lock", f)) => !f.is_empty() && !f.ends_with(':'),
        Some(_) => false,
    });
    if !ok {
        return Err(bad(&r.id, "unknown version_from"));
    }
    Ok(())
}

fn validate_origin(r: &OriginRule) -> Result<(), ConfigError> {
    check_id(&r.id, &r.name)?;
    for (f, v) in [
        ("exe", &r.exe),
        ("argv0", &r.argv0),
        ("argv_contains", &r.argv_contains),
        ("env", &r.env),
        ("weak_env", &r.weak_env),
        ("label", &r.label),
    ] {
        no_empty(&r.id, f, v)?;
    }
    for c in &r.env_all {
        if c.name.trim().is_empty()
            || (c.equals.is_none() && c.contains.is_none() && c.not_contains.is_none())
            || [&c.equals, &c.contains, &c.not_contains]
                .into_iter()
                .flatten()
                .any(|v| v.is_empty())
        {
            return Err(bad(&r.id, "bad env_all condition"));
        }
    }
    if r.exe.is_empty()
        && r.argv0.is_empty()
        && r.argv_contains.is_empty()
        && r.env_all.is_empty()
        && r.env.is_empty()
        && r.weak_env.is_empty()
        && r.label.is_empty()
    {
        return Err(bad(&r.id, "rule has no patterns"));
    }
    Ok(())
}

/// Replace the rule with the same id in place, else put the new rule first so it wins ties.
fn put<T>(list: &mut Vec<T>, rule: T, id: impl Fn(&T) -> &str) {
    match list.iter().position(|r| id(r) == id(&rule)) {
        Some(i) => list[i] = rule,
        None => list.insert(0, rule),
    }
}

fn tool_matcher(r: &OriginRule) -> Option<ToolMatcher> {
    r.tool.then(|| ToolMatcher {
        names: r.exe.iter().chain(&r.argv0).cloned().collect(),
        // Only agents: their variables are specific. IDE variables leak into every terminal.
        env_markers: if r.kind == OriginKind::Agent {
            r.env.clone()
        } else {
            Vec::new()
        },
    })
}

impl Rules {
    /// The embedded rules, or an error naming the broken rule.
    pub fn try_builtin() -> Result<Self, ConfigError> {
        Self::from_sources(BUILTIN_FRAMEWORKS, BUILTIN_ORIGINS, BUILTIN_PROTECTED)
    }

    /// Parse and validate rule tables from TOML text.
    pub fn from_sources(
        frameworks: &str,
        origins: &str,
        protected: &str,
    ) -> Result<Self, ConfigError> {
        let f: Table<FrameworkRule> = parse("rules/frameworks.toml", frameworks)?;
        let o: Table<OriginRule, ToolEntry> = parse("rules/origins.toml", origins)?;
        let p: ProtectedFile = parse("rules/protected.toml", protected)?;
        f.rule.iter().try_for_each(validate_framework)?;
        o.rule.iter().try_for_each(validate_origin)?;
        no_empty("protected", "name", &p.name)?;
        let mut tool_internal: Vec<ToolMatcher> = o.rule.iter().filter_map(tool_matcher).collect();
        tool_internal.extend(o.tool.into_iter().map(|t| ToolMatcher {
            names: t.names,
            env_markers: Vec::new(),
        }));
        Ok(Self {
            frameworks: f.rule,
            origins: o.rule,
            tool_internal,
            protected: p.name.iter().map(|n| norm(n)).collect(),
            builtin_error: None,
        })
    }

    /// Embedded rules. A build with broken embedded rules fails `builtin_rules_are_valid`.
    /// At runtime a failure fails closed: no detection rules, a hard-coded protected list and
    /// `builtin_error` set, which stop planning must treat as a refusal.
    pub fn builtin() -> Self {
        Self::try_builtin().unwrap_or_else(|e| Self::fail_closed(&e.to_string()))
    }

    pub fn fail_closed(error: &str) -> Self {
        Self {
            protected: FALLBACK_PROTECTED.iter().map(|s| s.to_string()).collect(),
            builtin_error: Some(error.to_string()),
            ..Self::default()
        }
    }

    pub fn builtin_error(&self) -> Option<&str> {
        self.builtin_error.as_deref()
    }

    /// Adds user rules after validating all of them. Nothing changes when one is invalid.
    pub fn merge_user(&mut self, user: RulesFile) -> Result<(), ConfigError> {
        user.frameworks.iter().try_for_each(validate_framework)?;
        user.origins.iter().try_for_each(validate_origin)?;
        for r in user.frameworks {
            put(&mut self.frameworks, r, |r| &r.id);
        }
        for r in user.origins {
            // The replaced rule's tool matcher goes with it; the new one is added once.
            let old = self
                .origins
                .iter()
                .find(|o| o.id == r.id)
                .and_then(tool_matcher);
            if let Some(i) = old.and_then(|m| self.tool_internal.iter().position(|t| *t == m)) {
                self.tool_internal.remove(i);
            }
            if let Some(m) = tool_matcher(&r)
                && !self.tool_internal.contains(&m)
            {
                self.tool_internal.push(m);
            }
            put(&mut self.origins, r, |r| &r.id);
        }
        Ok(())
    }

    /// Every environment variable name the probe should report as a marker.
    pub fn env_marker_names(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .origins
            .iter()
            .flat_map(|r| {
                r.env
                    .iter()
                    .chain(&r.weak_env)
                    .chain(r.env_all.iter().map(|c| &c.name))
            })
            .cloned()
            .collect();
        v.sort();
        v.dedup();
        v
    }

    pub fn framework(&self, id: &str) -> Option<&FrameworkRule> {
        self.frameworks.iter().find(|r| r.id == id)
    }

    pub fn is_protected(&self, name: &str) -> bool {
        let n = norm(name);
        self.protected.contains(&n)
    }
}

/// Lowercase, drop a trailing `.exe` and a leading `-` (login shells).
pub(crate) fn norm(s: &str) -> String {
    let l = s.trim_start_matches('-').to_ascii_lowercase();
    l.strip_suffix(".exe").map(str::to_string).unwrap_or(l)
}

/// Equal, or the rule name followed by a space (`code helper (renderer)` matches `code helper`).
pub(crate) fn name_matches(have: &str, rule: &str) -> bool {
    let rule = norm(rule);
    have == rule
        || have
            .strip_prefix(rule.as_str())
            .is_some_and(|rest| rest.starts_with(' '))
}
