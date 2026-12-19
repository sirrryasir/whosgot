//! Framework detection (spec 3.8): match the rule table against one process, its project's
//! manifests and an optional container image. Pure apart from reading project files.

use std::cell::OnceCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::enrich::project::read_small;
use crate::model::{Confidence, Framework, FrameworkKind, Process, Project};
use crate::rules::{FrameworkRule, Rules, name_matches, norm};

/// Dependency names mapped to the version text the manifest gives, when it gives one.
type Deps = HashMap<String, Option<String>>;

struct Cx<'a> {
    proc: &'a Process,
    project: Option<&'a Project>,
    image: Option<&'a str>,
    /// Normalised argv: lowercase, basename for paths, no `.exe`.
    argv: Vec<String>,
    /// Lowercase exe path and argv with `/` separators, for substring rules.
    paths: Vec<String>,
    names: Vec<String>,
    title: String,
    deps: OnceCell<Deps>,
}

fn tok(s: &str) -> String {
    if s.starts_with('-') {
        return s.to_string();
    }
    let l = s.to_ascii_lowercase();
    let base = l.rsplit(['/', '\\']).next().unwrap_or(&l);
    base.strip_suffix(".exe").unwrap_or(base).to_string()
}

/// Equal, or a short flag glued to its value (`-L3000:host:80`).
fn tok_eq(arg: &str, want: &str) -> bool {
    let w = tok(want);
    arg == w || (w.len() == 2 && w.starts_with('-') && !w.starts_with("--") && arg.starts_with(&w))
}

impl<'a> Cx<'a> {
    fn new(proc: &'a Process, project: Option<&'a Project>, image: Option<&'a str>) -> Self {
        let cmd = proc.cmdline.as_deref().unwrap_or_default();
        let exe = proc.exe.as_ref().map(|e| e.to_string_lossy().into_owned());
        let names = [Some(proc.name.clone()), exe.clone()]
            .into_iter()
            .flatten()
            .map(|n| norm(n.rsplit(['/', '\\']).next().unwrap_or(&n)))
            .collect();
        Self {
            proc,
            project,
            image,
            argv: cmd.iter().map(|a| tok(a)).collect(),
            paths: exe
                .iter()
                .chain(cmd)
                .map(|a| a.to_ascii_lowercase().replace('\\', "/"))
                .collect(),
            names,
            title: proc
                .title
                .as_deref()
                .unwrap_or(&proc.name)
                .to_ascii_lowercase(),
            deps: OnceCell::new(),
        }
    }

    /// Project directories to read, nearest package first.
    fn dirs(&self) -> Vec<PathBuf> {
        let Some(p) = self.project else {
            return Vec::new();
        };
        let mut v = Vec::new();
        if let Some(rel) = &p.package_path {
            v.push(p.root.join(rel));
        }
        v.push(p.root.clone());
        v
    }

    fn deps(&self) -> &Deps {
        self.deps.get_or_init(|| {
            let mut d = Deps::new();
            for dir in self.dirs() {
                read_deps(&dir, &mut d);
            }
            d
        })
    }

    fn has_file(&self, rel: &str) -> bool {
        self.dirs().iter().any(|d| d.join(rel).is_file())
    }

    fn name_hit(&self, rule: &str) -> bool {
        self.names.iter().any(|n| name_matches(n, rule))
    }

    fn argv_hit(&self, seq: &[String]) -> bool {
        let mut at = 0;
        seq.iter().all(|t| {
            let found = self.argv[at..].iter().position(|a| tok_eq(a, t));
            at += found.map_or(0, |i| i + 1);
            found.is_some()
        })
    }
}

/// `name`, `name==1.2` and `name[extra]>=1` requirement forms.
fn req_name(s: &str) -> (String, Option<String>) {
    let s = s.trim();
    let end = s
        .find(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '.')))
        .unwrap_or(s.len());
    let ver = s[end..].split_once("==").map(|(_, v)| v.trim().to_string());
    (s[..end].to_ascii_lowercase().replace('_', "-"), ver)
}

