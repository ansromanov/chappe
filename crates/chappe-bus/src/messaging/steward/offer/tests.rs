//! Offering a steward's notice to the project's developers: the pure decisions over facts made
//! up in the test, then the whole path through the store with a clock the test moves.

use super::*;
use crate::registry::NewSession;

const T0: i64 = 1_800_000_000;
const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

fn session(handle: &str, roles: &[&str], last_seen: i64) -> Session {
    Session {
        handle: handle.into(),
        machine: "host-a".into(),
        tool: "claude".into(),
        roles: roles.iter().map(|r| r.to_string()).collect(),
        project: "demo".into(),
        issue: None,
        branch: None,
        worktree: None,
        session_id: None,
        transcript: None,
        name: None,
        registered_at: T0 - 3600,
        last_seen,
        left_at: None,
        process_gone_at: None,
        steward: false,
        activity: None,
        ephemeral: false,
        alive_at: None,
    }
}

fn handles(sessions: &[Session]) -> Vec<&str> {
    sessions.iter().map(|s| s.handle.as_str()).collect()
}

#[test]
fn only_a_red_check_a_stuck_merge_and_review_threads_are_offered() {
    for (reason, offered) in [
        ("checks-red", true),
        ("not-merging", true),
        ("review-threads", true),
        ("awaiting-review", true),
        ("main-red", false),
        ("handed-over", false),
        ("something-else", false),
    ] {
        assert_eq!(offered_to_developers(reason), offered, "{reason}");
    }
}

/// A session silent this long whose process is gone has ended.
const PROCESS_GONE: i64 = crate::registry::PROCESS_GONE_AFTER_SECS;

#[test]
fn the_developers_are_dev_sessions_whose_process_is_alive_the_latest_first_at_most_five() {
    let now = T0;
    let steward = Session {
        steward: true,
        ..session("steward-2", &["dev"], now)
    };
    let left = Session {
        left_at: Some(now - 10),
        ..session("dev-left", &["dev"], now - 10)
    };
    let gone = Session {
        process_gone_at: Some(now - 60),
        ..session("dev-gone", &["dev"], now - PROCESS_GONE)
    };
    let cases: Vec<(&str, Vec<Session>, Vec<&str>)> = vec![
        ("nobody", vec![], vec![]),
        (
            "one",
            vec![session("dev-1", &["dev"], now - 5)],
            vec!["dev-1"],
        ),
        (
            "role dev only",
            vec![
                session("ops-1", &["ops"], now),
                session("dev-1", &["ops", "dev"], now - 1),
            ],
            vec!["dev-1"],
        ),
        ("not a steward", vec![steward], vec![]),
        ("not one that left", vec![left], vec![]),
        ("not one whose process is gone", vec![gone.clone()], vec![]),
        (
            "all active",
            vec![
                session("dev-1", &["dev"], now - 10),
                session("dev-2", &["dev"], now - 20),
            ],
            vec!["dev-1", "dev-2"],
        ),
        (
            "all idle but alive",
            vec![
                session("dev-1", &["dev"], now - 12 * 60),
                session("dev-2", &["dev"], now - 3 * 60),
            ],
            vec!["dev-2", "dev-1"],
        ),
        (
            "idle for hours, process not reported gone",
            vec![session("dev-1", &["dev"], now - 5 * 3600)],
            vec!["dev-1"],
        ),
        (
            "all gone",
            vec![
                gone.clone(),
                Session {
                    left_at: Some(now - 1),
                    ..session("dev-2", &["dev"], now - 1)
                },
            ],
            vec![],
        ),
        (
            "idle with the host finding no process now",
            vec![Session {
                process_gone_at: Some(now - 60),
                ..session("dev-1", &["dev"], now - 10 * 60)
            }],
            vec![],
        ),
        (
            "mixed active, idle, gone, steward, other role",
            vec![
                session("dev-idle", &["dev"], now - 600),
                gone.clone(),
                session("dev-active", &["dev"], now - 5),
                Session {
                    process_gone_at: Some(now - 60),
                    ..session("dev-noproc", &["dev"], now - 600)
                },
                session("ops-1", &["ops"], now),
            ],
            vec!["dev-active", "dev-idle"],
        ),
        (
            "never the sender",
            vec![session("steward-1", &["dev"], now)],
            vec![],
        ),
        (
            "the most recently heard first, then by handle",
            vec![
                session("dev-b", &["dev"], now - 100),
                session("dev-c", &["dev"], now - 5),
                session("dev-a", &["dev"], now - 100),
            ],
            vec!["dev-c", "dev-a", "dev-b"],
        ),
        (
            "at most five",
            (0..7)
                .map(|i| session(&format!("dev-{i}"), &["dev"], now - i))
                .collect(),
            vec!["dev-0", "dev-1", "dev-2", "dev-3", "dev-4"],
        ),
    ];
    for (case, sessions, want) in cases {
        let picked = pick_developers(&sessions, "steward-1", now);
        assert_eq!(handles(&picked), want, "{case}");
    }
    assert_eq!(MAX_DEVS, 5);
}

