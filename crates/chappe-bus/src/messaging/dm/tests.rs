use super::*;
use crate::registry::NewSession;

const T0: i64 = 1_800_000_000;

fn devbox() -> Agent {
    Agent {
        machine: "host-a".into(),
        tool: "claude".into(),
    }
}

fn session(s: &Store, role: &str, project: &str) -> String {
    let new = NewSession {
        roles: vec![role.into()],
        project: project.into(),
        ..NewSession::default()
    };
    s.register(&devbox(), new, T0).unwrap().handle
}

fn store() -> Store {
    let s = Store::open_in_memory().unwrap();
    s.ensure_projects(&["all".into(), "demo".into()]).unwrap();
    s.create_topic("all", "lab", None, OWNER, T0).unwrap();
    s
}

#[test]
fn a_message_of_the_owner_to_a_session_reaches_that_session_only() {
    let s = store();
    let (a, b) = (session(&s, "dev", "demo"), session(&s, "audio", "demo"));
    let dm = s.owner_dm(&a, "please look at the driver", T0 + 1).unwrap();
    assert_eq!(dm.message.sender, OWNER);
    assert_eq!(dm.message.target.as_deref(), Some(a.as_str()));
    // The session is working: it reads it at its next step, no wake needed.
    assert_eq!(dm.wake, WakeOutcome::NotNeeded);
    let inbox = s.inbox(&devbox(), &a, T0 + 2).unwrap();
    assert_eq!(inbox.messages.len(), 1);
    assert!(
        inbox.messages[0]
            .rendered
            .contains("please look at the driver")
    );
    assert!(s.inbox(&devbox(), &b, T0 + 2).unwrap().messages.is_empty());
}

#[test]
fn an_idle_session_with_a_host_is_woken_for_a_message_of_the_owner() {
    let s = store();
    let a = session(&s, "dev", "demo");
    s.host_is_up("host-a", T0 + 10);
    // An hour of silence: the session is idle.
    let late = T0 + 3600;
    s.host_is_up("host-a", late);
    let dm = s.owner_dm(&a, "wake up", late).unwrap();
    assert_eq!(dm.wake, WakeOutcome::Requested);
}

#[test]
fn what_the_owner_may_not_send_is_refused() {
    let s = store();
    let a = session(&s, "dev", "demo");
    assert!(matches!(
        s.owner_dm(&a, "   ", T0),
        Err(SendError::Invalid(_))
    ));
    assert!(matches!(
        s.owner_dm("nobody-0000", "hi", T0),
        Err(SendError::Unavailable(_))
    ));
    s.leave(&devbox(), &a, T0 + 1).unwrap();
    assert!(matches!(
        s.owner_dm(&a, "hi", T0 + 2),
        Err(SendError::Unavailable(_))
    ));
}

#[test]
fn the_conversation_with_a_session_has_both_sides_and_nothing_else() {
    let s = store();
    let (a, b) = (session(&s, "dev", "demo"), session(&s, "audio", "demo"));
    s.owner_dm(&a, "question for a", T0 + 1).unwrap();
    s.owner_dm(&b, "question for b", T0 + 2).unwrap();
    // The session writes to the owner.
    let say = Outgoing {
        handle: a.clone(),
        kind: "owner".into(),
        what: Some("which driver?".into()),
        why: Some("two exist".into()),
        expect: Some("a name".into()),
        ..Outgoing::default()
    };
    s.send(&devbox(), say, T0 + 3).unwrap();
    // An announcement of the session to everyone is not part of the conversation.
    let chatter = Outgoing {
        handle: a.clone(),
        kind: "announce".into(),
        topic: Some("lab".into()),
        what: Some("starting".into()),
        ..Outgoing::default()
    };
    s.send(&devbox(), chatter, T0 + 4).unwrap();
    let texts: Vec<String> = s
        .dm_messages(&a, 50)
        .unwrap()
        .into_iter()
        .map(|m| m.text)
        .collect();
    assert_eq!(texts.len(), 2, "{texts:?}");
    assert!(texts[0].contains("question for a"));
    assert!(texts[1].contains("which driver?"));
}

#[test]
fn a_message_of_the_owner_goes_to_a_working_session_that_is_not_a_steward() {
    let s = store_with_session();
    let working = s.session(&s_handle(&s)).unwrap();
    let handle = working.as_ref().unwrap().handle.clone();
    assert_eq!(
        dm_receiver(&handle, working.clone(), T0).unwrap().handle,
        handle
    );
    let refused = |s: Option<Session>| dm_receiver(&handle, s, T0).unwrap_err().to_string();
    let expected = format!("{handle} is not a session that works now");
    assert_eq!(refused(None), expected);
    let bot = working.clone().map(|s| Session { steward: true, ..s });
    assert_eq!(refused(bot), expected);
    let left = working.map(|s| Session {
        left_at: Some(T0),
        ..s
    });
    assert_eq!(refused(left), expected);
}

fn store_with_session() -> Store {
    let s = Store::open_in_memory().unwrap();
    s.ensure_projects(&["demo".into()]).unwrap();
    session(&s, "dev", "demo");
    s
}

fn s_handle(s: &Store) -> String {
    s.sessions(crate::registry::Filter::default(), T0).unwrap()[0]
        .handle
        .clone()
}
