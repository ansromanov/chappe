//! The contract of [`MessageStore`]: projects, topics and messages here, the queue methods
//! in `message_queue.rs`. Each test runs its checks once called directly and once, on a
//! fresh backend seeded the same way, with every call in its own `atomic`
//! (see `Backend::queue_ways`).

use super::wake::T0;
use super::*;
use crate::chat::{AskInfo, Message, TopicInfo};
use crate::message::{GENERAL, Kind, OWNER};
use crate::storage::message::METHODS;
use crate::storage::{MessageStore, NewRecord, TopicFacts};

impl Backend {
    pub(super) fn messages(&self) -> &dyn MessageStore {
        match self {
            Backend::Sqlite(s) => s,
            Backend::Fake(s) => s,
            Backend::Postgres(p) => &p.pg,
        }
    }

    /// Archives the thread that starts with message `root`.
    fn archive_thread(&self, root: i64) {
        match self {
            Backend::Sqlite(s) => {
                s.conn()
                    .execute(
                        "INSERT INTO threads (root_id, state, at) VALUES (?1, 'archived', 0)",
                        [root],
                    )
                    .unwrap();
            }
            Backend::Fake(s) => s.archive_thread(root),
            Backend::Postgres(p) => {
                p.db.client()
                    .execute(
                        "INSERT INTO threads (root_id, state, at) VALUES ($1, 'archived', 0)",
                        &[&root],
                    )
                    .unwrap();
            }
        }
    }
}

fn projects(s: &Backend) {
    s.messages().ensure_project("demo").unwrap();
    s.messages().ensure_project("all").unwrap();
}

fn post(m: &dyn MessageStore, topic: &str, sender: &str, text: &str, at: i64) -> i64 {
    m.add_message(&NewRecord::plain(
        "demo",
        topic,
        sender,
        Kind::Announce,
        text,
        at,
    ))
    .unwrap()
}

fn names(topics: &[(String, TopicInfo)]) -> Vec<(String, String)> {
    topics
        .iter()
        .map(|(p, t)| (p.clone(), t.name.clone()))
        .collect()
}

fn info(name: &str, about: &str) -> TopicInfo {
    TopicInfo {
        name: name.into(),
        about: Some(about.into()),
        messages: 0,
        last_at: None,
        unread: 0,
    }
}

