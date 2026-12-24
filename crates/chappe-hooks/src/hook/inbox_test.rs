use std::sync::Arc;

use super::*;
use crate::client::Reply;
use crate::http::FakeHttp;
use std::collections::HashMap;

fn client(fake: &Arc<FakeHttp>) -> Client {
    Client::with_http("http://bus.invalid", "tok".into(), Box::new(fake.clone()))
}

fn hook_env(id: &str, remembered: Option<&str>) -> (Env, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("chappe-hook-{}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let env = Env {
        vars: HashMap::from([
            ("XDG_STATE_HOME".into(), dir.display().to_string()),
            ("CHAPPE_PROJECT".into(), "demo".into()),
            ("CHAPPE_ROLES".into(), "dev".into()),
        ]),
        cwd: None,
    };
    if let Some(handle) = remembered {
        env.remember_handle(id, handle);
    }
    (env, dir)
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
fn a_missing_or_gone_handle_needs_registration() {
    assert!(needs_registration(None, None));
    assert!(needs_registration(
        Some("dev-1"),
        Some(&Reply::Refused {
            status: 410,
            reason: "gone".into(),
        })
    ));
    assert!(!needs_registration(
        Some("dev-1"),
        Some(&Reply::Refused {
            status: 403,
            reason: "forbidden".into(),
        })
    ));
}

#[test]
fn inbox_registers_when_the_handle_is_missing() {
    let id = format!("missing-{}", std::process::id());
    let (env, dir) = hook_env(&id, None);
    let fake = Arc::new(FakeHttp::default().answer(200, r#"{"handle":"dev-2"}"#));
    let mut err = Vec::new();
    let _ = inbox(
        &client(&fake),
        &env,
        &id,
        &json!({}),
        "UserPromptSubmit",
        false,
        RegisterOnInbox {
            tool: Tool::Claude,
            err: &mut err,
        },
    );
    assert_eq!(env.remembered_handle(&id).as_deref(), Some("dev-2"));
    assert_eq!(
        fake.sent()
            .iter()
            .map(|r| r.url.as_str())
            .collect::<Vec<_>>(),
        ["http://bus.invalid/v1/sessions"]
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn inbox_registers_again_when_the_service_says_handle_is_gone() {
    let id = format!("gone-{}", std::process::id());
    let (env, dir) = hook_env(&id, Some("dev-1"));
    let fake = Arc::new(
        FakeHttp::default()
            .answer(410, r#"{"error":"gone"}"#)
            .answer(200, r#"{"handle":"dev-2"}"#),
    );
    let mut err = Vec::new();
    let _ = inbox(
        &client(&fake),
        &env,
        &id,
        &json!({}),
        "UserPromptSubmit",
        false,
        RegisterOnInbox {
            tool: Tool::Claude,
            err: &mut err,
        },
    );
    assert_eq!(env.remembered_handle(&id).as_deref(), Some("dev-2"));
    assert_eq!(
        fake.sent()
            .iter()
            .map(|r| r.url.as_str())
            .collect::<Vec<_>>(),
        [
            "http://bus.invalid/v1/inbox",
            "http://bus.invalid/v1/sessions",
        ]
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_binary_hint_names_an_absolute_path_and_is_empty_without_one() {
    assert_eq!(binary_hint(None), "");
    assert_eq!(binary_hint(Some(std::path::Path::new("chappe"))), "");
    // A path with no drive letter is not absolute on Windows, so the fixture follows the OS.
    let absolute = if cfg!(windows) {
        r"C:\opt\chappe\bin\chappe.exe"
    } else {
        "/opt/chappe/bin/chappe"
    };
    let hint = binary_hint(Some(std::path::Path::new(absolute)));
    assert!(hint.contains(absolute), "{hint}");
}

#[test]
fn the_session_start_briefing_names_the_absolute_binary_path() {
    let id = format!("brief-{}", std::process::id());
    let (env, dir) = hook_env(&id, None);
    let fake = Arc::new(FakeHttp::default().answer(200, r#"{"handle":"dev-2"}"#));
    let mut err = Vec::new();
    let text = start(
        &client(&fake),
        &env,
        &id,
        &json!({}),
        Tool::Claude,
        &mut err,
    )
    .expect("registered");
    let exe = std::env::current_exe().unwrap();
    assert!(exe.is_absolute(), "{}", exe.display());
    assert!(
        text.contains(&exe.display().to_string()),
        "briefing names the binary at {}: {text}",
        exe.display()
    );
    let _ = std::fs::remove_dir_all(dir);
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

#[test]
fn a_subagent_reports_that_it_works_and_that_it_stopped() {
    let table = [
        (
            "PostToolBatch",
            json!({"session_id": "s1", "agent_id": "a1"}),
            Some(("a1", false)),
        ),
        (
            "SubagentStop",
            json!({"session_id": "s1", "agent_id": "a1"}),
            Some(("a1", true)),
        ),
        ("PostToolBatch", json!({"session_id": "s1"}), None),
        (
            "UserPromptSubmit",
            json!({"session_id": "s1", "agent_id": "a1"}),
            None,
        ),
        (
            "SubagentStop",
            json!({"session_id": "s1", "agent_id": "../x"}),
            None,
        ),
    ];
    for (event, payload, want) in table {
        assert_eq!(subagent_of(event, &payload), want, "{event} {payload}");
    }
    let id = format!("sub-{}", std::process::id());
    let (env, dir) = hook_env(&id, Some("dev-1"));
    let fake = Arc::new(FakeHttp::default().answer(204, "").answer(204, ""));
    let bus = client(&fake);
    report_subagent(&bus, &env, &id, "a1", false);
    // A second batch right after the first is not reported again; the end always is.
    report_subagent(&bus, &env, &id, "a1", false);
    report_subagent(&bus, &env, &id, "a1", true);
    let sent = fake.sent();
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(sent[0].url.ends_with("/v1/subagents"), "{sent:?}");
    let _ = std::fs::remove_dir_all(dir);
}
