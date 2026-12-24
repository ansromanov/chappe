use super::*;

#[test]
fn the_report_of_a_notice_to_a_branch_says_whether_a_session_or_the_owner_got_it() {
    let row = |route: &str, receivers: Vec<ReceiverRow>| SentRow {
        id: Some(9),
        project: "demo".into(),
        topic: "general".into(),
        text: "x".into(),
        receivers,
        wake: None,
        dry_run: false,
        similar: vec![],
        route: Some(route.into()),
    };
    let owner = sent_report(&row("owner", vec![]), "notice");
    assert!(
        owner.starts_with("sent #9 to the owner in demo/general\n")
            && owner.contains("Nobody works on that branch now"),
        "{owner}"
    );
    let author = || ReceiverRow {
        handle: "dev-1a2b".into(),
        agent: "claude@host-a".into(),
        roles: vec!["dev".into()],
        issue: None,
        active: true,
    };
    let session = sent_report(&row("session", vec![author()]), "notice");
    assert_eq!(session, "sent #9 to dev-1a2b in demo/general\n");
    let offered = sent_report(&row("developers", vec![author()]), "notice");
    assert!(
        offered.starts_with("sent #9 to dev-1a2b in demo/general\n")
            && offered.contains("offered to the project's developers"),
        "{offered}"
    );
}

#[test]
fn a_queued_message_is_never_reported_as_sent_to_the_owner() {
    let row = SentRow {
        id: Some(9),
        project: "demo".into(),
        topic: "general".into(),
        text: "x".into(),
        receivers: vec![],
        wake: None,
        dry_run: false,
        similar: vec![],
        route: Some("queued".into()),
    };
    let report = sent_report(&row, "ask");
    assert!(
        report.starts_with("sent #9 to the next session of that role in demo/general\n")
            && !report.contains("owner"),
        "{report}"
    );
}

#[test]
fn the_report_of_a_take_names_the_pull_request_and_the_commit() {
    let t = TakenRow {
        id: 12,
        pull: "acme/app#7".into(),
        head: "0123456789abcdef0123456789abcdef01234567".into(),
        reason: "checks-red".into(),
    };
    assert_eq!(
        taken_report(&t),
        "took acme/app#7 at 0123456789ab (checks-red, message #12): it is yours now; the others no longer get it"
    );
}

#[test]
fn the_sent_report_shows_ask_state_and_deadline() {
    let row = SentAskRow {
        id: 429,
        to: Some("audio-1a2b".into()),
        state: "delivered".into(),
        at: Some(1_800_000_123),
        reply_by: Some(1_800_001_800),
    };
    assert_eq!(
        sent_asks_report(&[row]),
        "#429 delivered to audio-1a2b at unix 1800000123; deadline unix 1800001800\n"
    );
    assert_eq!(sent_asks_report(&[]), "no recent asks\n");
}

#[test]
fn the_report_of_a_reply_says_who_got_it_and_that_nobody_was_woken() {
    let row = |receivers: &[&str]| RepliedRow {
        id: 31,
        thread: 12,
        receivers: receivers.iter().map(|r| r.to_string()).collect(),
    };
    assert_eq!(
        replied_report(&row(&["dev-1", "dev-2"])),
        "replied in the thread of #12 (message #31): dev-1, dev-2 will see it at their next inbox; nobody is woken"
    );
    assert_eq!(
        replied_report(&row(&[])),
        "replied in the thread of #12 (message #31): no other session works there now; the owner sees it on the page"
    );
}