fn read_deps(dir: &Path, out: &mut Deps) {
    let mut add = |n: &str, v: Option<String>| {
        out.entry(n.to_string()).or_insert(v);
    };
    for f in ["package.json", "composer.json"] {
        let Some(v) = read_small(&dir.join(f))
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        else {
            continue;
        };
        for k in ["dependencies", "devDependencies", "require", "require-dev"] {
            for (n, ver) in v.get(k).and_then(|m| m.as_object()).into_iter().flatten() {
                add(n, ver.as_str().map(str::to_string));
            }
        }
    }
    if let Some(t) = read_small(&dir.join("requirements.txt")) {
        for line in t
            .lines()
            .filter(|l| !l.trim_start().starts_with(['#', '-']))
        {
            let (n, v) = req_name(line);
            if !n.is_empty() {
                add(&n, v);
            }
        }
    }
    if let Some(t) =
        read_small(&dir.join("pyproject.toml")).and_then(|t| t.parse::<toml::Table>().ok())
    {
        let project = t.get("project").and_then(|p| p.get("dependencies"));
        for s in project.and_then(|d| d.as_array()).into_iter().flatten() {
            let (n, v) = req_name(s.as_str().unwrap_or_default());
            if !n.is_empty() {
                add(&n, v);
            }
        }
        let poetry = t
            .get("tool")
            .and_then(|p| p.get("poetry"))
            .and_then(|p| p.get("dependencies"));
        for n in poetry
            .and_then(|d| d.as_table())
            .into_iter()
            .flat_map(|d| d.keys())
        {
            add(&n.to_ascii_lowercase().replace('_', "-"), None);
        }
    }
    if let Some(t) = read_small(&dir.join("Cargo.toml")).and_then(|t| t.parse::<toml::Table>().ok())
    {
        for n in t
            .get("dependencies")
            .and_then(|d| d.as_table())
            .into_iter()
            .flat_map(|d| d.keys())
        {
            add(n, None);
        }
    }
    if let Some(t) = read_small(&dir.join("Gemfile")) {
        for l in t.lines() {
            let rest = l.trim().strip_prefix("gem ");
            if let Some(n) =
                rest.and_then(|r| r.trim_start_matches(['"', '\'']).split(['"', '\'']).next())
            {
                add(n, None);
            }
        }
    }
    if let Some(t) = read_small(&dir.join("mix.exs")) {
        for part in t.split("{:").skip(1) {
            let n: String = part
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            add(&n, None);
        }
    }
}

/// `^1.2.3`, `~1.2`, `>=1` become the bare version; ranges, tags and `*` give nothing.
fn clean_version(v: &str) -> Option<String> {
    let v = v
        .trim()
        .trim_start_matches(['^', '~', '=', '>', '<', 'v', ' ']);
    let v: String = v
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    (v.starts_with(|c: char| c.is_ascii_digit())).then_some(v)
}

fn title_version(title: &str) -> Option<String> {
    title.split('(').skip(1).find_map(|s| {
        let s = s.trim_start_matches('v');
        let v: String = s
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        (v.starts_with(|c: char| c.is_ascii_digit())).then_some(v)
    })
}

/// Last path segment of an image reference without tag or digest: `ghcr.io/x/postgres:16` is `postgres`.
fn image_base(image: &str) -> String {
    let no_digest = image.split('@').next().unwrap_or(image);
    let last = no_digest.rsplit('/').next().unwrap_or(no_digest);
    last.split(':').next().unwrap_or(last).to_ascii_lowercase()
}

fn image_tag(image: &str) -> Option<String> {
    let last = image.split('@').next()?.rsplit('/').next()?;
    let tag = last.split_once(':')?.1;
    let v: String = tag
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let v = v.trim_end_matches('.').to_string();
    v.starts_with(|c: char| c.is_ascii_digit()).then_some(v)
}

fn lock_version(cx: &Cx<'_>, file: &str, pkg: Option<&str>) -> Option<String> {
    cx.dirs().iter().find_map(|d| {
        let text = read_small(&d.join(file))?;
        match file {
            "Gemfile.lock" => {
                let prefix = format!("{} (", pkg?);
                let l = text
                    .lines()
                    .find_map(|l| l.trim().strip_prefix(prefix.as_str()))?;
                Some(l.split([')', ',']).next()?.to_string())
            }
            "mix.lock" => {
                let key = format!(":{}, \"", pkg?);
                let rest = text.split(&key).nth(1)?;
                Some(rest.split('"').next()?.to_string())
            }
            "composer.lock" => {
                let pkg = pkg?;
                let v: serde_json::Value = serde_json::from_str(&text).ok()?;
                let p = v
                    .get("packages")?
                    .as_array()?
                    .iter()
                    .find(|p| p["name"] == pkg)?;
                Some(p["version"].as_str()?.trim_start_matches('v').to_string())
            }
            "Cargo.toml" => {
                let t: toml::Table = text.parse().ok()?;
                Some(t.get("package")?.get("version")?.as_str()?.to_string())
            }
            _ => None,
        }
    })
}

