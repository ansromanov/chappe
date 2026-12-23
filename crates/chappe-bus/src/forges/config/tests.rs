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
    assert_eq!(github.api, "https://api.github.com");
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
            vec![("CHAPPE_GITHUB_APP_DIR", "/a"), ("CHAPPE_GITHUB_MODE", "push")],
            "CHAPPE_GITHUB_MODE",
        ),
        (vec![gitea], "CHAPPE_GITEA_TOKEN_FILE"),
        (vec![gitea, ("CHAPPE_GITEA_TOKEN_FILE", "/t")], "CHAPPE_HOOKS_URL"),
    ] {
        let e = config(&pairs).err().unwrap_or_default();
        assert!(e.contains(name), "{pairs:?}: {e}");
    }
}
