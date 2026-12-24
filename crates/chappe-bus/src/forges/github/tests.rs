use std::sync::Arc;

use serde_json::{Value, json};

use super::*;
use crate::forges::RepoHost;
use crate::http::FakeHttp;

const API: &str = "https://api.example";

fn key() -> rcgen::KeyPair {
    rcgen::KeyPair::generate_for(&rcgen::PKCS_RSA_SHA256).unwrap()
}

pub(crate) fn unbase64url(text: &str) -> Vec<u8> {
    let mut bits = 0u32;
    let mut have = 0;
    let mut out = Vec::new();
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            other => panic!("{other}"),
        };
        bits = (bits << 6) | u32::from(v);
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have) as u8);
        }
    }
    out
}

fn app(http: FakeHttp, key: &rcgen::KeyPair) -> (GitHubApp, Arc<FakeHttp>) {
    let http = Arc::new(http);
    let creds = AppCreds::new("42", &key.serialize_pem()).unwrap();
    let app = GitHubApp::new(API, creds, Box::new(http.clone()), || 1_800_000_000);
    (app, http)
}

#[test]
fn the_app_signs_its_own_token_with_its_key() {
    let key = key();
    let creds = AppCreds::new("42", &key.serialize_pem()).unwrap();
    let jwt = creds.jwt(1_800_000_000).unwrap();
    let parts: Vec<&str> = jwt.split('.').collect();
    let claims: Value = serde_json::from_slice(&unbase64url(parts[1])).unwrap();
    assert_eq!(
        claims,
        json!({"iat": 1_799_999_940, "exp": 1_800_000_540, "iss": "42"})
    );
    let header: Value = serde_json::from_slice(&unbase64url(parts[0])).unwrap();
    assert_eq!(header["alg"], "RS256");
    aws_lc_rs::signature::UnparsedPublicKey::new(
        &aws_lc_rs::signature::RSA_PKCS1_2048_8192_SHA256,
        key.public_key_raw(),
    )
    .verify(
        format!("{}.{}", parts[0], parts[1]).as_bytes(),
        &unbase64url(parts[2]),
    )
    .unwrap();
    let bad = AppCreds::new("42", "not a key").err().unwrap();
    assert!(!bad.contains("not a key"), "{bad}");
}

#[test]
fn the_repositories_of_every_installation_and_their_files_are_read() {
    let http = FakeHttp::default()
        .on(&format!("GET {API}/app/installations?per_page=100&page=1"), 200, r#"[{"id": 7}]"#)
        .on(&format!("POST {API}/app/installations/7/access_tokens"), 201, r#"{"token": "t-made-up"}"#)
        .on(
            &format!("GET {API}/installation/repositories?per_page=100&page=1"),
            200,
            r#"{"total_count": 1, "repositories": [{"full_name": "acme/web", "default_branch": "trunk"}]}"#,
        )
        .on(&format!("GET {API}/repos/acme/web/contents/.chappe.yaml?ref=trunk"), 200, "project: shop\n");
    let (app, http) = app(http, &key());
    let repos = app.repositories().unwrap();
    assert_eq!(repos[0].full_name, "acme/web");
    assert!(!repos[0].admin, "the App has one hook for all");
    assert_eq!(
        app.file(&repos[0], ".chappe.yaml").unwrap().as_deref(),
        Some("project: shop\n")
    );
    assert_eq!(app.file(&repos[0], "chappe.yaml").unwrap(), None);
    let sent = http.sent.lock().unwrap();
    let auth = |i: usize| {
        sent[i]
            .headers
            .iter()
            .find(|h| h.0 == "authorization")
            .unwrap()
            .1
            .clone()
    };
    assert!(auth(0).starts_with("Bearer ey"));
    assert_eq!(auth(3), "Bearer t-made-up");
    assert!(
        sent[3]
            .headers
            .iter()
            .any(|h| h.1 == "application/vnd.github.raw+json")
    );
}

#[test]
fn an_answer_that_is_not_a_success_is_an_error_not_an_empty_list() {
    let (app, _) = app(FakeHttp::default(), &key());
    let e = app.repositories().unwrap_err();
    assert!(e.contains("404") && !e.contains("Bearer"), "{e}");
}

#[test]
fn the_deliveries_since_the_last_one_are_fetched_oldest_first() {
    let detail = |guid: &str, event: &str| {
        json!({"guid": guid, "event": event, "request": {"payload": {"n": guid}}}).to_string()
    };
    let http = FakeHttp::default()
        .on(
            &format!("GET {API}/app/hook/deliveries?per_page=100"),
            200,
            r#"[{"id": 3, "guid": "c"}, {"id": 2, "guid": "b"}, {"id": 1, "guid": "a"}]"#,
        )
        .on(
            &format!("GET {API}/app/hook/deliveries/2"),
            200,
            &detail("b", "release"),
        )
        .on(
            &format!("GET {API}/app/hook/deliveries/3"),
            200,
            &detail("c", "issues"),
        );
    let (app, _) = app(http, &key());
    let (got, last) = app.deliveries(1).unwrap();
    assert_eq!(last, 3);
    let seen: Vec<(&str, &str)> = got
        .iter()
        .map(|d| (d.id.as_str(), d.event.as_str()))
        .collect();
    assert_eq!(seen, [("b", "release"), ("c", "issues")]);
    assert_eq!(got[0].payload, json!({"n": "b"}));
}

#[test]
fn deliveries_that_piled_up_are_read_page_by_page() {
    let detail = |guid: &str| {
        json!({"guid": guid, "event": "release", "request": {"payload": {}}}).to_string()
    };
    let first = format!("{API}/app/hook/deliveries?per_page=100");
    let second = format!("{API}/app/hook/deliveries?per_page=100&cursor=c2");
    let http = FakeHttp::default()
        .on_page(
            &format!("GET {first}"),
            200,
            r#"[{"id": 4}, {"id": 3}]"#,
            &second,
        )
        .on(&format!("GET {second}"), 200, r#"[{"id": 2}, {"id": 1}]"#)
        .on(
            &format!("GET {API}/app/hook/deliveries/2"),
            200,
            &detail("b"),
        )
        .on(
            &format!("GET {API}/app/hook/deliveries/3"),
            200,
            &detail("c"),
        )
        .on(
            &format!("GET {API}/app/hook/deliveries/4"),
            200,
            &detail("d"),
        );
    let (app, _) = app(http, &key());
    let (got, last) = app.deliveries(1).unwrap();
    assert_eq!(last, 4);
    let ids: Vec<&str> = got.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(
        ids,
        ["b", "c", "d"],
        "none that came while nobody asked is missed"
    );
}
