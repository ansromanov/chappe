use super::*;

#[test]
fn the_repository_name_comes_from_every_form_of_an_origin_address() {
    let cases: &[(&str, Option<&str>)] = &[
        // https, with and without `.git`, a trailing slash, a port, uppercase.
        ("https://forge.example/owner/repo.git", Some("repo")),
        ("https://forge.example/owner/repo", Some("repo")),
        ("https://forge.example/owner/repo/", Some("repo")),
        ("https://forge.example/owner/repo.git/", Some("repo")),
        ("https://forge.example:8443/owner/repo.git", Some("repo")),
        ("https://Forge.Example/Owner/My_Repo.GIT", Some("my-repo")),
        ("http://forge.example/owner/repo", Some("repo")),
        // ssh and the scp-like form.
        ("ssh://git@forge.example/owner/repo.git", Some("repo")),
        ("ssh://git@forge.example:2222/owner/repo.git", Some("repo")),
        ("git@forge.example:owner/repo.git", Some("repo")),
        ("git@forge.example:owner/repo", Some("repo")),
        ("forge.example:owner/Repo.git", Some("repo")),
        ("git://forge.example/owner/repo.git", Some("repo")),
        // Subgroups: the last part is the repository.
        ("https://forge.example/group/sub/repo.git", Some("repo")),
        ("git@forge.example:group/sub/deeper/repo.git", Some("repo")),
        // Local paths and file://.
        ("/srv/git/repo.git", Some("repo")),
        ("/srv/git/repo", Some("repo")),
        ("../repo.git", Some("repo")),
        ("file:///srv/git/repo.git", Some("repo")),
        // Named as the service wants a project named.
        (
            "https://forge.example/owner/repo.name.git",
            Some("repo-name"),
        ),
        // No path, nothing usable.
        ("https://forge.example", None),
        ("https://forge.example/", None),
        ("https://forge.example:8443", None),
        ("git@forge.example:", None),
        ("git@forge.example:/", None),
        ("https://forge.example/owner/.git", None),
        ("https://forge.example/owner/___.git", None),
        ("", None),
        ("   ", None),
    ];
    for (url, want) in cases {
        assert_eq!(project_from_remote(url).as_deref(), *want, "{url:?}");
    }
}

/// Credentials put together at run time: no literal that looks like a password.
fn credentials() -> (String, String) {
    let n = std::process::id();
    (format!("usr{n}x"), format!("pw{n}z{}", n % 7))
}

#[test]
fn credentials_in_the_address_never_come_back() {
    let (user, secret) = credentials();
    let urls = [
        format!("https://{user}:{secret}@forge.example/owner/repo.git"),
        format!("https://{user}:{secret}@forge.example:8443/group/sub/repo"),
        format!("ssh://{user}:{secret}@forge.example/owner/repo.git"),
        format!("{user}:{secret}@forge.example:owner/repo.git"),
        // A `/` in the password, and no path after the host.
        format!("https://{user}:a/{secret}@forge.example/owner/repo.git"),
        format!("https://{user}:a/{secret}@forge.example"),
        format!("https://{user}:{secret}@forge.example"),
    ];
    for url in &urls {
        let got = project_from_remote(url);
        let shown = format!("{got:?}");
        assert!(
            !shown.contains(&user) && !shown.contains(&secret),
            "{shown}"
        );
        assert!(matches!(got.as_deref(), Some("repo") | None), "{shown}");
    }
    assert_eq!(project_from_remote(&urls[0]).as_deref(), Some("repo"));
    assert_eq!(project_from_remote(&urls[4]).as_deref(), Some("repo"));
    assert_eq!(project_from_remote(&urls[5]), None);
}

#[test]
fn a_map_entry_wins_then_the_remote_then_the_directory() {
    let map = "demo-*=demo,old-name=core";
    // An entry for the directory wins over the remote.
    let c = choose("old-name", Some("renamed"), map);
    assert_eq!((c.project.as_str(), c.area), ("core", None));
    assert!(c.rule.contains("old-name=core"), "{}", c.rule);
    // No entry for the directory: the remote names the project.
    let c = choose("checkout", Some("repo"), map);
    assert_eq!(c.project, "repo");
    assert!(c.rule.contains("origin remote") && c.rule.contains("repo"));
    // The map also gathers the repository name, with its area as a role.
    let c = choose("checkout", Some("demo-wifi"), map);
    assert_eq!(
        (c.project.as_str(), c.area.as_deref()),
        ("demo", Some("wifi"))
    );
    assert!(c.rule.contains("demo-*=demo") && c.rule.contains("demo-wifi"));
    // No remote: the directory name, gathered or not.
    let c = choose("demo-lab", None, map);
    assert_eq!(
        (c.project.as_str(), c.area.as_deref()),
        ("demo", Some("lab"))
    );
    let c = choose("parent", None, map);
    assert_eq!((c.project.as_str(), c.area), ("parent", None));
    assert!(c.rule.contains("directory name"), "{}", c.rule);
}

