use std::sync::Arc;

use super::*;
use crate::http::FakeHttp;

fn client(fake: &Arc<FakeHttp>) -> Client {
    Client::with_http("http://bus.invalid", "tok".into(), Box::new(fake.clone()))
}

fn body(project: Option<&str>) -> InboxBody<'_> {
    InboxBody {
        handle: "dev-1",
        name: None,
        project,
        worktree: None,
        branch: None,
        activity: None,
    }
}

/// The bodies the fake was sent.
fn sent(fake: &FakeHttp) -> Vec<Value> {
    fake.sent()
        .into_iter()
        .filter_map(|r| serde_json::from_str(&r.body?).ok())
        .collect()
}

#[test]
fn an_older_service_that_does_not_know_the_project_is_asked_again_without_it() {
    let refused = "Failed to deserialize the JSON body into the target type: project: unknown field `project`, expected one of `handle`, `name`, `worktree`, `branch`, `activity`";
    let fake = Arc::new(
        FakeHttp::default()
            .answer(422, &format!(r#"{{"error":"{refused}"}}"#))
            .answer(200, r#"{"notes":[],"messages":[]}"#),
    );
    let mut b = body(Some("repo"));
    let (reply, stop) = post_inbox(&client(&fake), &mut b);
    assert!(matches!(reply, Reply::Ok(_)));
    assert!(stop, "the hook stops sending the project");
    assert_eq!(b.project, None);
    assert_eq!(
        sent(&fake),
        [
            json!({"handle": "dev-1", "project": "repo"}),
            json!({"handle": "dev-1"})
        ]
    );
}

#[test]
fn only_a_refused_project_is_asked_again() {
    // A service that takes the project: one ask.
    let fake = Arc::new(FakeHttp::default().answer(200, "{}"));
    let mut b = body(Some("repo"));
    let (reply, stop) = post_inbox(&client(&fake), &mut b);
    assert!(matches!(reply, Reply::Ok(_)) && !stop);
    assert_eq!(sent(&fake).len(), 1);
    // Another refusal, or one without a project sent, is the answer.
    for (project, status, reason) in [
        (Some("repo"), 403, r#"{"error":"not your session"}"#),
        (Some("repo"), 422, r#"{"error":"handle: unknown"}"#),
        (None, 422, r#"{"error":"unknown field `project`"}"#),
    ] {
        let fake = Arc::new(FakeHttp::default().answer(status, reason));
        let mut b = body(project);
        let (reply, stop) = post_inbox(&client(&fake), &mut b);
        assert!(matches!(reply, Reply::Refused { .. }) && !stop, "{reason}");
        assert_eq!(sent(&fake).len(), 1, "{reason}");
    }
}

#[test]
fn a_hook_inside_a_subagent_does_not_take_the_inbox_of_its_session() {
    let table = [
        (json!({"session_id": "s1"}), true),
        (json!({"session_id": "s1", "agent_type": "main"}), true),
        (json!({"session_id": "s1", "agent_id": ""}), true),
        (json!(null), true),
        (json!({"session_id": "s1", "agent_id": "a1b2"}), false),
        (
            json!({"session_id": "s1", "agent_id": "a1b2", "agent_type": "Explore"}),
            false,
        ),
    ];
    for (payload, want) in table {
        assert_eq!(should_deliver(&payload), want, "{payload}");
    }
}
