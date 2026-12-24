//! #326: an ask goes to who was asked, or the sender hears at once that it cannot.

use std::collections::HashMap;

use crate::coord::Watched;
use crate::forge::{ForgeEvent, Merged};
use crate::messaging::{Outgoing, SendError, Sent};
use crate::registry::{NewSession, SessionError};
use crate::store::{Agent, Store};
use crate::wakes::{Finish, WakeOutcome};

const T0: i64 = 1_800_000_000;
/// Long enough after the registration for a session to be idle and past every grace.
const LATER: i64 = T0 + 700;

fn agent(machine: &str, tool: &str) -> Agent {
    Agent {
        machine: machine.into(),
        tool: tool.into(),
    }
}

fn gm() -> Agent {
    agent("host-a", "claude")
}

fn mac() -> Agent {
    agent("mac", "claude")
}

fn mac_host() -> Agent {
    agent("mac", "host")
}

fn store() -> Store {
    let s = Store::open_in_memory().unwrap();
    s.ensure_projects(&["all".into(), "demo".into()]).unwrap();
    s
}

/// A dev session of demo on mac, with a session id `sid-<id>`.
fn dev(s: &Store, id: &str, branch: Option<&str>) -> String {
    let new = NewSession {
        roles: vec!["dev".into()],
        project: "demo".into(),
        session_id: Some(format!("sid-{id}")),
        worktree: Some(format!("/work/{id}")),
        branch: branch.map(str::to_string),
        ..NewSession::default()
    };
    s.register(&mac(), new, T0).unwrap().handle
}

fn sender(s: &Store) -> String {
    let new = NewSession {
        roles: vec!["browser".into()],
        project: "demo".into(),
        session_id: Some("sid-sender".into()),
        ..NewSession::default()
    };
    s.register(&gm(), new, T0).unwrap().handle
}

fn ask(from: &str, to: &str) -> Outgoing {
    Outgoing {
        handle: from.into(),
        kind: "ask".into(),
        to: Some(to.into()),
        what: Some("check the sound".into()),
        why: Some("w".into()),
        expect: Some("e".into()),
        by: Some("2h".into()),
        ..Outgoing::default()
    }
}

/// The host of mac finds the processes of `alive` only.
fn processes(s: &Store, alive: &[&str], now: i64) {
    let running = HashMap::from([(
        "claude".to_string(),
        alive.iter().map(|id| format!("sid-{id}")).collect(),
    )]);
    s.note_processes(&mac_host(), &running, now).unwrap();
}

fn send(s: &Store, o: Outgoing, now: i64) -> Result<Sent, SendError> {
    s.host_is_up("mac", now);
    s.send(&gm(), o, now)
}

fn refusal(r: Result<Sent, SendError>) -> String {
    match r {
        Err(e) => e.to_string(),
        Ok(sent) => panic!("sent: {sent:?}"),
    }
}

#[test]
fn an_ask_to_a_closed_session_without_a_branch_is_refused_at_once_with_what_to_do() {
    let s = store();
    let me = sender(&s);
    let closed = dev(&s, "one", None);
    let other = dev(&s, "two", None);
    processes(&s, &["two"], LATER);
    // Within seconds of the process being gone, not ten minutes later.
    let said = refusal(send(&s, ask(&me, &closed), LATER + 60));
    assert!(said.contains("the session is closed"), "{said}");
    assert!(said.contains(&other), "names a live session: {said}");
    assert!(said.contains("@dev") || said.contains("@role"), "{said}");
    assert!(said.contains("--queue"), "{said}");
}

#[test]
fn another_session_of_the_same_role_is_not_a_successor() {
    let s = store();
    let me = sender(&s);
    let closed = dev(&s, "one", Some("feat/a"));
    let other = dev(&s, "two", Some("feat/b"));
    s.leave(&mac(), &closed, T0 + 10).unwrap();
    let said = send(&s, ask(&me, &closed), LATER);
    match said {
        Ok(sent) => assert!(
            sent.receivers.iter().all(|r| r.handle != other),
            "went to another dev session: {sent:?}"
        ),
        Err(e) => assert!(e.to_string().contains("closed"), "{e}"),
    }
}

#[test]
fn a_session_on_the_same_branch_succeeds_the_closed_one() {
    let s = store();
    let me = sender(&s);
    let closed = dev(&s, "one", Some("feat/a"));
    s.leave(&mac(), &closed, T0 + 10).unwrap();
    let next = dev(&s, "two", Some("feat/a"));
    let sent = send(&s, ask(&me, &closed), LATER).unwrap();
    assert_eq!(sent.receivers[0].handle, next);
}

