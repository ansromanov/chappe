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
    s.set_steward_tools(&["lineworker".into()], T0);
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
    assert!(err_text(s.send(&bot(), ask, T0)).contains("steward"));
    let bare = Outgoing {
        pull: None,
        ..pull_notice(&steward, &author, "acme/app#7", HEAD, "checks-red")
    };
    assert!(err_text(s.send(&bot(), bare, T0)).contains("--pull"));
    for (pull, head, reason, word) in [
        ("acme/app", HEAD, "checks-red", "--pull"),
        ("acme#7", HEAD, "checks-red", "--pull"),
        ("acme/app#x", HEAD, "checks-red", "--pull"),
        ("ac me/app#7", HEAD, "checks-red", "--pull"),
        ("acme/app#7", "abc", "checks-red", "--head"),
        ("acme/app#7", "zzzzzzzz", "checks-red", "--head"),
        ("acme/app#7", HEAD, "feeling-chatty", "--reason"),
    ] {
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
    assert!(err_text(s.send(&dev(), ask("@steward"), T0)).contains("nobody"));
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
