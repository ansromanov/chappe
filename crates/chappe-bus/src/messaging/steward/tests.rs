use super::super::*;
use super::check_address;
use crate::registry::NewSession;

const T0: i64 = 1_800_000_000;
const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

fn agent(machine: &str, tool: &str) -> Agent {
    Agent {
        machine: machine.into(),
        tool: tool.into(),
    }
}

fn bot() -> Agent {
    agent("ci", "lineworker")
}

fn dev() -> Agent {
    agent("host-a", "claude")
}

fn session(s: &Store, a: &Agent, role: &str, now: i64) -> String {
    let new = NewSession {
        roles: vec![role.into()],
        project: "demo".into(),
        ..NewSession::default()
    };
    s.register(a, new, now).unwrap().handle
}

/// A steward, an author (`dev`) and another agent (`audio`) in `demo`.
fn world() -> (Store, String, String, String) {
    let mut s = Store::open_in_memory().unwrap();
    s.ensure_projects(&["all".into(), "demo".into()]).unwrap();
    s.set_steward_tools(&["lineworker".into()], T0).unwrap();
    let steward = session(&s, &bot(), "steward", T0);
    let author = session(&s, &dev(), "dev", T0);
    let other = session(&s, &agent("mac", "codex"), "audio", T0);
    (s, steward, author, other)
}

fn some(s: &str) -> Option<String> {
    Some(s.to_string())
}

fn pull_notice(from: &str, to: &str, pull: &str, head: &str, reason: &str) -> Outgoing {
    Outgoing {
        handle: from.into(),
        kind: "notice".into(),
        to: some(to),
        what: some("a required check failed"),
        why: some("you opened the pull request"),
        pull: some(pull),
        head: some(head),
        reason: some(reason),
        ..Outgoing::default()
    }
}

