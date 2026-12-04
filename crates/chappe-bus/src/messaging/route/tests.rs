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
    let to_owner = s
        .send(
            &bot(),
            pull("branch:demo/feat/nobody", "review-threads"),
            T0 + 2,
        )
        .unwrap();
    assert_eq!(to_owner.route, Some(BranchRoute::Owner));
}

#[test]
fn an_address_that_is_not_a_branch_says_nothing_about_routing() {
    let s = store();
    let me = on(&s, &mac(), "audio", "demo", None);
    let author = on(&s, &dev(), "dev", "demo", Some("feat/login"));
    let sent = s.send(&mac(), notice(&me, &author), T0).unwrap();
    assert_eq!(sent.route, None);
}
