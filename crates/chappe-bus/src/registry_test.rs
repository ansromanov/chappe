use super::*;

const T0: i64 = 1_800_000_000;

fn store() -> Store {
    Store::open_in_memory().unwrap()
}

fn agent(machine: &str, tool: &str) -> Agent {
    Agent {
        machine: machine.into(),
        tool: tool.into(),
    }
}

fn new(role: &str, project: &str) -> NewSession {
    NewSession {
        roles: vec![role.into()],
        project: project.into(),
        ..NewSession::default()
    }
}

fn devbox() -> Agent {
    agent("host-a", "claude")
}

#[test]
fn state_follows_the_last_signal() {
    let s = |age: i64| state(T0 - age, None, T0);
    assert_eq!(s(0), State::Active);
    assert_eq!(s(ACTIVE_WINDOW_SECS - 1), State::Active);
    assert_eq!(s(ACTIVE_WINDOW_SECS), State::Idle);
    assert_eq!(s(GONE_AFTER_SECS - 1), State::Idle);
    assert_eq!(s(GONE_AFTER_SECS), State::Gone);
}

#[test]
fn an_ephemeral_session_past_its_ttl_is_gone_and_not_picked_for_its_role() {
    let s = store();
    let headless = NewSession {
        ephemeral: true,
        ..new("dev", "demo")
    };
    let run = s.register(&devbox(), headless, T0).unwrap();
    let person = s
        .register(&agent("host-b", "claude"), new("dev", "demo"), T0)
        .unwrap();
    assert!(run.ephemeral && !person.ephemeral);
    let devs = |now: i64| -> Vec<String> {
        let filter = Filter {
            project: Some("demo"),
            role: Some("dev"),
            ..Filter::default()
        };
        let mut handles: Vec<String> = s
            .sessions(filter, now)
            .unwrap()
            .into_iter()
            .map(|x| x.handle)
            .collect();
        handles.sort();
        handles
    };
    let mut both = vec![run.handle.clone(), person.handle.clone()];
    both.sort();
    // Within its time to live it is a session like any other.
    let before = T0 + DEFAULT_EPHEMERAL_TTL_SECS - 1;
    assert_eq!(devs(before), both);
    assert_eq!(run.state(before), State::Idle);
    // After it, only the normal session is picked; the run shows as gone, not ended.
    let after = T0 + DEFAULT_EPHEMERAL_TTL_SECS;
    assert_eq!(devs(after), std::slice::from_ref(&person.handle));
    assert_eq!(run.state(after), State::Gone);
    assert_eq!(person.state(after), State::Idle);
    assert!(!run.ended(after));
    // Its next signal brings it back.
    s.beat(&devbox(), &run.handle, after + 1).unwrap();
    assert_eq!(devs(after + 2), both);
}

#[test]
fn leaving_ends_the_session_at_once() {
    assert_eq!(state(T0, Some(T0), T0), State::Gone);
}

#[test]
fn register_takes_machine_and_tool_from_the_token() {
    let s = store();
    let session = s.register(&devbox(), new("browser", "demo"), T0).unwrap();
    assert_eq!(
        (session.machine.as_str(), session.tool.as_str()),
        ("host-a", "claude")
    );
    assert_eq!(session.agent(), "claude@host-a");
    assert_eq!(session.state(T0), State::Active);
    assert!(session.handle.starts_with("browser-"));
    assert_eq!(session.handle.len(), "browser-".len() + 4);
}

#[test]
fn handles_are_unique() {
    let s = store();
    let handles: std::collections::HashSet<_> = (0..200)
        .map(|i| {
            s.register(
                &devbox(),
                NewSession {
                    name: Some(format!("worker-{i}")),
                    ..new("kernel", "demo")
                },
                T0,
            )
            .unwrap()
            .handle
        })
        .collect();
    assert_eq!(handles.len(), 200);
}