#[test]
fn the_report_of_a_sent_ask_says_what_became_of_the_wake() {
    let row = |wake: Option<&str>| SentRow {
        id: Some(5),
        project: "demo".into(),
        topic: "general".into(),
        text: "x".into(),
        receivers: vec![ReceiverRow {
            handle: "audio-1a2b".into(),
            agent: "codex@mac".into(),
            roles: vec!["audio".into()],
            issue: None,
            active: false,
        }],
        wake: wake.map(String::from),
        dry_run: false,
        similar: vec![],
        route: None,
    };
    let first = "sent #5 to audio-1a2b in demo/general\n";
    assert_eq!(sent_report(&row(None), "ask"), first);
    let working = sent_report(&row(Some("not_needed")), "ask");
    assert!(
        working.contains("next checkpoint") && !working.contains("end of its turn"),
        "{working}"
    );
    for (wake, says) in [
        ("requested", "the host of its machine was asked to wake it"),
        ("requested", "An open Codex window takes it at once"),
        ("waiter", "delivered now"),
        ("pending", "a wake is already on its way"),
        ("limit", "woken twice in the last hour"),
        ("no_host", "No host daemon is running on its machine"),
        ("cannot_wake", "cannot be reached while idle"),
    ] {
        let report = sent_report(&row(Some(wake)), "ask");
        assert!(
            report.starts_with(first) && report.contains(says),
            "{wake}: {report}"
        );
    }
}

#[test]
fn a_look_before_asking_shows_what_was_answered_before() {
    let row = SentRow {
        route: None,
        id: None,
        project: "p".into(),
        topic: "general".into(),
        text: "x".into(),
        receivers: vec![],
        wake: None,
        dry_run: true,
        similar: vec![SimilarRow {
            id: 16,
            question: "which token opens the PR".into(),
            answer: "EXAMPLE_TOKEN".into(),
        }],
    };
    let out = sent_report(&row, "ask");
    assert!(
        out.contains("This was asked before, and answered:\n  #16 which token opens the PR\n     -> EXAMPLE_TOKEN\n"),
        "{out}"
    );
    assert!(out.find("asked before").unwrap() < out.find("send the same command").unwrap());
}

#[test]
fn query_string() {
    assert_eq!(query(None, None, None), "");
    assert_eq!(query(Some("demo"), None, None), "?project=demo");
    assert_eq!(
        query(Some("a b&c"), Some("x"), None),
        "?project=a%20b%26c&role=x"
    );
    assert_eq!(
        query(Some("demo"), None, Some("feat/x")),
        "?project=demo&branch=feat%2Fx"
    );
}

#[test]
fn who_keeps_only_the_branch_asked_for_even_from_an_old_server() {
    let row = |handle: &str, branch: Option<&str>| Row {
        handle: handle.into(),
        name: None,
        roles: vec!["dev".into()],
        agent: "claude@host-a".into(),
        project: "demo".into(),
        issue: None,
        branch: branch.map(str::to_string),
        state: "active".into(),
        last_seen_secs_ago: 0,
        host_down: false,
        activity: None,
    };
    let rows = vec![
        row("a-1", Some("feat/x")),
        row("b-1", Some("feat/y")),
        row("c-1", None),
    ];
    let kept: Vec<String> = on_branch(rows, Some(" feat/x "))
        .into_iter()
        .map(|r| r.handle)
        .collect();
    assert_eq!(kept, ["a-1"]);
    assert_eq!(on_branch(vec![row("c-1", None)], None).len(), 1);
}

#[test]
fn who_says_when_the_host_of_a_session_is_down() {
    let row = |host_down| Row {
        handle: "a-1".into(),
        name: None,
        roles: vec!["dev".into()],
        agent: "claude@host-a".into(),
        project: "demo".into(),
        issue: None,
        branch: None,
        state: "idle".into(),
        last_seen_secs_ago: 5,
        host_down,
        activity: None,
    };
    assert!(!who_table(&[row(false)]).contains("host down"));
    assert!(who_table(&[row(true)]).contains("idle (host down)"));
}

