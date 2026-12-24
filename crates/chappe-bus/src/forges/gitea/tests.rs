use std::sync::Arc;

use serde_json::{Value, json};

use super::*;
use crate::forges::{RepoHost, RepoInfo};
use crate::http::FakeHttp;

const URL: &str = "https://git.example";
const HOOK: &str = "https://hooks.example/hooks/gitea";

fn gitea(http: FakeHttp) -> (Gitea, Arc<FakeHttp>) {
    let http = Arc::new(http);
    let g = Gitea::new(
        URL,
        "tok-made-up",
        HOOK,
        "secret-made-up-000",
        Box::new(http.clone()),
    );
    (g, http)
}

fn repo() -> RepoInfo {
    RepoInfo {
        full_name: "acme/web".into(),
        default_branch: "main".into(),
        admin: true,
        archived: false,
    }
}

#[test]
fn repositories_are_paged_through_and_files_read_from_the_default_branch() {
    let page = |n: u32| format!("GET {URL}/api/v1/user/repos?limit=50&page={n}");
    let http = FakeHttp::default()
        .on(&page(1), 200, &json!([{"full_name": "acme/web", "default_branch": "main", "permissions": {"admin": true}}]).to_string())
        .on(&page(2), 200, "[]")
        .on(&format!("GET {URL}/api/v1/repos/acme/web/raw/.chappe.yaml?ref=main"), 200, "");
    let (g, http) = gitea(http);
    assert_eq!(g.repositories().unwrap(), [repo()]);
    assert_eq!(
        g.file(&repo(), ".chappe.yaml").unwrap().as_deref(),
        Some("")
    );
    assert_eq!(g.file(&repo(), "chappe.yaml").unwrap(), None);
    assert!(
        http.sent.lock().unwrap()[0]
            .headers
            .contains(&("authorization", "token tok-made-up".into()))
    );
}

#[test]
fn a_hook_is_made_once_and_taken_away_only_if_it_is_ours() {
    let list = format!("GET {URL}/api/v1/repos/acme/web/hooks?limit=50");
    let make = format!("POST {URL}/api/v1/repos/acme/web/hooks");
    let (g, http) = gitea(
        FakeHttp::default()
            .on(&list, 200, "[]")
            .on(&make, 201, "{}"),
    );
    assert_eq!(
        g.hook(&repo(), true, false).unwrap().as_deref(),
        Some("create webhook")
    );
    assert_eq!(http.asked(), std::slice::from_ref(&list));
    assert!(g.hook(&repo(), true, true).unwrap().is_some());
    let body: Value = serde_json::from_str(
        http.sent
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .body
            .as_deref()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(body["config"]["url"], HOOK);
    assert_eq!(body["config"]["secret"], "secret-made-up-000");
    assert!(
        body["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e == "pull_request_sync")
    );

    let ours = json!([{"id": 4, "config": {"url": "https://other.example/x"}}, {"id": 5, "config": {"url": HOOK}}]).to_string();
    let delete = format!("DELETE {URL}/api/v1/repos/acme/web/hooks/5");
    let (g, http) = gitea(
        FakeHttp::default()
            .on(&list, 200, &ours)
            .on(&delete, 204, ""),
    );
    assert_eq!(g.hook(&repo(), true, true).unwrap(), None);
    assert_eq!(
        g.hook(&repo(), false, true).unwrap().as_deref(),
        Some("delete webhook")
    );
    assert_eq!(http.asked().last().unwrap(), &delete);
}

#[test]
fn renewing_makes_the_hook_with_the_current_secret_before_the_old_one_goes() {
    let list = format!("GET {URL}/api/v1/repos/acme/web/hooks?limit=50");
    let make = format!("POST {URL}/api/v1/repos/acme/web/hooks");
    let delete = format!("DELETE {URL}/api/v1/repos/acme/web/hooks/5");
    let ours = json!([{"id": 5, "config": {"url": HOOK}}]).to_string();
    let (g, http) = gitea(
        FakeHttp::default()
            .on(&list, 200, &ours)
            .on(&make, 201, "{}")
            .on(&delete, 204, ""),
    );
    assert_eq!(
        g.renew(&repo(), false).unwrap().as_deref(),
        Some("renew webhook")
    );
    assert_eq!(http.asked(), std::slice::from_ref(&list));
    assert!(g.renew(&repo(), true).unwrap().is_some());
    assert_eq!(http.asked()[2..], [make, delete]);
    // A repository without a hook of ours is left to `sync`.
    let (none, _) = gitea(FakeHttp::default().on(&list, 200, "[]"));
    assert_eq!(none.renew(&repo(), true).unwrap(), None);
}
