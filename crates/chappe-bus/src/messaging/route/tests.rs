//! Routing by branch: `--to branch:<project>/<branch>`.

use super::super::*;
use crate::registry::NewSession;

const T0: i64 = 1_800_000_000;
const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

fn agent(machine: &str, tool: &str) -> Agent {
    Agent {
        machine: machine.into(),
        tool: tool.into(),
    }
}

fn dev() -> Agent {
    agent("host-a", "claude")
}

fn mac() -> Agent {
    agent("mac", "codex")
}

fn bot() -> Agent {
    agent("ci", "lineworker")
}

fn store() -> Store {
    let mut s = Store::open_in_memory().unwrap();
    s.ensure_projects(&["all".into(), "demo".into(), "core".into()])
        .unwrap();
    s.set_steward_tools(&["lineworker".into()], T0).unwrap();
    s
}

fn on(s: &Store, a: &Agent, role: &str, project: &str, branch: Option<&str>) -> String {
    let new = NewSession {
        roles: vec![role.into()],
        project: project.into(),
        name: branch.map(|name| name.chars().take(60).collect()),
        branch: branch.map(str::to_string),
        ..NewSession::default()
    };
    s.register(a, new, T0).unwrap().handle
}

fn some(s: &str) -> Option<String> {
    Some(s.to_string())
}

fn notice(from: &str, to: &str) -> Outgoing {
    Outgoing {
        handle: from.into(),
        kind: "notice".into(),
        to: some(to),
        what: some("the schema of the inbox changed"),
        why: some("your branch reads it"),
        ..Outgoing::default()
    }
}

