use super::*;

fn parse_str(line: &str) -> Result<Command, String> {
    parse(
        &line
            .split_whitespace()
            .map(str::to_string)
            .collect::<Vec<_>>(),
    )
}

#[test]
fn install_hooks_takes_an_optional_config_dir() {
    assert_eq!(
        parse_str("install-hooks"),
        Ok(Command::InstallHooks { config_dir: None })
    );
    assert_eq!(
        parse_str("install-hooks --config-dir /x/y"),
        Ok(Command::InstallHooks {
            config_dir: Some("/x/y".into())
        })
    );
}

#[test]
fn register_collects_roles_from_repeated_and_comma_separated_flags() {
    let Ok(Command::Register(r)) = parse_str(
        "register --role audio,desktop --role=kernel --project demo --issue=471 --session-id abc --name=Audio",
    ) else {
        panic!("not a register")
    };
    assert_eq!(r.roles, ["audio", "desktop", "kernel"]);
    assert_eq!(
        (
            r.project.as_deref(),
            r.issue.as_deref(),
            r.session_id.as_deref()
        ),
        (Some("demo"), Some("471"), Some("abc"))
    );
    assert_eq!(r.branch, None);
    assert_eq!(r.name.as_deref(), Some("Audio"));
    assert!(!r.ephemeral);
    let Ok(Command::Register(r)) = parse_str("register --role dev --project demo --ephemeral")
    else {
        panic!("not a register")
    };
    assert!(r.ephemeral);
}

#[test]
fn run_splits_its_flags_from_the_command_at_the_double_dash() {
    let Ok(Command::Run(r)) =
        parse_str("run --role dev,audio --project=demo --name Codex -- codex --model x -- --flag")
    else {
        panic!("not a run")
    };
    assert_eq!(r.roles, ["dev", "audio"]);
    assert_eq!(r.project.as_deref(), Some("demo"));
    assert_eq!(r.name.as_deref(), Some("Codex"));
    assert_eq!(r.command, ["codex", "--model", "x", "--", "--flag"]);
    let Ok(Command::Run(bare)) = parse_str("run -- codex") else {
        panic!("not a run")
    };
    assert_eq!(
        (bare.roles.is_empty(), bare.project, bare.name, bare.command),
        (true, None, None, vec!["codex".to_string()])
    );
}

#[test]
fn run_needs_a_command_after_the_double_dash() {
    for line in ["run", "run --role dev", "run --role dev --", "run codex"] {
        assert!(
            parse_str(line).unwrap_err().contains("usage: run"),
            "{line}"
        );
    }
    assert!(
        parse_str("run --bogus x -- codex")
            .unwrap_err()
            .contains("unknown flag")
    );
}

#[test]
fn handle_commands() {
    assert_eq!(
        parse_str("beat --handle audio-1a2b"),
        Ok(Command::Beat {
            handle: Some("audio-1a2b".into())
        })
    );
    assert_eq!(
        parse_str("leave"),
        Ok(Command::Leave {
            handle: None,
            subagent: false
        })
    );
    assert_eq!(
        parse_str("leave --subagent"),
        Ok(Command::Leave {
            handle: None,
            subagent: true
        })
    );
    assert_eq!(
        parse_str("who --project p --role r"),
        Ok(Command::Who {
            project: Some("p".into()),
            role: Some("r".into()),
            branch: None,
        })
    );
    assert_eq!(
        parse_str("who --project p --branch feat/x"),
        Ok(Command::Who {
            project: Some("p".into()),
            role: None,
            branch: Some("feat/x".into()),
        })
    );
}