fn version(rule: &FrameworkRule, cx: &Cx<'_>) -> Option<String> {
    rule.version_from
        .split('|')
        .find_map(|how| match how.split_once(':') {
            None if how == "title" => title_version(cx.proc.title.as_deref().unwrap_or_default()),
            None if how == "image_tag" => cx.image.and_then(image_tag),
            None => None,
            Some(("dep", name)) => cx
                .dirs()
                .iter()
                .find_map(|d| {
                    let t = read_small(&d.join("node_modules").join(name).join("package.json"))?;
                    let v: serde_json::Value = serde_json::from_str(&t).ok()?;
                    v.get("version")?.as_str().map(str::to_string)
                })
                .or_else(|| cx.deps().get(name)?.as_deref().and_then(clean_version)),
            Some(("lock", rest)) => {
                let (file, pkg) = rest
                    .split_once(':')
                    .map_or((rest, None), |(f, p)| (f, Some(p)));
                lock_version(cx, file, pkg)
            }
            Some(_) => None,
        })
}

fn rank(c: Confidence) -> u8 {
    match c {
        Confidence::High => 2,
        Confidence::Medium => 1,
        Confidence::Low => 0,
    }
}

/// How well one rule matches: confidence and the evidence lines.
fn eval(rule: &FrameworkRule, cx: &Cx<'_>) -> Option<(Confidence, Vec<String>)> {
    let m = &rule.matcher;
    if !rule.require_dep.is_empty() && !rule.require_dep.iter().any(|d| cx.deps().contains_key(d)) {
        return None;
    }
    let weak_ok =
        rule.exe_needs_file.is_empty() || rule.exe_needs_file.iter().any(|f| cx.has_file(f));
    let exe = weak_ok
        .then(|| m.exe.iter().find(|e| cx.name_hit(e)))
        .flatten();
    let title = weak_ok
        .then(|| {
            m.title_prefix
                .iter()
                .find(|t| cx.title.starts_with(&t.to_ascii_lowercase()))
        })
        .flatten();
    let argv = m
        .argv
        .iter()
        .find(|s| cx.argv_hit(s))
        .filter(|_| !rule.exe_with_argv || exe.is_some());
    let exe = exe.filter(|_| !rule.exe_with_argv);
    let path = m
        .path_contains
        .iter()
        .find(|p| cx.paths.iter().any(|a| a.contains(&p.to_ascii_lowercase())));
    let image = cx.image.and_then(|img| {
        let base = image_base(img);
        m.image
            .iter()
            .find(|i| i.eq_ignore_ascii_case(&base))
            .map(|_| img)
    });
    let dep = m.deps.iter().find(|d| cx.deps().contains_key(*d));

    let mut ev = Vec::new();
    let mut conf = None;
    let mut up = |c: Confidence, line: String| {
        ev.push(line);
        conf = Some(conf.map_or(c, |o| if rank(c) > rank(o) { c } else { o }));
    };
    let ceiling = rule.confidence.unwrap_or(Confidence::High);
    if let Some(t) = title {
        up(Confidence::High, format!("title: {t}"));
    }
    if let Some(s) = argv {
        up(Confidence::High, format!("argv: {}", s.join(" ")));
    }
    if let Some(i) = image {
        up(Confidence::High, format!("image: {i}"));
    }
    if let Some(p) = path {
        up(Confidence::Medium, format!("path: {p}"));
    }
    if let Some(e) = exe {
        up(ceiling, format!("exe: {e}"));
    }
    if let Some(d) = dep {
        up(Confidence::Low, format!("dep: {d}"));
    }
    conf.map(|c| (c, ev))
}

pub fn detect(
    proc: &Process,
    project: Option<&Project>,
    image: Option<&str>,
    rules: &Rules,
) -> Option<Framework> {
    let cx = Cx::new(proc, project, image);
    // Highest confidence wins; a rule gated on a dependency beats an ungated one (Vite vs
    // SvelteKit, Uvicorn vs FastAPI); remaining ties go to the earlier rule.
    let (rule, conf, ev) = rules
        .frameworks
        .iter()
        .filter_map(|r| eval(r, &cx).map(|(c, e)| (r, c, e)))
        .fold(
            None::<(&FrameworkRule, Confidence, Vec<String>)>,
            |best, cur| match best {
                Some(b)
                    if (rank(b.1), !b.0.require_dep.is_empty())
                        >= (rank(cur.1), !cur.0.require_dep.is_empty()) =>
                {
                    Some(b)
                }
                _ => Some(cur),
            },
        )?;
    Some(Framework {
        id: rule.id.clone(),
        name: rule.name.clone(),
        version: version(rule, &cx),
        kind: rule.kind,
        evidence: ev,
        confidence: conf,
    })
}

