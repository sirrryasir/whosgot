//! Project detection from a working directory (spec 3.7). Reads project files directly;
//! no `git` subprocess.

use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::config::{Pattern, ProjectRule};
use crate::model::{Container, Listener, Process, Project, ProjectId, ProjectSource, Vcs, VcsKind};

const MAX_LEVELS: usize = 40;
const MAX_MANIFEST: u64 = 1024 * 1024;

/// Markers in priority order (spec 3.7). `*.csproj` and `*.sln` are matched by extension.
const MARKERS: &[&str] = &[
    "package.json",
    "Cargo.toml",
    "pyproject.toml",
    "go.mod",
    "composer.json",
    "Gemfile",
    "mix.exs",
    "deno.json",
    "deno.jsonc",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "*.csproj",
    "*.sln",
    "pubspec.yaml",
    "manage.py",
    "requirements.txt",
    "Makefile",
    "justfile",
    "docker-compose.yml",
    "compose.yaml",
    "flake.nix",
    ".devports.toml",
    ".git",
];

type Watch = Vec<(PathBuf, Option<SystemTime>)>;

#[derive(Debug)]
struct Entry {
    /// Files whose mtime must be unchanged for the entry to stay valid.
    watch: Watch,
    project: Project,
    /// Refresh number of the last use.
    used: u64,
}

/// Marker names found in a directory, its mtime then, and the refresh of the last use.
type DirMemo = HashMap<PathBuf, (SystemTime, Vec<String>, u64)>;

/// Entries unused for this many refreshes are dropped, so the cache does not grow with every
/// directory a short-lived process ever ran in.
const KEEP_REFRESHES: u64 = 30;

/// Results by start directory, valid while the marker and HEAD files keep their mtimes.
/// Misses (no project) are not cached.
#[derive(Debug, Default)]
pub struct ProjectCache {
    map: HashMap<(PathBuf, ProjectSource), Entry>,
    /// Marker names found in a directory, valid while its mtime is unchanged. A walk up from
    /// `/usr/bin/node` would otherwise list `/usr/bin` for every listener on every refresh.
    dirs: DirMemo,
    /// `[project_markers] add` from the config, after the built-in markers.
    extra_markers: Vec<String>,
    refresh: u64,
}

impl ProjectCache {
    /// Changing the markers empties the cache.
    pub fn set_extra_markers(&mut self, markers: &[String]) {
        if self.extra_markers != markers {
            self.extra_markers = markers.to_vec();
            self.map.clear();
            self.dirs.clear();
        }
    }

    /// Starts a refresh: drops entries no refresh used for a while.
    pub fn next_refresh(&mut self) {
        self.refresh += 1;
        let keep = |used: u64| used + KEEP_REFRESHES >= self.refresh;
        self.map.retain(|_, e| keep(e.used));
        self.dirs.retain(|_, (_, _, used)| keep(*used));
    }