contract_tests! {
    ensure_project_adds_general_and_events_once => |s| {
        s.queue_ways(|_| {}, |_, m| {
            m.ensure_project("demo").unwrap();
            m.ensure_project("demo").unwrap();
            assert_eq!(
                m.topics().unwrap(),
                [
                    ("demo".to_string(), info(GENERAL, "Project-wide topic, open to everyone")),
                    (
                        "demo".to_string(),
                        info("events", "Forge events: leases, red main, releases, daily summary"),
                    ),
                ]
            );
        });
    }

    topics_come_with_all_first_and_general_first => |s| {
        s.queue_ways(projects, |_, m| {
            m.ensure_project("core").unwrap();
            m.add_topic("demo", "zeta", None, OWNER, T0).unwrap();
            m.add_topic("demo", "audio", Some("sound"), "audio-1", T0).unwrap();
            let pairs = |list: &[(&str, &str)]| -> Vec<(String, String)> {
                list.iter().map(|(p, t)| (p.to_string(), t.to_string())).collect()
            };
            assert_eq!(
                names(&m.topics().unwrap()),
                pairs(&[
                    ("all", "general"),
                    ("all", "events"),
                    ("core", "general"),
                    ("core", "events"),
                    ("demo", "general"),
                    ("demo", "audio"),
                    ("demo", "events"),
                    ("demo", "zeta"),
                ])
            );
        });
    }

    topics_count_messages_and_what_the_owner_has_not_read => |s| {
        s.queue_ways(projects, |_, m| {
            // Only what is for the owner counts: agents talk among themselves without him.
            let ask_owner = |text, at| m.add_message(&NewRecord::plain("demo", GENERAL, "dev-1", Kind::Owner, text, at)).unwrap();
            m.add_message(&NewRecord { to_handle: Some("dev-2"), ..NewRecord::plain("demo", GENERAL, "dev-1", Kind::Ask, "between agents", T0 - 1) }).unwrap();
            ask_owner("one", T0);
            post(m, GENERAL, OWNER, "mine", T0 + 5);
            let unread = |m: &dyn MessageStore| {
                let topics = m.topics().unwrap();
                let (_, t) = topics.iter().find(|(p, t)| p == "demo" && t.name == GENERAL).unwrap();
                (t.messages, t.last_at, t.unread)
            };
            assert_eq!(unread(m), (3, Some(T0 + 5), 1), "only a question to the owner is unread");
            m.mark_read("demo", GENERAL).unwrap();
            assert_eq!(unread(m), (3, Some(T0 + 5), 0));
            m.add_message(&NewRecord { target: Some(OWNER), ..NewRecord::plain("demo", GENERAL, "dev-1", Kind::Notice, "for the owner", T0 + 6) }).unwrap();
            assert_eq!(unread(m).2, 1, "a notice to the owner counts");
            m.mark_read("demo", "events").unwrap();
            m.mark_read("demo", GENERAL).unwrap();
            m.mark_read("demo", GENERAL).unwrap();
            assert_eq!(unread(m).2, 0, "reading twice changes nothing");
        });
    }

    topic_reads_one_topic => |s| {
        s.queue_ways(projects, |_, m| {
            m.add_topic("demo", "audio", Some("sound"), "audio-1", T0).unwrap();
            post(m, "audio", "dev-1", "x", T0 + 3);
            assert_eq!(
                m.topic("demo", "audio").unwrap(),
                Some(TopicInfo { messages: 1, last_at: Some(T0 + 3), ..info("audio", "sound") }),
                "unread is not counted here"
            );
            assert_eq!(m.topic("all", "audio").unwrap(), None);
            assert_eq!(m.topic("nope", GENERAL).unwrap(), None);
        });
    }

    topic_facts_tell_what_a_new_topic_needs => |s| {
        s.queue_ways(projects, |_, m| {
            m.add_topic("demo", "a", None, "audio-1", T0).unwrap();
            m.add_topic("demo", "b", None, "audio-1", T0 + 10).unwrap();
            m.add_topic("all", "c", None, "audio-1", T0 + 20).unwrap();
            m.add_topic("demo", "d", None, "kernel-1", T0 + 20).unwrap();
            assert_eq!(
                m.topic_facts("demo", "a", "audio-1", T0).unwrap(),
                TopicFacts { project_exists: true, exists: true, created_lately: 2, in_project: 5 },
                "only topics made after `since` count, in any project"
            );
            assert_eq!(
                m.topic_facts("demo", "new", "nobody", T0).unwrap(),
                TopicFacts { project_exists: true, exists: false, created_lately: 0, in_project: 5 }
            );
            assert_eq!(
                m.topic_facts("nope", "a", "audio-1", T0 + 100).unwrap(),
                TopicFacts { project_exists: false, exists: false, created_lately: 0, in_project: 0 }
            );
        });
    }

    add_message_numbers_messages_and_message_place_finds_them => |s| {
        s.queue_ways(projects, |_, m| {
            let a = post(m, GENERAL, "dev-1", "a", T0);
            let b = m
                .add_message(&NewRecord::plain("all", "events", "forge", Kind::Notice, "b", T0))
                .unwrap();
            assert!(b > a);
            assert_eq!(m.message_place(a).unwrap(), Some(("demo".into(), GENERAL.into())));
            assert_eq!(m.message_place(b).unwrap(), Some(("all".into(), "events".into())));
            assert_eq!(m.message_place(b + 100).unwrap(), None);
        });
    }

    sent_ask_lookup_is_sender_scoped_and_finds_old_messages => |s| {
        s.queue_ways(projects, |_, m| {
            let ask = m
                .add_message(&NewRecord::plain("demo", GENERAL, "audio-1", Kind::Ask, "old ask", T0))
                .unwrap();
            let other = m
                .add_message(&NewRecord::plain("demo", GENERAL, "kernel-1", Kind::Ask, "other ask", T0 + 1))
                .unwrap();
            for i in 0..1_001 {
                post(m, GENERAL, "audio-1", &format!("later {i}"), T0 + 2 + i);
            }
            assert_eq!(m.sent_ask("audio-1", ask).unwrap().map(|x| x.id), Some(ask));
            assert_eq!(m.sent_ask("kernel-1", ask).unwrap(), None);
            assert_eq!(m.sent_ask("audio-1", other).unwrap(), None);
        });
    }

    recent_messages_are_the_last_of_a_topic_oldest_first => |s| {
        s.queue_ways(projects, |b, m| {
            let first = post(m, GENERAL, "dev-1", "m0", T0);
            for i in 1..5 {
                post(m, GENERAL, "dev-1", &format!("m{i}"), T0 + i);
            }
            post(m, "events", "dev-1", "elsewhere", T0);
            let texts = |m: &dyn MessageStore, limit| -> Vec<String> {
                m.recent_messages("demo", GENERAL, limit).unwrap().into_iter().map(|x| x.text).collect()
            };
            assert_eq!(texts(m, 3), ["m2", "m3", "m4"]);
            let reply = m
                .add_message(&NewRecord { reply_to: Some(first), ..NewRecord::plain("demo", GENERAL, OWNER, Kind::Owner, "re", T0 + 9) })
                .unwrap();
            assert_eq!(texts(m, 10).len(), 6);
            b.archive_thread(first);
            assert_eq!(texts(m, 10), ["m1", "m2", "m3", "m4"], "an archived thread is left out, replies too");
            assert!(m.recent_messages("demo", "nope", 10).unwrap().is_empty());
            assert!(reply > first);
        });
    }

    recent_messages_carry_every_column_and_what_became_of_an_ask => |s| {
        s.queue_ways(projects, |_, m| {
            let ask = m
                .add_message(&NewRecord {
                    sender_name: Some("Sound"),
                    target: Some("@kernel"),
                    to_handle: Some("kernel-1"),
                    reply_by: Some(T0 + 600),
                    from_project: Some("demo"),
                    wait: true,
                    route: Some("session"),
                    meant_for: Some("branch:demo/feat/x"),
                    ..NewRecord::plain("demo", GENERAL, "audio-1", Kind::Ask, "Need: x", T0)
                })
                .unwrap();
            let approve = m
                .add_message(&NewRecord::plain("demo", GENERAL, "audio-1", Kind::Approve, "allow", T0 + 1))
                .unwrap();
            let got = m.recent_messages("demo", GENERAL, 10).unwrap();
            assert_eq!(
                got[0],
                Message {
                    id: ask,
                    project: "demo".into(),
                    topic: GENERAL.into(),
                    sender: "audio-1".into(),
                    sender_name: Some("Sound".into()),
                    kind: Kind::Ask,
                    text: "Need: x".into(),
                    created_at: T0,
                    target: Some("@kernel".into()),
                    ask: Some(AskInfo { delivery: None, delivered_at: None, answered_at: None, reply_by: Some(T0 + 600) }),
                    answers: None,
                    reply_to: None,
                    to_handle: Some("kernel-1".into()),
                    route: Some(crate::messaging::BranchRoute::Session),
                    meant_for: Some("branch:demo/feat/x".into()),
                }
            );
            assert_eq!((got[1].id, got[1].kind, got[1].ask.clone()), (approve, Kind::Owner, None), "stored as a message to the owner");
            m.queue_message(ask, &["kernel-1".to_string()]).unwrap();
            m.mark_delivered("kernel-1", &[ask], T0 + 10).unwrap();
            let answer = m
                .add_message(&NewRecord { answers: Some(ask), ..NewRecord::plain("demo", GENERAL, "kernel-1", Kind::Answer, "Answer: y", T0 + 20) })
                .unwrap();
            let got = m.recent_messages("demo", GENERAL, 10).unwrap();
            assert_eq!(
                got[0].ask,
                Some(AskInfo {
                    delivery: Some("delivered".into()),
                    delivered_at: Some(T0 + 10),
                    answered_at: Some(T0 + 20),
                    reply_by: Some(T0 + 600),
                })
            );
            assert_eq!((got[2].id, got[2].answers), (answer, Some(ask)));
        });
    }

    a_refused_topic_inside_atomic_leaves_nothing => |s| {
        projects(&s);
        let err = s
            .atomic(|tx| {
                tx.add_topic("demo", "audio", None, OWNER, T0)?;
                Err::<(), _>(StoreError::TopicExists)
            })
            .unwrap_err();
        assert!(matches!(err, StoreError::TopicExists));
        assert_eq!(s.messages().topic("demo", "audio").unwrap(), None, "rolled back");
    }
}

/// ADR 0004: every trait method has a contract test. The list of methods must match the
/// trait, and each must be called in this file, in `message_queue.rs` or in `message_send.rs`.
#[test]
fn every_message_store_method_has_a_contract_test() {
    let source = include_str!("../message.rs");
    let start = source.find("pub trait MessageStore").unwrap();
    let body = &source[start..start + source[start..].find("\n}").unwrap()];
    let declared: Vec<&str> = body
        .lines()
        .filter_map(|l| l.trim().strip_prefix("fn "))
        .map(|l| &l[..l.find(['(', '<']).unwrap()])
        .collect();
    assert_eq!(
        declared, METHODS,
        "METHODS lists the trait's methods in order"
    );
    let tests = [
        include_str!("message.rs"),
        include_str!("message_queue.rs"),
        include_str!("message_send.rs"),
        include_str!("message_threads.rs"),
    ]
    .map(|t| &t[t.find("contract_tests! {").unwrap()..])
    .concat();
    let untested: Vec<&&str> = METHODS
        .iter()
        .filter(|m| !tests.contains(&format!(".{m}(")))
        .collect();
    assert!(untested.is_empty(), "no contract test calls {untested:?}");
}