fn offer(reason: &str, at: i64) -> Offer {
    Offer {
        message_id: 7,
        agent: "lineworker@ci".into(),
        pull: "acme/app#7".into(),
        head: HEAD.into(),
        reason: reason.into(),
        project: "demo".into(),
        topic: "general".into(),
        sender: "steward-1".into(),
        text: "Changed: a check failed".into(),
        at,
        fell_back_at: None,
        take: None,
        meant_for: None,
    }
}

fn take(handle: &str, at: i64) -> PullTake {
    PullTake {
        handle: handle.into(),
        at,
    }
}

type FallbackCase<'a> = (
    &'a str,
    Offer,
    Option<&'a PullTake>,
    Option<&'a Session>,
    i64,
    Fallback,
);

#[test]
fn an_offer_falls_back_to_the_owner_once_when_nobody_took_it_or_the_taker_went_silent() {
    use Fallback::*;
    use FallbackReason::*;
    let at = T0;
    let fell = Offer {
        fell_back_at: Some(at + DEADLINE_SECS),
        ..offer("checks-red", at)
    };
    let alive = session("dev-1", &["dev"], at + 100);
    let left = Session {
        left_at: Some(at + 200),
        ..session("dev-1", &["dev"], at + 200)
    };
    let t = take("dev-1", at + 60);
    let red = || offer("checks-red", at);
    let deadline = at + DEADLINE_SECS;
    let silent_until = at + 100 + CLAIM_SILENT_SECS;
    let cases: Vec<FallbackCase> = vec![
        (
            "deadline not reached",
            red(),
            None,
            None,
            deadline - 1,
            Wait,
        ),
        (
            "deadline reached unclaimed",
            red(),
            None,
            None,
            deadline,
            FallbackToOwner(NobodyTook),
        ),
        (
            "not-merging unclaimed",
            offer("not-merging", at),
            None,
            None,
            deadline,
            FallbackToOwner(NobodyTook),
        ),
        (
            "taken and live",
            red(),
            Some(&t),
            Some(&alive),
            deadline * 4 - at * 3,
            Wait,
        ),
        (
            "taken, the session left",
            offer("review-threads", at),
            Some(&t),
            Some(&left),
            at + 300,
            FallbackToOwner(TakerSilent),
        ),
        (
            "taken, the session is no more",
            red(),
            Some(&t),
            None,
            at + 300,
            FallbackToOwner(TakerSilent),
        ),
        (
            "taken, silent within two hours",
            red(),
            Some(&t),
            Some(&alive),
            silent_until,
            Wait,
        ),
        (
            "taken, silent over two hours",
            red(),
            Some(&t),
            Some(&alive),
            silent_until + 1,
            FallbackToOwner(TakerSilent),
        ),
        (
            "already fell back",
            fell.clone(),
            None,
            None,
            deadline + 900,
            Done,
        ),
        (
            "already fell back, taker silent",
            fell,
            Some(&t),
            None,
            deadline + 900,
            Done,
        ),
        (
            "unclaimed, found days late: still the owner's",
            red(),
            None,
            None,
            at + 3 * DAY,
            FallbackToOwner(NobodyTook),
        ),
        (
            "taken, the taker gone, found days late: still the owner's",
            red(),
            Some(&t),
            None,
            at + 3 * DAY,
            FallbackToOwner(TakerSilent),
        ),
        (
            "main-red is not an offer",
            offer("main-red", at),
            None,
            None,
            deadline,
            Done,
        ),
        (
            "handed-over is not an offer",
            offer("handed-over", at),
            None,
            None,
            deadline,
            Done,
        ),
    ];
    for (case, o, t, s, now, want) in cases {
        assert_eq!(decide_fallback(&o, t, s, now), want, "{case}");
    }
    assert_eq!(DEADLINE_SECS, 900);
    assert_eq!(NobodyTook.line(), "Nobody took it");
    assert_eq!(TakerSilent.line(), "The session that took it went silent");
}

