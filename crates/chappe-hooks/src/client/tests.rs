use std::sync::Arc;

use super::*;
use crate::http::{FakeHttp, Method};

fn client(fake: &Arc<FakeHttp>) -> Client {
    Client::with_http("http://bus.invalid/", "tok".into(), Box::new(fake.clone()))
}

fn auth(request: &Request) -> Option<&str> {
    request
        .headers
        .iter()
        .find(|(n, _)| n == "Authorization")
        .map(|(_, v)| v.as_str())
}

fn ok(reply: Reply) -> String {
    match reply {
        Reply::Ok(body) => body,
        Reply::Refused { status, reason } => panic!("refused {status}: {reason}"),
        Reply::Down(why) => panic!("down: {why}"),
    }
}

#[test]
fn every_request_carries_the_token_and_goes_under_the_base_without_its_slash() {
    let fake = Arc::new(
        FakeHttp::default()
            .answer(200, "g")
            .answer(204, "")
            .answer(200, "p"),
    );
    let c = client(&fake);
    assert_eq!(ok(c.get("/v1/a")), "g");
    assert_eq!(ok(c.delete("/v1/b")), "");
    assert_eq!(ok(c.post_empty("/v1/c")), "p");
    let sent = fake.sent();
    let shape: Vec<_> = sent
        .iter()
        .map(|r| (r.method, r.url.as_str(), auth(r), r.body.as_deref()))
        .collect();
    assert_eq!(
        shape,
        vec![
            (
                Method::Get,
                "http://bus.invalid/v1/a",
                Some("Bearer tok"),
                None
            ),
            (
                Method::Delete,
                "http://bus.invalid/v1/b",
                Some("Bearer tok"),
                None
            ),
            (
                Method::Post,
                "http://bus.invalid/v1/c",
                Some("Bearer tok"),
                None
            ),
        ]
    );
}

#[test]
fn a_json_post_sends_the_body_as_json() {
    let fake = Arc::new(FakeHttp::default().answer(201, "{}"));
    ok(client(&fake).post_json("/v1/m", &serde_json::json!({"handle": "a-1"})));
    let sent = fake.sent();
    let r = &sent[0];
    assert_eq!((r.method, auth(r)), (Method::Post, Some("Bearer tok")));
    assert!(
        r.headers
            .iter()
            .any(|(n, v)| n == "Content-Type" && v.starts_with("application/json"))
    );
    let body: serde_json::Value = serde_json::from_str(r.body.as_deref().unwrap()).unwrap();
    assert_eq!(body, serde_json::json!({"handle": "a-1"}));
}

#[test]
fn a_server_error_or_no_answer_means_the_service_is_down() {
    let fake = Arc::new(
        FakeHttp::default()
            .answer(503, "busy")
            .fail("connection refused"),
    );
    let c = client(&fake);
    assert!(matches!(c.get("/x"), Reply::Down(w) if w == "the service answered 503"));
    assert!(matches!(c.get("/x"), Reply::Down(w) if w == "connection refused"));
}

#[test]
fn a_refusal_carries_the_service_reason_or_a_plain_one() {
    let fake = Arc::new(
        FakeHttp::default()
            .answer(404, r#"{"error":"no such session"}"#)
            .answer(401, "nope")
            .answer(400, "bad"),
    );
    let c = client(&fake);
    let refused = |r: Reply| match r {
        Reply::Refused { status, reason } => (status, reason),
        _ => panic!("not a refusal"),
    };
    assert_eq!(refused(c.get("/x")), (404, "no such session".into()));
    assert_eq!(refused(c.get("/x")), (401, "the token was rejected".into()));
    assert_eq!(refused(c.get("/x")), (400, "status 400".into()));
}
