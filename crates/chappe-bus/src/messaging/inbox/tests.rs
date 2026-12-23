//! The pure part of the inbox: what it hands over and what it holds back.

use super::*;

const INBOX_INTERVAL: i64 = 5 * 60;

const T0: i64 = 1_800_000_000;

fn item(id: i64, kind: Kind) -> InboxItem {
    InboxItem {
        id,
        kind,
        from: "kernel-1".into(),
        from_name: None,
        agent: None,
        project: "p".into(),
        topic: "general".into(),
        text: format!("text {id}"),
        reply_by: None,
        urgent: false,
        rendered: String::new(),
    }
}

fn ids(inbox: &Inbox) -> Vec<i64> {
    inbox.messages.iter().map(|i| i.id).collect()
}

#[test]
fn nothing_waiting_hands_over_nothing_but_the_notes() {
    let inbox = inbox_plan(
        vec![],
        Some(T0),
        vec!["note".into()],
        T0 + 1,
        INBOX_INTERVAL,
    );
    assert_eq!(
        inbox,
        Inbox {
            notes: vec!["note".into()],
            messages: vec![],
            waiting: 0,
            next_in_secs: None,
            swept: vec![],
        }
    );
}

#[test]
fn everything_comes_when_nothing_was_delivered_lately() {
    let waiting = vec![item(1, Kind::Notice), item(2, Kind::Ask)];
    let inbox = inbox_plan(waiting.clone(), None, vec![], T0, INBOX_INTERVAL);
    assert_eq!(
        (ids(&inbox), inbox.waiting, inbox.next_in_secs),
        (vec![1, 2], 0, None)
    );
    let inbox = inbox_plan(
        waiting,
        Some(T0 - INBOX_INTERVAL),
        vec![],
        T0,
        INBOX_INTERVAL,
    );
    assert_eq!(ids(&inbox), [1, 2], "the interval has passed");
}

#[test]
fn inside_the_interval_only_what_waits_for_an_answer_comes() {
    let waiting = vec![
        item(1, Kind::Notice),
        item(2, Kind::Ask),
        item(3, Kind::Announce),
        item(4, Kind::Answer),
        item(5, Kind::Owner),
    ];
    let inbox = inbox_plan(waiting, Some(T0 - 60), vec![], T0, INBOX_INTERVAL);
    assert_eq!(ids(&inbox), [2, 4, 5]);
    assert_eq!(inbox.waiting, 2);
    assert_eq!(inbox.next_in_secs, Some(INBOX_INTERVAL - 60));
}

#[test]
fn inside_the_interval_with_nothing_urgent_says_when_to_come_back() {
    let inbox = inbox_plan(
        vec![item(1, Kind::Notice)],
        Some(T0 - 10),
        vec![],
        T0,
        INBOX_INTERVAL,
    );
    assert!(inbox.messages.is_empty());
    assert_eq!(
        (inbox.waiting, inbox.next_in_secs),
        (1, Some(INBOX_INTERVAL - 10))
    );
}

#[test]
fn inside_the_interval_with_only_urgent_messages_names_no_next_time() {
    let inbox = inbox_plan(
        vec![item(1, Kind::Ask)],
        Some(T0 - 10),
        vec![],
        T0,
        INBOX_INTERVAL,
    );
    assert_eq!(
        (ids(&inbox), inbox.waiting, inbox.next_in_secs),
        (vec![1], 0, None)
    );
}

mod over_the_fake {
    //! The read, decide, apply of the inbox against the in-memory fake.

    use super::*;
    use crate::registry::NewSession;
    use crate::storage::fake::Fake;
    use crate::storage::{MessageStore, NewRecord, RegistryStore};

    fn agent(machine: &str) -> Agent {
        Agent {
            machine: machine.into(),
            tool: "claude".into(),
        }
    }

    /// `audio-1` of host-a has an ask and a notice of `kernel-1` queued, and a note.
    fn fake() -> Fake {
        let f = Fake::new();
        let new = NewSession {
            roles: vec!["audio".into()],
            project: "p".into(),
            ..NewSession::default()
        };
        f.insert_session("audio-1", &agent("host-a"), &new, false, T0)
            .unwrap();
        f.ensure_project("p").unwrap();
        for kind in [Kind::Ask, Kind::Notice] {
            let id = f
                .add_message(&NewRecord::plain(
                    "p", GENERAL, "kernel-1", kind, "text", T0,
                ))
                .unwrap();
            f.queue_message(id, &["audio-1".to_string()]).unwrap();
        }
        f.leave_note("audio-1", "note", T0).unwrap();
        f
    }

    fn read(f: &Fake, machine: &str, now: i64) -> std::result::Result<Inbox, SessionError> {
        f.atomic(|tx| inbox_in(tx, &agent(machine), "audio-1", now, &Default::default()))
            .unwrap()
    }

    #[test]
    fn the_inbox_hands_over_the_queue_and_the_notes_once() {
        let f = fake();
        let inbox = read(&f, "host-a", T0 + 10).unwrap();
        assert_eq!(ids(&inbox), [1, 2]);
        assert_eq!(inbox.notes, ["note"]);
        assert!(
            inbox.messages[0]
                .rendered
                .starts_with("[chappe] From kernel-1")
        );
        assert_eq!(f.last_delivered("audio-1").unwrap(), Some(T0 + 10));
        assert_eq!(f.session("audio-1").unwrap().unwrap().last_seen, T0 + 10);
        let again = read(&f, "host-a", T0 + 11).unwrap();
        assert!(again.messages.is_empty() && again.notes.is_empty());
    }

    #[test]
    fn a_session_of_another_agent_gets_nothing_and_changes_nothing() {
        let f = fake();
        assert!(matches!(
            read(&f, "host-b", T0 + 10),
            Err(SessionError::Forbidden)
        ));
        assert_eq!(f.queued("audio-1").unwrap().len(), 2);
        assert_eq!(f.session("audio-1").unwrap().unwrap().last_seen, T0);
    }

    #[test]
    fn what_is_held_back_waits_and_what_is_handed_over_is_rendered() {
        let f = fake();
        read(&f, "host-a", T0 + 10).unwrap();
        for kind in [Kind::Notice, Kind::Ask] {
            let id = f
                .add_message(&NewRecord::plain(
                    "p",
                    GENERAL,
                    "kernel-1",
                    kind,
                    "more",
                    T0 + 20,
                ))
                .unwrap();
            f.queue_message(id, &["audio-1".to_string()]).unwrap();
        }
        let inbox = read(&f, "host-a", T0 + 30).unwrap();
        assert_eq!((ids(&inbox), inbox.waiting), (vec![4], 1));
        assert!(
            inbox.messages[0]
                .rendered
                .starts_with("[chappe] From kernel-1")
        );
        assert_eq!(f.queued("audio-1").unwrap().len(), 1, "the notice waits");
    }
}