#[test]
fn the_default_branch_makes_no_successor() {
    let s = store();
    let me = sender(&s);
    let closed = dev(&s, "one", Some("main"));
    s.leave(&mac(), &closed, T0 + 10).unwrap();
    dev(&s, "two", Some("main"));
    let said = refusal(send(&s, ask(&me, &closed), LATER));
    assert!(said.contains("closed"), "{said}");
}

#[test]
fn a_closed_session_with_a_branch_is_woken() {
    let s = store();
    let me = sender(&s);
    let closed = dev(&s, "one", Some("feat/a"));
    processes(&s, &[], LATER);
    let sent = send(&s, ask(&me, &closed), LATER + 60).unwrap();
    assert_eq!(sent.receivers[0].handle, closed);
    assert_eq!(sent.wake, Some(WakeOutcome::Requested));
}

#[test]
fn an_ask_waiting_when_the_session_closes_is_refused_and_the_sender_is_woken() {
    let s = store();
    let me = sender(&s);
    let closed = dev(&s, "one", None);
    let id = send(&s, ask(&me, &closed), T0 + 5).unwrap().id.unwrap();
    // The sender goes idle; then the session is gone.
    processes(&s, &[], T0 + 60);
    s.claim_wakes(&mac_host(), LATER).unwrap();
    let inbox = s.inbox(&gm(), &me, LATER + 1).unwrap();
    let text: String = inbox.messages.iter().map(|m| m.rendered.clone()).collect();
    assert!(
        text.contains("Not delivered")
            && text.contains("closed")
            && text.contains(&format!("#{id}")),
        "{text}"
    );
    assert!(
        inbox.messages.iter().any(|m| m.urgent),
        "an idle sender is woken for it"
    );
}

#[test]
fn an_ask_sent_with_queue_is_kept_and_reaches_the_successor() {
    let s = store();
    let me = sender(&s);
    let closed = dev(&s, "one", Some("feat/a"));
    s.leave(&mac(), &closed, T0 + 10).unwrap();
    let o = Outgoing {
        queue: true,
        ..ask(&me, &closed)
    };
    send(&s, o, LATER).unwrap();
    let next = dev(&s, "two", Some("feat/a"));
    let inbox = s.inbox(&mac(), &next, LATER + 10).unwrap();
    assert!(
        inbox
            .messages
            .iter()
            .any(|m| m.text.contains("check the sound")),
        "{inbox:?}"
    );
}

#[test]
fn an_idle_codex_without_a_session_id_is_said_to_be_unreachable() {
    let s = store();
    let me = sender(&s);
    let codex = agent("mac", "codex");
    let new = NewSession {
        roles: vec!["dev".into()],
        project: "demo".into(),
        ..NewSession::default()
    };
    let h = s.register(&codex, new, T0).unwrap().handle;
    let sent = send(&s, ask(&me, &h), LATER).unwrap();
    assert_eq!(sent.wake, Some(WakeOutcome::CannotWake));
}

#[test]
fn an_unreachable_idle_session_is_not_blocked_and_the_sender_is_woken() {
    let s = store();
    let me = sender(&s);
    let h = dev(&s, "one", None);
    send(&s, ask(&me, &h), LATER).unwrap();
    let job = s.claim_wakes(&mac_host(), LATER + 1).unwrap().remove(0);
    s.finish_wake(
        &mac_host(),
        job.id,
        Finish::Unsupported {
            reason: "not reachable while idle, reads at its next turn".into(),
        },
        LATER + 2,
    )
    .unwrap();
    let inbox = s.inbox(&gm(), &me, LATER + 3).unwrap();
    assert!(
        inbox
            .messages
            .iter()
            .any(|m| m.urgent && m.text.contains("not reachable while idle")),
        "{inbox:?}"
    );
    let again = send(
        &s,
        Outgoing {
            what: Some("other".into()),
            ..ask(&me, &h)
        },
        LATER + 4,
    )
    .unwrap();
    assert_ne!(again.wake, Some(WakeOutcome::CannotWake), "it is not stuck");
}

fn merged() -> ForgeEvent {
    ForgeEvent::Merged(Merged {
        repo: "acme/demo".into(),
        number: Some(7),
        branch: Some("feat/a".into()),
        head: None,
        base: None,
        default_branch: None,
    })
}