fn chosen(r: std::result::Result<Offer, TakeError>) -> std::result::Result<i64, String> {
    r.map(|o| o.message_id).map_err(|e| match e {
        TakeError::Invalid(_) => format!("invalid: {e}"),
        TakeError::NotFound(_) => format!("not found: {e}"),
        TakeError::NotYours(_) => format!("not yours: {e}"),
        TakeError::Taken(_) => format!("taken: {e}"),
        other => format!("{other:?}"),
    })
}

#[test]
fn a_session_takes_the_one_open_notice_offered_to_it() {
    let at = T0;
    let other_head = "f".repeat(40);
    let second = Offer {
        message_id: 8,
        head: other_head.clone(),
        ..offer("checks-red", at)
    };
    let mine = |o: Offer| (o, true);
    let choose = |offers: Vec<(Offer, bool)>, head: Option<&str>| {
        chosen(choose_offer(offers, "dev-1", "acme/app#7", head, None))
    };
    assert!(choose(vec![], None).unwrap_err().starts_with("not found"));
    assert!(
        choose(vec![(offer("checks-red", at), false)], None)
            .unwrap_err()
            .starts_with("not yours")
    );
    assert_eq!(choose(vec![mine(offer("checks-red", at))], None), Ok(7));
    let taken = |by: &str| Offer {
        take: Some(take(by, at + 1)),
        ..offer("checks-red", at)
    };
    assert_eq!(
        choose(vec![mine(taken("dev-2"))], None),
        Err("taken: taken by dev-2".into())
    );
    assert_eq!(
        choose(vec![mine(taken("dev-1"))], None),
        Ok(7),
        "again, still mine"
    );
    let fell = Offer {
        fell_back_at: Some(at + DEADLINE_SECS),
        ..offer("checks-red", at)
    };
    assert!(
        choose(vec![mine(fell)], None)
            .unwrap_err()
            .contains("went to the owner"),
    );
    let two = vec![mine(offer("checks-red", at)), mine(second.clone())];
    let ambiguous = choose(two.clone(), None).unwrap_err();
    assert!(
        ambiguous.starts_with("invalid") && ambiguous.contains(&other_head),
        "{ambiguous}"
    );
    assert_eq!(choose(two, Some(&other_head)), Ok(8), "--head says which");
    assert_eq!(
        choose(vec![mine(taken("dev-2")), mine(second)], None),
        Ok(8),
        "the one still open"
    );
}

// The whole path, through the store, with the clock moved by the test.

fn agent(machine: &str, tool: &str) -> Agent {
    Agent {
        machine: machine.into(),
        tool: tool.into(),
    }
}

fn bot() -> Agent {
    agent("ci", "lineworker")
}

fn store() -> Store {
    let mut s = Store::open_in_memory().unwrap();
    s.ensure_projects(&["all".into(), "demo".into()]).unwrap();
    s.set_steward_tools(&["lineworker".into()], T0).unwrap();
    s
}

fn on(s: &Store, a: &Agent, role: &str, branch: Option<&str>, at: i64) -> String {
    let new = NewSession {
        roles: vec![role.into()],
        project: "demo".into(),
        branch: branch.map(str::to_string),
        ..NewSession::default()
    };
    s.register(a, new, at).unwrap().handle
}

