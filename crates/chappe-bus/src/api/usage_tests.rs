use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::web::testutil::*;

async fn get(app: &axum::Router, uri: &str, token: &str) -> Value {
    let (status, _, body) = call(app, api("GET", uri, Some(token), None)).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    serde_json::from_str(&body).unwrap()
}

async fn host_settings(app: &axum::Router) -> Value {
    let uri = "/v1/host/usage/settings";
    let (status, _, body) = call(app, api("POST", uri, Some(TOKEN_HOST), Some("{}"))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    serde_json::from_str(&body).unwrap()
}

async fn post(app: &axum::Router, token: &str, body: &Value) -> StatusCode {
    let body = body.to_string();
    call(app, api("POST", "/v1/host/usage", Some(token), Some(&body)))
        .await
        .0
}

fn report(now: i64) -> Value {
    json!({
        "version": 1,
        "accounts": [{"account": "0123456789abcdef", "tool": "claude", "plan": "max"}],
        "rows": [{"account": "0123456789abcdef", "tool": "claude", "project": "demo",
                  "session": "s-1", "subagent": "", "model": "claude-opus-5-5", "at": now,
                  "input": 1000, "cache_read": 5000, "cache_write": 100, "output": 200,
                  "calls": 2, "direct": 3}],
        "limits": [{"account": "0123456789abcdef", "tool": "claude", "window": "seven_day",
                    "used_permille": 420, "resets_at": now + 86_400, "observed_at": now}],
        "unknown": [{"tool": "codex", "version": "9.9.9"}]
    })
}

#[tokio::test]
async fn usage_is_off_until_it_is_switched_on() {
    let (app, state) = app();
    let settings = host_settings(&app).await;
    assert_eq!(settings["enabled"], false);
    assert!(settings.get("salt").is_none());
    let now = crate::store::now();
    assert_eq!(
        post(&app, TOKEN_HOST, &report(now)).await,
        StatusCode::FORBIDDEN
    );
    state.store.set_usage(true, None);
    let settings = host_settings(&app).await;
    let salt = settings["salt"].as_str().unwrap().to_string();
    assert!(salt.len() >= 32);
    assert_eq!(host_settings(&app).await["salt"], salt.as_str());
    assert_eq!(post(&app, TOKEN, &report(now)).await, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_report_is_read_back_by_every_session_and_twice_changes_nothing() {
    let (app, state) = app();
    state.store.set_usage(true, None);
    let now = crate::store::now();
    for _ in 0..2 {
        assert_eq!(post(&app, TOKEN_HOST, &report(now)).await, StatusCode::OK);
    }
    let usage = get(&app, "/v1/usage?by=machine", TOKEN).await;
    assert_eq!(usage["version"], 1);
    assert_eq!(usage["rows"][0]["key"], "mac");
    assert_eq!(usage["total"]["input"], 1000);
    assert_eq!(usage["total"]["direct"], 3);
    assert_eq!(usage["limits"][0]["used_percent"], 42.0);
    let stats = get(&app, "/v1/stats?since=7d", TOKEN_MAC).await;
    assert_eq!(stats["version"], 1);
    assert_eq!(stats["usage"]["total"]["output"], 200);
    assert!(stats["messages"]["asks"].is_i64());
    let review = get(&app, "/v1/review", TOKEN).await;
    assert!(
        review["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["rule"] == "format-not-known"),
        "{review}"
    );
    let text = state.store.scrape(now + 60).unwrap();
    assert!(
        text.contains(r#"chappe_usage_tokens_total{tool="claude",machine="mac",project="demo",model="claude-opus-5-5",class="input"} 1000"#),
        "{text}"
    );
    let hosts = serde_json::to_string(&state.store.hosts(now).unwrap()).unwrap();
    assert!(hosts.contains("format not known, version 9.9.9"), "{hosts}");
    assert_eq!(
        call(&app, api("GET", "/v1/usage", None, None)).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(&app, api("GET", "/v1/usage?by=nonsense", Some(TOKEN), None))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn a_report_holds_counters_and_identifiers_only() {
    let (app, state) = app();
    state.store.set_usage(true, None);
    let now = crate::store::now();
    let mut text = report(now);
    text["rows"][0]["prompt"] = json!("please do this");
    assert_eq!(
        post(&app, TOKEN_HOST, &text).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    for field in ["session", "model", "project", "subagent", "account"] {
        let mut bad = report(now);
        bad["rows"][0][field] = json!("two words /and/a/path");
        assert_eq!(
            post(&app, TOKEN_HOST, &bad).await,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{field}"
        );
    }
    let mut negative = report(now);
    negative["rows"][0]["input"] = json!(-5);
    assert_eq!(
        post(&app, TOKEN_HOST, &negative).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    // Rows older than the hourly retention are not taken again: their day is rolled up.
    assert_eq!(
        post(&app, TOKEN_HOST, &report(now - 40 * 86_400)).await,
        StatusCode::OK
    );
    assert_eq!(
        get(&app, "/v1/usage?since=90d", TOKEN).await["total"]["input"],
        0
    );
}

#[tokio::test]
async fn a_report_of_many_rows_is_taken() {
    let (app, state) = app();
    state.store.set_usage(true, None);
    let now = crate::store::now();
    let mut large = report(now);
    let row = large["rows"][0].clone();
    large["rows"] = (0..1000)
        .map(|i| {
            let mut row = row.clone();
            row["session"] = json!(format!("s-{i}"));
            row
        })
        .collect();
    assert_eq!(post(&app, TOKEN_HOST, &large).await, StatusCode::OK);
}
