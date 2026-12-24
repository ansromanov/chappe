use super::*;

#[test]
fn github_app_create_takes_its_address_and_directory() {
    let env = |k: &str| (k == "CHAPPE_HOOKS_URL").then(|| "https://hooks.example".to_string());
    let c = create_args(&["--dir", "/x/app", "--org", "acme"], env).unwrap();
    assert_eq!(c.hooks_url, "https://hooks.example");
    assert_eq!(c.dir, std::path::PathBuf::from("/x/app"));
    assert_eq!(c.listen.to_string(), "127.0.0.1:8765");
    assert_eq!(
        c.action(),
        "https://github.com/organizations/acme/settings/apps/new"
    );
    let c = create_args(
        &[
            "--dir",
            "/x",
            "--url",
            "https://h.example",
            "--listen",
            "127.0.0.1:9000",
        ],
        env,
    )
    .unwrap();
    assert_eq!(c.hooks_url, "https://h.example");
    assert_eq!(c.redirect(), "http://127.0.0.1:9000/created");
    assert_eq!(c.action(), "https://github.com/settings/apps/new");
    assert!(create_args(&[], env).is_err(), "no directory");
    assert!(
        create_args(&["--dir", "/x"], |_| None).is_err(),
        "no address"
    );
    assert!(create_args(&["--dir", "/x", "--org", "a/b"], env).is_err());
    assert!(create_args(&["--dir", "/x", "--colour", "red"], env).is_err());
}

#[test]
fn a_sync_takes_apply_and_nothing_else() {
    assert_eq!(sync_args(&[]), Ok(false));
    assert_eq!(sync_args(&["--apply"]), Ok(true));
    assert!(sync_args(&["--force"]).is_err());
}

#[test]
fn the_address_of_the_forge_is_a_setting() {
    let env = |k: &str| match k {
        "CHAPPE_HOOKS_URL" => Some("https://hooks.example".to_string()),
        "CHAPPE_GITHUB_WEB_URL" => Some("https://forge.example/".to_string()),
        "CHAPPE_GITHUB_API_URL" => Some("https://forge.example/api/v3".to_string()),
        _ => None,
    };
    let c = create_args(&["--dir", "/x"], env).unwrap();
    assert_eq!(c.action(), "https://forge.example/settings/apps/new");
    assert_eq!(c.api, "https://forge.example/api/v3");
}

#[test]
fn the_directory_of_a_list_is_taken_only_when_it_names_one() {
    let env = |list: &'static str| {
        move |k: &str| match k {
            "CHAPPE_GITHUB_APP_DIR" => Some(list.to_string()),
            "CHAPPE_HOOKS_URL" => Some("https://hooks.example".to_string()),
            _ => None,
        }
    };
    let one = create_args(&[], env("/run/app, ")).unwrap();
    assert_eq!(one.dir, std::path::PathBuf::from("/run/app"));
    assert!(create_args(&[], env("/run/a,/run/b")).is_err());
}
