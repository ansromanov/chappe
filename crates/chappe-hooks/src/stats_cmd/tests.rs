use serde_json::json;

use super::{limits_of, parse, render};

fn args(text: &str) -> Vec<String> {
    text.split_whitespace().map(String::from).collect()
}

#[test]
fn the_commands_become_read_only_paths() {
    let path = |text: &str| parse(&args(text), Some("demo-claude-1")).map(|r| r.path);
    assert_eq!(path("usage").unwrap(), "/v1/usage?by=session&since=7d");
    assert_eq!(
        path("usage --by model --since 24h --project demo").unwrap(),
        "/v1/usage?by=model&since=24h&project=demo"
    );
    assert_eq!(
        path("stats --session me").unwrap(),
        "/v1/stats?since=7d&session=demo-claude-1"
    );
    assert_eq!(path("review --since 4w").unwrap(), "/v1/review?since=4w");
    assert!(path("usage --by").is_err());
    assert!(path("usage --by x&since=1").is_err());
    assert!(path("review --by model").is_err());
    assert!(parse(&args("stats --session me"), None).is_err());
}

#[test]
fn the_tables_show_numbers_and_leave_unknown_ones_empty() {
    let body = json!({"version": 1, "by": "session", "currency": "EUR",
        "rows": [{"key": "demo-claude-1", "input": 1500, "cache_read": 2_000_000, "cache_write": 0,
                  "output": 10, "total": 2_001_510, "calls": 3, "subagent_tokens": 0, "direct": null,
                  "bus": 2, "weighted": 1.5, "list_price": null, "share_cents": 1234,
                  "weight_assumed": true}],
        "total": {"key": "", "input": 1500, "cache_read": 2_000_000, "cache_write": 0, "output": 10,
                  "total": 2_001_510, "calls": 3, "subagent_tokens": 0, "direct": 4, "bus": 2,
                  "weighted": 1.5, "list_price": 1.5, "share_cents": 1234, "weight_assumed": false},
        "unused": [{"account": "work", "cents": 50}],
        "limits": [{"account": "work", "tool": "claude", "window": "seven_day",
                    "used_percent": 42.5, "resets_at": 0, "observed_at": 0}]});
    let out = render("usage", &body.to_string()).unwrap();
    assert!(
        out.contains("demo-claude-1") && out.contains("2.0M") && out.contains("12.34 EUR"),
        "{out}"
    );
    assert!(out.contains("paid, not used: work 0.50 EUR"), "{out}");
    assert!(out.contains("work claude seven_day 42.5 %"), "{out}");
    assert!(out.contains("*"), "an assumed weight is marked: {out}");
    let review = json!({"version": 1, "findings": []});
    assert_eq!(
        render("review", &review.to_string()).unwrap(),
        "no findings\n"
    );
}

#[test]
fn the_status_line_input_gives_the_limits_and_nothing_else() {
    let input = json!({"session_id": "s", "cwd": "/secret", "rate_limits": {
        "five_hour": {"used_percentage": 23.5, "resets_at": 100},
        "seven_day": {"used_percentage": 40, "resets_at": 200}}});
    let found = limits_of(&input.to_string(), "/home/u/.claude", 50).unwrap();
    assert_eq!(
        found,
        json!({"config_dir": "/home/u/.claude", "observed_at": 50,
               "five_hour": {"used_percentage": 23.5, "resets_at": 100},
               "seven_day": {"used_percentage": 40.0, "resets_at": 200}})
    );
    assert_eq!(limits_of(r#"{"session_id":"s"}"#, "/d", 1), None);
}