#[test]
fn topic_commands() {
    assert_eq!(
        parse_str("topic create audio-driver --about driver --handle audio-1a2b"),
        Ok(Command::TopicCreate {
            name: "audio-driver".into(),
            about: Some("driver".into()),
            handle: Some("audio-1a2b".into())
        })
    );
    assert_eq!(
        parse_str("topic create x"),
        Ok(Command::TopicCreate {
            name: "x".into(),
            about: None,
            handle: None
        })
    );
    assert_eq!(
        parse_str("topics --project demo"),
        Ok(Command::Topics {
            project: Some("demo".into()),
            all: false
        })
    );
    assert_eq!(
        parse_str("topics --all"),
        Ok(Command::Topics {
            project: None,
            all: true
        })
    );
    assert!(parse_str("topic").unwrap_err().contains("usage"));
    assert!(parse_str("topic delete x").unwrap_err().contains("usage"));
    assert!(
        parse_str("topic create --about x")
            .unwrap_err()
            .contains("usage")
    );
    assert!(
        parse_str("topic create x --role r")
            .unwrap_err()
            .contains("unknown flag")
    );
}

#[test]
fn message_commands_collect_their_fields() {
    let Ok(Command::Message(m)) = parse_str(
        "ask --to @audio --what x --why y --expect z --by 30m --topic audio-driver --handle b-1 --send",
    ) else {
        panic!("not a message")
    };
    assert_eq!(m.kind, "ask");
    assert_eq!(
        (m.to.as_deref(), m.by.as_deref(), m.topic.as_deref()),
        (Some("@audio"), Some("30m"), Some("audio-driver"))
    );
    assert!(m.send);
    let Ok(Command::Message(a)) = parse_str("answer --ask #12 --result ok") else {
        panic!()
    };
    assert_eq!(
        (a.ask, a.result.as_deref(), a.send),
        (Some(12), Some("ok"), false)
    );
    assert_eq!(
        parse_str("inbox --handle b-1"),
        Ok(Command::Inbox {
            handle: Some("b-1".into())
        })
    );
    assert!(
        parse_str("answer --ask abc --result x")
            .unwrap_err()
            .contains("--ask")
    );
    assert!(
        parse_str("announce --nope x")
            .unwrap_err()
            .contains("unknown flag")
    );
    assert!(
        parse_str("announce --what")
            .unwrap_err()
            .contains("needs a value")
    );
}

#[test]
fn take_names_the_pull_request_and_optionally_which_notice() {
    assert_eq!(
        parse_str("take --pull acme/app#7"),
        Ok(Command::Take {
            handle: None,
            pull: Some("acme/app#7".into()),
            head: None,
            reason: None,
        })
    );
    assert_eq!(
        parse_str("take --pull acme/app#7 --head 0123 --reason checks-red --handle dev-1"),
        Ok(Command::Take {
            handle: Some("dev-1".into()),
            pull: Some("acme/app#7".into()),
            head: Some("0123".into()),
            reason: Some("checks-red".into()),
        })
    );
    assert!(parse_str("take --pull acme/app#7 --to x").is_err());
}

#[test]
fn a_reply_names_the_thread_and_the_text() {
    assert_eq!(
        parse(&[
            "reply".into(),
            "--thread".into(),
            "#12".into(),
            "--text".into(),
            "yes, tagged".into(),
            "--handle=dev-1".into()
        ]),
        Ok(Command::Reply {
            handle: Some("dev-1".into()),
            thread: Some(12),
            text: Some("yes, tagged".into()),
        })
    );
    assert!(parse_str("reply --thread x --text y").is_err());
    assert!(parse_str("reply --thread 1 --to x").is_err());
}

#[test]
fn a_stewards_notice_names_the_pull_request_its_head_and_the_reason() {
    let Ok(Command::Message(m)) = parse_str(
        "notice --to dev-1 --what x --why y --pull acme/app#7 --head 0123abcd --reason checks-red",
    ) else {
        panic!("not a message")
    };
    assert_eq!(
        (m.pull.as_deref(), m.head.as_deref(), m.reason.as_deref()),
        (Some("acme/app#7"), Some("0123abcd"), Some("checks-red"))
    );
}

