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
