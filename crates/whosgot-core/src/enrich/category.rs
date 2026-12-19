//! Category and default visibility (spec 3.12).

use crate::enrich::origin;
use crate::model::{Category, FrameworkKind, Listener, Process, Protocol};
use crate::rules::{Rules, ToolMatcher, name_matches, norm};

/// What `classify` needs to know about the holder's surroundings.
pub struct ChainRules<'a> {
    pub matchers: &'a [ToolMatcher],
    /// Needed to stop the tool walk at an interactive shell or other boundary.
    pub rules: &'a Rules,
    /// Category the matched framework rule forces (tunnels).
    pub fw_category: Option<Category>,
    /// Parent chain of the holder, nearest first.
    pub ancestors: Vec<&'a Process>,
    /// First port of the host's ephemeral range.
    pub ephemeral_from: u16,
}

/// Ephemeral range start: 32768 on Linux, 49152 elsewhere.
pub fn ephemeral_start(os: &str) -> u16 {
    if os == "linux" { 32768 } else { 49152 }
}

const SYSTEM_PORTS: &[u16] = &[22, 53, 68, 123, 631, 5353];

/// Whole-word, case-insensitive match on the process name or the executable's base name.
fn named(m: &ToolMatcher, p: &Process) -> bool {
    let name = norm(p.name.rsplit(['/', '\\']).next().unwrap_or(&p.name));
    let exe = p
        .exe
        .as_ref()
        .and_then(|e| e.file_name())
        .map(|n| norm(&n.to_string_lossy()));
    m.names
        .iter()
        .any(|n| name_matches(&name, n) || exe.as_deref().is_some_and(|e| name_matches(e, n)))
}

fn marked(m: &ToolMatcher, p: &Process) -> bool {
    m.env_markers.iter().any(|e| p.env_markers.contains(e))
}

/// The process is the tool, not something it started: children inherit an agent's
/// environment markers, so a marker counts only on a process that matches an origin rule too.
fn is_tool(p: &Process, chain: &ChainRules<'_>) -> bool {
    chain
        .matchers
        .iter()
        .any(|m| named(m, p) || (marked(m, p) && origin::is_boundary(p, chain.rules)))
}

fn system_account(l: &Listener, p: Option<&Process>) -> bool {
    let uid = p.and_then(|p| p.uid.as_ref()).or(l.owner_uid.as_ref());
    uid.is_some_and(|u| u.0 == "0" || matches!(u.0.as_str(), "S-1-5-18" | "S-1-5-19" | "S-1-5-20"))
        || p.and_then(|p| p.user.as_deref())
            .is_some_and(|u| u == "root" || u.eq_ignore_ascii_case("system"))
}

/// The holder or an ancestor is a tool, reaching it without leaving through a boundary.
/// `self_only`: only the holder itself counts.
fn under_tool(p: Option<&Process>, chain: &ChainRules<'_>, self_only: bool) -> bool {
    let ancestors = chain
        .ancestors
        .iter()
        .copied()
        .take(if self_only { 0 } else { usize::MAX });
    for q in p.into_iter().chain(ancestors) {
        if chain.matchers.iter().any(|m| named(m, q) || marked(m, q)) {
            return true;
        }
        if origin::is_boundary(q, chain.rules) {
            return false;
        }
    }
    false
}

/// The category, hidden by default, and left out of bulk stops.
pub fn classify(
    l: &Listener,
    p: Option<&Process>,
    chain: &ChainRules<'_>,
) -> (Category, bool, bool) {
    let fw_kind = l.framework.as_ref().map(|f| f.kind);
    // Spec 3.12: tool helpers are typically on ephemeral ports. On a fixed port without a
    // project, and on an ephemeral port with one, only the tool's own process counts.
    let ephemeral = l.port >= chain.ephemeral_from;
    let tool = match l.project {
        Some(_) => ephemeral && p.is_some_and(|p| is_tool(p, chain)),
        None => under_tool(p, chain, !ephemeral),
    };
    let cat = if l.container.is_some() {
        Category::Container
    } else if chain.fw_category == Some(Category::Tunnel) {
        Category::Tunnel
    } else if fw_kind.is_none() && tool {
        Category::ToolInternal
    } else if matches!(
        fw_kind,
        Some(FrameworkKind::Database | FrameworkKind::Cache)
    ) {
        Category::Database
    } else if l.project.is_some() || fw_kind.is_some() {
        Category::DevServer
    } else if SYSTEM_PORTS.contains(&l.port) || l.service.is_some() || system_account(l, p) {
        Category::System
    } else {
        Category::Unknown
    };
    let hidden = matches!(cat, Category::ToolInternal | Category::System)
        || (cat == Category::Unknown && l.protocol == Protocol::Udp);
    // Shown because it has a project, yet it may be the tool's helper and not a dev server.
    let skip_in_bulk =
        cat == Category::DevServer && fw_kind.is_none() && ephemeral && under_tool(p, chain, false);
    (cat, hidden, skip_in_bulk)
}