    /// Cached projects and directories.
    pub fn len(&self) -> usize {
        self.map.len() + self.dirs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The home directory test, case-insensitive on Windows (`C:\Users\Dev` is `c:\users\dev`).
fn same_dir(a: &Path, b: Option<&Path>) -> bool {
    b.is_some_and(|b| same_dir_as(a, b, cfg!(windows)))
}

fn same_dir_as(a: &Path, b: &Path, fold_case: bool) -> bool {
    if !fold_case {
        return a == b;
    }
    let norm = |p: &Path| {
        p.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    norm(a) == norm(b)
}

fn mtime(p: &Path) -> Option<SystemTime> {
    fs::metadata(p).and_then(|m| m.modified()).ok()
}

pub fn detect(cwd: &Path, home: Option<&Path>, cache: &mut ProjectCache) -> Option<Project> {
    detect_from(cwd, home, cache, ProjectSource::Cwd)
}

/// Cwd first; then, when it is missing, `/` or the home directory, a script path in the
/// command line, then the executable path.
pub fn for_process(p: &Process, home: Option<&Path>, cache: &mut ProjectCache) -> Option<Project> {
    let cwd_usable = p
        .cwd
        .as_deref()
        .filter(|c| !p.cwd_deleted && c.parent().is_some() && !same_dir(c, home));
    if let Some(c) = cwd_usable {
        return detect(c, home, cache);
    }
    let args = p.cmdline.iter().flatten().skip(1);
    for a in args {
        let path = Path::new(a);
        if path.is_absolute()
            && path.exists()
            && let Some(found) = detect_from(path, home, cache, ProjectSource::ScriptPath)
        {
            return Some(found);
        }
    }
    p.exe
        .as_deref()
        .and_then(|e| detect_from(e, home, cache, ProjectSource::ExePath))
}

fn detect_from(
    start: &Path,
    home: Option<&Path>,
    cache: &mut ProjectCache,
    source: ProjectSource,
) -> Option<Project> {
    let key = (start.to_path_buf(), source);
    let now = cache.refresh;
    if let Some(e) = cache.map.get_mut(&key)
        && e.watch.iter().all(|(p, t)| mtime(p) == *t)
    {
        e.used = now;
        return Some(e.project.clone());
    }
    let (project, watch) = scan(
        start,
        home,
        source,
        &cache.extra_markers,
        &mut cache.dirs,
        now,
    )?;
    cache.map.insert(
        key,
        Entry {
            watch,
            project: project.clone(),
            used: now,
        },
    );
    Some(project)
}

/// Existing markers in `dir`, in priority order.
fn dir_markers(dir: &Path, extra: &[String], memo: &mut DirMemo, now: u64) -> Vec<String> {
    let stamp = mtime(dir);
    if let (Some(t), Some((seen, found, used))) = (stamp, memo.get_mut(dir))
        && *seen == t
    {
        *used = now;
        return found.clone();
    }
    let names: Vec<String> = fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default();
    let mut out = Vec::new();
    for m in MARKERS
        .iter()
        .copied()
        .chain(extra.iter().map(String::as_str))
    {
        match m.strip_prefix("*.") {
            Some(ext) => out.extend(
                names
                    .iter()
                    .filter(|n| n.ends_with(&format!(".{ext}")))
                    .cloned(),
            ),
            None if names.iter().any(|n| n == m) => out.push((*m).to_string()),
            None => {}
        }
    }
    // A change within the timestamp granularity would go unseen, so a directory that
    // changed in the last two seconds is listed again next time.
    if let Some(t) = stamp
        && t + Duration::from_secs(2) < SystemTime::now()
    {
        memo.insert(dir.to_path_buf(), (t, out.clone(), now));
    }
    out
}

fn scan(
    start: &Path,
    home: Option<&Path>,
    source: ProjectSource,
    extra: &[String],
    memo: &mut DirMemo,
    now: u64,
) -> Option<(Project, Watch)> {
    // A file (script or executable) starts the walk at its directory.
    let mut dir = if start.is_file() {
        start.parent()?
    } else {
        start
    };
    let mut package: Option<(PathBuf, Vec<String>)> = None;
    let mut repo: Option<PathBuf> = None;

    for _ in 0..MAX_LEVELS {
        if same_dir(dir, home) || dir.parent().is_none() {
            break;
        }
        let markers = dir_markers(dir, extra, memo, now);
        if package.is_none() && !markers.is_empty() {
            package = Some((dir.to_path_buf(), markers.clone()));
        }
        if markers.iter().any(|m| m == ".git") {
            repo = Some(dir.to_path_buf());
            // A `.git` file marks a worktree or submodule: that is where this repo ends.
            if dir.join(".git").is_file() {
                break;
            }
        }
        dir = dir.parent()?;
    }

    let (pkg_dir, markers) = package?;
    let root = repo.clone().unwrap_or_else(|| pkg_dir.clone());
    let package_path = (pkg_dir != root)
        .then(|| pkg_dir.strip_prefix(&root).ok().map(Path::to_path_buf))
        .flatten();

    let mut watch = Vec::new();
    if let Some(m) = markers.first() {
        let p = pkg_dir.join(m);
        watch.push((p.clone(), mtime(&p)));
    }
    let vcs = repo.as_deref().and_then(|r| read_vcs(r, &mut watch));

    let name = manifest_name(&pkg_dir, &markers).unwrap_or_else(|| {
        let base = file_name(&pkg_dir);
        match &package_path {
            Some(_) => format!("{}/{base}", file_name(&root)),
            None => base,
        }
    });

    let project = Project {
        id: ProjectId(root.to_string_lossy().into_owned()),
        name,
        root,
        package_path,
        markers,
        vcs,
        source,
    };
    Some((project, watch))
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub(crate) fn read_small(p: &Path) -> Option<String> {
    (fs::metadata(p).ok()?.len() <= MAX_MANIFEST)
        .then(|| fs::read_to_string(p).ok())
        .flatten()
}

fn manifest_name(dir: &Path, markers: &[String]) -> Option<String> {
    markers.iter().find_map(|m| {
        let text = read_small(&dir.join(m))?;
        match m.as_str() {
            "package.json" | "composer.json" | "deno.json" => {
                let v: serde_json::Value = serde_json::from_str(&text).ok()?;
                v.get("name")?.as_str().map(str::to_string)
            }
            "Cargo.toml" => {
                let t: toml::Table = text.parse().ok()?;
                t.get("package")?.get("name")?.as_str().map(str::to_string)
            }
            "pyproject.toml" => {
                let t: toml::Table = text.parse().ok()?;
                let n = t
                    .get("project")
                    .and_then(|p| p.get("name"))
                    .or_else(|| t.get("tool")?.get("poetry")?.get("name"))?;
                n.as_str().map(str::to_string)
            }
            "go.mod" => {
                let line = text
                    .lines()
                    .find_map(|l| l.trim().strip_prefix("module "))?;
                line.trim().rsplit('/').next().map(str::to_string)
            }
            "mix.exs" => {
                let rest = text.split("app: :").nth(1)?;
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                (!name.is_empty()).then_some(name)
            }
            _ => None,
        }
    })
}

fn head_branch(head: &Path) -> Option<String> {
    let text = read_small(head)?;
    text.trim()
        .strip_prefix("ref: refs/heads/")
        .map(str::to_string)
}

/// Resolves `..` without touching the disk.
fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

fn read_vcs(root: &Path, watch: &mut Watch) -> Option<Vcs> {
    let dotgit = root.join(".git");
    let (gitdir, worktree_of) = if dotgit.is_dir() {
        (dotgit, None)
    } else {
        let text = read_small(&dotgit)?;
        let rel = text.trim().strip_prefix("gitdir:")?.trim();
        let gitdir = normalize(&root.join(rel));
        let in_worktrees = gitdir.parent().is_some_and(|p| p.ends_with("worktrees"));
        let worktree = in_worktrees.then(|| {
            let main = gitdir
                .parent()
                .and_then(Path::parent)
                .and_then(Path::parent)
                .map(Path::to_path_buf);
            (file_name(&gitdir), main)
        });
        (gitdir, worktree)
    };
    let head = gitdir.join("HEAD");
    watch.push((head.clone(), mtime(&head)));
    Some(Vcs {
        kind: VcsKind::Git,
        branch: head_branch(&head),
        worktree: worktree_of.as_ref().map(|(n, _)| n.clone()),
        main_root: worktree_of.and_then(|(_, m)| m),
    })
}

/// A git worktree whose registration is gone: the `.git` file points at a `worktrees/<name>`
/// directory that no longer exists (`git worktree remove` or `prune` ran).
pub fn worktree_gone(p: &Project) -> bool {
    if p.vcs.as_ref().is_none_or(|v| v.worktree.is_none()) {
        return false;
    }
    let dotgit = p.root.join(".git");
    let Some(text) = read_small(&dotgit) else {
        return false;
    };
    text.trim()
        .strip_prefix("gitdir:")
        .is_some_and(|rel| !normalize(&p.root.join(rel.trim())).exists())
}

/// What the first matching `[[project]]` rule says: `None` when no rule matches,
/// `Some(None)` for an ignore rule, else the configured project.
pub fn from_rules(
    rules: &[ProjectRule],
    l: &Listener,
    proc: Option<&Process>,
    container: Option<&Container>,
    home: Option<&Path>,
    cache: &mut ProjectCache,
) -> Option<Option<Project>> {
    let text = |want: &Pattern, have: Option<String>| have.is_some_and(|h| want.matches(&h));
    let hits = |r: &ProjectRule| {
        let m = &r.matcher;
        let any = m.cmdline.is_some()
            || m.exe.is_some()
            || m.cwd.is_some()
            || m.port.is_some()
            || m.container.is_some();
        any && m.cmdline.as_ref().is_none_or(|w| {
            text(
                w,
                proc.and_then(|p| p.cmdline.as_ref()).map(|c| c.join(" ")),
            )
        }) && m.exe.as_ref().is_none_or(|w| {
            text(
                w,
                proc.and_then(|p| p.exe.as_ref())
                    .map(|e| e.to_string_lossy().into_owned()),
            )
        }) && m.cwd.as_ref().is_none_or(|w| {
            proc.and_then(|p| p.cwd.as_deref())
                .is_some_and(|c| w.matches_path(c))
        }) && m.port.is_none_or(|w| w == l.port)
            && m.container
                .as_ref()
                .is_none_or(|w| text(w, container.map(|c| c.name.clone())))
    };
    let r = rules.iter().find(|r| hits(r))?;
    if r.ignore {
        return Some(None);
    }
    let found = match &r.root {
        Some(root) => detect(root, home, cache).or_else(|| {
            Some(Project {
                id: ProjectId(root.to_string_lossy().into_owned()),
                name: file_name(root),
                root: root.clone(),
                package_path: None,
                markers: Vec::new(),
                vcs: None,
                source: ProjectSource::Config,
            })
        }),
        None => proc.and_then(|p| for_process(p, home, cache)),
    };
    Some(found.map(|mut p| {
        if let Some(n) = &r.name {
            p.name = n.clone();
        }
        p.source = ProjectSource::Config;
        p
    }))
}

#[cfg(test)]
mod tests {
    use super::same_dir_as;
    use std::path::Path;

    #[test]
    fn home_compare_folds_case_only_when_asked() {
        let (a, b) = (Path::new("C:/Users/Dev"), Path::new("c:\\users\\dev\\"));
        assert!(same_dir_as(a, b, true));
        assert!(!same_dir_as(a, b, false));
        assert!(!same_dir_as(a, Path::new("c:/users/dev2"), true));
    }
}