#[test]
fn register_validates_the_fields() {
    let s = store();
    let err = |n: NewSession| s.register(&devbox(), n, T0).unwrap_err().to_string();
    assert!(
        err(NewSession {
            roles: vec![],
            ..new("x", "p")
        })
        .contains("at least one role")
    );
    assert!(err(new("Bad Role", "p")).contains("role"));
    assert!(err(new("a/../b", "p")).contains("role"));
    assert!(err(new("browser", "Studio OS")).contains("project"));
    assert!(
        err(NewSession {
            roles: (0..9).map(|i| format!("r{i}")).collect(),
            ..new("x", "p")
        })
        .contains("at most")
    );
    assert!(
        err(NewSession {
            issue: Some("a\nb".into()),
            ..new("browser", "p")
        })
        .contains("control characters")
    );
    assert!(
        err(NewSession {
            branch: Some("x".repeat(101)),
            ..new("browser", "p")
        })
        .contains("longer than")
    );
    assert!(
        s.sessions(Filter::default(), T0).unwrap().is_empty(),
        "nothing was stored"
    );
}

#[test]
fn roles_are_deduplicated_and_blank_fields_are_absent() {
    let s = store();
    let n = NewSession {
        roles: vec!["audio".into(), " audio ".into(), "desktop".into()],
        issue: Some("  ".into()),
        branch: Some(" main ".into()),
        ..new("x", "demo")
    };
    let session = s.register(&devbox(), n, T0).unwrap();
    assert_eq!(session.roles, ["audio", "desktop"]);
    assert_eq!(
        (session.issue, session.branch.as_deref()),
        (None, Some("main"))
    );
}

#[test]
fn secrets_are_not_stored() {
    let s = store();
    let token = "0123456789abcdef".repeat(4);
    for field in 0..3 {
        let mut n = new("browser", "demo");
        match field {
            0 => n.issue = Some(format!("#1 {token}")),
            1 => n.worktree = Some(format!("/home/x/{token}")),
            _ => n.branch = Some("-----BEGIN OPENSSH PRIVATE KEY-----".into()),
        }
        let err = s.register(&devbox(), n, T0).unwrap_err().to_string();
        assert!(err.contains("looks like a secret"), "{err}");
        assert!(!err.contains(&token), "the error must not echo the value");
    }
    let uuid = NewSession {
        session_id: Some("3f2b8c1e-9d4a-4e7b-a1c2-5d6e7f8a9b0c".into()),
        ..new("browser", "p")
    };
    assert!(
        s.register(&devbox(), uuid, T0).is_ok(),
        "a session id is not a secret"
    );
}

#[test]
fn registering_again_with_the_same_session_id_returns_the_same_record() {
    let s = store();
    let n = |branch: &str| NewSession {
        session_id: Some("sid-1".into()),
        branch: Some(branch.into()),
        ..new("audio", "demo")
    };
    let first = s.register(&devbox(), n("one"), T0).unwrap();
    let second = s.register(&devbox(), n("two"), T0 + 60).unwrap();
    assert_eq!(first.handle, second.handle);
    assert_eq!(
        (second.branch.as_deref(), second.last_seen),
        (Some("two"), T0 + 60)
    );
    assert_eq!(s.sessions(Filter::default(), T0 + 60).unwrap().len(), 1);
    // The same id on another machine is another session.
    let other = s.register(&agent("mac", "claude"), n("one"), T0).unwrap();
    assert_ne!(other.handle, first.handle);
}

#[test]
fn a_session_id_of_an_ended_session_revives_its_handle() {
    let s = store();
    let n = || NewSession {
        session_id: Some("sid-1".into()),
        ..new("audio", "demo")
    };
    let first = s.register(&devbox(), n(), T0).unwrap();
    s.leave(&devbox(), &first.handle, T0 + 1).unwrap();
    let revived = s.register(&devbox(), n(), T0 + 2).unwrap();
    assert_eq!(revived.handle, first.handle);
    assert_eq!(revived.left_at, None);
}

#[test]
fn registering_manually_again_reuses_recent_session_identity() {
    let s = store();
    let n = || NewSession {
        name: Some("worker".into()),
        ..new("audio", "demo")
    };
    let first = s.register(&devbox(), n(), T0).unwrap();
    let second = s.register(&devbox(), n(), T0 + 1).unwrap();
    assert_eq!(second.handle, first.handle);
    assert_eq!(s.sessions(Filter::default(), T0 + 1).unwrap().len(), 1);
}