fn notice(steward: &str, to: &str, reason: &str) -> Outgoing {
    Outgoing {
        handle: steward.into(),
        kind: "notice".into(),
        to: Some(to.into()),
        what: Some("the required check `tests` failed".into()),
        why: Some("nobody else follows the pull request".into()),
        link: Some("https://forge.example/acme/app/pull/7".into()),
        pull: Some("acme/app#7".into()),
        head: Some(HEAD.into()),
        reason: Some(reason.into()),
        ..Outgoing::default()
    }
}

fn receivers(sent: &Sent) -> Vec<&str> {
    sent.receivers.iter().map(|r| r.handle.as_str()).collect()
}

fn take_req(handle: &str) -> TakeRequest {
    TakeRequest {
        handle: handle.into(),
        pull: "acme/App#07".into(),
        ..TakeRequest::default()
    }
}

/// The messages to the owner in `demo/general`.
fn to_owner(s: &Store) -> Vec<String> {
    s.messages()
        .recent_messages("demo", GENERAL, 50)
        .unwrap()
        .into_iter()
        .filter(|m| m.target.as_deref() == Some(OWNER))
        .map(|m| m.text)
        .collect()
}

#[test]
fn a_notice_nobody_would_read_is_offered_to_the_developers_and_the_first_take_wins() {
    let s = store();
    let steward = on(&s, &bot(), "steward", None, T0);
    let dev_a = on(&s, &agent("host-a", "claude"), "dev", Some("feat/a"), T0);
    let dev_b = on(&s, &agent("mac", "codex"), "dev", Some("feat/b"), T0 + 5);
    let ops = on(&s, &agent("host-b", "claude"), "ops", None, T0);
    let to = "branch:demo/feat/nobody";
    let sent = s
        .send(&bot(), notice(&steward, to, "checks-red"), T0 + 10)
        .unwrap();
    assert_eq!(sent.route, Some(BranchRoute::Developers));
    assert_eq!(
        receivers(&sent),
        [dev_b.as_str(), dev_a.as_str()],
        "the latest first"
    );
    assert!(!receivers(&sent).contains(&ops.as_str()));
    for line in [
        "Offered to the developers of demo: nobody works on branch:demo/feat/nobody",
        "To do: fix the red check named above",
        "First to run `chappe take --pull acme/app#7` owns it",
        "https://forge.example/acme/app/pull/7",
    ] {
        assert!(sent.text.contains(line), "{line}: {}", sent.text);
    }
    assert!(to_owner(&s).is_empty(), "the owner is not told yet");

    let won = s
        .take_pull(&agent("mac", "codex"), &take_req(&dev_b), T0 + 20)
        .unwrap();
    assert_eq!(
        (won.pull.as_str(), won.reason.as_str()),
        ("acme/app#7", "checks-red")
    );
    let lost = s.take_pull(&agent("host-a", "claude"), &take_req(&dev_a), T0 + 21);
    assert!(
        matches!(&lost, Err(TakeError::Taken(why)) if why == &format!("taken by {dev_b}")),
        "{lost:?}"
    );
    // The other developer's inbox no longer lists it.
    let inbox = s
        .inbox(&agent("host-a", "claude"), &dev_a, T0 + 30)
        .unwrap();
    assert!(inbox.messages.is_empty() && inbox.waiting == 0, "{inbox:?}");
    let inbox = s.inbox(&agent("mac", "codex"), &dev_b, T0 + 30).unwrap();
    assert_eq!(inbox.messages.len(), 1, "the taker still reads it");
    // Taken and alive: nothing reaches the owner after the deadline.
    s.beat(&agent("mac", "codex"), &dev_b, T0 + DEADLINE_SECS + 5)
        .unwrap();
    assert!(s.sweep_offers(T0 + DEADLINE_SECS + 20).unwrap().is_empty());
    assert!(to_owner(&s).is_empty());
    // A session it was not offered to may not take it.
    let not_mine = s.take_pull(&agent("host-b", "claude"), &take_req(&ops), T0 + 40);
    assert!(
        matches!(not_mine, Err(TakeError::NotYours(_))),
        "{not_mine:?}"
    );
}

