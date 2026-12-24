use std::sync::Arc;

use serde_json::json;
use tokio::sync::watch;

use super::*;
use crate::forge::EVENTS;
use crate::forges::github::AppCreds;
use crate::http::FakeHttp;
use crate::store::Store;
use crate::web::AppState;

const API: &str = "https://api.example";

#[test]
fn polled_deliveries_are_taken_as_webhooks_are_and_only_once() {
    let store = Store::open_in_memory().unwrap();
    let state = AppState::new(store, watch::channel(false).1);
    let payload = json!({"action": "published", "release": {"tag_name": "v1", "html_url": "u"},
                         "repository": {"full_name": "acme/web"}});
    let http = Arc::new(
        FakeHttp::default()
            .on(
                &format!("GET {API}/app/hook/deliveries?per_page=100"),
                200,
                r#"[{"id": 5}]"#,
            )
            .on(
                &format!("GET {API}/app/hook/deliveries/5"),
                200,
                &json!({"guid": "g1", "event": "release", "request": {"payload": payload}})
                    .to_string(),
            ),
    );
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_RSA_SHA256).unwrap();
    let creds = AppCreds::new("1", &key.serialize_pem()).unwrap();
    let app = GitHubApp::new(API, creds, Box::new(http), || 1_800_000_000);
    let mut cursor = 0;
    poll(&state, &app, &mut cursor).unwrap();
    assert_eq!(cursor, 5);
    // After a restart the same deliveries come again.
    poll(&state, &app, &mut 0).unwrap();
    assert_eq!(
        state
            .store
            .recent_messages("web", EVENTS, 10)
            .unwrap()
            .len(),
        1
    );
}

/// An App of one account that sees `repo`, whose file joins it to chappe.
fn app_of(repo: &str) -> GitHubApp {
    let http = FakeHttp::default()
        .on(
            &format!("GET {API}/app/installations?per_page=100&page=1"),
            200,
            r#"[{"id": 7}]"#,
        )
        .on(
            &format!("POST {API}/app/installations/7/access_tokens"),
            201,
            r#"{"token": "t-made-up"}"#,
        )
        .on(
            &format!("GET {API}/installation/repositories?per_page=100&page=1"),
            200,
            &json!({"repositories": [{"full_name": repo, "default_branch": "main"}]}).to_string(),
        )
        .on(
            &format!("GET {API}/repos/{repo}/contents/.chappe.yaml?ref=main"),
            200,
            "version: 1\n",
        );
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_RSA_SHA256).unwrap();
    let creds = AppCreds::new("1", &key.serialize_pem()).unwrap();
    GitHubApp::new(API, creds, Box::new(Arc::new(http)), || 1_800_000_000)
}

#[test]
fn the_apps_of_several_accounts_are_synced_as_one_forge() {
    let store = Store::open_in_memory().unwrap();
    let hosts = Hosts {
        github: Some(GitHubApps::new(vec![
            ("one".into(), app_of("acme/web")),
            ("two".into(), app_of("globex/api")),
        ])),
        gitea: None,
    };
    let (plan, failed) = hosts.sync_all(&store, true);
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(plan.len(), 2, "{plan:?}");
    // The second sync removes nothing: neither App takes the other's rows for gone.
    let (plan, failed) = hosts.sync_all(&store, true);
    assert!(plan.is_empty() && failed.is_empty(), "{plan:?} {failed:?}");
}

#[test]
fn an_app_that_cannot_be_listed_changes_nothing_and_is_named() {
    let store = Store::open_in_memory().unwrap();
    let both = |second: GitHubApp| Hosts {
        github: Some(GitHubApps::new(vec![
            ("one".into(), app_of("acme/web")),
            ("two".into(), second),
        ])),
        gitea: None,
    };
    both(app_of("globex/api")).sync_all(&store, true);
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_RSA_SHA256).unwrap();
    let creds = AppCreds::new("2", &key.serialize_pem()).unwrap();
    let down = GitHubApp::new(API, creds, Box::new(Arc::new(FakeHttp::default())), || {
        1_800_000_000
    });
    let (plan, failed) = both(down).sync_all(&store, true);
    assert!(plan.is_empty(), "{plan:?}");
    assert!(failed[0].contains("two"), "{failed:?}");
    assert_eq!(store.repo_files().unwrap().len(), 2);
}
