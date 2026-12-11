use super::*;

#[test]
fn every_webhook_is_logged_with_its_outcome() {
    assert_eq!(
        line("POST", "/hooks/gitea", 200, 4).as_deref(),
        Some("chappe-bus: POST /hooks/gitea -> 200 (4 ms)")
    );
    assert!(line("POST", "/hooks/gitea", 401, 1).is_some());
    assert!(line("POST", "/hooks/github", 404, 1).is_some());
}

#[test]
fn a_failed_request_is_logged_wherever_it_went() {
    assert!(line("POST", "/v1/messages", 422, 2).is_some());
    assert!(line("GET", "/", 503, 2).is_some());
    assert!(line("POST", "/v1/wait", 500, 25_000).is_some());
}

#[test]
fn routine_traffic_is_not_logged() {
    for path in [
        "/healthz",
        "/v1/wait",
        "/v1/inbox",
        "/events",
        "/app.js",
        "/",
    ] {
        assert_eq!(line("GET", path, 200, 1), None, "{path}");
    }
    // A refused host or session poll is a failure, though.
    assert!(line("POST", "/healthz", 500, 1).is_some());
}

#[test]
fn only_the_path_is_logged_never_the_query() {
    let l = line("GET", "/pages?token=secret", 400, 1).unwrap();
    assert!(!l.contains("secret"), "{l}");
    assert!(l.contains("/pages"), "{l}");
}