#[test]
fn an_offer_nobody_takes_reaches_the_owner_once_after_the_deadline() {
    let s = store();
    let steward = on(&s, &bot(), "steward", None, T0);
    let dev = on(&s, &agent("host-a", "claude"), "dev", None, T0);
    let to = "branch:demo/feat/nobody";
    let sent = s
        .send(&bot(), notice(&steward, to, "not-merging"), T0)
        .unwrap();
    assert_eq!(receivers(&sent), [dev.as_str()]);
    assert!(
        sent.text
            .contains("To do: merge the default branch into the branch")
    );
    assert!(s.sweep_offers(T0 + DEADLINE_SECS - 1).unwrap().is_empty());
    assert_eq!(
        s.sweep_offers(T0 + DEADLINE_SECS).unwrap(),
        ["msg:demo/general"]
    );
    let owner = to_owner(&s);
    assert_eq!(owner.len(), 1, "{owner:?}");
    assert!(
        owner[0].ends_with(
            "Meant for: branch:demo/feat/nobody, where nobody works now\nNobody took it"
        ) && !owner[0].contains("chappe take"),
        "{}",
        owner[0]
    );
    // The owner's copy keeps where it went and what it was meant for, for the page (#228).
    let copy = s
        .messages()
        .recent_messages("demo", GENERAL, 50)
        .unwrap()
        .into_iter()
        .find(|m| m.target.as_deref() == Some(OWNER))
        .unwrap();
    assert_eq!(
        (copy.route, copy.meant_for.as_deref()),
        (Some(BranchRoute::Owner), Some(to))
    );
    // Once: a second sweep, a checkpoint or a late take adds nothing.
    assert!(s.sweep_offers(T0 + DEADLINE_SECS + 600).unwrap().is_empty());
    s.inbox(&agent("host-a", "claude"), &dev, T0 + DEADLINE_SECS + 601)
        .unwrap();
    let late = s.take_pull(
        &agent("host-a", "claude"),
        &take_req(&dev),
        T0 + DEADLINE_SECS + 602,
    );
    assert!(
        matches!(&late, Err(TakeError::Taken(why)) if why.contains("went to the owner")),
        "{late:?}"
    );
    assert_eq!(to_owner(&s).len(), 1);
}

#[test]
fn a_taken_offer_reaches_the_owner_when_the_taker_goes_silent() {
    let s = store();
    let steward = on(&s, &bot(), "steward", None, T0);
    let dev = on(&s, &agent("host-a", "claude"), "dev", None, T0);
    s.send(
        &bot(),
        notice(&steward, "branch:demo/feat/x", "review-threads"),
        T0,
    )
    .unwrap();
    s.take_pull(&agent("host-a", "claude"), &take_req(&dev), T0 + 10)
        .unwrap();
    // The take is a sign of life: silent from then on.
    let silent = T0 + 10 + CLAIM_SILENT_SECS;
    assert!(s.sweep_offers(silent).unwrap().is_empty());
    assert_eq!(s.sweep_offers(silent + 1).unwrap().len(), 1);
    let owner = to_owner(&s);
    assert!(
        owner.len() == 1 && owner[0].ends_with("\nThe session that took it went silent"),
        "{owner:?}"
    );
}