#[test]
fn two_unnamed_manual_registrations_stay_distinct() {
    let s = store();
    let first = s.register(&devbox(), new("audio", "demo"), T0).unwrap();
    let second = s.register(&devbox(), new("audio", "demo"), T0 + 1).unwrap();
    assert_ne!(second.handle, first.handle);
    assert_eq!(s.sessions(Filter::default(), T0 + 1).unwrap().len(), 2);
}

#[test]
fn beat_keeps_a_session_active_and_reports_the_previous_state() {
    let s = store();
    let h = s
        .register(&devbox(), new("kernel", "demo"), T0)
        .unwrap()
        .handle;
    assert_eq!(s.beat(&devbox(), &h, T0 + 300).unwrap(), State::Active);
    let later = T0 + 300 + ACTIVE_WINDOW_SECS + 1;
    assert_eq!(
        s.sessions(Filter::default(), later).unwrap()[0].state(later),
        State::Idle
    );
    assert_eq!(s.beat(&devbox(), &h, later).unwrap(), State::Idle);
    assert_eq!(
        s.sessions(Filter::default(), later).unwrap()[0].state(later),
        State::Active
    );
}

#[test]
fn a_session_without_signal_becomes_idle_then_disappears() {
    let s = store();
    let h = s
        .register(&devbox(), new("kernel", "demo"), T0)
        .unwrap()
        .handle;
    let idle = T0 + ACTIVE_WINDOW_SECS;
    assert_eq!(
        s.sessions(Filter::default(), idle).unwrap()[0].state(idle),
        State::Idle
    );
    let gone = T0 + GONE_AFTER_SECS;
    assert!(s.sessions(Filter::default(), gone).unwrap().is_empty());
    assert!(
        matches!(s.beat(&devbox(), &h, gone), Err(SessionError::Gone)),
        "no resurrection by a late beat"
    );
}

#[test]
fn leave_removes_the_session_and_is_idempotent() {
    let s = store();
    let h = s
        .register(&devbox(), new("kernel", "demo"), T0)
        .unwrap()
        .handle;
    s.leave(&devbox(), &h, T0 + 5).unwrap();
    s.leave(&devbox(), &h, T0 + 9).unwrap();
    assert!(s.sessions(Filter::default(), T0 + 10).unwrap().is_empty());
    assert!(matches!(
        s.beat(&devbox(), &h, T0 + 10),
        Err(SessionError::Gone)
    ));
}

#[test]
fn only_the_owning_machine_and_tool_may_beat_or_leave() {
    let s = store();
    let h = s
        .register(&devbox(), new("kernel", "demo"), T0)
        .unwrap()
        .handle;
    for other in [agent("mac", "claude"), agent("host-a", "codex")] {
        assert!(matches!(
            s.beat(&other, &h, T0),
            Err(SessionError::Forbidden)
        ));
        assert!(matches!(
            s.leave(&other, &h, T0),
            Err(SessionError::Forbidden)
        ));
    }
    assert_eq!(
        s.sessions(Filter::default(), T0).unwrap().len(),
        1,
        "still there"
    );
    assert!(matches!(
        s.beat(&devbox(), "nope-0000", T0),
        Err(SessionError::NotFound)
    ));
}

#[test]
fn who_filters_by_project_and_role_and_sorts_active_first() {
    let s = store();
    let idle = s.register(&devbox(), new("audio", "demo"), T0).unwrap();
    let active = s
        .register(
            &agent("mac", "codex"),
            NewSession {
                roles: vec!["browser".into(), "audio".into()],
                ..new("x", "demo")
            },
            T0 + 2 * ACTIVE_WINDOW_SECS,
        )
        .unwrap();
    s.register(
        &devbox(),
        new("kernel", "core"),
        T0 + 2 * ACTIVE_WINDOW_SECS,
    )
    .unwrap();
    let now = T0 + 2 * ACTIVE_WINDOW_SECS + 1;

    let studio = s
        .sessions(
            Filter {
                project: Some("demo"),
                ..Filter::default()
            },
            now,
        )
        .unwrap();
    let handles: Vec<_> = studio.iter().map(|x| x.handle.as_str()).collect();
    assert_eq!(handles, [active.handle.as_str(), idle.handle.as_str()]);
    assert_eq!(
        s.sessions(
            Filter {
                role: Some("audio"),
                ..Filter::default()
            },
            now
        )
        .unwrap()
        .len(),
        2
    );
    assert_eq!(
        s.sessions(
            Filter {
                project: Some("core"),
                role: Some("audio"),
                ..Filter::default()
            },
            now
        )
        .unwrap()
        .len(),
        0
    );
    assert_eq!(s.sessions(Filter::default(), now).unwrap().len(), 3);
}