fn watch(s: &Store, handle: &str, now: i64) -> Result<Watched, SessionError> {
    s.watch(&gm(), handle, "acme/demo#8", now)
}

#[test]
fn a_watch_of_a_repository_that_never_sent_a_webhook_is_refused() {
    let s = store();
    let me = sender(&s);
    match watch(&s, &me, T0 + 1) {
        Err(SessionError::Invalid(why)) => {
            assert!(
                why.contains("webhook") && why.contains("chappe-bus"),
                "{why}"
            )
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_watch_of_a_quiet_repository_says_when_it_was_heard_last() {
    let s = store();
    let me = sender(&s);
    s.log_webhook("github", "Acme/Demo", "push", "accepted", T0 - 30 * 86_400)
        .unwrap();
    s.forge_event("d1", Some(&merged()), T0).unwrap();
    match watch(&s, &me, T0 + 1) {
        Ok(Watched::Waiting { quiet_since }) => assert_eq!(quiet_since, Some(T0 - 30 * 86_400)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_watch_of_a_heard_repository_is_accepted_and_a_merged_one_told_at_once() {
    let s = store();
    let me = sender(&s);
    s.log_webhook("github", "acme/demo", "push", "accepted", T0)
        .unwrap();
    s.forge_event("d1", Some(&merged()), T0).unwrap();
    match watch(&s, &me, T0 + 1) {
        Ok(Watched::Waiting { quiet_since: None }) => {}
        other => panic!("{other:?}"),
    }
    match s.watch(&gm(), &me, "acme/demo#7", T0 + 2) {
        Ok(Watched::Already(state)) => assert_eq!(state, "merged"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn queue_is_remembered_for_a_successor_and_refused_without_a_handle() {
    let s = store();
    let me = sender(&s);
    let closed = dev(&s, "one", Some("feat/a"));
    s.leave(&mac(), &closed, T0 + 10).unwrap();
    let next = dev(&s, "two", Some("feat/a"));
    let kept = Outgoing {
        queue: true,
        ..ask(&me, &closed)
    };
    let sent = send(&s, kept, LATER).unwrap();
    assert_eq!(sent.receivers[0].handle, next);
    assert_eq!(sent.route.map(|r| r.as_str()), Some("kept"));
    let role = Outgoing {
        queue: true,
        ..ask(&me, "@dev")
    };
    let said = refusal(send(&s, role, LATER + 1));
    assert!(
        said.contains("--queue") && said.contains("handle"),
        "{said}"
    );
}

#[test]
fn an_unreachable_session_is_reported_once_for_each_ask() {
    let s = store();
    let first = sender(&s);
    let second = dev(&s, "two", None);
    let h = dev(&s, "one", None);
    let reason = || Finish::Unsupported {
        reason: "not reachable while idle, reads at its next turn".into(),
    };
    let wake = |at: i64| {
        let job = s.claim_wakes(&mac_host(), at).unwrap().remove(0);
        s.finish_wake(&mac_host(), job.id, reason(), at + 1)
            .unwrap();
    };
    send(&s, ask(&first, &h), LATER).unwrap();
    wake(LATER + 1);
    assert_eq!(s.inbox(&gm(), &first, LATER + 3).unwrap().messages.len(), 1);
    s.host_is_up("mac", LATER + 1000);
    let o = Outgoing {
        what: Some("another".into()),
        ..ask(&second, &h)
    };
    s.send(&mac(), o, LATER + 1000).unwrap();
    wake(LATER + 1001);
    assert_eq!(
        s.inbox(&mac(), &second, LATER + 1003)
            .unwrap()
            .messages
            .len(),
        1
    );
    assert!(
        s.inbox(&gm(), &first, LATER + 1004)
            .unwrap()
            .messages
            .is_empty()
    );
}

#[test]
fn an_ask_another_receiver_still_holds_is_not_reported_as_undelivered() {
    let s = store();
    let me = sender(&s);
    let closed = dev(&s, "one", None);
    let other = dev(&s, "two", None);
    let id = send(&s, ask(&me, &closed), T0 + 5).unwrap().id.unwrap();
    s.messages()
        .queue_message(id, std::slice::from_ref(&other))
        .unwrap();
    processes(&s, &["two"], T0 + 60);
    s.claim_wakes(&mac_host(), LATER).unwrap();
    let inbox = s.inbox(&gm(), &me, LATER + 1).unwrap();
    assert!(
        inbox.messages.is_empty() && inbox.notes.is_empty(),
        "{inbox:?}"
    );
}