#[test]
fn without_developers_or_for_other_reasons_the_routes_stay_as_they_were() {
    let s = store();
    let steward = on(&s, &bot(), "steward", None, T0);
    // A developer that left is offered nothing.
    let gone = on(&s, &agent("host-a", "claude"), "dev", None, T0);
    s.leave(&agent("host-a", "claude"), &gone, T0 + 1).unwrap();
    let now = T0 + 2;
    let nobody = "branch:demo/feat/nobody";
    let sent = s
        .send(&bot(), notice(&steward, nobody, "checks-red"), now)
        .unwrap();
    assert_eq!(
        (sent.route, receivers(&sent).len()),
        (Some(BranchRoute::Queued), 0)
    );
    assert!(sent.text.ends_with(
        "Meant for: branch:demo/feat/nobody, where nobody works now; queued for the coordinator"
    ));
    // A live developer, but a red default branch or a hand-over keep their routes, and so does
    // a notice too long to carry the developers' lines.
    let long = Outgoing {
        pull: Some("acme/app#9".into()),
        what: Some("xx ".repeat(500)),
        why: Some("yy ".repeat(90)),
        ..notice(&steward, nobody, "checks-red")
    };
    let dev = on(&s, &agent("mac", "codex"), "dev", None, now);
    let sent = s.send(&bot(), long, now + 1).unwrap();
    assert_eq!(
        (sent.route, receivers(&sent).len()),
        (Some(BranchRoute::Owner), 0)
    );
    assert!(
        sent.text.ends_with("where nobody works now"),
        "{}",
        sent.text
    );
    for (reason, route) in [
        ("main-red", BranchRoute::Queued),
        ("handed-over", BranchRoute::Owner),
    ] {
        let sent = s
            .send(
                &bot(),
                notice(&steward, "branch:demo/feat/other", reason),
                now + 1,
            )
            .unwrap();
        assert_eq!(sent.route, Some(route), "{reason}");
    }
    // Somebody on the branch: it reaches that session, as before.
    let author = on(
        &s,
        &agent("host-b", "claude"),
        "dev",
        Some("feat/held"),
        now,
    );
    let held = Outgoing {
        pull: Some("acme/app#8".into()),
        ..notice(&steward, "branch:demo/feat/held", "checks-red")
    };
    let sent = s.send(&bot(), held, now + 2).unwrap();
    assert_eq!(
        (sent.route, receivers(&sent)),
        (Some(BranchRoute::Session), vec![author.as_str()])
    );
    assert!(!sent.text.contains("chappe take"));
    // An ordinary agent's notice to a branch nobody holds still goes to the owner.
    let plain = Outgoing {
        pull: None,
        head: None,
        reason: None,
        handle: dev.clone(),
        ..notice(&steward, nobody, "checks-red")
    };
    let sent = s.send(&agent("mac", "codex"), plain, now + 3).unwrap();
    assert_eq!(sent.route, Some(BranchRoute::Owner));
    assert!(
        s.sweep_offers(now + DEADLINE_SECS * 2).unwrap().is_empty(),
        "nothing was offered"
    );
}

#[test]
fn a_fallback_found_by_a_send_or_a_checkpoint_names_the_topic_to_refresh() {
    let s = store();
    let steward = on(&s, &bot(), "steward", None, T0);
    let dev = on(&s, &agent("host-a", "claude"), "dev", None, T0);
    let offer = |pull: &str, at: i64| {
        let o = Outgoing {
            pull: Some(pull.into()),
            ..notice(&steward, "branch:demo/feat/nobody", "checks-red")
        };
        s.send(&bot(), o, at).unwrap()
    };
    let first = offer("acme/app#1", T0);
    assert!(first.swept.is_empty(), "nothing was due");
    // The next send after the deadline gives the first one to the owner, and says where.
    s.beat(&agent("host-a", "claude"), &dev, T0 + DEADLINE_SECS)
        .unwrap();
    let second = offer("acme/app#2", T0 + DEADLINE_SECS);
    assert_eq!(second.swept, ["msg:demo/general"]);
    // A checkpoint after the second one's deadline does the same.
    let inbox = s
        .inbox(&agent("host-a", "claude"), &dev, T0 + 2 * DEADLINE_SECS)
        .unwrap();
    assert_eq!(inbox.swept, ["msg:demo/general"]);
    assert_eq!(to_owner(&s).len(), 2);
}

#[test]
fn an_offer_nobody_swept_for_days_still_reaches_the_owner_once() {
    let s = store();
    let steward = on(&s, &bot(), "steward", None, T0);
    on(&s, &agent("host-a", "claude"), "dev", None, T0);
    let sent = s
        .send(
            &bot(),
            notice(&steward, "branch:demo/feat/x", "checks-red"),
            T0,
        )
        .unwrap();
    assert_eq!(sent.route, Some(BranchRoute::Developers));
    // The service was down, or nobody sent or checked in, for three days.
    assert_eq!(s.sweep_offers(T0 + 3 * DAY).unwrap(), ["msg:demo/general"]);
    assert!(s.sweep_offers(T0 + 3 * DAY + 600).unwrap().is_empty());
    let owner = to_owner(&s);
    assert!(
        owner.len() == 1 && owner[0].ends_with("\nNobody took it"),
        "{owner:?}"
    );
}

