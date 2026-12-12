//! The contract of [`NotificationStore`]. Each test seeds a backend, then runs its checks once
//! called directly and once, on a fresh backend seeded the same way, inside `atomic`.

use super::wake::T0;
use super::*;
use crate::message::{GENERAL, Kind, OWNER};
use crate::registry::NewSession;
use crate::storage::notification::METHODS;
use crate::storage::{
    ApprovalStore, ClosedAsk, NewApproval, NewRecord, NotificationStore, OwnerQuestion, SilentHost,
    TopicMark,
};
use crate::store::Agent;

const DAY: i64 = 86_400;

impl Backend {
    fn notifications(&self) -> &dyn NotificationStore {
        match self {
            Backend::Sqlite(s) => s,
            Backend::Fake(s) => s,
            Backend::Postgres(p) => &p.pg,
        }
    }

    fn approval_store(&self) -> &dyn ApprovalStore {
        match self {
            Backend::Sqlite(s) => s,
            Backend::Fake(s) => s,
            Backend::Postgres(p) => &p.pg,
        }
    }

    /// Seeds this backend and runs `check` on it, then seeds a fresh one and runs `check`
    /// on it inside `atomic`. `check` gets what `seed` returned (the ids of messages).
    fn notification_ways(
        &self,
        seed: impl Fn(&Backend) -> Vec<i64>,
        check: impl Fn(&dyn NotificationStore, &[i64]),
    ) {
        let ids = seed(self);
        check(self.notifications(), &ids);
        let fresh = self.fresh();
        let ids = seed(&fresh);
        fresh
            .atomic(|tx| {
                check(&*tx, &ids);
                Ok(())
            })
            .unwrap();
    }

    /// Adds session `handle` of `machine`, last seen at `at`.
    fn session_on(&self, handle: &str, machine: &str, steward: bool, at: i64) {
        let agent = Agent {
            machine: machine.into(),
            tool: "claude".into(),
        };
        let new = NewSession {
            roles: vec!["dev".into()],
            project: "demo".into(),
            ..NewSession::default()
        };
        self.registry()
            .insert_session(handle, &agent, &new, steward, at)
            .unwrap();
    }
}

/// Posts a message in `demo` and returns its id.
fn post(s: &Backend, topic: &str, sender: &str, kind: Kind, at: i64) -> i64 {
    s.messages()
        .add_message(&NewRecord::plain(
            "demo",
            topic,
            sender,
            kind,
            "Which one?\nTwo exist",
            at,
        ))
        .unwrap()
}

/// Questions to the owner: open, old, answered, an approval card, and one sent under a name.
fn questions(s: &Backend) -> Vec<i64> {
    s.messages().ensure_project("demo").unwrap();
    let open = post(s, GENERAL, "audio-1", Kind::Owner, T0);
    let old = post(s, GENERAL, "audio-1", Kind::Owner, T0 - 8 * DAY);
    let answered = post(s, "events", "audio-1", Kind::Owner, T0);
    post(s, "events", OWNER, Kind::Announce, T0 + 1);
    let card = post(s, GENERAL, "audio-1", Kind::Approve, T0 + 2);
    s.approval_store()
        .add_approval(&NewApproval {
            id: card,
            handle: "audio-1",
            project: "demo",
            action: "merge",
            target: "acme/app#7",
            head: None,
            created_at: T0 + 2,
            expires_at: T0 + 3600,
        })
        .unwrap();
    let named = s
        .messages()
        .add_message(&NewRecord {
            sender_name: Some("Graphics"),
            ..NewRecord::plain("demo", GENERAL, "kernel-1", Kind::Owner, "Now?", T0 + 3)
        })
        .unwrap();
    // An announcement is not a question.
    post(s, GENERAL, "audio-1", Kind::Announce, T0 + 4);
    vec![open, old, answered, card, named]
}

/// Asks closed unanswered: to a session, to a target, to neither, and one closed long ago.
fn closed(s: &Backend) -> Vec<i64> {
    s.messages().ensure_project("demo").unwrap();
    let ask = |to_handle: Option<&'static str>, target: Option<&'static str>, name| {
        s.messages()
            .add_message(&NewRecord {
                to_handle,
                target,
                sender_name: name,
                ..NewRecord::plain("demo", GENERAL, "audio-1", Kind::Ask, "Need: x", T0)
            })
            .unwrap()
    };
    let ids = vec![
        ask(Some("kernel-1"), Some("@dev"), None),
        ask(None, Some("@dev"), Some("Graphics")),
        ask(None, None, None),
        ask(Some("kernel-1"), None, None),
    ];
    for (id, at) in ids.iter().zip([T0 + 10, T0 + 11, T0 + 12, T0 - DAY]) {
        s.messages().mark_ask_told(*id, at).unwrap();
    }
    ids
}