#[test]
fn who_output_is_aligned() {
    let rows = vec![
        Row {
            handle: "audio-1a2b".into(),
            name: Some("Audio".into()),
            roles: vec!["audio".into(), "desktop".into()],
            agent: "claude@host-a".into(),
            project: "demo".into(),
            issue: None,
            branch: None,
            state: "active".into(),
            last_seen_secs_ago: 5,
            host_down: false,
            activity: None,
        },
        Row {
            handle: "k-1".into(),
            name: None,
            roles: vec!["kernel".into()],
            agent: "codex@mac".into(),
            project: "p".into(),
            issue: Some("#471 svcd".into()),
            branch: Some("fix/x".into()),
            state: "idle".into(),
            last_seen_secs_ago: 7300,
            host_down: false,
            activity: None,
        },
    ];
    let out = who_table(&rows);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines[0],
        "HANDLE      NAME   ROLES          AGENT          PROJECT  BRANCH  ISSUE      STATE   SIGNAL"
    );
    assert_eq!(
        lines[1],
        "audio-1a2b  Audio  audio,desktop  claude@host-a  demo     -       -          active  now"
    );
    assert!(lines[2].ends_with("idle    2h ago"));
    // The branch of a session that has one.
    assert!(lines[2].contains("fix/x   #471 svcd"), "{out}");
    assert_eq!(who_table(&[]), "nobody is registered\n");
}