#[test]
fn a_dry_run_gives_no_offer_to_the_owner() {
    let s = store();
    let steward = on(&s, &bot(), "steward", None, T0);
    on(&s, &agent("host-a", "claude"), "dev", None, T0);
    let offer = |pull: &str, dry_run: bool, at: i64| {
        let o = Outgoing {
            pull: Some(pull.into()),
            dry_run,
            ..notice(&steward, "branch:demo/feat/x", "checks-red")
        };
        s.send(&bot(), o, at).unwrap()
    };
    offer("acme/app#1", false, T0);
    // Overdue now; a dry run checks and sends nothing, not even the owner's copy.
    let dry = offer("acme/app#2", true, T0 + DEADLINE_SECS + 1);
    assert!(dry.dry_run && dry.swept.is_empty(), "{:?}", dry.swept);
    assert!(to_owner(&s).is_empty());
    // The next real check gives it to the owner, once.
    assert_eq!(
        s.sweep_offers(T0 + DEADLINE_SECS + 2).unwrap(),
        ["msg:demo/general"]
    );
    assert!(s.sweep_offers(T0 + DEADLINE_SECS + 3).unwrap().is_empty());
    assert_eq!(to_owner(&s).len(), 1);
}

#[test]
fn an_offer_wakes_the_idle_developers_by_the_usual_rules_and_no_other_notice_wakes() {
    use crate::wakes::{WaitCall, WakeOutcome::*};
    let s = store();
    let idle = on(&s, &agent("host-a", "claude"), "dev", None, T0 - 1200);
    let waits = on(&s, &agent("host-b", "claude"), "dev", None, T0 - 1100);
    let busy = on(&s, &agent("host-c", "claude"), "dev", None, T0 - 5);
    let held = on(
        &s,
        &agent("host-a", "codex"),
        "ops",
        Some("feat/held"),
        T0 - 1300,
    );
    // The host of host-a asks for work; the session on host-b waits with its waiter.
    assert!(
        s.claim_wakes(&agent("host-a", "host"), T0 - 1)
            .unwrap()
            .is_empty()
    );
    let b = agent("host-b", "claude");
    let start = s.wait_for_wake(&b, &waits, WaitCall::Start, T0 - 1);
    assert!(start.unwrap().is_none());
    let steward = on(&s, &bot(), "steward", None, T0);
    let sent = s
        .send(
            &bot(),
            notice(&steward, "branch:demo/feat/x", "checks-red"),
            T0,
        )
        .unwrap();
    assert_eq!(sent.route, Some(BranchRoute::Developers));
    let wakes: Vec<_> = sent
        .receivers
        .iter()
        .map(|r| (r.handle.as_str(), r.wake))
        .collect();
    assert_eq!(
        wakes,
        [
            // Starting the waiter is the latest signal.
            (waits.as_str(), Some(Waiter)),
            (busy.as_str(), Some(NotNeeded)),
            (idle.as_str(), Some(Requested)),
        ]
    );
    // The host wakes the idle one with the offer; the waiter hands it over at once.
    let jobs = s.claim_wakes(&agent("host-a", "host"), T0 + 1).unwrap();
    let job: Vec<_> = jobs.iter().map(|j| j.handle.as_str()).collect();
    assert_eq!(job, [idle.as_str()]);
    assert!(jobs[0].text.contains("chappe take"), "{}", jobs[0].text);
    let woken = s.wait_for_wake(&b, &waits, WaitCall::Poll, T0 + 1).unwrap();
    assert!(
        woken
            .expect("the waiter gets the offer")
            .text
            .contains("chappe take")
    );
    // The one working then, idle now with the offer still open, is woken by its host.
    let jobs = s.claim_wakes(&agent("host-c", "host"), T0 + 700).unwrap();
    let job: Vec<_> = jobs.iter().map(|j| j.handle.as_str()).collect();
    assert_eq!(job, [busy.as_str()]);
    // A steward's notice to a session on its branch still waits for its checkpoint.
    let plain = Outgoing {
        pull: Some("acme/app#9".into()),
        ..notice(&steward, "branch:demo/feat/held", "checks-red")
    };
    let sent = s.send(&bot(), plain, T0 + 702).unwrap();
    assert_eq!(sent.route, Some(BranchRoute::Session));
    let wakes: Vec<_> = sent
        .receivers
        .iter()
        .map(|r| (r.handle.as_str(), r.wake))
        .collect();
    assert_eq!(wakes, [(held.as_str(), None)]);
    assert_eq!(sent.wake, None);
}

