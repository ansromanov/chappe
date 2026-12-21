use super::*;
use std::path::Path;
use std::process::Command;

fn dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("hook-root-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn at(root: &Path, sub: &str) -> Option<String> {
    project_below_root(root.to_str().unwrap(), root.join(sub).to_str().unwrap())
}

fn env_with(root: &Path, map: &str) -> Env {
    let mut vars = std::collections::HashMap::new();
    vars.insert(
        "CHAPPE_PROJECTS_ROOT".to_string(),
        root.display().to_string(),
    );
    if !map.is_empty() {
        vars.insert("CHAPPE_PROJECT_MAP".into(), map.into());
    }
    Env { vars, cwd: None }
}

#[test]
fn the_mac_directory_lab_is_the_project_studio_os_when_the_map_says_so() {
    let root = dir("lab");
    for d in ["lab/src", "lab-perf", "demo-wifi"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    let at_dir = |env: &Env, sub: &str| {
        placement(env, Some(root.join(sub).to_str().unwrap())).map(|p| (p.project, p.roles))
    };
    // Without the entry the sessions of the Mac land in a project of their own.
    let unmapped = env_with(&root, "demo-*=demo");
    assert_eq!(
        at_dir(&unmapped, "lab").unwrap(),
        ("lab".to_string(), vec!["dev".to_string()])
    );
    // The map of the machine: the directory itself, and the ones gathered by its prefix.
    let map = "demo-*=demo,lab=demo,lab-*=demo";
    let mapped = env_with(&root, map);
    for sub in ["lab", "lab/src"] {
        assert_eq!(
            at_dir(&mapped, sub).unwrap(),
            ("demo".to_string(), vec!["dev".to_string()]),
            "{sub}"
        );
    }
    assert_eq!(
        at_dir(&mapped, "lab-perf").unwrap(),
        ("demo".to_string(), vec!["perf".into(), "dev".into()])
    );
    // The doctor's explanation names the entry that decided it.
    let why = placement(&mapped, Some(root.join("lab").to_str().unwrap()))
        .unwrap()
        .why;
    assert!(why.contains("lab=demo"), "{why}");
    // Why a session is not registered, in words.
    let none = Env {
        vars: Default::default(),
        cwd: None,
    };
    assert!(
        placement(&none, Some("/x"))
            .unwrap_err()
            .contains("CHAPPE_PROJECTS_ROOT is not set")
    );
    assert!(
        placement(&mapped, Some("/elsewhere"))
            .unwrap_err()
            .contains("not inside a project directory")
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_project_is_the_first_directory_below_the_root() {
    let root = dir("plain");
    for d in ["core/docs", "Shop_Frontend", "worktrees"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    assert_eq!(at(&root, "core").as_deref(), Some("core"));
    assert_eq!(at(&root, "core/docs").as_deref(), Some("core"));
    assert_eq!(
        at(&root, "Shop_Frontend").as_deref(),
        Some("shop-frontend"),
        "named as the service wants a project named"
    );
    // Outside the root, at the root itself, or a directory that is not there.
    assert_eq!(project_below_root(root.to_str().unwrap(), "/"), None);
    assert_eq!(
        project_below_root(root.to_str().unwrap(), root.to_str().unwrap()),
        None
    );
    assert_eq!(at(&root, "missing"), None);
    // A worktree that is not a repository belongs to no project.
    assert_eq!(at(&root, "worktrees"), None);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn directories_can_be_gathered_into_one_project() {
    let map = "demo-*=demo, lab=demo,lab-*=demo,core-worktrees=core";
    assert_eq!(map_project("demo-wifi", map), "demo");
    assert_eq!(map_project("demo-iso-laptop", map), "demo");
    assert_eq!(map_project("lab-perf-test", map), "demo");
    assert_eq!(map_project("lab", map), "demo", "the Mac directory itself");
    assert_eq!(map_project("core-worktrees", map), "core");
    // A pattern without `*` is the whole name; a prefix needs its `-`.
    assert_eq!(map_project("core", map), "core");
    assert_eq!(map_project("core-worktrees-2", map), "core-worktrees-2");
    assert_eq!(map_project("demo", map), "demo");
    assert_eq!(map_project("demox", map), "demox");
    // The first entry that matches wins; nothing matching leaves the name alone.
    assert_eq!(map_project("a-b", "a-*=first,a-b=second"), "first");
    assert_eq!(map_project("shop-frontend", map), "shop-frontend");
    // Rubbish entries are skipped, not trusted.
    assert_eq!(
        map_project("x-1", "x-*=Bad Name,=y,novalue,x-*=good"),
        "good"
    );
    assert_eq!(map_project("x-1", ""), "x-1");
}

#[test]
fn a_gathered_directory_gives_its_area_as_a_role() {
    let map = "demo-*=demo,lab=demo,lab-*=demo,core-worktrees=core,x-*=x";
    assert_eq!(role_of("demo-wifi", map).as_deref(), Some("wifi"));
    assert_eq!(
        role_of("demo-iso-laptop", map).as_deref(),
        Some("iso-laptop")
    );
    assert_eq!(role_of("lab-perf-test", map).as_deref(), Some("perf-test"));
    // Not gathered by a prefix, not gathered at all, or no usable name left: no area.
    assert_eq!(role_of("core-worktrees", map), None);
    assert_eq!(role_of("demo", map), None);
    assert_eq!(role_of("shop-frontend", map), None);
    assert_eq!(role_of("x-2024", map), None, "a role starts with a letter");
    assert_eq!(role_of("demo-wifi", ""), None);
    let long = format!("demo-{}", "a".repeat(40));
    assert_eq!(role_of(&long, map).unwrap().len(), 24);
}

#[test]
fn a_worktree_belongs_to_the_repository_it_was_made_from() {
    let root = dir("git");
    let repo = root.join("core");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str], cwd: &Path| {
        Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(cwd)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    };
    if !git(&["init", "-q"], &repo) || !git(&["commit", "-q", "--allow-empty", "-m", "x"], &repo) {
        eprintln!("git is not available: skipped");
        return;
    }
    std::fs::create_dir_all(root.join("worktrees")).unwrap();
    let wt = root.join("worktrees/core-claude-names");
    assert!(git(
        &["worktree", "add", "-q", "-b", "b", wt.to_str().unwrap()],
        &repo
    ));
    assert_eq!(
        at(&root, "worktrees/core-claude-names").as_deref(),
        Some("core")
    );
    // A repository outside the root does not count.
    let other = dir("elsewhere");
    let foreign = other.join("proj");
    std::fs::create_dir_all(&foreign).unwrap();
    assert!(git(&["init", "-q"], &foreign));
    assert!(git(&["commit", "-q", "--allow-empty", "-m", "x"], &foreign));
    let wt2 = root.join("worktrees/foreign");
    assert!(git(
        &["worktree", "add", "-q", "-b", "c", wt2.to_str().unwrap()],
        &foreign
    ));
    assert_eq!(at(&root, "worktrees/foreign"), None);
    std::fs::remove_dir_all(root).unwrap();
    std::fs::remove_dir_all(other).unwrap();
}