#[test]
fn the_session_name_comes_from_the_environment_or_the_claude_record() {
    let home = std::env::temp_dir().join(format!("chappe-names-{}", std::process::id()));
    let sessions = home.join(".claude/sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let record = |pid: u32, id: &str, name: &str, at: i64| {
        let v = serde_json::json!({"pid": pid, "sessionId": id, "name": name, "updatedAt": at});
        std::fs::write(sessions.join(format!("{pid}.json")), v.to_string()).unwrap();
    };
    record(1, "sid-1", "Old name", 10);
    record(2, "sid-1", "Graphics and sound", 20);
    record(3, "sid-2", "Other", 5);
    std::fs::write(sessions.join("4.json"), "not json").unwrap();
    let home_dir = home.display().to_string();
    let env = |extra: &[(&str, &str)]| Env {
        vars: [("HOME", home_dir.as_str())]
            .iter()
            .chain(extra)
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        cwd: None,
    };
    let plain = env(&[]);
    assert_eq!(
        plain.session_name(Some("sid-1")).as_deref(),
        Some("Graphics and sound"),
        "the latest record of the session"
    );
    assert_eq!(plain.session_name(Some("nope")), None);
    assert_eq!(plain.session_name(None), None);
    assert_eq!(
        env(&[("CHAPPE_NAME", "  My\tname ")])
            .session_name(Some("sid-1"))
            .as_deref(),
        Some("My name"),
        "the environment wins; whitespace is tidied"
    );
    let long = "é".repeat(100);
    assert_eq!(
        env(&[("CHAPPE_NAME", &long)])
            .session_name(None)
            .unwrap()
            .chars()
            .count(),
        60
    );
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn token_comes_from_the_environment_or_a_file_and_is_trimmed() {
    let dir = std::env::temp_dir().join(format!("chappe-test-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("chappe")).unwrap();
    std::fs::write(dir.join("chappe/token"), "from-file\n").unwrap();
    let env = |pairs: &[(&str, &str)]| Env {
        vars: pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        cwd: None,
    };
    let cfg = dir.display().to_string();
    assert_eq!(
        env(&[("CHAPPE_TOKEN", " from-env\n"), ("XDG_CONFIG_HOME", &cfg)])
            .token()
            .unwrap(),
        "from-env"
    );
    assert_eq!(
        env(&[("XDG_CONFIG_HOME", &cfg)]).token().unwrap(),
        "from-file"
    );
    // A machine has one token per tool: the tool's own file wins when there is one.
    std::fs::write(dir.join("chappe/token.codex"), "codex-token\n").unwrap();
    assert_eq!(
        env(&[("XDG_CONFIG_HOME", &cfg), ("CODEX_THREAD_ID", "t-1")])
            .token()
            .unwrap(),
        "codex-token"
    );
    assert_eq!(
        env(&[("XDG_CONFIG_HOME", &cfg), ("CLAUDECODE", "1")])
            .token()
            .unwrap(),
        "from-file",
        "no file of its own: the plain one"
    );
    std::fs::write(dir.join("chappe/token.claude"), "claude-token\n").unwrap();
    assert_eq!(
        env(&[("XDG_CONFIG_HOME", &cfg), ("CLAUDECODE", "1")])
            .token()
            .unwrap(),
        "claude-token"
    );
    // `agy` puts the conversation id in the environment of its hooks.
    std::fs::write(dir.join("chappe/token.antigravity"), "agy-token\n").unwrap();
    assert_eq!(
        env(&[
            ("XDG_CONFIG_HOME", &cfg),
            ("ANTIGRAVITY_CONVERSATION_ID", "c-1")
        ])
        .token()
        .unwrap(),
        "agy-token"
    );
    let explicit = dir.join("chappe/token").display().to_string();
    assert_eq!(
        env(&[("CHAPPE_TOKEN_FILE", &explicit)]).token().unwrap(),
        "from-file"
    );
    let missing = env(&[("HOME", "/nonexistent")]).token().unwrap_err();
    assert!(missing.contains("no token") && missing.contains("CHAPPE_TOKEN"));
    std::fs::write(dir.join("chappe/token"), "  \n").unwrap();
    assert!(
        env(&[("XDG_CONFIG_HOME", &cfg)])
            .token()
            .unwrap_err()
            .contains("empty")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_session_id_is_the_one_of_the_tool_that_runs_the_command() {
    let env = |pairs: &[(&str, &str)]| Env {
        vars: pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        cwd: None,
    };
    assert_eq!(
        env(&[("CLAUDE_CODE_SESSION_ID", "c-1")]).tool_session_id(),
        Some("c-1")
    );
    assert_eq!(
        env(&[("CODEX_THREAD_ID", "x-1")]).tool_session_id(),
        Some("x-1")
    );
    // Codex started from a Claude Code session has both.
    assert_eq!(
        env(&[
            ("CLAUDE_CODE_SESSION_ID", "c-1"),
            ("CODEX_THREAD_ID", "x-1")
        ])
        .tool_session_id(),
        Some("x-1")
    );
    assert_eq!(env(&[]).tool_session_id(), None);
}

#[test]
fn handle_comes_from_the_flag_or_the_environment() {
    let env = Env {
        vars: [("CHAPPE_HANDLE".to_string(), "env-1".to_string())].into(),
        cwd: None,
    };
    assert_eq!(handle_of(Some("flag-1".into()), &env).unwrap(), "flag-1");
    assert_eq!(handle_of(None, &env).unwrap(), "env-1");
    assert!(
        handle_of(
            None,
            &Env {
                vars: HashMap::new(),
                cwd: None
            }
        )
        .is_err()
    );
}

fn plain_row(handle: &str) -> Row {
    Row {
        handle: handle.into(),
        name: None,
        roles: vec!["dev".into()],
        agent: "claude@host-a".into(),
        project: "demo".into(),
        issue: None,
        branch: None,
        state: "active".into(),
        last_seen_secs_ago: 0,
        host_down: false,
        activity: None,
    }
}

#[test]
fn who_shows_what_a_session_does_only_when_somebody_reports() {
    let mut rows = vec![plain_row("a-1"), plain_row("b-2")];
    assert!(!who_table(&rows).contains("DOING"));
    rows[0].activity = Some(ActivityRow {
        tool: Some("Bash".into()),
        command: Some("cargo test".into()),
        files: vec!["a.rs".into(), "b.rs".into()],
        secs_ago: 40,
    });
    let out = who_table(&rows);
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines[0].ends_with("DOING"), "{out}");
    assert!(lines[1].ends_with("Bash: cargo test, 2 files"), "{out}");
    assert!(lines[2].ends_with("now     -"), "{out}");
}

#[test]
fn an_old_activity_is_not_shown_as_what_the_session_does() {
    let mut rows = vec![plain_row("a-1")];
    rows[0].activity = Some(ActivityRow {
        tool: Some("Edit".into()),
        command: None,
        files: vec!["a.rs".into()],
        secs_ago: 3600,
    });
    assert!(who_table(&rows).lines().nth(1).unwrap().ends_with("-"));
}

#[test]
fn an_older_service_that_does_not_know_manual_registration_flags_is_told_again_without_them() {
    let refused = |status, reason: &str| Reply::Refused {
        status,
        reason: reason.into(),
    };
    assert!(refuses_manual_flags(&refused(
        422,
        "unknown field `name_by_hand`, expected one of `roles`"
    )));
    assert!(refuses_manual_flags(&refused(
        422,
        "unknown field `roles_by_hand`, expected one of `roles`"
    )));
    assert!(refuses_manual_flags(&refused(
        422,
        "unknown field `project_by_hand`, expected one of `roles`"
    )));
    assert!(!refuses_manual_flags(&refused(
        422,
        "role: Bad is not valid"
    )));
    assert!(!refuses_manual_flags(&refused(403, "name_by_hand")));
    assert!(!refuses_manual_flags(&Reply::Ok("{}".into())));
}

#[test]
fn manual_register_marks_roles_and_project_as_given_by_hand() {
    use std::sync::Arc;

    use crate::http::FakeHttp;

    let fake = Arc::new(FakeHttp::default().answer(201, r#"{"handle":"h-1"}"#));
    let client = Client::with_http("http://bus.invalid", "tok".into(), Box::new(fake.clone()));
    let reply = register(
        &client,
        Register {
            roles: vec!["dev".into()],
            project: Some("demo".into()),
            session_id: Some("sid-1".into()),
            roles_by_hand: true,
            project_by_hand: true,
            ..Register::default()
        },
        &Env {
            vars: HashMap::new(),
            cwd: None,
        },
    )
    .unwrap();
    assert!(matches!(reply, Reply::Ok(_)));
    let body: serde_json::Value =
        serde_json::from_str(fake.sent()[0].body.as_deref().unwrap()).unwrap();
    assert_eq!(body["roles_by_hand"], true);
    assert_eq!(body["project_by_hand"], true);
}

#[test]
fn a_register_whose_roles_and_project_were_detected_does_not_pin_them() {
    use std::sync::Arc;

    use crate::http::FakeHttp;

    let fake = Arc::new(FakeHttp::default().answer(201, r#"{"handle":"h-1"}"#));
    let client = Client::with_http("http://bus.invalid", "tok".into(), Box::new(fake.clone()));
    register(
        &client,
        Register {
            roles: vec!["dev".into()],
            project: Some("demo".into()),
            session_id: Some("sid-1".into()),
            ..Register::default()
        },
        &Env {
            vars: HashMap::new(),
            cwd: None,
        },
    )
    .unwrap();
    let body: serde_json::Value =
        serde_json::from_str(fake.sent()[0].body.as_deref().unwrap()).unwrap();
    assert_ne!(body["roles_by_hand"], true);
    assert_ne!(body["project_by_hand"], true);
}

#[test]
fn register_without_name_and_session_id_warns_that_every_call_is_a_new_session() {
    let warning = unnamed_register_warning(None, None).expect("a warning");
    assert!(
        warning.contains("--name") && warning.contains("new session"),
        "{warning}"
    );
    assert_eq!(unnamed_register_warning(Some("audio"), None), None);
    assert_eq!(unnamed_register_warning(None, Some("abc")), None);
}

fn env_of(pairs: &[(&str, &str)]) -> Env {
    Env {
        vars: pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        cwd: None,
    }
}

#[test]
fn register_marks_a_headless_or_flagged_run_ephemeral_and_drops_the_mark_for_an_old_service() {
    use std::sync::Arc;

    use crate::http::FakeHttp;

    let sent = |r: Register, env: Env, fake: Arc<FakeHttp>| {
        let client = Client::with_http("http://bus.invalid", "tok".into(), Box::new(fake.clone()));
        register(&client, r, &env).unwrap();
        fake.sent()
            .iter()
            .map(|req| {
                serde_json::from_str::<serde_json::Value>(req.body.as_deref().unwrap()).unwrap()
            })
            .collect::<Vec<_>>()
    };
    let base = || Register {
        roles: vec!["dev".into()],
        project: Some("demo".into()),
        session_id: Some("sid-1".into()),
        ..Register::default()
    };
    let ok = || Arc::new(FakeHttp::default().answer(201, r#"{"handle":"h-1"}"#));
    let plain = sent(base(), env_of(&[]), ok());
    assert_ne!(plain[0]["ephemeral"], true, "interactive: not sent");
    let flagged = sent(
        Register {
            ephemeral: true,
            ..base()
        },
        env_of(&[]),
        ok(),
    );
    assert_eq!(flagged[0]["ephemeral"], true);
    let headless = sent(
        base(),
        env_of(&[("CLAUDE_CODE_ENTRYPOINT", "sdk-cli")]),
        ok(),
    );
    assert_eq!(headless[0]["ephemeral"], true);
    // A service that does not know the field refuses it: register again without it.
    let old = Arc::new(
        FakeHttp::default()
            .answer(
                422,
                r#"{"error":"Failed to deserialize: unknown field `ephemeral`"}"#,
            )
            .answer(201, r#"{"handle":"h-1"}"#),
    );
    let tries = sent(
        Register {
            ephemeral: true,
            ..base()
        },
        env_of(&[]),
        old,
    );
    assert_eq!(tries.len(), 2);
    assert_ne!(tries[1]["ephemeral"], true);
}

#[test]
fn text_comes_from_standard_input_or_a_file_with_its_quotes_and_lines_intact() {
    let text = "it's \"quoted\" $(here)\nsecond line\n";
    let file = std::env::temp_dir().join(format!("chappe-text-{}", std::process::id()));
    std::fs::write(&file, text).unwrap();
    let line = |args: &[&str]| {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        match args::parse(&args).unwrap() {
            Command::Message(m) => m,
            other => panic!("{other:?}"),
        }
    };
    let m = line(&[
        "notice",
        "--what",
        "-",
        "--why-file",
        file.to_str().unwrap(),
    ]);
    let got = text::resolve_text(m, &mut text.as_bytes()).unwrap();
    assert_eq!(got.what.as_deref(), Some(text));
    assert_eq!(got.why.as_deref(), Some(text));
    std::fs::remove_file(&file).unwrap();
    let twice = line(&["notice", "--what", "-", "--why", "-"]);
    assert!(text::resolve_text(twice, &mut "x".as_bytes()).is_err());
    let both = line(&["answer", "--result", "a", "--result-file", "b"]);
    assert!(text::resolve_text(both, &mut "".as_bytes()).is_err());
}

#[test]
fn a_client_or_daemon_older_than_the_service_is_told_how_to_update() {
    assert!(version::older("0.16.1", "0.17.0"));
    assert!(version::older("0.9.0", "0.10.0"));
    assert!(!version::older("0.17.0", "0.17.0"));
    assert!(!version::older("1.0.0", "0.17.0"));
    assert!(!version::older("nonsense", "0.17.0"));
    let line = version::stale("chappe", "0.1.0", Some("9.0.0")).unwrap();
    assert!(
        line.contains("/install.") && line.contains("0.1.0"),
        "{line}"
    );
    assert!(version::stale("chappe", "9.0.0", None).is_none());
}