#[test]
fn who_filters_by_branch_exactly() {
    let s = store();
    let on_branch = |branch: &str| NewSession {
        branch: Some(branch.into()),
        ..new("dev", "demo")
    };
    let mine = s.register(&devbox(), on_branch("feat/login"), T0).unwrap();
    s.register(&agent("mac", "codex"), on_branch("feat/login-2"), T0)
        .unwrap();
    s.register(&agent("mac", "codex"), new("dev", "demo"), T0)
        .unwrap();
    let left = s
        .register(&agent("mac", "codex"), on_branch("feat/login"), T0)
        .unwrap();
    s.leave(&agent("mac", "codex"), &left.handle, T0 + 1)
        .unwrap();
    let by = |project: Option<&str>, branch: &str| -> Vec<String> {
        s.sessions(
            Filter {
                project,
                branch: Some(branch),
                ..Filter::default()
            },
            T0 + 2,
        )
        .unwrap()
        .into_iter()
        .map(|x| x.handle)
        .collect()
    };
    assert_eq!(
        by(Some("demo"), "feat/login"),
        std::slice::from_ref(&mine.handle)
    );
    assert_eq!(by(None, "feat/login"), std::slice::from_ref(&mine.handle));
    assert!(by(Some("core"), "feat/login").is_empty(), "another project");
    assert!(by(Some("demo"), "feat/log").is_empty(), "no prefix match");
    assert!(by(Some("demo"), "FEAT/LOGIN").is_empty(), "case matters");
    assert!(by(Some("demo"), "").is_empty());
    // A session that moves to another branch drops out of the old one.
    s.set_place(&devbox(), &mine.handle, None, Some("main"))
        .unwrap();
    assert!(by(Some("demo"), "feat/login").is_empty());
    assert_eq!(by(Some("demo"), "main"), [mine.handle]);
}