#[test]
fn an_approval_request_names_the_action_the_target_and_the_commit() {
    let Ok(Command::Message(m)) = parse_str(
        "approve --action merge --target acme/app#7 --why green --head 0123abcd --by 30m",
    ) else {
        panic!("not a message")
    };
    assert_eq!(m.kind, "approve");
    assert_eq!(
        (m.action.as_deref(), m.target.as_deref(), m.head.as_deref()),
        (Some("merge"), Some("acme/app#7"), Some("0123abcd"))
    );
}

#[test]
fn the_kinds_are_the_closed_list_of_the_design() {
    assert_eq!(
        KINDS,
        ["announce", "ask", "answer", "notice", "owner", "approve"]
    );
}

#[test]
fn help() {
    for h in ["help", "--help", "-h"] {
        assert_eq!(parse_str(h), Ok(Command::Help));
    }
}

#[test]
fn sent_selects_one_ask_or_recent_asks() {
    assert_eq!(
        parse_str("sent --id 429"),
        Ok(Command::Sent {
            handle: None,
            id: Some(429),
        })
    );
    assert_eq!(
        parse_str("sent"),
        Ok(Command::Sent {
            handle: None,
            id: None,
        })
    );
}

#[test]
fn mistakes_are_reported() {
    assert!(parse_str("").is_err());
    assert!(parse_str("greet").unwrap_err().contains("unknown command"));
    assert!(
        parse_str("beat --nope x")
            .unwrap_err()
            .contains("unknown flag --nope")
    );
    assert!(
        parse_str("beat --handle")
            .unwrap_err()
            .contains("needs a value")
    );
    assert!(
        parse_str("beat now")
            .unwrap_err()
            .contains("unexpected argument")
    );
    assert!(
        parse_str("who --project a --project b")
            .unwrap_err()
            .contains("more than once")
    );
    assert!(
        parse_str("beat --role x")
            .unwrap_err()
            .contains("unknown flag --role")
    );
}

#[test]
fn there_is_no_way_to_post_a_greeting_or_a_progress_report() {
    // The design closes the list of occasions: no greetings, thanks,
    // acknowledgements or progress reports, in any stage.
    for c in [
        "say", "post", "send", "hello", "thanks", "ack", "status", "progress",
    ] {
        assert!(parse_str(c).is_err(), "{c} must not exist");
    }
}

#[test]
fn lease_quiet_and_watch_read_their_words_and_flags() {
    let Ok(Command::Lease(l)) = parse_str("lease exclusive host:box --for 30m --wait 1h") else {
        panic!("not a lease")
    };
    assert_eq!(
        (l.action.as_str(), l.resource.as_deref()),
        ("exclusive", Some("host:box"))
    );
    assert_eq!(
        (l.held_for.as_deref(), l.wait.as_deref()),
        (Some("30m"), Some("1h"))
    );
    assert!(matches!(
        parse_str("lease list --project demo"),
        Ok(Command::Lease(_))
    ));
    assert!(parse_str("lease exclusive").is_err());
    let Ok(Command::Quiet(q)) = parse_str("quiet host:box --by 15m --why restart") else {
        panic!("not a quiet")
    };
    assert_eq!(
        (q.word.as_str(), q.by.as_deref()),
        ("host:box", Some("15m"))
    );
    let Ok(Command::Quiet(q)) = parse_str("quiet busy 3 --for 30m") else {
        panic!("not a quiet answer")
    };
    assert_eq!((q.word.as_str(), q.id), ("busy", Some(3)));
    let Ok(Command::Quiet(q)) = parse_str("quiet ready") else {
        panic!("not a quiet answer")
    };
    assert_eq!(q.id, None);
    assert!(matches!(
        parse_str("watch acme/demo#7"),
        Ok(Command::Watch { pull, .. }) if pull == "acme/demo#7"
    ));
    assert!(parse_str("watch").is_err());
}
