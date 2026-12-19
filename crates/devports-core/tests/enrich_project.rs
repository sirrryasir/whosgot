mod common;
use std::path::Path;

use common::*;
use devports_core::enrich::project::{ProjectCache, detect, for_process};
use devports_core::model::{Process, ProjectSource};

fn d(root: &Path, rel: &str, home: Option<&Path>) -> Option<devports_core::model::Project> {
    detect(&root.join(rel), home, &mut ProjectCache::default())
}

#[test]
fn project_worktree_detected() {
    let t = projects();
    let p = d(t.path(), "shop/.worktrees/fix-cart/web", None).unwrap();
    assert_eq!(p.name, "shop-web");
    assert_eq!(p.root, t.path().join("shop/.worktrees/fix-cart"));
    let vcs = p.vcs.unwrap();
    assert_eq!(vcs.worktree.as_deref(), Some("fix-cart"));
    assert_eq!(vcs.branch.as_deref(), Some("fix/cart-total"));
    assert_eq!(vcs.main_root, Some(t.path().join("shop")));
}

#[test]
fn project_plain_repo_package_and_branch() {
    let t = projects();
    let p = d(t.path(), "shop/web", None).unwrap();
    assert_eq!(p.name, "shop-web");
    assert_eq!(p.root, t.path().join("shop"));
    assert_eq!(p.package_path.as_deref(), Some(Path::new("web")));
    assert_eq!(p.vcs.as_ref().unwrap().branch.as_deref(), Some("main"));
    assert!(p.vcs.unwrap().worktree.is_none());
    assert_eq!(d(t.path(), "shop/ml", None).unwrap().name, "shop-ml");
    let docs = d(t.path(), "docs-site", None).unwrap();
    assert_eq!(docs.name, "docs-site");
    assert!(docs.vcs.is_none() && docs.package_path.is_none());
}

#[test]
fn project_monorepo_package_path() {
    let t = projects();
    let p = d(t.path(), "monorepo/packages/api", None).unwrap();
    assert_eq!(p.root, t.path().join("monorepo"));
    assert_eq!(p.package_path.as_deref(), Some(Path::new("packages/api")));
    assert_eq!(p.name, "@acme/api");
}

#[test]
fn project_home_dir_is_never_project() {
    let t = projects();
    let home = t.path().join("home-decoy");
    assert!(d(t.path(), "home-decoy", Some(&home)).is_none());
    assert!(d(t.path(), "home-decoy/work/scratch", Some(&home)).is_none());
    // Without the home hint the decoy's package.json would have matched.
    assert!(d(t.path(), "home-decoy/work/scratch", None).is_some());
}

fn proc_with(cwd: Option<&str>, cmdline: &[&str]) -> Process {
    let mut r = process(1, 0, "node");
    r.cwd = cwd.map(Into::into);
    r.cmdline = Some(cmdline.iter().map(ToString::to_string).collect());
    let snap = run(
        &raw(vec![], vec![r]),
        &devports_core::rules::Rules::builtin(),
    );
    snap.processes.into_iter().next().unwrap()
}

#[test]
fn project_falls_back_to_script_path_when_cwd_is_root() {
    let t = projects();
    let bin = t.path().join("shop/web/node_modules/.bin");
    std::fs::create_dir_all(&bin).unwrap();
    let next = bin.join("next");
    std::fs::write(&next, "").unwrap();
    let p = proc_with(Some("/"), &["node", next.to_str().unwrap()]);
    let got = for_process(&p, None, &mut ProjectCache::default()).unwrap();
    assert_eq!(got.name, "shop-web");
    assert_eq!(got.source, ProjectSource::ScriptPath);
}

#[test]
fn project_cache_follows_head_changes() {
    let t = projects();
    let mut cache = ProjectCache::default();
    let dir = t.path().join("shop/web");
    let a = detect(&dir, None, &mut cache).unwrap();
    assert_eq!(a.vcs.unwrap().branch.as_deref(), Some("main"));
    let head = t.path().join("shop/.git/HEAD");
    std::fs::write(&head, "ref: refs/heads/other\n").unwrap();
    // Force a different mtime even on coarse clocks.
    let f = std::fs::File::options().write(true).open(&head).unwrap();
    f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5))
        .unwrap();
    let b = detect(&dir, None, &mut cache).unwrap();
    assert_eq!(b.vcs.unwrap().branch.as_deref(), Some("other"));
}

#[test]
fn project_markers_added_after_a_cached_scan_are_seen() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(root.join("package.json"), r#"{"name":"demo"}"#).unwrap();
    // An old directory is memoised; adding a file changes its mtime and so ends the memo.
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    std::fs::create_dir(root.join("a")).unwrap();
    std::fs::create_dir(root.join("b")).unwrap();
    open_dir(&root).set_modified(old).unwrap();
    let mut cache = ProjectCache::default();
    let first = detect(&root.join("a"), None, &mut cache).unwrap();
    assert_eq!(first.markers, vec!["package.json"]);
    std::fs::write(root.join("Makefile"), "").unwrap();
    let second = detect(&root.join("b"), None, &mut cache).unwrap();
    assert_eq!(second.markers, vec!["package.json", "Makefile"]);
}
#[test]
fn cache_drops_entries_no_refresh_used() {
    let t = projects();
    let mut cache = ProjectCache::default();
    let (used, idle) = (t.path().join("shop/web"), t.path().join("docs-site"));
    cache.next_refresh();
    detect(&used, None, &mut cache).unwrap();
    detect(&idle, None, &mut cache);
    let full = cache.len();
    assert!(full > 0);
    for _ in 0..40 {
        cache.next_refresh();
        detect(&used, None, &mut cache).unwrap();
    }
    assert!(cache.len() < full, "{} of {full}", cache.len());
    assert!(!cache.is_empty(), "entries in use stay");
    for _ in 0..40 {
        cache.next_refresh();
    }
    assert!(cache.is_empty());
}

/// A directory handle that can change the directory's times. Windows opens a directory only
/// with FILE_FLAG_BACKUP_SEMANTICS, and setting a time needs FILE_WRITE_ATTRIBUTES.
fn open_dir(p: &std::path::Path) -> std::fs::File {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .access_mode(0x0100) // FILE_WRITE_ATTRIBUTES
            .custom_flags(0x0200_0000) // FILE_FLAG_BACKUP_SEMANTICS
            .open(p)
            .unwrap()
    }
    #[cfg(not(windows))]
    std::fs::File::open(p).unwrap()
}