#[test]
fn old_records_are_deleted_on_the_next_registration() {
    let s = store();
    let left = s
        .register(&devbox(), new("kernel", "p"), T0)
        .unwrap()
        .handle;
    s.leave(&devbox(), &left, T0).unwrap();
    let expired = s.register(&devbox(), new("audio", "p"), T0).unwrap().handle;
    let count = |s: &Store| -> i64 {
        s.conn()
            .query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(count(&s), 2);
    s.register(&devbox(), new("desktop", "p"), T0 + KEEP_GONE_SECS - 1)
        .unwrap();
    assert_eq!(count(&s), 3, "kept for a week");
    s.register(&devbox(), new("ci", "p"), T0 + KEEP_GONE_SECS + 1)
        .unwrap();
    assert_eq!(count(&s), 2, "the left and the expired record are gone");
    assert!(
        load(&s.conn(), &left).unwrap().is_none() && load(&s.conn(), &expired).unwrap().is_none()
    );
}

#[test]
fn a_session_name_is_stored_cleaned_and_updated() {
    let s = store();
    let named = |name: Option<&str>| NewSession {
        session_id: Some("sid-1".into()),
        name: name.map(str::to_string),
        ..new("audio", "demo")
    };
    let first = s
        .register(&devbox(), named(Some("  Graphics and sound ")), T0)
        .unwrap();
    assert_eq!(first.name.as_deref(), Some("Graphics and sound"));
    // Registering again without a name keeps it; with one, replaces it.
    let again = s.register(&devbox(), named(None), T0 + 1).unwrap();
    assert_eq!(again.name.as_deref(), Some("Graphics and sound"));
    let renamed = s.register(&devbox(), named(Some("Audio")), T0 + 2).unwrap();
    assert_eq!(renamed.name.as_deref(), Some("Audio"));
    s.set_name(&devbox(), &first.handle, "Audio 2", T0 + 3)
        .unwrap();
    s.set_name(&devbox(), &first.handle, "  ", T0 + 4).unwrap();
    let loaded = load(&s.conn(), &first.handle).unwrap().unwrap();
    assert_eq!(
        loaded.name.as_deref(),
        Some("Audio 2"),
        "blank keeps the name"
    );
    assert!(matches!(
        s.set_name(&agent("mac", "claude"), &first.handle, "x", T0),
        Err(SessionError::Forbidden)
    ));
}

#[test]
fn a_bad_session_name_is_refused() {
    let s = store();
    let err = |name: String| {
        s.register(
            &devbox(),
            NewSession {
                name: Some(name),
                ..new("audio", "p")
            },
            T0,
        )
        .unwrap_err()
        .to_string()
    };
    assert!(err("a\nb".into()).contains("control characters"));
    assert!(err("x".repeat(MAX_NAME + 1)).contains("longer than"));
    assert!(err("0123456789abcdef".repeat(4)).contains("secret"));
}

#[test]
fn a_session_says_where_it_is_now() {
    let s = store();
    let h = s.register(&devbox(), new("dev", "p"), T0).unwrap().handle;
    assert!(
        s.set_place(&devbox(), &h, Some("/w/a"), Some("claude/a"))
            .unwrap()
    );
    assert!(
        !s.set_place(&devbox(), &h, Some("/w/a"), Some("claude/a"))
            .unwrap(),
        "nothing changed"
    );
    // An absent value keeps the old one.
    assert!(s.set_place(&devbox(), &h, Some("/w/b"), None).unwrap());
    let loaded = load(&s.conn(), &h).unwrap().unwrap();
    assert_eq!(
        (loaded.worktree.as_deref(), loaded.branch.as_deref()),
        (Some("/w/b"), Some("claude/a"))
    );
    assert!(matches!(
        s.set_place(&agent("mac", "claude"), &h, Some("/x"), None),
        Err(SessionError::Forbidden)
    ));
    assert!(
        s.set_place(&devbox(), &h, Some(&"x".repeat(300)), None)
            .is_err()
    );
}

#[test]
fn a_session_moves_to_the_project_of_the_repository_it_works_in() {
    let s = store();
    let first = NewSession {
        issue: Some("7".into()),
        branch: Some("feat/x".into()),
        ..new("dev", "parent")
    };
    let h = s.register(&devbox(), first, T0).unwrap().handle;
    let before = s.session(&h).unwrap().unwrap();
    assert!(s.set_project(&devbox(), &h, "repo").unwrap());
    assert!(
        !s.set_project(&devbox(), &h, "repo").unwrap(),
        "already there"
    );
    let after = s.session(&h).unwrap().unwrap();
    assert_eq!(after.project, "repo");
    // Nothing else of the session changes.
    assert_eq!(
        Session {
            project: "parent".into(),
            ..after
        },
        before
    );
    // A new project is created, as by a registration.
    assert!(s.nav().unwrap().iter().any(|p| p.name == "repo"));
    // Only the token that registered the session moves it, and only to a valid name.
    assert!(matches!(
        s.set_project(&agent("mac", "claude"), &h, "other"),
        Err(SessionError::Forbidden)
    ));
    for bad in ["", "Repo", "a b", "-x", &"x".repeat(33)] {
        let err = s.set_project(&devbox(), &h, bad).unwrap_err().to_string();
        assert!(err.contains("project: lowercase letters"), "{bad:?}: {err}");
    }
    assert!(!s.nav().unwrap().iter().any(|p| p.name == "other"));
    assert_eq!(s.session(&h).unwrap().unwrap().project, "repo");
}

#[test]
fn registry_adds_no_messages() {
    let s = store();
    s.ensure_projects(&["all".into()]).unwrap();
    let h = s
        .register(&devbox(), new("kernel", "demo"), T0)
        .unwrap()
        .handle;
    s.beat(&devbox(), &h, T0 + 1).unwrap();
    s.leave(&devbox(), &h, T0 + 2).unwrap();
    assert!(s.recent_messages("all", "general", 10).unwrap().is_empty());
    assert_eq!(s.nav().unwrap()[0].topics[0].messages, 0);
}

#[test]
fn the_sidebar_counts_the_live_sessions_of_each_project_and_carries_the_quiet_window() {
    let mut s = store();
    s.set_quiet_after(3 * 86_400);
    s.ensure_projects(&["all".into(), "lab".into()]).unwrap();
    let now = crate::store::now();
    let h = s
        .register(&devbox(), new("kernel", "demo"), now)
        .unwrap()
        .handle;
    s.register(&devbox(), new("audio", "demo"), now).unwrap();
    let live = |s: &Store, name: &str| {
        s.nav()
            .unwrap()
            .iter()
            .find(|p| p.name == name)
            .unwrap()
            .live_sessions
    };
    assert_eq!(live(&s, "demo"), 2);
    assert_eq!(live(&s, "lab"), 0);
    s.leave(&devbox(), &h, now).unwrap();
    assert_eq!(live(&s, "demo"), 1, "an ended session is not live");
    let nav = s.nav().unwrap();
    assert_eq!(nav.quiet_after_secs, 3 * 86_400);
    assert!(nav.now >= now);
}

fn bot() -> Agent {
    agent("ci", "lineworker")
}

/// Every session, the stewards too.
fn everyone() -> Filter<'static> {
    Filter {
        include_stewards: true,
        ..Filter::default()
    }
}