#[test]
fn an_offer_that_falls_back_leaves_every_queue_and_a_pending_wake_delivers_nothing() {
    let s = store();
    let idle = on(&s, &agent("host-a", "claude"), "dev", None, T0 - 1200);
    let busy = on(&s, &agent("host-c", "claude"), "dev", None, T0 - 5);
    assert!(
        s.claim_wakes(&agent("host-a", "host"), T0 - 1)
            .unwrap()
            .is_empty()
    );
    let steward = on(&s, &bot(), "steward", None, T0);
    let sent = s
        .send(
            &bot(),
            notice(&steward, "branch:demo/feat/x", "checks-red"),
            T0,
        )
        .unwrap();
    let id = sent.id.unwrap();
    assert_eq!(receivers(&sent), [busy.as_str(), idle.as_str()]);
    // The working one reads it; the idle one has a wake pending that nobody carried out.
    let read = s.inbox(&agent("host-c", "claude"), &busy, T0 + 10).unwrap();
    assert_eq!(read.messages.len(), 1);
    // Nobody takes it: the owner gets it, and the developers' queued copies go.
    let late = T0 + DEADLINE_SECS + 1;
    assert_eq!(s.sweep_offers(late).unwrap(), ["msg:demo/general"]);
    assert_eq!(to_owner(&s).len(), 1);
    let jobs = s.claim_wakes(&agent("host-a", "host"), late + 1).unwrap();
    assert!(jobs.is_empty(), "the pending wake has nothing to deliver");
    let inbox = s
        .inbox(&agent("host-a", "claude"), &idle, late + 2)
        .unwrap();
    assert!(inbox.messages.is_empty() && inbox.waiting == 0, "{inbox:?}");
    let m = s.messages();
    assert!(m.queued(&idle).unwrap().is_empty(), "withdrawn");
    assert_eq!(read.messages[0].id, id);
    assert_eq!(
        m.last_delivered(&busy).unwrap(),
        Some(T0 + 10),
        "a read copy stays read"
    );
}

#[test]
fn an_offer_for_a_project_whose_developers_are_all_idle_goes_to_them_not_the_owner() {
    let s = store();
    let now = T0 + 3 * 3600;
    let a = on(&s, &agent("host-a", "claude"), "dev", None, now - 600);
    let b = on(&s, &agent("host-b", "claude"), "dev", None, now - 3 * 3600);
    let steward = on(&s, &bot(), "steward", None, now);
    let sent = s
        .send(
            &bot(),
            notice(&steward, "branch:demo/feat/x", "checks-red"),
            now,
        )
        .unwrap();
    assert_eq!(sent.route, Some(BranchRoute::Developers));
    assert_eq!(receivers(&sent), [a.as_str(), b.as_str()]);
    assert!(to_owner(&s).is_empty());
}

#[test]
fn an_awaiting_review_offer_says_to_review_the_head_and_post_the_marker() {
    let key = PullKey {
        pull: "acme/app#7".into(),
        head: "0123456789abcdef0123456789abcdef01234567".into(),
        reason: "awaiting-review",
    };
    let note = developers_note(&key, "demo", "branch:demo/feat/x");
    assert!(
        note.contains("run /code-review on the head, fix the findings, post the review marker naming the full head"),
        "{note}"
    );
}