fn err_text(r: Result<Sent>) -> String {
    match r {
        Err(SendError::Invalid(t) | SendError::Refused(t) | SendError::Unavailable(t)) => t,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn handles(sent: &Sent) -> Vec<&str> {
    sent.receivers.iter().map(|r| r.handle.as_str()).collect()
}

#[test]
fn a_notice_to_a_branch_reaches_the_sessions_registered_on_it() {
    let s = store();
    let me = on(&s, &mac(), "audio", "demo", None);
    let author = on(&s, &dev(), "dev", "demo", Some("feat/login"));
    on(&s, &dev(), "dev", "demo", Some("feat/login-2"));
    on(&s, &dev(), "dev", "core", Some("feat/login"));
    let sent = s
        .send(&mac(), notice(&me, "branch:demo/feat/login"), T0)
        .unwrap();
    assert_eq!(handles(&sent), [author.as_str()]);
    assert_eq!(sent.route, Some(BranchRoute::Session));
    let target: String = s
        .conn()
        .query_row("SELECT target FROM messages", [], |r| r.get(0))
        .unwrap();
    assert_eq!(target, "branch:demo/feat/login");
}

#[test]
fn nobody_on_the_branch_or_a_session_gone_sends_it_to_the_owner_and_says_so() {
    let s = store();
    let me = on(&s, &mac(), "audio", "demo", Some("feat/login"));
    let left = on(&s, &dev(), "dev", "demo", Some("feat/gone"));
    s.leave(&dev(), &left, T0 + 1).unwrap();
    for (to, why) in [
        ("branch:demo/feat/nobody", "nobody there"),
        ("branch:demo/feat/gone", "the session left"),
        ("branch:demo/feat/login", "only the sender is there"),
        ("branch:core/feat/login", "a project nobody works in now"),
    ] {
        let what = format!("the inbox changed ({why})");
        let o = Outgoing {
            what: Some(what),
            ..notice(&me, to)
        };
        let sent = s.send(&mac(), o, T0 + 2).unwrap();
        assert!(sent.receivers.is_empty(), "{why}");
        assert_eq!(sent.route, Some(BranchRoute::Owner), "{why}");
        let target: String = s
            .conn()
            .query_row(
                "SELECT target FROM messages WHERE id = ?1",
                [sent.id.unwrap()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(target, OWNER, "{why}");
        // The owner can tell which branch it was meant for.
        assert!(
            sent.text
                .contains(&format!("Meant for: {to}, where nobody works now")),
            "{why}: {}",
            sent.text
        );
    }
    // A project that does not exist is a typo to correct, not a message for the owner.
    let typo = err_text(s.send(&mac(), notice(&me, "branch:dmeo/feat/login"), T0 + 3));
    assert!(typo.contains("no project dmeo"), "{typo}");
    // A session silent for a day is gone too.
    let idle = on(&s, &dev(), "dev", "demo", Some("feat/old"));
    let later = T0 + crate::registry::GONE_AFTER_SECS + 10;
    let me_later = s
        .register(
            &agent("mac2", "codex"),
            NewSession {
                roles: vec!["audio".into()],
                project: "demo".into(),
                ..NewSession::default()
            },
            later,
        )
        .unwrap()
        .handle;
    let sent = s
        .send(
            &agent("mac2", "codex"),
            notice(&me_later, "branch:demo/feat/old"),
            later,
        )
        .unwrap();
    assert_eq!(sent.route, Some(BranchRoute::Owner));
    assert!(!handles(&sent).contains(&idle.as_str()));
}

#[test]
fn two_sessions_on_the_branch_the_one_with_the_latest_signal_gets_it() {
    let s = store();
    let me = on(&s, &mac(), "audio", "demo", None);
    let older = on(&s, &dev(), "dev", "demo", Some("feat/login"));
    let newer = on(
        &s,
        &agent("host-b", "claude"),
        "dev",
        "demo",
        Some("feat/login"),
    );
    s.beat(&agent("host-b", "claude"), &newer, T0 + 5).unwrap();
    let sent = s
        .send(&mac(), notice(&me, "branch:demo/feat/login"), T0 + 6)
        .unwrap();
    assert_eq!(handles(&sent), [newer.as_str()]);
    assert!(!handles(&sent).contains(&older.as_str()));
}

#[test]
fn a_branch_is_counted_in_characters_like_at_registration() {
    let s = store();
    let me = on(&s, &mac(), "audio", "demo", None);
    let branch = format!("feat/{}", "ж".repeat(60));
    let author = on(&s, &dev(), "dev", "demo", Some(&branch));
    let sent = s
        .send(&mac(), notice(&me, &format!("branch:demo/{branch}")), T0)
        .unwrap();
    assert_eq!(handles(&sent), [author.as_str()]);
}

#[test]
fn only_a_branch_address_may_be_long() {
    let s = store();
    let me = on(&s, &mac(), "audio", "demo", None);
    for to in [
        format!("@{}", "a".repeat(45)),
        format!("project:{}", "a".repeat(40)),
    ] {
        let text = err_text(s.send(&mac(), notice(&me, &to), T0));
        assert!(text.contains("40 characters"), "{to}: {text}");
    }
}

#[test]
fn a_dry_run_says_where_it_would_go_and_stores_nothing() {
    let s = store();
    let me = on(&s, &mac(), "audio", "demo", None);
    let dry = Outgoing {
        dry_run: true,
        ..notice(&me, "branch:demo/feat/nobody")
    };
    let sent = s.send(&mac(), dry, T0).unwrap();
    assert_eq!(sent.route, Some(BranchRoute::Owner));
    let stored: i64 = s
        .conn()
        .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
        .unwrap();
    assert_eq!(stored, 0);
}

#[test]
fn only_a_notice_goes_to_a_branch_and_the_address_is_checked() {
    let s = store();
    let me = on(&s, &mac(), "audio", "demo", None);
    let ask = Outgoing {
        handle: me.clone(),
        kind: "ask".into(),
        to: some("branch:demo/feat/login"),
        what: some("x"),
        why: some("y"),
        expect: some("z"),
        by: some("30m"),
        ..Outgoing::default()
    };
    assert!(err_text(s.send(&mac(), ask, T0)).contains("notice"));
    for to in [
        "branch:demo",
        "branch:demo/",
        "branch:/feat/x",
        "branch:Demo/feat/x",
    ] {
        let text = err_text(s.send(&mac(), notice(&me, to), T0));
        assert!(text.contains("branch:"), "{to}: {text}");
    }
    // A long branch name fits.
    let long = format!("branch:demo/feat/{}", "x".repeat(95));
    s.send(&mac(), notice(&me, &long), T0).unwrap();
}

#[test]
fn a_steward_tells_the_author_by_branch_or_the_owner_once_per_key() {
    let s = store();
    let steward = on(&s, &bot(), "steward", "demo", None);
    let author = on(&s, &dev(), "dev", "demo", Some("feat/login"));
    let pull = |to: &str, reason: &str| Outgoing {
        pull: some("acme/app#7"),
        head: some(HEAD),
        reason: some(reason),
        ..notice(&steward, to)
    };
    let sent = s
        .send(&bot(), pull("branch:demo/feat/login", "checks-red"), T0)
        .unwrap();
    assert_eq!(
        (handles(&sent), sent.route),
        (vec![author.as_str()], Some(BranchRoute::Session))
    );
    let again = err_text(s.send(&bot(), pull("branch:demo/feat/login", "checks-red"), T0 + 1));
    assert!(again.contains("one notice per"), "{again}");
    // Nobody on that branch: offered to the project's developers (see `steward/offer.rs`);
    // a hand-over still goes to the owner.
    let offered = s
        .send(
            &bot(),
            pull("branch:demo/feat/nobody", "review-threads"),
            T0 + 2,
        )
        .unwrap();
    assert_eq!(
        (handles(&offered), offered.route),
        (vec![author.as_str()], Some(BranchRoute::Developers))
    );
    let to_owner = s
        .send(
            &bot(),
            pull("branch:demo/feat/nobody", "handed-over"),
            T0 + 3,
        )
        .unwrap();
    assert_eq!(to_owner.route, Some(BranchRoute::Owner));
}

#[test]
fn a_notice_for_a_pull_request_on_another_branch_finds_the_session_of_its_issue_then_the_coordinator()
 {
    let s = store();
    let steward = on(&s, &bot(), "steward", "demo", None);
    let new = |role: &str, branch: &str, issue: Option<&str>| NewSession {
        roles: vec![role.into()],
        project: "demo".into(),
        name: Some(branch.into()),
        branch: Some(branch.into()),
        issue: issue.map(str::to_string),
        ..NewSession::default()
    };
    let author = s
        .register(
            &mac(),
            new("dev", "feat/handover-order-229", Some("229")),
            T0,
        )
        .unwrap()
        .handle;
    let boss = s
        .register(&dev(), new("coordinator", "main", None), T0)
        .unwrap()
        .handle;
    let pull = |to: &str, n: u32| Outgoing {
        pull: some(&format!("acme/app#{n}")),
        head: some(HEAD),
        reason: some("checks-red"),
        ..notice(&steward, to)
    };
    let sent = s
        .send(
            &bot(),
            pull("branch:demo/fix/handover-live-gate-229", 236),
            T0 + 1,
        )
        .unwrap();
    assert_eq!(
        (handles(&sent), sent.route),
        (vec![author.as_str()], Some(BranchRoute::Issue))
    );
    // No issue in the branch, nobody on it: the coordinator, not the owner.
    s.leave(&mac(), &author, T0 + 2).unwrap();
    let sent = s
        .send(&bot(), pull("branch:demo/fix/other-229", 237), T0 + 3)
        .unwrap();
    assert_eq!(
        (handles(&sent), sent.route),
        (vec![boss.as_str()], Some(BranchRoute::Coordinator))
    );
}

#[test]
fn a_branch_notice_reaches_a_coordinator_of_another_project_or_waits_for_one_never_the_owner() {
    let s = store();
    let steward = on(&s, &bot(), "steward", "demo", None);
    let pull = |n: u32, reason: &str| Outgoing {
        pull: some(&format!("acme/app#{n}")),
        head: some(HEAD),
        reason: some(reason),
        ..notice(&steward, "branch:demo/feat/nobody")
    };
    // Nobody live anywhere: queued for the role, not sent to the owner.
    let sent = s.send(&bot(), pull(1, "awaiting-review"), T0 + 1).unwrap();
    assert_eq!(
        (handles(&sent), sent.route),
        (vec![], Some(crate::messaging::BranchRoute::Queued))
    );
    // The next coordinator to register, in any project, is given it, once.
    let boss = on(&s, &mac(), "coordinator", "core", None);
    let items = s.inbox(&mac(), &boss, T0 + 10).unwrap().messages;
    assert_eq!(items.len(), 1);
    assert!(
        items[0].text.contains("nobody works now"),
        "{}",
        items[0].text
    );
    let second = s
        .register(
            &dev(),
            NewSession {
                roles: vec!["coordinator".into()],
                project: "core".into(),
                ..NewSession::default()
            },
            T0 + 20,
        )
        .unwrap()
        .handle;
    assert!(
        s.inbox(&dev(), &second, T0 + 30)
            .unwrap()
            .messages
            .is_empty()
    );
    // Now a coordinator of another project is live: it gets the notice.
    let sent = s.send(&bot(), pull(2, "checks-red"), T0 + 40).unwrap();
    assert_eq!(sent.route, Some(BranchRoute::Coordinator));
    assert_eq!(handles(&sent).len(), 1);
}

#[test]
fn an_address_that_is_not_a_branch_says_nothing_about_routing() {
    let s = store();
    let me = on(&s, &mac(), "audio", "demo", None);
    let author = on(&s, &dev(), "dev", "demo", Some("feat/login"));
    let sent = s.send(&mac(), notice(&me, &author), T0).unwrap();
    assert_eq!(sent.route, None);
}

/// The pure decisions of routing and the budgets, over facts made up in the test.
mod decide {
    use super::super::super::*;
    use super::T0;

    fn session(handle: &str, project: &str, last_seen: i64) -> Session {
        Session {
            handle: handle.into(),
            machine: "host-a".into(),
            tool: "claude".into(),
            roles: vec!["audio".into()],
            project: project.into(),
            issue: None,
            branch: None,
            worktree: None,
            session_id: None,
            transcript: None,
            name: None,
            registered_at: T0,
            last_seen,
            left_at: None,
            process_gone_at: None,
            steward: false,
            activity: None,
            ephemeral: false,
        }
    }

    fn me() -> Session {
        session("audio-1", "demo", T0)
    }

    fn fields(kind: Kind, to: Option<&str>) -> Fields {
        let o = Outgoing {
            handle: "audio-1".into(),
            kind: kind.as_str().into(),
            to: to.map(str::to_string),
            what: Some("x".into()),
            why: Some("y".into()),
            expect: Some("z".into()),
            by: (kind == Kind::Ask).then(|| "30m".into()),
            ask: (kind == Kind::Answer).then_some(7),
            result: (kind == Kind::Answer).then(|| "r".into()),
            ..Outgoing::default()
        };
        let o = match kind {
            Kind::Announce => Outgoing {
                why: None,
                expect: None,
                ..o
            },
            Kind::Notice => Outgoing { expect: None, ..o },
            Kind::Answer => Outgoing {
                what: None,
                why: None,
                expect: None,
                ..o
            },
            _ => o,
        };
        Fields::clean(kind, &o, 2000).unwrap()
    }

    fn facts(sessions: Vec<Session>) -> RouteFacts {
        RouteFacts {
            topic_exists: true,
            sessions,
            ..RouteFacts::default()
        }
    }

    /// A steward's notice about a pull request to `to`.
    fn steward_fields(to: &str) -> Fields {
        Fields {
            pull: Some(super::super::super::steward::PullKey {
                pull: "acme/app#7".into(),
                head: "0123456789abcdef0123456789abcdef01234567".into(),
                reason: "awaiting-review",
            }),
            ..fields(Kind::Notice, Some(to))
        }
    }

    fn handles(r: &Route) -> Vec<&str> {
        r.receivers.iter().map(|s| s.handle.as_str()).collect()
    }

    fn refusal(r: Result<Route>) -> String {
        match r {
            Err(e) => e.to_string(),
            Ok(r) => panic!("routed to {:?}", handles(&r)),
        }
    }

    #[test]
    fn the_address_is_read_from_the_fields() {
        let f = |to| fields(Kind::Notice, Some(to));
        let at = |to| {
            address(Kind::Notice, &me(), &f(to))
                .map(|a| format!("{a:?}"))
                .map_err(|e| e.to_string())
        };
        let ok = |a: Address<'_>| Ok(format!("{a:?}"));
        assert_eq!(at("@kernel"), ok(Address::Role("kernel")));
        assert_eq!(at("project:core"), ok(Address::Project("core")));
        assert_eq!(at("kernel-1"), ok(Address::Handle("kernel-1")));
        assert_eq!(
            at("branch:demo/feat/x"),
            ok(Address::Branch {
                project: "demo",
                branch: "feat/x"
            })
        );
        assert!(at("@Kernel").unwrap_err().contains("@role"));
        assert!(at("@steward").unwrap_err().contains("stewards are bots"));
        assert!(at("audio-1").unwrap_err().contains("to yourself"));
        assert!(
            at("branch:demo")
                .unwrap_err()
                .contains("branch:<project>/<branch>")
        );
        let ask = fields(Kind::Ask, Some("branch:demo/feat/x"));
        assert!(address(Kind::Ask, &me(), &ask).is_err(), "a notice only");
        assert_eq!(
            address(Kind::Announce, &me(), &fields(Kind::Announce, None)).unwrap(),
            Address::All
        );
        assert_eq!(
            address(Kind::Answer, &me(), &fields(Kind::Answer, None)).unwrap(),
            Address::Answer(7)
        );
    }

    #[test]
    fn a_missing_topic_is_refused_before_a_bad_address() {
        let f = fields(Kind::Notice, Some("audio-1"));
        let no_topic = RouteFacts::default();
        assert!(
            refusal(decide_route(Kind::Notice, &me(), &f, &no_topic, T0))
                .contains("no topic general in demo")
        );
        let answer = fields(Kind::Answer, None);
        assert!(
            refusal(decide_route(Kind::Answer, &me(), &answer, &no_topic, T0))
                .contains("there is no message #7"),
            "an answer goes to the topic of its ask"
        );
    }

    #[test]
    fn an_announcement_goes_to_everyone_else() {
        let f = fields(Kind::Announce, None);
        let all = facts(vec![me(), session("kernel-1", "core", T0)]);
        let r = decide_route(Kind::Announce, &me(), &f, &all, T0).unwrap();
        assert_eq!(
            (r.project.as_str(), r.target.as_str(), r.to_handle.clone()),
            ("all", "all", None)
        );
        assert_eq!(handles(&r), ["kernel-1"]);
    }

    #[test]
    fn an_ask_to_a_role_goes_to_the_latest_holder_and_a_notice_to_all() {
        let holders = facts(vec![
            session("kernel-1", "demo", T0 - 50),
            me(),
            session("kernel-2", "demo", T0 - 10),
        ]);
        let ask = decide_route(
            Kind::Ask,
            &me(),
            &fields(Kind::Ask, Some("@kernel")),
            &holders,
            T0,
        )
        .unwrap();
        assert_eq!(
            (handles(&ask), ask.target.as_str()),
            (vec!["kernel-2"], "@kernel")
        );
        assert_eq!(ask.to_handle.as_deref(), Some("kernel-2"));
        let notice = decide_route(
            Kind::Notice,
            &me(),
            &fields(Kind::Notice, Some("@kernel")),
            &holders,
            T0,
        )
        .unwrap();
        assert_eq!(
            (handles(&notice), notice.to_handle.clone()),
            (vec!["kernel-1", "kernel-2"], None)
        );
        let nobody = facts(vec![me()]);
        // Nobody holds the role: kept for the next holder of it in the sender's project.
        let r = decide_route(
            Kind::Ask,
            &me(),
            &fields(Kind::Ask, Some("@kernel")),
            &nobody,
            T0,
        )
        .unwrap();
        assert_eq!(
            (r.branch_route, r.target.as_str(), r.project.as_str()),
            (
                Some(crate::messaging::BranchRoute::Queued),
                "@kernel",
                "demo"
            )
        );
        assert!(r.receivers.is_empty() && r.to_handle.is_none());
    }

    #[test]
    fn a_message_to_an_ended_session_of_the_senders_project_is_queued_for_its_role() {
        let f = fields(Kind::Notice, Some("kernel-1"));
        let ended = Session {
            left_at: Some(T0),
            roles: vec!["kernel".into(), "dev".into()],
            ..session("kernel-1", "demo", T0)
        };
        let with = RouteFacts {
            session: Some(ended),
            ..facts(vec![])
        };
        let r = decide_route(Kind::Notice, &me(), &f, &with, T0 + 1).unwrap();
        assert_eq!(
            (r.branch_route, r.target.as_str(), r.receivers.len()),
            (Some(crate::messaging::BranchRoute::Queued), "@kernel", 0)
        );
    }

    #[test]
    fn an_ask_queued_for_an_ended_handle_keeps_that_handle_as_its_addressee() {
        let f = fields(Kind::Ask, Some("kernel-1"));
        let ended = Session {
            left_at: Some(T0),
            roles: vec!["kernel".into()],
            ..session("kernel-1", "demo", T0)
        };
        let with = RouteFacts {
            session: Some(ended),
            ..facts(vec![])
        };
        let r = decide_route(Kind::Ask, &me(), &f, &with, T0 + 1).unwrap();
        assert_eq!(r.to_handle.as_deref(), Some("kernel-1"));
        assert_eq!(r.target, "@kernel");
    }

    fn ended_with(session_id: Option<&str>, name: Option<&str>) -> Session {
        Session {
            left_at: Some(T0),
            session_id: session_id.map(Into::into),
            name: name.map(Into::into),
            ..session("audio-old", "demo", T0)
        }
    }

    fn forwarded(ended: Session, successors: Vec<Session>) -> RouteFacts {
        RouteFacts {
            session: Some(ended),
            successors,
            ..facts(vec![])
        }
    }

    #[test]
    fn a_message_to_an_ended_session_goes_to_its_live_successor() {
        let f = fields(Kind::Notice, Some("audio-old"));
        let new = Session {
            session_id: Some("sid-1".into()),
            ..session("audio-new", "demo", T0 + 5)
        };
        let with = forwarded(ended_with(Some("sid-1"), None), vec![new]);
        let r = decide_route(Kind::Notice, &me(), &f, &with, T0 + 6).unwrap();
        assert_eq!(
            (r.to_handle.as_deref(), r.branch_route, r.target.as_str()),
            (Some("audio-new"), None, "audio-new")
        );
        assert!(r.note.unwrap().contains("audio-old"));
    }

    #[test]
    fn a_message_to_an_ended_session_of_another_project_goes_to_its_successor() {
        let f = fields(Kind::Notice, Some("audio-old"));
        let ended = Session {
            project: "other".into(),
            ..ended_with(Some("sid-1"), None)
        };
        let new = Session {
            session_id: Some("sid-1".into()),
            ..session("audio-new", "other", T0 + 5)
        };
        let with = forwarded(ended, vec![new]);
        let r = decide_route(Kind::Notice, &me(), &f, &with, T0 + 6).unwrap();
        assert_eq!(r.to_handle.as_deref(), Some("audio-new"));
    }

    #[test]
    fn a_message_to_an_ended_session_of_another_project_without_successor_is_refused() {
        let f = fields(Kind::Notice, Some("audio-old"));
        let ended = Session {
            project: "other".into(),
            ..ended_with(Some("sid-1"), None)
        };
        let stranger = Session {
            session_id: Some("sid-2".into()),
            ..session("audio-new", "other", T0 + 5)
        };
        let with = forwarded(ended, vec![stranger]);
        let r = decide_route(Kind::Notice, &me(), &f, &with, T0 + 6);
        assert!(matches!(r, Err(SendError::Unavailable(_))));
    }

    #[test]
    fn the_sender_is_never_its_own_successor() {
        let f = fields(Kind::Notice, Some("audio-old"));
        let own = Session {
            session_id: Some("sid-1".into()),
            ..me()
        };
        let with = forwarded(ended_with(Some("sid-1"), None), vec![own]);
        let r = decide_route(Kind::Notice, &me(), &f, &with, T0 + 6).unwrap();
        assert_ne!(r.to_handle.as_deref(), Some("audio-1"));
        assert!(r.receivers.is_empty());
    }

    #[test]
    fn the_successor_is_found_by_session_id_else_by_role_and_name() {
        let live = |id: Option<&str>, name: Option<&str>, handle: &str, seen: i64| Session {
            session_id: id.map(Into::into),
            name: name.map(Into::into),
            ..session(handle, "demo", seen)
        };
        let pick = |ended: Session, live: Vec<Session>| {
            successor(&ended, "audio-1", &live).map(|s| s.handle.clone())
        };
        // The session id wins over a newer session of the same name.
        let both = vec![
            live(None, Some("music"), "by-name", T0 + 9),
            live(Some("sid"), None, "by-id", T0 + 1),
        ];
        assert_eq!(
            pick(ended_with(Some("sid"), Some("music")), both),
            Some("by-id".into())
        );
        // Without a session id: same name and a shared role, the latest signal first.
        let named = vec![
            live(None, Some("music"), "old", T0 + 1),
            live(None, Some("music"), "new", T0 + 3),
            live(None, Some("other"), "else", T0 + 9),
        ];
        assert_eq!(
            pick(ended_with(None, Some("music")), named),
            Some("new".into())
        );
        // No identity at all: no successor, however alike the role.
        assert_eq!(
            pick(ended_with(None, None), vec![live(None, None, "x", T0)]),
            None
        );
        // A different session id is another session.
        assert_eq!(
            pick(
                ended_with(Some("a"), None),
                vec![live(Some("b"), None, "x", T0)]
            ),
            None
        );
    }

    #[test]
    fn without_a_successor_the_ended_session_still_waits_in_the_role_queue() {
        let f = fields(Kind::Notice, Some("audio-old"));
        let with = forwarded(ended_with(Some("sid-1"), None), vec![]);
        let r = decide_route(Kind::Notice, &me(), &f, &with, T0 + 6).unwrap();
        assert_eq!(r.branch_route, Some(crate::messaging::BranchRoute::Queued));
    }

    #[test]
    fn an_ended_session_is_queued_for_its_specific_role_whatever_the_order() {
        let target = |roles: &[&str]| {
            let ended = Session {
                left_at: Some(T0),
                roles: roles.iter().map(|r| r.to_string()).collect(),
                ..session("x-1", "demo", T0)
            };
            let with = RouteFacts {
                session: Some(ended),
                ..facts(vec![])
            };
            let f = fields(Kind::Notice, Some("x-1"));
            decide_route(Kind::Notice, &me(), &f, &with, T0 + 1)
                .unwrap()
                .target
        };
        assert_eq!(target(&["dev", "audio"]), "@audio");
        assert_eq!(target(&["dev"]), "@dev");
    }

    #[test]
    fn an_ask_to_a_project_goes_to_its_first_session() {
        let there = facts(vec![
            session("core-1", "core", T0),
            session("core-2", "core", T0 - 5),
        ]);
        let r = decide_route(
            Kind::Ask,
            &me(),
            &fields(Kind::Ask, Some("project:core")),
            &there,
            T0,
        )
        .unwrap();
        assert_eq!(
            (handles(&r), r.target.as_str()),
            (vec!["core-1"], "project:core")
        );
        assert!(
            refusal(decide_route(
                Kind::Ask,
                &me(),
                &fields(Kind::Ask, Some("project:core")),
                &facts(vec![]),
                T0
            ))
            .contains("nobody is working in the project core")
        );
    }

    #[test]
    fn a_message_to_a_handle_needs_a_working_session_that_is_not_a_steward() {
        let f = fields(Kind::Ask, Some("kernel-1"));
        let with = |s: Option<Session>| RouteFacts {
            session: s,
            ..facts(vec![])
        };
        let r = decide_route(
            Kind::Ask,
            &me(),
            &f,
            &with(Some(session("kernel-1", "core", T0))),
            T0,
        )
        .unwrap();
        assert_eq!(
            (handles(&r), r.target.as_str()),
            (vec!["kernel-1"], "kernel-1")
        );
        assert!(
            refusal(decide_route(Kind::Ask, &me(), &f, &with(None), T0))
                .contains("there is no session kernel-1")
        );
        let left = Session {
            left_at: Some(T0),
            ..session("kernel-1", "core", T0)
        };
        assert!(
            refusal(decide_route(Kind::Ask, &me(), &f, &with(Some(left)), T0))
                .contains("has ended")
        );
        let bot = Session {
            steward: true,
            ..session("kernel-1", "core", T0)
        };
        assert!(
            refusal(decide_route(Kind::Ask, &me(), &f, &with(Some(bot)), T0))
                .contains("is a steward")
        );
    }

    #[test]
    fn a_notice_to_a_branch_goes_to_its_session_or_to_the_owner() {
        let f = fields(Kind::Notice, Some("branch:core/feat/x"));
        let on = RouteFacts {
            project_exists: true,
            ..facts(vec![
                session("core-1", "core", T0),
                session("core-2", "core", T0),
            ])
        };
        let r = decide_route(Kind::Notice, &me(), &f, &on, T0).unwrap();
        assert_eq!(
            (handles(&r), r.target.as_str(), r.branch_route),
            (
                vec!["core-1"],
                "branch:core/feat/x",
                Some(BranchRoute::Session)
            )
        );
        let empty = RouteFacts {
            project_exists: true,
            ..facts(vec![])
        };
        let r = decide_route(Kind::Notice, &me(), &f, &empty, T0).unwrap();
        assert_eq!(
            (r.target.as_str(), r.branch_route),
            (OWNER, Some(BranchRoute::Owner))
        );
        assert_eq!(
            r.note.as_deref(),
            Some("Meant for: branch:core/feat/x, where nobody works now")
        );
        assert!(
            refusal(decide_route(Kind::Notice, &me(), &f, &facts(vec![]), T0))
                .contains("there is no project core")
        );
    }

    fn with_role(mut s: Session, role: &str, issue: Option<&str>) -> Session {
        s.roles = vec![role.into()];
        s.issue = issue.map(str::to_string);
        s
    }

    fn branch_facts() -> RouteFacts {
        RouteFacts {
            project_exists: true,
            ..facts(vec![])
        }
    }

    #[test]
    fn the_issue_of_a_branch_is_its_last_number() {
        for (branch, issue) in [
            ("fix/handover-live-gate-229", Some("229")),
            ("feat/handover-order-229", Some("229")),
            ("feat/262-fallback", Some("262")),
            ("feat/login", None),
            ("release/v1", None),
            ("fix/x-1234567890", None),
        ] {
            assert_eq!(branch_issue(branch).as_deref(), issue, "{branch}");
        }
    }

    #[test]
    fn a_notice_to_an_empty_branch_goes_to_the_session_of_its_issue() {
        let f = fields(Kind::Notice, Some("branch:core/fix/live-gate-229"));
        let facts = RouteFacts {
            issue_sessions: vec![
                with_role(session("core-1", "core", T0), "dev", Some("#229")),
                with_role(session("core-2", "core", T0 - 5), "dev", Some("229")),
            ],
            developers: vec![with_role(session("core-3", "core", T0), "dev", None)],
            coordinators: vec![with_role(
                session("core-4", "core", T0),
                "coordinator",
                None,
            )],
            ..branch_facts()
        };
        let r = decide_route(Kind::Notice, &me(), &f, &facts, T0).unwrap();
        assert_eq!(
            (handles(&r), r.target.as_str(), r.branch_route),
            (
                vec!["core-1"],
                "branch:core/fix/live-gate-229",
                Some(BranchRoute::Issue)
            )
        );
        assert!(r.note.as_deref().unwrap().contains("issue 229"));
        // A session on the branch itself comes first.
        let on = RouteFacts {
            sessions: vec![session("core-9", "core", T0)],
            ..facts
        };
        let r = decide_route(Kind::Notice, &me(), &f, &on, T0).unwrap();
        assert_eq!(
            (handles(&r), r.branch_route),
            (vec!["core-9"], Some(BranchRoute::Session))
        );
    }

    #[test]
    fn nobody_on_the_branch_or_the_issue_and_no_developers_the_coordinator_gets_it_not_the_owner() {
        let f = fields(Kind::Notice, Some("branch:core/fix/live-gate-229"));
        let facts = RouteFacts {
            coordinators: vec![
                with_role(session("core-4", "core", T0 - 9), "coordinator", None),
                with_role(session("core-5", "core", T0), "coordinator", None),
            ],
            ..branch_facts()
        };
        let r = decide_route(Kind::Notice, &me(), &f, &facts, T0).unwrap();
        assert_eq!(
            (handles(&r), r.target.as_str(), r.branch_route),
            (
                vec!["core-5"],
                "branch:core/fix/live-gate-229",
                Some(BranchRoute::Coordinator)
            )
        );
        assert!(r.note.as_deref().unwrap().contains("nobody works"));
        // The sender is not its own coordinator.
        let alone = RouteFacts {
            coordinators: vec![with_role(
                session("audio-1", "demo", T0),
                "coordinator",
                None,
            )],
            ..branch_facts()
        };
        let steward = steward_fields("branch:core/fix/live-gate-229");
        let r = decide_route(Kind::Notice, &me(), &steward, &alone, T0).unwrap();
        assert_eq!(r.branch_route, Some(crate::messaging::BranchRoute::Queued));
    }

    #[test]
    fn a_coordinator_of_another_project_takes_it_when_the_project_has_none() {
        let f = fields(Kind::Notice, Some("branch:core/fix/live-gate-229"));
        let other = with_role(session("ops-1", "ops", T0), "coordinator", None);
        let facts = RouteFacts {
            any_coordinators: vec![other.clone()],
            ..branch_facts()
        };
        let r = decide_route(Kind::Notice, &me(), &f, &facts, T0).unwrap();
        assert_eq!(
            (handles(&r), r.target.as_str(), r.branch_route),
            (
                vec!["ops-1"],
                "branch:core/fix/live-gate-229",
                Some(BranchRoute::Coordinator)
            )
        );
        // The project's own coordinator comes first.
        let both = RouteFacts {
            coordinators: vec![with_role(
                session("core-4", "core", T0 - 9),
                "coordinator",
                None,
            )],
            any_coordinators: vec![other],
            ..branch_facts()
        };
        let r = decide_route(Kind::Notice, &me(), &f, &both, T0).unwrap();
        assert_eq!(handles(&r), vec!["core-4"]);
    }

    #[test]
    fn no_coordinator_live_the_notice_is_queued_for_the_role_never_the_owner() {
        let f = steward_fields("branch:core/fix/live-gate-229");
        let r = decide_route(Kind::Notice, &me(), &f, &branch_facts(), T0).unwrap();
        assert_eq!(
            (handles(&r), r.target.as_str(), r.branch_route),
            (
                vec![],
                "@coordinator",
                Some(crate::messaging::BranchRoute::Queued)
            )
        );
        assert!(r.note.as_deref().unwrap().contains("nobody works"));
    }

    #[test]
    fn a_notice_that_is_not_a_stewards_still_ends_at_the_owner() {
        let f = fields(Kind::Notice, Some("branch:core/fix/live-gate-229"));
        let r = decide_route(Kind::Notice, &me(), &f, &branch_facts(), T0).unwrap();
        assert_eq!(r.branch_route, Some(BranchRoute::Owner));
    }

    #[test]
    fn an_answer_goes_to_the_asker_of_an_open_ask_addressed_to_the_sender() {
        let f = fields(Kind::Answer, None);
        let ask = AskRecord {
            kind: Kind::Ask,
            sender: "kernel-1".into(),
            to_handle: Some("audio-1".into()),
            project: "core".into(),
            topic: "build".into(),
            reply_by: Some(T0 + 60),
            wait: false,
            answered: false,
        };
        let with = |ask: AskRecord, asker: Option<Session>| RouteFacts {
            ask: Some(ask),
            session: asker,
            ..RouteFacts::default()
        };
        let asker = Some(session("kernel-1", "core", T0));
        let r = decide_route(
            Kind::Answer,
            &me(),
            &f,
            &with(ask.clone(), asker.clone()),
            T0,
        )
        .unwrap();
        assert_eq!(
            (r.project.as_str(), r.topic.as_str(), r.answers, handles(&r)),
            ("core", "build", Some(7), vec!["kernel-1"])
        );
        let refused = |a: AskRecord, s: Option<Session>| {
            refusal(decide_route(Kind::Answer, &me(), &f, &with(a, s), T0))
        };
        assert!(
            refused(
                AskRecord {
                    kind: Kind::Notice,
                    ..ask.clone()
                },
                asker.clone()
            )
            .contains("is not an ask")
        );
        assert!(
            refused(
                AskRecord {
                    to_handle: None,
                    ..ask.clone()
                },
                asker.clone()
            )
            .contains("not addressed to you")
        );
        assert!(
            refused(
                AskRecord {
                    answered: true,
                    ..ask.clone()
                },
                asker.clone()
            )
            .contains("already answered")
        );
        // A late answer is not dropped: it goes to the asker, marked late.
        let late = decide_route(
            Kind::Answer,
            &me(),
            &f,
            &with(
                AskRecord {
                    reply_by: Some(T0 - 1),
                    ..ask.clone()
                },
                asker.clone(),
            ),
            T0,
        )
        .unwrap();
        assert_eq!(handles(&late), vec!["kernel-1"]);
        assert!(late.note.unwrap().starts_with("Late:"));
        assert_eq!(r.note, None);
        assert!(refused(ask.clone(), None).contains("the asker's session has ended"));
        // An asker that ended without a successor: refused as before.
        let ended = Session {
            left_at: Some(T0 - 1),
            session_id: Some("sid-k".into()),
            ..session("kernel-1", "core", T0 - 2)
        };
        assert!(
            refused(ask.clone(), Some(ended.clone())).contains("the asker's session has ended")
        );
        // With a successor (the same session id, a new handle): the answer goes to it.
        let next = Session {
            session_id: Some("sid-k".into()),
            ..session("kernel-2", "core", T0)
        };
        let forwarded = RouteFacts {
            successors: vec![next],
            ..with(ask, Some(ended))
        };
        let r = decide_route(Kind::Answer, &me(), &f, &forwarded, T0).unwrap();
        assert_eq!(
            (
                r.answers,
                r.target.as_str(),
                r.to_handle.as_deref(),
                handles(&r)
            ),
            (Some(7), "kernel-2", Some("kernel-2"), vec!["kernel-2"])
        );
        assert!(
            r.note
                .unwrap()
                .contains("kernel-1 has ended; forwarded to kernel-2")
        );
        // Late and forwarded: the late line stays the last line.
        let late_fwd = RouteFacts {
            ask: Some(AskRecord {
                reply_by: Some(T0 - 1),
                ..forwarded.ask.clone().unwrap()
            }),
            ..forwarded.clone()
        };
        let r = decide_route(Kind::Answer, &me(), &f, &late_fwd, T0).unwrap();
        let note = r.note.unwrap();
        assert!(note.lines().last().unwrap().starts_with("Late:"), "{note}");
    }

    fn query<'a>(_kind: Kind, r: &'a Route) -> BudgetQuery<'a> {
        budget_query("audio-1", r, "text", T0, DUPLICATE_WINDOW)
    }

    fn route_to(peer: Option<&str>) -> Route {
        Route {
            project: "demo".into(),
            topic: GENERAL.into(),
            target: "kernel-1".into(),
            to_handle: peer.map(str::to_string),
            answers: None,
            receivers: vec![],
            branch_route: None,
            note: None,
            meant_for: None,
        }
    }

    fn code(
        kind: Kind,
        facts: BudgetFacts,
        approvals: Option<ApprovalCounts>,
    ) -> Option<&'static str> {
        let r = route_to(Some("kernel-1"));
        default_budget_refusal(kind, &query(kind, &r), &facts, approvals).map(|(c, _)| c)
    }

    #[test]
    fn the_budget_query_carries_the_windows() {
        let r = route_to(Some("kernel-1"));
        let q = query(Kind::Ask, &r);
        assert_eq!(
            (q.duplicate_since, q.hour_since, q.day_since),
            (T0 - DUPLICATE_WINDOW, T0 - HOUR, T0 - DAY)
        );
    }

    #[test]
    fn the_first_budget_broken_is_the_one_told() {
        let none = BudgetFacts::default();
        assert_eq!(code(Kind::Ask, none, None), None);
        assert_eq!(
            code(
                Kind::Ask,
                BudgetFacts {
                    duplicate: true,
                    sent_in_hour: MAX_PER_HOUR,
                    ..none
                },
                None
            ),
            Some("duplicate")
        );
        assert_eq!(
            code(
                Kind::Ask,
                BudgetFacts {
                    sent_in_hour: MAX_PER_HOUR,
                    asks_in_hour: MAX_ASKS_PER_HOUR,
                    ..none
                },
                None
            ),
            Some("hour")
        );
        assert_eq!(
            code(
                Kind::Ask,
                BudgetFacts {
                    asks_in_hour: MAX_ASKS_PER_HOUR,
                    ..none
                },
                None
            ),
            Some("asks")
        );
        assert_eq!(
            code(
                Kind::Notice,
                BudgetFacts {
                    asks_in_hour: MAX_ASKS_PER_HOUR,
                    ..none
                },
                None
            ),
            None,
            "asks count for an ask"
        );
        let full = ApprovalCounts {
            pending: MAX_PENDING_APPROVALS,
            lately: 0,
        };
        assert_eq!(
            code(Kind::Approve, none, Some(full)),
            Some("approvals-pending")
        );
        assert_eq!(
            code(
                Kind::Approve,
                none,
                Some(ApprovalCounts {
                    pending: 0,
                    lately: MAX_APPROVALS_PER_HOUR
                })
            ),
            Some("approvals-hour")
        );
        assert_eq!(
            code(
                Kind::Announce,
                BudgetFacts {
                    announced_in_day: MAX_ANNOUNCE_PER_TOPIC,
                    ..none
                },
                None
            ),
            Some("announce")
        );
    }

    #[test]
    fn answers_are_exempt_from_the_hour_and_ask_limits() {
        let none = BudgetFacts::default();
        let used_up = BudgetFacts {
            sent_in_hour: MAX_PER_HOUR,
            oldest_in_hour: Some(T0 - 600),
            asks_in_hour: MAX_ASKS_PER_HOUR,
            ..none
        };
        assert_eq!(code(Kind::Ask, used_up, None), Some("hour"));
        assert_eq!(code(Kind::Notice, used_up, None), Some("hour"));
        assert_eq!(code(Kind::Answer, used_up, None), None);
        assert_eq!(
            code(
                Kind::Answer,
                BudgetFacts {
                    duplicate: true,
                    ..used_up
                },
                None
            ),
            Some("duplicate"),
            "the duplicate filter still applies to answers"
        );
        let asks_used_up = BudgetFacts {
            asks_in_hour: MAX_ASKS_PER_HOUR,
            ..none
        };
        assert_eq!(code(Kind::Ask, asks_used_up, None), Some("asks"));
        assert_eq!(code(Kind::Answer, asks_used_up, None), None);
    }

    #[test]
    fn the_hour_budget_says_when_the_next_slot_opens() {
        let r = route_to(None);
        let facts = BudgetFacts {
            sent_in_hour: MAX_PER_HOUR,
            oldest_in_hour: Some(T0 - 600),
            ..BudgetFacts::default()
        };
        let (_, why) =
            default_budget_refusal(Kind::Notice, &query(Kind::Notice, &r), &facts, None).unwrap();
        assert!(
            why.ends_with(&format!("opens at {} UTC", format_hm(T0 - 600 + HOUR))),
            "{why}"
        );
    }

    const MAX_PER_HOUR: i64 = 60;
    const MAX_ASKS_PER_HOUR: i64 = 20;
    const MAX_ANNOUNCE_PER_TOPIC: i64 = 2;
    const DUPLICATE_WINDOW: i64 = 30 * 60;

    /// [`budget_refusal`] with the default budgets.
    fn default_budget_refusal(
        kind: Kind,
        q: &BudgetQuery<'_>,
        facts: &BudgetFacts,
        approvals: Option<ApprovalCounts>,
    ) -> Option<(&'static str, String)> {
        let policy = crate::policy::Policy::default();
        budget_refusal(kind, q, facts, approvals, &Budget::of(&policy, "demo"))
    }
}