fn stewards() -> Store {
    let mut s = store();
    s.set_steward_tools(&["lineworker".into()], T0).unwrap();
    s
}

#[test]
fn only_a_tool_listed_as_a_steward_may_register_the_steward_role() {
    let s = stewards();
    match s.register(&devbox(), new("steward", "demo"), T0) {
        Err(SessionError::NotAllowed(why)) => assert!(why.contains("steward"), "{why}"),
        other => panic!("an ordinary agent became a steward: {other:?}"),
    }
    assert!(
        s.sessions(everyone(), T0).unwrap().is_empty(),
        "nothing is stored"
    );
    // Without the list nobody is a steward, the bot included.
    match store().register(&bot(), new("steward", "demo"), T0) {
        Err(SessionError::NotAllowed(_)) => {}
        other => panic!("{other:?}"),
    }
    let mixed = NewSession {
        roles: vec!["steward".into(), "dev".into()],
        ..new("x", "demo")
    };
    assert!(matches!(
        s.register(&bot(), mixed, T0),
        Err(SessionError::Invalid(_))
    ));
    let steward = s.register(&bot(), new("steward", "demo"), T0).unwrap();
    assert!(steward.steward);
    // The bot may also work as an ordinary session, under the ordinary rules.
    let plain = s.register(&bot(), new("dev", "demo"), T0).unwrap();
    assert!(!plain.steward);
}

#[test]
fn a_steward_session_does_not_expire_while_its_token_is_valid() {
    let s = stewards();
    s.sync_tokens(&[crate::store::TokenEntry {
        name: "ci.lineworker".into(),
        machine: "ci".into(),
        tool: "lineworker".into(),
        hash: [7; 32],
    }])
    .unwrap();
    let steward = s.register(&bot(), new("steward", "demo"), T0).unwrap();
    let later = T0 + 10 * GONE_AFTER_SECS;
    // Other registrations clean up old records; the steward stays.
    s.register(&devbox(), new("dev", "demo"), later).unwrap();
    let listed = s.sessions(everyone(), later).unwrap();
    let found = listed.iter().find(|x| x.handle == steward.handle).unwrap();
    assert_eq!(found.state(later), State::Idle);
    assert!(!found.ended(later));
    assert_eq!(s.beat(&bot(), &steward.handle, later).unwrap(), State::Idle);
    // The host daemon finds no process for it: that does not end a steward.
    let mut none = std::collections::HashMap::new();
    none.insert("lineworker".to_string(), Vec::<String>::new());
    s.note_processes(&agent("ci", "host"), &none, later)
        .unwrap();
    let much_later = later + 3 * PROCESS_GONE_AFTER_SECS;
    assert!(
        s.sessions(everyone(), much_later)
            .unwrap()
            .iter()
            .any(|x| x.handle == steward.handle)
    );
    // Its token is withdrawn: the steward session ends with it.
    s.sync_tokens(&[]).unwrap();
    assert!(
        !s.sessions(everyone(), much_later)
            .unwrap()
            .iter()
            .any(|x| x.handle == steward.handle)
    );
}

