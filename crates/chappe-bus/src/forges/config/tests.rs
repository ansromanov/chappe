use super::*;

fn config(pairs: &[(&str, &str)]) -> Result<ForgesConfig, String> {
    ForgesConfig::from_lookup(|k| {
        pairs
            .iter()
            .find(|(n, _)| *n == k)
            .map(|(_, v)| v.to_string())
    })
}

#[test]
fn without_settings_every_repository_is_taken_and_nothing_is_synced() {
    let c = config(&[]).unwrap();
    assert_eq!(c.repositories, Mode::All);
    assert!(c.hooks_listen.is_none() && c.github.is_none() && c.gitea.is_none());
}

#[test]
fn the_forges_come_from_their_variables() {
    let c = config(&[
        ("CHAPPE_REPOSITORIES", "opt-in"),
        ("CHAPPE_HOOKS_LISTEN", "0.0.0.0:8081"),
        ("CHAPPE_HOOKS_URL", "https://hooks.example/"),
        ("CHAPPE_GITHUB_APP_DIR", "/run/app"),
        ("CHAPPE_GITHUB_MODE", "poll"),
        ("CHAPPE_GITEA_URL", "https://git.example"),
        ("CHAPPE_GITEA_TOKEN_FILE", "/run/gitea-token"),
    ])
    .unwrap();
    assert_eq!(c.repositories, Mode::OptIn);
    assert_eq!(c.hooks_listen.unwrap().to_string(), "0.0.0.0:8081");
    assert_eq!(c.hooks_url.as_deref(), Some("https://hooks.example"));
    let github = c.github.unwrap();
    assert_eq!(c.github_api, "https://api.github.com");
    assert!(github.poll);
    assert_eq!(c.gitea.unwrap().url, "https://git.example");
}

#[test]
fn a_wrong_or_half_setting_is_refused() {
    let gitea = ("CHAPPE_GITEA_URL", "https://git.example");
    for (pairs, name) in [
        (vec![("CHAPPE_REPOSITORIES", "some")], "CHAPPE_REPOSITORIES"),
        (vec![("CHAPPE_HOOKS_LISTEN", "x")], "CHAPPE_HOOKS_LISTEN"),
        (
            vec![
                ("CHAPPE_GITHUB_APP_DIR", "/a"),
                ("CHAPPE_GITHUB_MODE", "push"),
            ],
            "CHAPPE_GITHUB_MODE",
        ),
        (vec![gitea], "CHAPPE_GITEA_TOKEN_FILE"),
        (
            vec![gitea, ("CHAPPE_GITEA_TOKEN_FILE", "/t")],
            "CHAPPE_HOOKS_URL",
        ),
    ] {
        let e = config(&pairs).err().unwrap_or_default();
        assert!(e.contains(name), "{pairs:?}: {e}");
    }
}

#[test]
fn intervals_addresses_and_limits_have_defaults_and_can_be_set() {
    let c = config(&[]).unwrap();
    assert_eq!(c.sync_every.as_secs(), 300);
    assert_eq!(c.poll_every.as_secs(), 60);
    assert_eq!(c.timeout.as_secs(), 20);
    assert_eq!(c.max_body, 1024 * 1024);
    assert_eq!(c.github_web, "https://github.com");
    assert_eq!(c.github_api, "https://api.github.com");
    let c = config(&[
        ("CHAPPE_FORGES_SYNC_EVERY", "10m"),
        ("CHAPPE_GITHUB_POLL_EVERY", "30s"),
        ("CHAPPE_FORGES_TIMEOUT", "5s"),
        ("CHAPPE_HOOKS_MAX_BODY", "2048"),
        ("CHAPPE_GITHUB_WEB_URL", "https://forge.example/"),
        ("CHAPPE_GITHUB_API_URL", "https://forge.example/api/v3"),
    ])
    .unwrap();
    assert_eq!((c.sync_every.as_secs(), c.poll_every.as_secs()), (600, 30));
    assert_eq!((c.timeout.as_secs(), c.max_body), (5, 2048));
    assert_eq!(c.github_web, "https://forge.example");
    assert_eq!(c.github_api, "https://forge.example/api/v3");
    for name in [
        "CHAPPE_FORGES_SYNC_EVERY",
        "CHAPPE_GITHUB_POLL_EVERY",
        "CHAPPE_FORGES_TIMEOUT",
        "CHAPPE_HOOKS_MAX_BODY",
    ] {
        for bad in ["0", "soon", "-1"] {
            let e = config(&[(name, bad)]).err().unwrap_or_default();
            assert!(e.contains(name), "{name}={bad}: {e}");
        }
    }
}

#[test]
fn several_apps_are_a_list_of_directories() {
    let c = config(&[("CHAPPE_GITHUB_APP_DIR", "/run/app-one, /run/app-two,")]).unwrap();
    let dirs = c.github.unwrap().dirs;
    assert_eq!(
        dirs,
        ["/run/app-one", "/run/app-two"].map(std::path::PathBuf::from)
    );
    let e = config(&[("CHAPPE_GITHUB_APP_DIR", "/run/a,/run/a")])
        .err()
        .unwrap_or_default();
    assert!(e.contains("CHAPPE_GITHUB_APP_DIR"), "{e}");
    let e = config(&[("CHAPPE_GITHUB_APP_DIR", " , ")])
        .err()
        .unwrap_or_default();
    assert!(e.contains("CHAPPE_GITHUB_APP_DIR"), "{e}");
}
