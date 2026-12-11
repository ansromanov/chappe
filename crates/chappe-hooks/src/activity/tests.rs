use super::*;
use serde_json::json;

#[test]
fn a_prompt_starts_a_turn_and_names_no_tool() {
    let a = activity_of("UserPromptSubmit", &json!({"prompt": "secret plans"})).unwrap();
    assert!(a.turn_start);
    assert_eq!(a.tool, None);
    assert!(a.command.is_none() && a.files.is_empty());
}

#[test]
fn a_shell_call_gives_the_tool_and_the_command_only() {
    let payload = json!({"cwd": "/w", "tool_calls": [
        {"tool_name": "Bash", "tool_input": {"command": "cargo test"}, "tool_response": {"stdout": "SECRET OUTPUT"}}
    ]});
    let a = activity_of("PostToolBatch", &payload).unwrap();
    assert_eq!(a.tool.as_deref(), Some("Bash"));
    assert_eq!(a.command.as_deref(), Some("cargo test"));
    assert!(!serde_json::to_string(&a).unwrap().contains("SECRET"));
}

#[test]
fn the_last_call_of_a_batch_is_the_current_tool_and_all_edits_count() {
    let payload = json!({"cwd": "/w/repo", "tool_calls": [
        {"tool_name": "Edit", "tool_input": {"file_path": "/w/repo/src/a.rs"}},
        {"tool_name": "Write", "tool_input": {"file_path": "/elsewhere/b.txt"}},
        {"tool_name": "Read", "tool_input": {"file_path": "/w/repo/src/c.rs"}}
    ]});
    let a = activity_of("PostToolBatch", &payload).unwrap();
    assert_eq!(a.tool.as_deref(), Some("Read"));
    assert_eq!(a.files, ["/w/repo/src/a.rs", "/elsewhere/b.txt"]);
}

#[test]
fn a_single_call_payload_is_understood_too() {
    let payload = json!({"tool_name": "MultiEdit", "tool_input": {"file_path": "x.rs"}});
    let a = activity_of("PostToolBatch", &payload).unwrap();
    assert_eq!(a.tool.as_deref(), Some("MultiEdit"));
    assert_eq!(a.files, ["x.rs"]);
}

#[test]
fn a_payload_of_an_unknown_shape_gives_nothing() {
    assert!(activity_of("PostToolBatch", &json!({"x": 1})).is_none());
    assert!(activity_of("PostToolBatch", &json!(null)).is_none());
    assert!(activity_of("Stop", &json!({})).is_none());
}

#[test]
fn the_command_is_cut_and_env_values_are_not_sent() {
    let cmd = format!(
        "API_KEY=abc123 TOKEN=\"s e\" cargo run -- {}",
        "z".repeat(200)
    );
    let out = redact_command(&cmd);
    assert!(out.starts_with("API_KEY=… TOKEN=… cargo run --"), "{out}");
    assert!(!out.contains("abc123"));
    assert_eq!(out.chars().count(), MAX_COMMAND);
}

#[test]
fn the_value_after_a_secret_flag_or_bearer_is_not_sent() {
    assert_eq!(
        redact_command(
            "curl -H 'Authorization: Bearer abc.def' --token xyz --password=pw https://h/"
        ),
        "curl -H 'Authorization: …' --token … --password=… https://h/"
    );
}

#[test]
fn a_command_is_one_line() {
    assert_eq!(redact_command("ls\n-la"), "ls -la");
}

#[test]
fn credentials_of_urls_users_and_auth_headers_are_not_sent() {
    let out = redact_command(
        "curl -u admin:hunter2 -H 'X-Api-Key: abc' -H \"Cookie: s=1\" https://bob:pw@host/x",
    );
    assert!(
        !out.contains("hunter2") && !out.contains("abc") && !out.contains("s=1"),
        "{out}"
    );
    assert!(!out.contains("bob:pw"), "{out}");
    assert!(out.contains("https://…@host/x"), "{out}");
    assert!(out.contains("-u …"), "{out}");
    assert!(out.contains("'X-Api-Key: …'"), "{out}");
}

#[test]
fn a_flag_u_of_another_command_is_kept() {
    assert_eq!(
        redact_command("git push -u origin main"),
        "git push -u origin main"
    );
}

#[test]
fn the_paths_are_made_relative_to_the_top_of_the_worktree_and_the_repository_is_named() {
    let mut a = ActivityBody {
        files: vec!["/w/repo/src/a.rs".into(), "/elsewhere/b.txt".into()],
        ..ActivityBody::default()
    };
    locate(&mut a, "/w/repo", Some("git@GitHub.com:Acme/core.git"));
    assert_eq!(a.files, ["src/a.rs", "/elsewhere/b.txt"]);
    assert_eq!(a.root.as_deref(), Some("/w/repo"));
    assert_eq!(a.repo.as_deref(), Some("github.com/acme/core"));
    // Nothing edited, nothing to place.
    let mut none = ActivityBody::default();
    locate(&mut none, "/w/repo", Some("x"));
    assert!(none.root.is_none() && none.repo.is_none());
}

#[test]
fn the_remote_is_named_the_same_whatever_its_form() {
    for url in [
        "git@github.com:acme/core.git",
        "https://github.com/acme/core",
        "https://user:ghp_secret@github.com/acme/core.git",
        "ssh://git@github.com:22/acme/core.git",
        "https://GitHub.com/acme/core/",
    ] {
        assert_eq!(
            normalize_remote(url).as_deref(),
            Some("github.com/acme/core"),
            "{url}"
        );
    }
    assert_eq!(normalize_remote(""), None);
    assert_eq!(normalize_remote("/local/path"), None);
}

#[test]
fn windows_paths_become_relative_to_the_root_git_shows() {
    let mut a = ActivityBody {
        files: vec![
            "C:\\w\\repo\\src\\a.rs".into(),
            "\\\\?\\C:\\w\\repo\\b.rs".into(),
        ],
        ..ActivityBody::default()
    };
    locate(&mut a, "C:/w/repo", None);
    assert_eq!(a.files, ["src/a.rs", "b.rs"]);
}
