use super::*;
use crate::chat::NewMessage;
use crate::registry::NewSession;

const T0: i64 = 1_800_000_000;

fn devbox() -> Agent {
    Agent {
        machine: "host-a".into(),
        tool: "claude".into(),
    }
}

fn store() -> Store {
    let s = Store::open_in_memory().unwrap();
    s.ensure_projects(&["demo".into()]).unwrap();
    s
}

fn session(s: &Store) -> String {
    let new = NewSession {
        roles: vec!["dev".into()],
        project: "demo".into(),
        ..NewSession::default()
    };
    s.register(&devbox(), new, T0).unwrap().handle
}

fn say(s: &Store, sender: &str, text: &str) -> i64 {
    s.add_message(&NewMessage {
        project: "demo",
        topic: "general",
        sender,
        kind: Kind::Announce,
        text,
    })
    .unwrap()
    .id
}

#[test]
fn the_owner_replies_to_a_message_and_only_its_author_gets_the_reply() {
    let s = store();
    let (a, b) = (session(&s), session(&s));
    let root = say(&s, &a, "the driver is ready");
    let reply = s.owner_reply(root, "ship it", T0 + 1).unwrap();
    assert_eq!(reply.message.reply_to, Some(root));
    assert_eq!(reply.message.target.as_deref(), Some(a.as_str()));
    let inbox = s.inbox(&devbox(), &a, T0 + 2).unwrap();
    assert!(inbox.messages[0].rendered.contains("ship it"));
    assert!(s.inbox(&devbox(), &b, T0 + 2).unwrap().messages.is_empty());
    // A reply to a reply goes to the same thread.
    let again = s
        .owner_reply(reply.message.id, "and tag it", T0 + 3)
        .unwrap();
    assert_eq!(again.message.reply_to, Some(root));
    let t = s.thread(reply.message.id).unwrap().unwrap();
    assert_eq!(t.root.id, root);
    assert_eq!(t.replies.len(), 2);
    assert_eq!(t.state, ThreadState::Open);
}

#[test]
fn a_reply_needs_an_author_who_is_here_and_text() {
    let s = store();
    let a = session(&s);
    let own = say(&s, OWNER, "a note of mine");
    assert!(matches!(
        s.owner_reply(own, "hi", T0),
        Err(SendError::Unavailable(_))
    ));
    let root = say(&s, &a, "hello");
    assert!(matches!(
        s.owner_reply(root, "  ", T0),
        Err(SendError::Invalid(_))
    ));
    assert!(matches!(
        s.owner_reply(9999, "hi", T0),
        Err(SendError::Unavailable(_))
    ));
    s.leave(&devbox(), &a, T0 + 1).unwrap();
    assert!(matches!(
        s.owner_reply(root, "hi", T0 + 2),
        Err(SendError::Unavailable(_))
    ));
}

#[test]
fn a_closed_thread_takes_no_replies_and_can_be_opened_again() {
    let s = store();
    let a = session(&s);
    let root = say(&s, &a, "question");
    s.set_thread_state(root, ThreadState::Closed, T0).unwrap();
    assert_eq!(s.thread(root).unwrap().unwrap().state, ThreadState::Closed);
    assert!(matches!(
        s.owner_reply(root, "late", T0 + 1),
        Err(SendError::Unavailable(_))
    ));
    s.set_thread_state(root, ThreadState::Open, T0 + 2).unwrap();
    assert!(s.owner_reply(root, "now", T0 + 3).is_ok());
    // The state belongs to the root, whichever message of the thread is named.
    let reply = s.thread(root).unwrap().unwrap().replies[0].id;
    s.set_thread_state(reply, ThreadState::Archived, T0 + 4)
        .unwrap();
    assert_eq!(
        s.thread(root).unwrap().unwrap().state,
        ThreadState::Archived
    );
}

#[test]
fn an_archived_thread_leaves_the_feed_and_comes_back_when_opened() {
    let s = store();
    let a = session(&s);
    let root = say(&s, &a, "old business");
    let other = say(&s, &a, "current business");
    let reply = s.owner_reply(root, "done", T0).unwrap().message.id;
    let ids = |s: &Store| -> Vec<i64> {
        s.recent_messages("demo", "general", 50)
            .unwrap()
            .iter()
            .map(|m| m.id)
            .collect()
    };
    assert_eq!(ids(&s), [root, other, reply]);
    s.set_thread_state(root, ThreadState::Archived, T0 + 1)
        .unwrap();
    assert_eq!(ids(&s), [other]);
    s.set_thread_state(root, ThreadState::Open, T0 + 2).unwrap();
    assert_eq!(ids(&s), [root, other, reply]);
}

mod decide {
    //! The pure parts: a thread from its messages, and who a reply goes to.

    use super::*;

    fn message(id: i64, sender: &str, reply_to: Option<i64>) -> Message {
        Message {
            id,
            project: "demo".into(),
            topic: "audio".into(),
            sender: sender.into(),
            sender_name: None,
            kind: Kind::Announce,
            text: "x".into(),
            created_at: T0,
            target: None,
            ask: None,
            answers: None,
            reply_to,
        }
    }

    #[test]
    fn a_thread_is_its_root_and_the_replies() {
        let all = vec![message(3, "dev-1", None), message(5, OWNER, Some(3))];
        let t = thread_of(3, all.clone(), ThreadState::Closed).unwrap();
        assert_eq!(
            (t.root.id, t.replies.len(), t.state),
            (3, 1, ThreadState::Closed)
        );
        assert!(
            thread_of(4, all, ThreadState::Open).is_none(),
            "the root is not there"
        );
        assert!(thread_of(3, vec![], ThreadState::Open).is_none());
    }

    #[test]
    fn a_reply_goes_to_the_author_of_an_open_thread() {
        let open = thread_of(3, vec![message(3, "dev-1", None)], ThreadState::Open).unwrap();
        assert_eq!(reply_target(&open).unwrap(), ("dev-1", "demo", "audio", 3));
        let closed = Thread {
            state: ThreadState::Archived,
            ..open
        };
        let err = reply_target(&closed).unwrap_err().to_string();
        assert_eq!(err, "the thread of #3 is archived: open it to reply");
    }
}

#[test]
fn a_thread_with_more_replies_than_the_limit_still_opens_at_its_root() {
    let s = store();
    let a = session(&s);
    let root = say(&s, &a, "the driver is ready");
    for i in 0..505 {
        s.owner_reply(root, "again", T0 + 1 + i).unwrap();
    }
    let t = s.thread(root).unwrap().unwrap();
    assert_eq!(t.root.id, root);
    assert_eq!(t.replies.len(), 499);
}
