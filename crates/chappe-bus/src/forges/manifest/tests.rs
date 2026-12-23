use std::sync::Arc;

use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use tower::ServiceExt;

use super::*;
use crate::http::FakeHttp;

#[test]
fn the_manifest_asks_to_read_only_and_points_the_one_hook_at_the_receiver() {
    let m = manifest(
        "chappe",
        "https://hooks.example/",
        "http://127.0.0.1:8765/created",
    );
    assert_eq!(
        m["hook_attributes"]["url"],
        "https://hooks.example/hooks/github"
    );
    assert_eq!(m["public"], false);
    assert_eq!(m["url"], "https://hooks.example");
    assert_eq!(m["redirect_url"], "http://127.0.0.1:8765/created");
    let permissions = m["default_permissions"].as_object().unwrap();
    assert_eq!(
        permissions.keys().collect::<Vec<_>>(),
        [
            "actions",
            "checks",
            "contents",
            "issues",
            "metadata",
            "pull_requests"
        ]
    );
    assert!(permissions.values().all(|v| v == "read"));
    assert_eq!(
        m["default_events"],
        serde_json::json!([
            "issue_comment",
            "issues",
            "pull_request",
            "release",
            "workflow_run"
        ])
    );
}

async fn get(router: &axum::Router, path: &str) -> (u16, String) {
    let res = router
        .clone()
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = res.status().as_u16();
    let body = res.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&body).into_owned())
}

#[tokio::test]
async fn the_owner_confirms_once_and_the_key_goes_to_files_only() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("app");
    let pem = "PEM-made-up";
    let http = Arc::new(FakeHttp::default().on(
        "POST https://api.example/app-manifests/c0de/conversions",
        201,
        &serde_json::json!({"id": 42, "slug": "chappe-x", "pem": pem, "webhook_secret": "w-made-up-0000000000",
                            "html_url": "https://forge.example/apps/chappe-x"}).to_string(),
    ));
    let (done, mut finished) = tokio::sync::mpsc::channel(1);
    let flow = Flow {
        manifest: manifest(
            "chappe",
            "https://hooks.example",
            "http://127.0.0.1:1/created",
        ),
        action: "https://forge.example/settings/apps/new".into(),
        api: "https://api.example".into(),
        state: "s1".into(),
        dir: target.clone(),
        http: Box::new(http.clone()),
        done,
    };
    let router = router(flow);
    let (status, page) = get(&router, "/").await;
    assert_eq!(status, 200);
    assert!(
        page.contains("https://forge.example/settings/apps/new?state=s1"),
        "{page}"
    );
    assert!(page.contains("name=\"manifest\"") && page.contains("&quot;default_permissions&quot;"));
    assert_eq!(get(&router, "/created?code=c0de&state=wrong").await.0, 400);
    assert_eq!(get(&router, "/created?code=..%2Fx&state=s1").await.0, 400);
    assert!(http.asked().is_empty());
    let (status, page) = get(&router, "/created?code=c0de&state=s1").await;
    assert_eq!(status, 200, "{page}");
    assert!(!page.contains(pem) && !page.contains("w-made-up"));
    assert!(
        page.contains("https://forge.example/apps/chappe-x/installations/new"),
        "{page}"
    );
    assert!(finished.try_recv().unwrap().is_ok());
    let read = |name: &str| std::fs::read_to_string(target.join(name)).unwrap();
    assert_eq!(read("private-key.pem"), pem);
    assert_eq!(read("webhook-secret"), "w-made-up-0000000000");
    assert_eq!(read("app-id"), "42");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(target.join("private-key.pem"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    // A key that is there is never overwritten.
    let (status, _) = get(&router, "/created?code=c0de&state=s1").await;
    assert_eq!(status, 500);
    assert_eq!(read("private-key.pem"), pem);
}