fn err_text(r: Result<Sent>) -> String {
    match r {
        Err(SendError::Invalid(t) | SendError::Refused(t) | SendError::Unavailable(t)) => t,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn a_steward_sends_one_notice_per_pull_request_head_and_reason() {
    let (s, steward, author, _) = world();
    let send = |pull: &str, head: &str, reason: &str, now: i64| {
        s.send(
            &bot(),
            pull_notice(&steward, &author, pull, head, reason),
            now,
        )
    };
    let first = send("acme/app#7", HEAD, "checks-red", T0).unwrap();
    assert_eq!(first.receivers.len(), 1);
    assert!(
        first
            .text
            .contains("Pull request: acme/app#7 at 0123456789ab: a check is red"),
        "{}",
        first.text
    );
    // The same key, even hours later and with other words: refused, and said why.
    let again = err_text(s.send(
        &bot(),
        Outgoing {
            what: some("still red"),
            ..pull_notice(&steward, &author, "acme/app#7", HEAD, "checks-red")
        },
        T0 + 20 * 3600,
    ));
    assert!(
        again.contains("one notice per pull request, head commit and reason"),
        "{again}"
    );
    // A bot that polls repeats itself all day: that is not noise to count.
    let rejections = |s: &Store| -> i64 {
        s.conn()
            .query_row("SELECT COUNT(*) FROM rejections", [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(rejections(&s), 0);
    // The same pull request written another way is the same key.
    for pull in ["Acme/App#7", "acme/app#07", "acme/app#0000000007"] {
        let text = err_text(send(pull, HEAD, "checks-red", T0 + 1));
        assert!(text.contains("one notice per"), "{pull}: {text}");
    }
    // A new head, another reason or another pull request is a new key. The ordinary
    // budgets (six an hour, four between two sessions, the same text) do not apply.
    for i in 0..10 {
        let head = format!("{:040x}", i + 1);
        send("acme/app#7", &head, "checks-red", T0 + 10 + i).unwrap();
    }
    send("acme/app#7", HEAD, "review-threads", T0 + 30).unwrap();
    send("acme/app#8", HEAD, "checks-red", T0 + 31).unwrap();
    // The head is matched without regard to case.
    let upper = err_text(send(
        "acme/app#8",
        &HEAD.to_uppercase(),
        "checks-red",
        T0 + 32,
    ));
    assert!(upper.contains("one notice per"), "{upper}");
    // A dry run checks but does not use up the key.
    let dry = Outgoing {
        dry_run: true,
        ..pull_notice(&steward, &author, "acme/app#9", HEAD, "checks-red")
    };
    s.send(&bot(), dry, T0 + 33).unwrap();
    send("acme/app#9", HEAD, "checks-red", T0 + 34).unwrap();
}

#[test]
fn a_steward_has_an_hourly_ceiling_all_the_same() {
    let (s, steward, author, _) = world();
    for i in 0..MAX_STEWARD_PER_HOUR {
        let pull = format!("acme/app#{}", i + 1);
        s.send(
            &bot(),
            pull_notice(&steward, &author, &pull, HEAD, "not-merging"),
            T0 + i,
        )
        .unwrap();
    }
    let over = err_text(s.send(
        &bot(),
        pull_notice(&steward, &author, "acme/app#999", HEAD, "not-merging"),
        T0 + 100,
    ));
    assert!(over.contains("per hour"), "{over}");
    let rejections: i64 = s
        .conn()
        .query_row("SELECT COUNT(*) FROM rejections", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        rejections, 0,
        "a bot at its ceiling is not counted as noise either"
    );
    s.send(
        &bot(),
        pull_notice(&steward, &author, "acme/app#999", HEAD, "not-merging"),
        T0 + 3601,
    )
    .unwrap();
}

#[test]
fn the_pull_request_fields_are_for_a_stewards_notice_only_and_are_checked() {
    let (s, steward, author, other) = world();
    // An ordinary agent cannot use the steward's budget by naming a pull request.
    let ordinary = err_text(s.send(
        &dev(),
        pull_notice(&author, &other, "acme/app#7", HEAD, "checks-red"),
        T0,
    ));
    assert!(ordinary.contains("steward"), "{ordinary}");
    // A steward only sends notices about pull requests, with all three fields.
    let ask = Outgoing {
        handle: steward.clone(),
        kind: "ask".into(),
        to: some(&author),
        what: some("x"),
        why: some("y"),
        expect: some("z"),
        by: some("30m"),
        ..Outgoing::default()
    };
    assert!(err_text(s.send(&bot(), ask.clone(), T0)).contains("only notices"));
    // The kind is the first thing wrong, whatever the address.
    let to_role = Outgoing {
        to: some("@dev"),
        ..ask
    };
    assert!(err_text(s.send(&bot(), to_role, T0)).contains("only notices"));
    let bare = Outgoing {
        pull: None,
        ..pull_notice(&steward, &author, "acme/app#7", HEAD, "checks-red")
    };
    assert!(err_text(s.send(&bot(), bare, T0)).contains("--pull"));
    let (long, sha256_short, not_hex) = (
        format!("{HEAD}0"),
        format!("{HEAD}{}", &HEAD[..23]),
        format!("{}g", &HEAD[..39]),
    );
    let cases: Vec<(&str, &str, &str, &str)> = vec![
        ("acme/app", HEAD, "checks-red", "--pull"),
        ("acme#7", HEAD, "checks-red", "--pull"),
        ("acme/app#x", HEAD, "checks-red", "--pull"),
        ("ac me/app#7", HEAD, "checks-red", "--pull"),
        ("acme/app#7", "abc", "checks-red", "--head"),
        ("acme/app#7", "0123abc", "checks-red", "--head"),
        ("acme/app#7", &HEAD[..39], "checks-red", "--head"),
        ("acme/app#7", &long, "checks-red", "--head"),
        ("acme/app#7", &sha256_short, "checks-red", "--head"),
        ("acme/app#7", &not_hex, "checks-red", "--head"),
        ("acme/app#0", HEAD, "checks-red", "--pull"),
        ("acme/app#7", "zzzzzzzz", "checks-red", "--head"),
        ("acme/app#7", HEAD, "feeling-chatty", "--reason"),
    ];
    for (pull, head, reason, word) in cases {
        let text = err_text(s.send(
            &bot(),
            pull_notice(&steward, &author, pull, head, reason),
            T0,
        ));
        assert!(text.contains(word), "{pull} {head} {reason}: {text}");
    }
}

#[test]
fn a_steward_is_not_a_receiver_of_asks_or_other_messages() {
    let (s, steward, author, _) = world();
    let ask = |to: &str| Outgoing {
        handle: author.clone(),
        kind: "ask".into(),
        to: some(to),
        what: some("is main green"),
        why: some("before merging"),
        expect: some("yes or no"),
        by: some("30m"),
        ..Outgoing::default()
    };
    assert!(err_text(s.send(&dev(), ask(&steward), T0)).contains("steward"));
    assert!(err_text(s.send(&dev(), ask("@steward"), T0)).contains("steward"));
    // Not even a session from before the rules that merely holds a role named steward.
    s.conn()
        .execute(
            "INSERT INTO sessions (handle, machine, tool, roles, project, registered_at, last_seen)
             VALUES ('steward-0000', 'old', 'claude', 'steward', 'demo', ?1, ?1)",
            [T0],
        )
        .unwrap();
    assert!(err_text(s.send(&dev(), ask("@steward"), T0)).contains("steward"));
    // A question to the project goes to someone else.
    let to_project = s.send(&dev(), ask("project:demo"), T0).unwrap();
    assert!(to_project.receivers.iter().all(|r| r.handle != steward));
    let announced = s
        .send(
            &dev(),
            Outgoing {
                handle: author.clone(),
                kind: "announce".into(),
                what: some("restarting the runners"),
                ..Outgoing::default()
            },
            T0,
        )
        .unwrap();
    assert!(announced.receivers.iter().all(|r| r.handle != steward));
}

#[test]
fn only_main_red_may_go_to_the_developers_or_a_project() {
    let refusal = |reason: &str, to: &str| match check_address(reason, Some(to)) {
        Err(SendError::Invalid(t)) => Some(t),
        Ok(()) => None,
        Err(other) => panic!("{other:?}"),
    };
    // main-red: a handle, a branch, @dev and project:<name> are taken, another role is not.
    for to in [
        "dev-1",
        "branch:demo/feat/x",
        "@dev",
        "project:demo",
        "project:x",
    ] {
        assert_eq!(refusal("main-red", to), None, "main-red to {to}");
    }
    for to in ["@ops", "@audio", "@steward", "@dev2"] {
        let text = refusal("main-red", to).unwrap_or_default();
        assert!(text.contains("@dev"), "main-red to {to}: {text}");
    }
    // Every other reason keeps one session.
    for reason in ["checks-red", "review-threads", "not-merging", "handed-over"] {
        for to in ["@dev", "@ops", "project:x"] {
            let text = refusal(reason, to).unwrap_or_default();
            assert!(text.contains("one session"), "{reason} to {to}: {text}");
        }
        for to in ["dev-1", "branch:demo/feat/x"] {
            assert_eq!(refusal(reason, to), None, "{reason} to {to}");
        }
    }
}

#[test]
fn a_stewards_notice_goes_to_one_session_not_to_a_role_or_a_project() {
    let (s, steward, _, _) = world();
    for reason in ["checks-red", "review-threads", "not-merging", "handed-over"] {
        for to in ["@dev", "project:demo"] {
            let text = err_text(s.send(
                &bot(),
                pull_notice(&steward, to, "acme/app#7", HEAD, reason),
                T0,
            ));
            assert!(
                text.contains("one session") || text.contains("hand-over"),
                "{reason} to {to}: {text}"
            );
        }
    }
}

#[test]
fn a_red_default_branch_reaches_the_developers_and_not_the_steward() {
    let (s, steward, author, other) = world();
    let (second, third) = (
        session(&s, &agent("host-b", "claude"), "dev", T0),
        session(&s, &agent("host-c", "claude"), "dev", T0),
    );
    for (to, pull) in [("@dev", "acme/app#7"), ("project:demo", "acme/app#8")] {
        let sent = s
            .send(
                &bot(),
                pull_notice(&steward, to, pull, HEAD, "main-red"),
                T0,
            )
            .unwrap();
        let mut got: Vec<&str> = sent.receivers.iter().map(|r| r.handle.as_str()).collect();
        got.sort_unstable();
        let mut want = vec![author.as_str(), second.as_str(), third.as_str()];
        if to == "project:demo" {
            want.push(other.as_str());
        }
        want.sort_unstable();
        assert_eq!(got, want, "main-red to {to}");
        assert!(sent.receivers.iter().all(|r| r.handle != steward));
    }
    // Same budget key: the second identical notice is refused, whatever the address.
    let text = err_text(s.send(
        &bot(),
        pull_notice(&steward, "@dev", "acme/app#7", HEAD, "main-red"),
        T0,
    ));
    assert!(text.contains("one notice per pull request"), "{text}");
    // Another role, and a project that does not exist.
    let text = err_text(s.send(
        &bot(),
        pull_notice(&steward, "@audio", "acme/app#9", HEAD, "main-red"),
        T0,
    ));
    assert!(text.contains("@dev"), "{text}");
    let text = err_text(s.send(
        &bot(),
        pull_notice(&steward, "project:nope", "acme/app#9", HEAD, "main-red"),
        T0,
    ));
    assert!(
        text.contains("nobody is working in the project nope"),
        "{text}"
    );
}

#[test]
fn the_owners_posts_are_not_queued_for_a_steward_that_never_reads() {
    let (s, steward, author, _) = world();
    let m = s
        .add_message(&crate::chat::NewMessage {
            project: "demo",
            topic: "general",
            sender: OWNER,
            kind: Kind::Announce,
            text: "freeze until noon",
        })
        .unwrap();
    s.deliver_owner_message(&m, T0).unwrap();
    let queued = |h: &str| -> i64 {
        s.conn()
            .query_row(
                "SELECT COUNT(*) FROM deliveries WHERE handle = ?1",
                [h],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!((queued(&steward), queued(&author)), (0, 1));
}

mod budget {
    use super::super::{PullKey, budget_refusal};
    use super::*;
    #[test]
    fn the_steward_budget_is_one_notice_per_key_and_a_ceiling_per_hour() {
        let key = PullKey {
            pull: "acme/app#7".into(),
            head: HEAD.into(),
            reason: "checks-red",
        };
        assert_eq!(budget_refusal(&key, StewardFacts::default()), None);
        let told = StewardFacts {
            told_at: Some(T0),
            in_hour: MAX_STEWARD_PER_HOUR,
        };
        let (code, why) = budget_refusal(&key, told).unwrap();
        assert_eq!(code, "steward-repeat", "the key first");
        assert!(
            why.contains("acme/app#7 at 0123456789ab: a check is red was told at"),
            "{why}"
        );
        let busy = StewardFacts {
            told_at: None,
            in_hour: MAX_STEWARD_PER_HOUR,
        };
        assert_eq!(
            budget_refusal(&key, busy).map(|(c, _)| c),
            Some("steward-hour")
        );
        let notice = key.notice("lineworker@ci");
        assert_eq!(
            (notice.agent, notice.pull, notice.head, notice.reason),
            ("lineworker@ci", "acme/app#7", HEAD, "checks-red")
        );
    }
}

fn digest(from: &str, to: &str) -> Outgoing {
    Outgoing {
        handle: from.into(),
        kind: "notice".into(),
        to: some(to),
        what: some("3 pull requests stuck: acme/app#7, acme/app#9, acme/lib#2"),
        why: some("the owner reads one summary a day"),
        link: some("https://forge.example/acme/app/pulls"),
        reason: some("digest"),
        ..Outgoing::default()
    }
}

#[test]
fn a_digest_goes_to_the_owner_without_a_pull_request() {
    let (s, steward, _, _) = world();
    let sent = s.send(&bot(), digest(&steward, "owner"), T0).unwrap();
    assert!(sent.receivers.is_empty());
    assert!(
        sent.text.starts_with("Changed: 3 pull requests stuck"),
        "{}",
        sent.text
    );
    assert!(!sent.text.contains("Pull request:"), "{}", sent.text);
    let target: String = s
        .conn()
        .query_row(
            "SELECT target FROM messages WHERE id = ?1",
            [sent.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(target, "owner");
}

#[test]
fn a_digest_is_one_per_bot_in_twenty_hours_across_the_window_edge() {
    let (s, steward, _, _) = world();
    // T0 starts a 20-hour window; the first digest is at its last second.
    let first = T0 + 71_999;
    s.send(&bot(), digest(&steward, "owner"), first).unwrap();
    for at in [first + 1, first + 2, first + 20 * 3600 - 1] {
        let text = err_text(s.send(&bot(), digest(&steward, "owner"), at));
        assert!(text.contains("one digest"), "at {at}: {text}");
    }
    s.send(&bot(), digest(&steward, "owner"), first + 20 * 3600)
        .unwrap();
}

#[test]
fn a_digest_takes_no_pull_request_and_goes_only_to_the_owner() {
    let (s, steward, author, _) = world();
    let mut with_pull = digest(&steward, "owner");
    with_pull.pull = some("acme/app#7");
    assert!(err_text(s.send(&bot(), with_pull, T0)).contains("--pull"));
    let mut with_head = digest(&steward, "owner");
    with_head.head = some(HEAD);
    assert!(err_text(s.send(&bot(), with_head, T0)).contains("--head"));
    let to_dev = err_text(s.send(&bot(), digest(&steward, &author), T0));
    assert!(to_dev.contains("owner"), "{to_dev}");
    // Not a steward: the reason is not for it.
    let dev_session = session(&s, &agent("host-b", "claude"), "dev", T0);
    s.send(&dev(), digest(&dev_session, "owner"), T0)
        .unwrap_err();
}