#[test]
fn a_new_steward_session_ends_the_old_one_of_the_same_bot() {
    let s = stewards();
    let old = s.register(&bot(), new("steward", "demo"), T0).unwrap();
    let new_one = s.register(&bot(), new("steward", "core"), T0 + 5).unwrap();
    let live: Vec<String> = s
        .sessions(everyone(), T0 + 6)
        .unwrap()
        .into_iter()
        .map(|x| x.handle)
        .collect();
    assert_eq!(live, [new_one.handle]);
    assert!(matches!(
        s.beat(&bot(), &old.handle, T0 + 6),
        Err(SessionError::Gone)
    ));
}

#[test]
fn a_tool_taken_off_the_steward_list_loses_its_steward_sessions() {
    let mut s = stewards();
    let steward = s.register(&bot(), new("steward", "demo"), T0).unwrap();
    s.set_steward_tools(&[], T0 + 1).unwrap();
    assert!(matches!(
        s.beat(&bot(), &steward.handle, T0 + 2),
        Err(SessionError::Gone)
    ));
}

#[test]
fn stewards_are_listed_only_when_asked_for() {
    let s = stewards();
    s.register(&bot(), new("steward", "demo"), T0).unwrap();
    s.register(&devbox(), new("dev", "demo"), T0).unwrap();
    // Whoever looks for receivers gets no steward without asking for one.
    assert_eq!(s.sessions(Filter::default(), T0).unwrap().len(), 1);
    assert_eq!(s.sessions(everyone(), T0).unwrap().len(), 2);
}

#[test]
fn a_name_given_by_hand_stays_until_it_is_given_by_hand_again() {
    let s = store();
    let by = |name: &str, hand: bool| NewSession {
        session_id: Some("sid-9".into()),
        name: Some(name.into()),
        name_by_hand: hand,
        ..new("dev", "demo")
    };
    let first = s
        .register(&devbox(), by("Bus test (desktop)", true), T0)
        .unwrap();
    // The hook registers again with the title of the tool, and sends it with every inbox call.
    let hook = s
        .register(&devbox(), by("Tool title", false), T0 + 1)
        .unwrap();
    assert_eq!(hook.name.as_deref(), Some("Bus test (desktop)"));
    s.set_name(&devbox(), &first.handle, "Tool title", T0 + 2)
        .unwrap();
    let loaded = load(&s.conn(), &first.handle).unwrap().unwrap();
    assert_eq!(loaded.name.as_deref(), Some("Bus test (desktop)"));
    // By hand again replaces it.
    let again = s.register(&devbox(), by("Renamed", true), T0 + 3).unwrap();
    assert_eq!(again.name.as_deref(), Some("Renamed"));
    // A session never named by hand follows the title of the tool.
    let other = NewSession {
        session_id: Some("sid-10".into()),
        name: Some("A".into()),
        ..new("dev", "demo")
    };
    let o = s.register(&devbox(), other, T0 + 4).unwrap();
    s.set_name(&devbox(), &o.handle, "B", T0 + 5).unwrap();
    assert_eq!(
        load(&s.conn(), &o.handle).unwrap().unwrap().name.as_deref(),
        Some("B")
    );
}

#[test]
fn choose_handle_tries_longer_ids_while_taken() {
    let mut asked = Vec::new();
    let handle = choose_handle(
        "audio",
        |extra| format!("{extra}"),
        |h| -> std::result::Result<bool, ()> {
            asked.push(h.to_string());
            Ok(asked.len() < 7)
        },
    )
    .unwrap();
    assert_eq!(handle, "audio-4");
    assert_eq!(
        asked,
        [
            "audio-0", "audio-1", "audio-2", "audio-3", "audio-4", "audio-4", "audio-4"
        ],
        "the id grows up to four extra digits"
    );
    let failed = choose_handle("audio", |_| "x".into(), |_| Err("down"));
    assert_eq!(failed, Err("down"));
}