fn temp_root(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("project-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A git repository in `dir`, with `origin` when `url` is given; false without git.
fn git_repo(dir: &std::path::Path, url: Option<&str>) -> bool {
    std::fs::create_dir_all(dir).unwrap();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .is_ok_and(|o| o.status.success())
    };
    git(&["init", "-q"]) && url.is_none_or(|u| git(&["remote", "add", "origin", u]))
}

#[test]
fn a_session_below_the_root_takes_its_project_from_the_origin_remote() {
    use crate::Env;
    let root = temp_root("root");
    let outside = temp_root("outside");
    let renamed = root.join("old-name");
    if !git_repo(&renamed, Some("git@forge.example:owner/Renamed.git")) {
        eprintln!("git is not available: skipped");
        return;
    }
    assert!(git_repo(
        &root.join("parent/inner"),
        Some("https://forge.example/o/inner")
    ));
    assert!(git_repo(&root.join("local-only"), None));
    assert!(git_repo(
        &outside.join("away"),
        Some("https://forge.example/o/away")
    ));
    std::fs::create_dir_all(renamed.join("src")).unwrap();
    let env = |map: &str| {
        let mut vars = std::collections::HashMap::new();
        vars.insert(
            "CHAPPE_PROJECTS_ROOT".to_string(),
            root.display().to_string(),
        );
        if !map.is_empty() {
            vars.insert("CHAPPE_PROJECT_MAP".to_string(), map.to_string());
        }
        Env { vars, cwd: None }
    };
    let at = |env: &Env, sub: &std::path::Path| {
        crate::hook::placement(env, Some(sub.to_str().unwrap())).map(|p| (p.project, p.why))
    };
    let plain = env("");
    // A renamed checkout, anywhere inside it: the repository's name.
    for dir in [renamed.clone(), renamed.join("src")] {
        let (project, why) = at(&plain, &dir).unwrap();
        assert_eq!(project, "renamed", "{why}");
        assert!(
            why.contains("origin remote") && !why.contains("forge.example"),
            "{why}"
        );
    }
    // A parent of several repositories is not a checkout: its directory name.
    let (project, why) = at(&plain, &root.join("parent")).unwrap();
    assert_eq!(project, "parent");
    assert!(why.contains("directory name"), "{why}");
    // A session that starts inside a repository of the parent: that repository.
    assert_eq!(at(&plain, &root.join("parent/inner")).unwrap().0, "inner");
    // No origin: the directory name.
    assert_eq!(
        at(&plain, &root.join("local-only")).unwrap().0,
        "local-only"
    );
    // An entry for the directory still wins.
    let (project, why) = at(&env("old-name=core"), &renamed).unwrap();
    assert_eq!(project, "core");
    assert!(why.contains("old-name=core"), "{why}");
    // A remote does not place a session the root refuses.
    assert!(at(&plain, &outside.join("away")).is_err());
    assert!(at(&plain, &root).is_err());
    std::fs::remove_dir_all(root).unwrap();
    std::fs::remove_dir_all(outside).unwrap();
}

#[test]
fn the_project_follows_the_repository_by_the_rules_of_the_root() {
    let map = "demo-*=demo,parent=parent";
    // A checkout with an origin below the root: the repository, the map applied to it.
    assert_eq!(
        followed(false, Some("group"), Some("repo"), "").as_deref(),
        Some("repo")
    );
    assert_eq!(
        followed(false, Some("group"), Some("demo-wifi"), map).as_deref(),
        Some("demo")
    );
    // A map entry for the directory wins, as at the start.
    assert_eq!(
        followed(false, Some("parent"), Some("repo"), map).as_deref(),
        Some("parent")
    );
    // Nothing moves: an explicit CHAPPE_PROJECT, outside the root, or no origin.
    assert_eq!(followed(true, Some("group"), Some("repo"), ""), None);
    assert_eq!(followed(false, None, Some("repo"), ""), None);
    assert_eq!(followed(false, Some("group"), None, ""), None);
}

#[test]
fn an_origin_address_gives_owner_and_repository() {
    for (url, want) in [
        ("git@forge.example:Owner/Repo.git", Some("owner/repo")),
        (
            "https://user@forge.example/group/sub/repo",
            Some("sub/repo"),
        ),
        (
            "ssh://git@forge.example:2222/owner/repo.git/",
            Some("owner/repo"),
        ),
        ("/srv/repo.git", Some("srv/repo")),
        ("repo.git", None),
        ("https://forge.example", None),
    ] {
        assert_eq!(full_name_from_remote(url).as_deref(), want, "{url}");
    }
}

#[test]
fn the_project_a_file_names_wins_over_the_remote_and_the_map() {
    let by_remote = choose("web-checkout", Some("web"), "");
    let named = named_by_file(by_remote, Some("shop".into()));
    assert_eq!((named.project.as_str(), named.area), ("shop", None));
    assert!(named.rule.contains(".chappe.yaml"), "{}", named.rule);
    let mapped = choose("web", Some("web"), "web=all-web");
    assert_eq!(named_by_file(mapped, None).project, "all-web");
}

#[test]
fn a_session_takes_the_project_the_file_of_its_checkout_names() {
    use crate::Env;
    let root = temp_root("named");
    let checkout = root.join("web");
    if !git_repo(&checkout, Some("git@forge.example:owner/web.git")) {
        eprintln!("git is not available: skipped");
        return;
    }
    std::fs::write(checkout.join(".chappe.yaml"), "project: shop\n").unwrap();
    std::fs::create_dir_all(checkout.join("src")).unwrap();
    let vars = [(
        "CHAPPE_PROJECTS_ROOT".to_string(),
        root.display().to_string(),
    )];
    let env = Env {
        vars: vars.into_iter().collect(),
        cwd: None,
    };
    let place = crate::hook::placement(&env, checkout.join("src").to_str()).unwrap();
    assert_eq!(place.project, "shop", "{}", place.why);
    std::fs::remove_dir_all(root).unwrap();
}
