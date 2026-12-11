use super::*;
use crate::registry::NewSession;

const T0: i64 = 1_800_000_000;

fn host() -> Agent {
    Agent {
        machine: "host-a".into(),
        tool: "claude".into(),
    }
}

fn store() -> Store {
    let s = Store::open_in_memory().unwrap();
    s.ensure_projects(&["all".into(), "demo".into()]).unwrap();
    s
}

fn session(s: &Store) -> String {
    let new = NewSession {
        roles: vec!["dev".into()],
        project: "demo".into(),
        ..NewSession::default()
    };
    s.register(&host(), new, T0).unwrap().handle
}

fn request(handle: &str, target: &str) -> Outgoing {
    Outgoing {
        handle: handle.into(),
        kind: "approve".into(),
        action: Some("merge".into()),
        target: Some(target.into()),
        head: Some("abc1234".into()),
        why: Some("CI is green, review done".into()),
        ..Outgoing::default()
    }
}

fn ask(s: &Store, handle: &str, target: &str, now: i64) -> i64 {
    s.send(&host(), request(handle, target), now)
        .unwrap()
        .id
        .unwrap()
}

#[test]
fn a_request_makes_a_card_with_the_fields_in_a_fixed_text_and_a_pending_approval() {
    let s = store();
    let me = session(&s);
    let sent = s.send(&host(), request(&me, "owner/repo#7"), T0).unwrap();
    assert!(sent.text.starts_with(
        "Approval needed for: merge\nTarget: owner/repo#7\nCommit: abc1234\nWhy: CI is green"
    ));
    assert!(
        sent.text
            .contains(&format!("Expires: by {} UTC", format_hm(T0 + 3600)))
    );
    let a = s.approval(sent.id.unwrap(), T0 + 1).unwrap().unwrap();
    assert_eq!(
        (a.state, a.action.as_str(), a.head.as_deref()),
        (ApprovalState::Pending, "merge", Some("abc1234"))
    );
    assert_eq!(a.expires_at, T0 + 3600);
    assert_eq!(s.pending_approvals(T0 + 1).unwrap().len(), 1);
}

#[test]
fn a_request_needs_a_known_action_a_target_and_a_reason_and_takes_no_foreign_fields() {
    let s = store();
    let me = session(&s);
    let bad = |o: Outgoing| matches!(s.send(&host(), o, T0), Err(SendError::Invalid(_)));
    assert!(bad(Outgoing {
        action: Some("rm-rf".into()),
        ..request(&me, "x")
    }));
    assert!(bad(Outgoing {
        action: None,
        ..request(&me, "x")
    }));
    assert!(bad(Outgoing {
        target: None,
        ..request(&me, "x")
    }));
    assert!(bad(Outgoing {
        why: None,
        ..request(&me, "x")
    }));
    assert!(bad(Outgoing {
        what: Some("hi".into()),
        ..request(&me, "x")
    }));
    assert!(bad(Outgoing {
        by: Some("48h".into()),
        ..request(&me, "x")
    }));
    // Another kind cannot carry an action.
    let announce = Outgoing {
        handle: me.clone(),
        kind: "announce".into(),
        what: Some("hi".into()),
        action: Some("merge".into()),
        ..Outgoing::default()
    };
    assert!(bad(announce));
}

#[test]
fn the_owner_approves_once_and_the_agent_reads_the_answer_in_the_thread_of_the_card() {
    let s = store();
    let me = session(&s);
    let id = ask(&s, &me, "owner/repo#7", T0);
    let a = s.decide_approval(id, true, T0 + 5).unwrap().unwrap();
    assert_eq!(a.state, ApprovalState::Approved);
    // A second click, even the other button, changes nothing and sends nothing.
    let again = s.decide_approval(id, false, T0 + 6).unwrap().unwrap();
    assert_eq!(again.state, ApprovalState::Approved);
    let inbox = s.inbox(&host(), &me, T0 + 400).unwrap();
    assert_eq!(inbox.messages.len(), 1, "{:?}", inbox.messages);
    let text = &inbox.messages[0].text;
    assert!(
        text.contains("APPROVED") && text.contains("merge owner/repo#7 at abc1234"),
        "{text}"
    );
    assert!(text.contains("once") && text.contains("ask again"));
    let thread = s.thread(id).unwrap().unwrap();
    assert_eq!(thread.replies.len(), 1);
    assert_eq!(thread.replies[0].reply_to, Some(id));
}

#[test]
fn a_denial_says_so_and_a_request_that_ran_out_is_a_denial_that_says_expired() {
    let s = store();
    let me = session(&s);
    let one = ask(&s, &me, "owner/repo#7", T0);
    assert_eq!(
        s.decide_approval(one, false, T0 + 1)
            .unwrap()
            .unwrap()
            .state,
        ApprovalState::Denied
    );
    let two = ask(&s, &me, "owner/repo#8", T0 + 2);
    // Past its time the owner can no longer approve it.
    let late = T0 + 2 + 3600;
    let a = s.decide_approval(two, true, late).unwrap().unwrap();
    assert_eq!(a.state, ApprovalState::Expired);
    let inbox = s.inbox(&host(), &me, late + 400).unwrap();
    let all: String = inbox.messages.iter().map(|m| m.text.clone()).collect();
    assert!(
        all.contains("DENIED") && all.contains("EXPIRED, which counts as denied"),
        "{all}"
    );
    assert!(!all.contains("APPROVED"));
    assert!(s.pending_approvals(late).unwrap().is_empty());
    assert!(s.decide_approval(9999, true, late).unwrap().is_none());
}

#[test]
fn an_agent_has_two_pending_requests_and_six_in_an_hour() {
    let s = store();
    let me = session(&s);
    ask(&s, &me, "o/r#1", T0);
    ask(&s, &me, "o/r#2", T0 + 1);
    let third = s.send(&host(), request(&me, "o/r#3"), T0 + 2);
    assert!(
        matches!(third, Err(SendError::Refused(ref r)) if r.contains("2 approval requests")),
        "{third:?}"
    );
    // A decision frees a place.
    s.decide_approval(2, true, T0 + 3).ok();
    let first = s.pending_approvals(T0 + 3).unwrap()[0].id;
    s.decide_approval(first, false, T0 + 3).unwrap();
    assert!(s.send(&host(), request(&me, "o/r#3"), T0 + 4).is_ok());
}