#[test]
fn check_owner_needs_the_same_machine_and_tool() {
    let mine = s_for(&devbox());
    assert!(check_owner(Some(mine.clone()), &devbox()).is_ok());
    assert!(matches!(
        check_owner(None, &devbox()),
        Err(SessionError::NotFound)
    ));
    for other in [agent("host-b", "claude"), agent("host-a", "codex")] {
        assert!(matches!(
            check_owner(Some(mine.clone()), &other),
            Err(SessionError::Forbidden)
        ));
    }
}

#[test]
fn the_steward_role_is_for_listed_tools_only() {
    let roles = |r: &str| vec![r.to_string()];
    assert!(!steward_role(&roles("audio"), "claude", false).unwrap());
    assert!(steward_role(&roles(STEWARD), "bot", true).unwrap());
    assert!(matches!(
        steward_role(&roles(STEWARD), "claude", false),
        Err(SessionError::NotAllowed(_))
    ));
}

#[test]
fn sessions_sort_active_first_then_by_latest_signal_then_handle() {
    let at = |handle: &str, last_seen: i64| Session {
        handle: handle.into(),
        last_seen,
        ..s_for(&devbox())
    };
    let mut list = vec![
        at("idle", T0 - ACTIVE_WINDOW_SECS),
        at("b", T0 - 5),
        at("a", T0 - 5),
        at("newest", T0),
    ];
    sort_sessions(&mut list, T0);
    let order: Vec<_> = list.iter().map(|s| s.handle.as_str()).collect();
    assert_eq!(order, ["newest", "a", "b", "idle"]);
}

/// A plain session of `agent`, for the pure functions.
fn s_for(agent: &Agent) -> Session {
    Session {
        handle: "audio-1".into(),
        machine: agent.machine.clone(),
        tool: agent.tool.clone(),
        roles: vec!["audio".into()],
        project: "p".into(),
        issue: None,
        branch: None,
        worktree: None,
        session_id: None,
        transcript: None,
        name: None,
        registered_at: T0,
        last_seen: T0,
        left_at: None,
        process_gone_at: None,
        steward: false,
        activity: None,
        ephemeral: false,
        alive_at: None,
    }
}

fn ends(s: &Store, reason: &str, tool: &str) -> bool {
    let line = format!("chappe_session_ends_total{{reason=\"{reason}\",tool=\"{tool}\"}} 1\n");
    s.metrics().render().contains(&line)
}

#[test]
fn leaving_counts_one_end_with_its_reason_and_tool() {
    let s = store();
    let me = s.register(&devbox(), new("audio", "demo"), T0).unwrap();
    s.leave(&devbox(), &me.handle, T0 + 1).unwrap();
    assert!(ends(&s, "leave", "claude"), "{}", s.metrics().render());
    // Leaving twice is not a second end.
    s.leave(&devbox(), &me.handle, T0 + 2).unwrap();
    assert!(ends(&s, "leave", "claude"), "{}", s.metrics().render());
}

#[test]
fn a_replaced_steward_counts_as_an_end_by_replacement() {
    let s = stewards();
    s.register(&bot(), new("steward", "demo"), T0).unwrap();
    s.register(&bot(), new("steward", "demo"), T0 + 1).unwrap();
    assert!(
        ends(&s, "steward_replace", "lineworker"),
        "{}",
        s.metrics().render()
    );
}

#[test]
fn a_dropped_steward_tool_counts_as_an_end() {
    let mut s = stewards();
    s.register(&bot(), new("steward", "demo"), T0).unwrap();
    s.set_steward_tools(&[], T0 + 1).unwrap();
    assert!(
        ends(&s, "steward_removed", "lineworker"),
        "{}",
        s.metrics().render()
    );
}

#[test]
fn the_end_line_names_who_and_why() {
    let mut ended = s_for(&devbox());
    ended.project = "demo".into();
    let line = end_line(&ended, "leave");
    assert_eq!(
        line,
        "chappe-bus: session ended: handle=audio-1 reason=leave machine=host-a tool=claude project=demo"
    );
}