contract_tests! {
    open_owner_questions_are_the_unanswered_ones_that_are_not_cards => |s| {
        s.notification_ways(questions, |n, ids| {
            let [open, _, _, _, named] = ids else { panic!("{ids:?}") };
            assert_eq!(
                n.open_owner_questions(T0 - 7 * DAY).unwrap(),
                [
                    OwnerQuestion {
                        id: *open,
                        project: "demo".into(),
                        topic: GENERAL.into(),
                        who: "audio-1".into(),
                        text: "Which one?\nTwo exist".into(),
                        at: T0,
                    },
                    OwnerQuestion {
                        id: *named,
                        project: "demo".into(),
                        topic: GENERAL.into(),
                        who: "Graphics".into(),
                        text: "Now?".into(),
                        at: T0 + 3,
                    },
                ],
                "not the old one, the answered one or the card; by id"
            );
            assert_eq!(
                n.open_owner_questions(T0).unwrap().iter().map(|q| q.id).collect::<Vec<_>>(),
                [*named],
                "written after `since`"
            );
        });
    }

    topic_marks_date_each_topic_and_name_the_owners_last_message => |s| {
        s.notification_ways(
            |s| {
                s.messages().ensure_project("demo").unwrap();
                post(s, GENERAL, "audio-1", Kind::Announce, T0);
                let owner = post(s, GENERAL, OWNER, Kind::Announce, T0 + 1);
                post(s, GENERAL, "audio-1", Kind::Announce, T0 + 2);
                vec![owner]
            },
            |n, ids| {
                assert_eq!(
                    n.topic_marks().unwrap(),
                    [
                        TopicMark {
                            project: "demo".into(),
                            topic: "events".into(),
                            owner_last: 0,
                            last_at: None,
                        },
                        TopicMark {
                            project: "demo".into(),
                            topic: GENERAL.into(),
                            owner_last: ids[0],
                            last_at: Some(T0 + 2),
                        },
                    ]
                );
            },
        );
    }

    closed_asks_name_the_sender_and_the_receiver => |s| {
        s.notification_ways(closed, |n, ids| {
            let at = |i: usize, from: &str, to: &str, at: i64| ClosedAsk {
                id: ids[i],
                from: from.into(),
                to: to.into(),
                at,
            };
            assert_eq!(
                n.closed_asks(T0 - 1).unwrap(),
                [
                    at(0, "audio-1", "kernel-1", T0 + 10),
                    at(1, "Graphics", "@dev", T0 + 11),
                    at(2, "audio-1", "?", T0 + 12),
                ],
                "the session first, then the target; not one closed before `since`"
            );
            assert!(n.closed_asks(T0 + 12).unwrap().is_empty());
        });
    }

    silent_hosts_are_quiet_ones_with_live_sessions => |s| {
        s.notification_ways(
            |s| {
                s.session_on("audio-1", "host-a", false, T0);
                s.session_on("steward-1", "host-c", true, T0);
                s.session_on("left-1", "host-d", false, T0);
                s.registry().end_session("left-1", T0 + 1).unwrap();
                s.session_on("busy-1", "host-e", false, T0);
                s.session_on("old-1", "host-f", false, T0 - 3 * 3600);
                for host in ["host-a", "host-b", "host-c", "host-d", "host-f"] {
                    s.wakes().host_seen(host, T0 - 100).unwrap();
                }
                s.wakes().host_seen("host-e", T0).unwrap();
                Vec::new()
            },
            |n, _| {
                assert_eq!(
                    n.silent_hosts(T0 - 10, T0 - 2 * 3600).unwrap(),
                    [SilentHost { machine: "host-a".into(), last_poll: T0 - 100 }],
                    "not without sessions, with only a steward, a session that left, \
                     a poll after `quiet_before` or sessions seen before `live_since`"
                );
                assert!(n.silent_hosts(T0 - 100, T0 - 2 * 3600).unwrap().is_empty());
            },
        );
    }

    seen_keys_are_marked_and_forgotten => |s| {
        s.notification_ways(|_| Vec::new(), |n, _| {
            assert!(n.seen_keys().unwrap().is_empty());
            n.mark_seen(&["owner:1", "host:a:5"], T0).unwrap();
            n.mark_seen(&[], T0 + 1).unwrap();
            n.mark_seen(&["owner:1"], T0 + 10).unwrap();
            let keys = |n: &dyn NotificationStore| {
                let mut k: Vec<String> = n.seen_keys().unwrap().into_iter().collect();
                k.sort();
                k
            };
            assert_eq!(keys(n), ["host:a:5", "owner:1"]);
            n.forget_seen(T0 + 5).unwrap();
            assert_eq!(keys(n), ["owner:1"], "marking again renews the time");
            n.forget_seen(T0 + 10).unwrap();
            assert_eq!(keys(n), ["owner:1"], "kept at `before`");
        });
    }

    marks_inside_a_failed_atomic_leave_nothing => |s| {
        let err = s
            .atomic(|tx| {
                tx.mark_seen(&["owner:1"], T0)?;
                Err::<(), _>(StoreError::NoSuchTopic)
            })
            .unwrap_err();
        assert!(matches!(err, StoreError::NoSuchTopic));
        assert!(s.notifications().seen_keys().unwrap().is_empty(), "rolled back");
    }
}

/// ADR 0004: every trait method has a contract test.
#[test]
fn every_notification_store_method_has_a_contract_test() {
    let source = include_str!("../notification.rs");
    let start = source.find("pub trait NotificationStore").unwrap();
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
    let tests = include_str!("notification.rs");
    let tests = &tests[tests.find("contract_tests! {").unwrap()..];
    let untested: Vec<&&str> = METHODS
        .iter()
        .filter(|m| !tests.contains(&format!(".{m}(")))
        .collect();
    assert!(untested.is_empty(), "no contract test calls {untested:?}");
}