const HTTPS_FLAGS: &[&str] = &[
    "--https",
    "--experimental-https",
    "--ssl",
    "--ssl-cert",
    "--ssl-crt",
    "--ssl-key",
    "--cert",
    "--certfile",
    "--keyfile",
    "--tls-cert",
];

/// URL guess (spec 3.8): `http://localhost:<port>` for web-ish kinds and unknown TCP, `https`
/// when the rule or argv says so, none for databases, caches and UDP.
pub fn guess_url(
    port: u16,
    tcp: bool,
    fw: Option<&Framework>,
    proc: Option<&Process>,
    rules: &Rules,
) -> Option<String> {
    let rule = fw.and_then(|f| rules.framework(&f.id));
    let no_url = rule.is_some_and(|r| r.url == Some(false))
        || (rule.is_some_and(|r| r.url != Some(true))
            && matches!(
                fw.map(|f| f.kind),
                Some(FrameworkKind::Database | FrameworkKind::Cache)
            ));
    if !tcp || no_url {
        return None;
    }
    if let Some(t) = rule.and_then(|r| r.url_template.as_deref()) {
        return Some(t.replace("{port}", &port.to_string()));
    }
    let flags = |a: &str| {
        let a = a.split('=').next().unwrap_or(a);
        HTTPS_FLAGS.contains(&a) || rule.is_some_and(|r| r.https_flags.iter().any(|f| f == a))
    };
    let https = proc
        .and_then(|p| p.cmdline.as_deref())
        .is_some_and(|c| c.iter().any(|a| flags(a)));
    Some(format!(
        "{}://localhost:{port}",
        if https { "https" } else { "http" }
    ))
}
/// Local port of an ssh forward spec: `-L [bind:]port:host:hostport` or `-D [bind:]port`,
/// with an optional `[v6]` bind address.
fn forward_port(spec: &str, dynamic: bool) -> Option<u16> {
    let (rest, bind_given) = match spec.strip_prefix('[') {
        Some(r) => (r.split_once("]:")?.1, true),
        None => (spec, false),
    };
    let parts: Vec<&str> = rest.split(':').collect();
    let first_is_port = parts.first()?.parse::<u16>().is_ok();
    let local = match (bind_given, dynamic) {
        (true, _) => parts.first(),
        (false, true) => parts.last(),
        (false, false) if first_is_port => parts.first(),
        (false, false) => parts.get(1),
    };
    local?.parse().ok()
}

/// The `-L` and `-D` forwards on an ssh command line, glued (`-L8080:h:80`) or separate.
fn ssh_forwards(cmd: &[String]) -> Vec<(String, u16)> {
    let mut out = Vec::new();
    let mut it = cmd.iter().skip(1);
    while let Some(a) = it.next() {
        let Some((flag, glued)) = ["-L", "-D"]
            .iter()
            .find_map(|f| a.strip_prefix(f).map(|g| (*f, g)))
        else {
            continue;
        };
        let spec = if glued.is_empty() {
            it.next().cloned()
        } else {
            Some(glued.to_string())
        };
        if let Some(s) = spec
            && let Some(p) = forward_port(&s, flag == "-D")
        {
            out.push((s, p));
        }
    }
    out
}

/// Spec 3.8 `ssh-tunnel`: the listener's port must be the local end of one of the forwards.
/// Drops the match otherwise, and names the matching forward in the evidence.
pub fn check_forward(
    fw: Option<Framework>,
    proc: Option<&Process>,
    port: u16,
) -> Option<Framework> {
    let mut fw = fw?;
    if fw.id != "ssh-tunnel" {
        return Some(fw);
    }
    let cmd = proc.and_then(|p| p.cmdline.as_deref()).unwrap_or_default();
    let (spec, _) = ssh_forwards(cmd).into_iter().find(|(_, p)| *p == port)?;
    fw.evidence.push(format!("forward: {spec}"));
    Some(fw)
}
