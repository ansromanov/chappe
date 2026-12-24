//! The contract of the queue methods of [`MessageStore`]: deliveries, notes and closed
//! asks. Seeding goes past the traits, to set ids and columns no method writes.

use super::wake::{Delivery, T0, message};
use super::*;
use crate::message::Kind;
use crate::messaging::{HAND_LEASE, closed_ask_note, unseen_ask_note};
use crate::storage::{MessageStore, QueuedMessage};

const DAY: i64 = 86_400;

impl Backend {
    fn delivery(&self, id: i64, handle: &str) -> Option<Delivery> {
        match self {
            Backend::Sqlite(s) => s
                .conn()
                .query_row(
                    "SELECT state, handed_at, delivered_at FROM deliveries WHERE message_id = ?1 AND handle = ?2",
                    rusqlite::params![id, handle],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .ok(),
            Backend::Fake(s) => s
                .delivery(id, handle)
                .map(|d| (d.state.to_string(), d.handed_at, d.delivered_at)),
            Backend::Postgres(p) => p
                .db
                .client()
                .query_opt(
                    "SELECT state, handed_at, delivered_at FROM deliveries WHERE message_id = $1 AND handle = $2",
                    &[&id, &handle],
                )
                .unwrap()
                .map(|r| (r.get(0), r.get(1), r.get(2))),
        }
    }

    fn state_of(&self, id: i64, handle: &str) -> String {
        self.delivery(id, handle).unwrap().0
    }

    /// The notes of `handle`, oldest first, with whether each was taken.
    fn notes(&self, handle: &str) -> Vec<(String, bool)> {
        match self {
            Backend::Sqlite(s) => {
                let conn = s.conn();
                let mut stmt = conn
                    .prepare("SELECT text, delivered_at IS NOT NULL FROM notes WHERE handle = ?1 ORDER BY id")
                    .unwrap();
                stmt.query_map([handle], |r| Ok((r.get(0)?, r.get(1)?)))
                    .unwrap()
                    .map(|r| r.unwrap())
                    .collect()
            }
            Backend::Fake(s) => s.notes_of(handle),
            Backend::Postgres(p) => p
                .db
                .client()
                .query(
                    "SELECT text, delivered_at IS NOT NULL FROM notes WHERE handle = $1 ORDER BY id",
                    &[&handle],
                )
                .unwrap()
                .iter()
                .map(|r| (r.get(0), r.get(1)))
                .collect(),
        }
    }

    fn ask_told(&self, id: i64) -> bool {
        match self {
            Backend::Sqlite(s) => {
                s.conn()
                    .query_row(
                        "SELECT COUNT(*) FROM ask_closed WHERE message_id = ?1",
                        [id],
                        |r| r.get::<_, i64>(0),
                    )
                    .unwrap()
                    > 0
            }
            Backend::Fake(s) => s.ask_told(id),
            Backend::Postgres(p) => {
                p.db.client()
                    .query_one(
                        "SELECT COUNT(*) FROM ask_closed WHERE message_id = $1",
                        &[&id],
                    )
                    .unwrap()
                    .get::<_, i64>(0)
                    > 0
            }
        }
    }

    /// Runs `check` on this backend and on a fresh one, both seeded by `seed`, the
    /// second inside `atomic` but with the reads of the result outside it.
    pub(super) fn queue_ways(
        &self,
        seed: impl Fn(&Backend),
        check: impl Fn(&Backend, &dyn MessageStore),
    ) {
        seed(self);
        check(self, self.messages());
        let fresh = self.fresh();
        seed(&fresh);
        check(&fresh, &AtomicMessages(&fresh));
    }
}

/// A [`MessageStore`] that runs each call in its own `atomic`, so the checks of a queue
/// test can read the result through the backend in between.
struct AtomicMessages<'a>(&'a Backend);

macro_rules! through_atomic {
    ($($name:ident($($arg:ident: $ty:ty),*) -> $out:ty;)*) => {
        impl MessageStore for AtomicMessages<'_> {
            $(fn $name(&self, $($arg: $ty),*) -> Result<$out> {
                self.0.atomic(|tx| tx.$name($($arg),*))
            })*
        }
    };
}

through_atomic! {
    ensure_project(project: &str) -> ();
    topics() -> Vec<(String, crate::chat::TopicInfo)>;
    topic(project: &str, name: &str) -> Option<crate::chat::TopicInfo>;
    topic_facts(project: &str, name: &str, created_by: &str, since: i64) -> crate::storage::TopicFacts;
    add_topic(project: &str, name: &str, about: Option<&str>, created_by: &str, now: i64) -> ();
    mark_read(project: &str, topic: &str) -> ();
    add_message(new: &crate::storage::NewRecord<'_>) -> i64;
    message_place(id: i64) -> Option<(String, String)>;
    recent_messages(project: &str, topic: &str, limit: usize) -> Vec<crate::chat::Message>;
    queue_message(id: i64, handles: &[String]) -> ();
    queue_role_messages(handle: &str, project: Option<&str>, role: &str, now: i64) -> ();
    delivery_handles(id: i64) -> Vec<String>;
    queued(handle: &str) -> Vec<QueuedMessage>;
    queued_on(machine: &str) -> Vec<(String, QueuedMessage)>;
    last_delivered(handle: &str) -> Option<i64>;
    expire_queue(handle: &str, now: i64) -> ();
    sweep_queue(now: i64) -> usize;
    drop_queued(handle: &str, message_ids: &[i64]) -> ();
    take_notes(handle: &str, now: i64) -> Vec<String>;
    leave_note(handle: &str, text: &str, now: i64) -> ();
    mark_ask_told(message_id: i64, now: i64) -> ();
    mark_delivered(handle: &str, ids: &[i64], now: i64) -> ();
    hand_over(handle: &str, ids: &[i64], now: i64) -> ();
    settle_handed(handle: &str, ids: &[i64], now: i64) -> usize;
    topic_exists(project: &str, topic: &str) -> bool;
    project_exists(project: &str) -> bool;
    ask_record(id: i64) -> Option<crate::storage::AskRecord>;
    budget_facts(q: &crate::storage::BudgetQuery<'_>) -> crate::storage::BudgetFacts;
    add_rejection(r: &crate::storage::Rejection<'_>) -> ();
    steward_facts(notice: &crate::storage::StewardNotice<'_>, since: i64) -> crate::storage::StewardFacts;
    steward_notices_of(pull: &str) -> Vec<(i64, String)>;
    record_steward_notice(notice: &crate::storage::StewardNotice<'_>, message_id: i64, now: i64) -> ();
    answered_asks(since: i64) -> Vec<crate::storage::AnsweredAsk>;
    answer_times(since: i64) -> Vec<Option<i64>>;
    sent_counts(since: i64) -> Vec<crate::storage::SentCounts>;
    rejection_counts(since: i64) -> Vec<(String, i64)>;
    dm_messages(handle: &str, limit: usize) -> Vec<crate::chat::Message>;
    session_messages(handle: &str, limit: usize) -> Vec<crate::chat::Message>;
    sent_ask(handle: &str, id: i64) -> Option<crate::chat::Message>;
    thread_root(id: i64) -> Option<i64>;
    thread_state(root: i64) -> crate::messaging::ThreadState;
    thread_messages(root: i64, limit: usize) -> Vec<crate::chat::Message>;
    set_thread_state(root: i64, state: crate::messaging::ThreadState, now: i64) -> ();
}

/// `audio-1` on host-a gets an ask (1, from `kernel-1`) and an announcement (2); `left-1`
/// on host-a and `video-1` on host-b get one message each.
fn queue(s: &Backend) {
    s.add_session("audio-1", "host-a", None, T0);
    s.add_session("kernel-1", "host-b", None, T0);
    s.add_session("video-1", "host-b", None, T0);
    s.add_session("left-1", "host-a", None, T0);
    s.registry().end_session("left-1", T0).unwrap();
    let ask = crate::storage::fake::FakeMessage {
        reply_by: Some(T0 + 3600),
        sender_name: Some("Kernel".into()),
        ..message(1, Kind::Ask, "kernel-1", T0)
    };
    s.add_message(&ask);
    s.add_message(&message(2, Kind::Announce, "gone-1", T0 + 1));
    s.add_message(&message(3, Kind::Announce, "kernel-1", T0 + 2));
    s.add_delivery(2, "audio-1");
    s.add_delivery(1, "audio-1");
    s.add_delivery(3, "left-1");
    s.add_delivery(3, "video-1");
}

contract_tests! {
    queued_lists_a_session_s_queue_oldest_first => |s| {
        s.queue_ways(queue, |_, w| {
            assert_eq!(
                w.queued("audio-1").unwrap(),
                [
                    QueuedMessage {
                        id: 1,
                        kind: Kind::Ask,
                        sender: "kernel-1".into(),
                        sender_name: Some("Kernel".into()),
                        agent: Some("claude@host-b".into()),
                        project: "p".into(),
                        topic: "general".into(),
                        text: "text 1".into(),
                        created_at: T0,
                        reply_by: Some(T0 + 3600),
                        answers_waiting_ask: false,
                        open_offer: false,
                        wakes: false,
                        kept: false,
                    },
                    QueuedMessage {
                        id: 2,
                        kind: Kind::Announce,
                        sender: "gone-1".into(),
                        sender_name: None,
                        agent: None,
                        project: "p".into(),
                        topic: "general".into(),
                        text: "text 2".into(),
                        created_at: T0 + 1,
                        reply_by: None,
                        answers_waiting_ask: false,
                        open_offer: false,
                        wakes: false,
                        kept: false,
                    },
                ]
            );
            w.mark_delivered("audio-1", &[1], T0 + 5).unwrap();
            assert_eq!(w.queued("audio-1").unwrap().len(), 1, "only what is queued");
        });
    }

    queued_says_which_answer_wakes => |s| {
        let seed = |s: &Backend| {
            s.add_session("audio-1", "host-a", None, T0);
            let waits = crate::storage::fake::FakeMessage { wait: true, ..message(1, Kind::Ask, "audio-1", T0) };
            s.add_message(&waits);
            s.add_message(&message(2, Kind::Ask, "audio-1", T0));
            s.add_message(&crate::storage::fake::FakeMessage { answers: Some(1), ..message(3, Kind::Answer, "kernel-1", T0 + 1) });
            s.add_message(&crate::storage::fake::FakeMessage { answers: Some(2), ..message(4, Kind::Answer, "kernel-1", T0 + 1) });
            s.add_delivery(3, "audio-1");
            s.add_delivery(4, "audio-1");
        };
        s.queue_ways(seed, |_, w| {
            let got: Vec<(i64, bool)> = w.queued("audio-1").unwrap().iter().map(|m| (m.id, m.answers_waiting_ask)).collect();
            assert_eq!(got, [(3, true), (4, false)]);
        });
    }

    queued_on_lists_the_sessions_of_a_machine => |s| {
        s.queue_ways(queue, |_, w| {
            let got: Vec<(String, i64)> = w.queued_on("host-a").unwrap().into_iter().map(|(h, m)| (h, m.id)).collect();
            assert_eq!(got, [("audio-1".to_string(), 1), ("audio-1".to_string(), 2), ("left-1".to_string(), 3)], "one that left too");
            let got: Vec<(String, i64)> = w.queued_on("host-b").unwrap().into_iter().map(|(h, m)| (h, m.id)).collect();
            assert_eq!(got, [("video-1".to_string(), 3)]);
        });
    }

    drop_queued_takes_messages_out_of_one_queue => |s| {
        s.queue_ways(queue, |b, w| {
            w.drop_queued("audio-1", &[1]).unwrap();
            assert_eq!(b.state_of(1, "audio-1"), "expired");
            assert_eq!(b.state_of(2, "audio-1"), "queued");
            w.drop_queued("video-1", &[1]).unwrap();
            assert_eq!(b.state_of(3, "video-1"), "queued");
        });
    }

    expire_queue_drops_what_is_late_and_returns_lost_handovers => |s| {
        s.queue_ways(queue, |b, w| {
            w.hand_over("audio-1", &[2], T0 + 10).unwrap();
            w.expire_queue("audio-1", T0 + 10 + HAND_LEASE - 1).unwrap();
            assert_eq!(b.state_of(2, "audio-1"), "handed", "the lease runs");
            w.expire_queue("audio-1", T0 + 10 + HAND_LEASE).unwrap();
            assert_eq!(b.delivery(2, "audio-1").unwrap(), ("queued".to_string(), None, None), "back to the queue");
            w.expire_queue("audio-1", T0 + 3601).unwrap();
            assert_eq!(b.state_of(1, "audio-1"), "expired", "the sender stopped waiting");
            assert_eq!(b.state_of(2, "audio-1"), "queued");
            w.expire_queue("audio-1", T0 + 1 + DAY + 1).unwrap();
            assert_eq!(b.state_of(2, "audio-1"), "expired", "older than a day");
            assert_eq!(b.state_of(3, "video-1"), "queued", "another session's queue");
        });
    }

    an_ask_the_hook_never_shows_is_woken_again_once_then_reported_not_seen => |s| {
        s.queue_ways(queue, |b, w| {
            w.hand_over("audio-1", &[1, 2], T0 + 10).unwrap();
            w.expire_queue("audio-1", T0 + 10 + HAND_LEASE).unwrap();
            assert_eq!(b.state_of(1, "audio-1"), "queued", "the first lapse: handed again");
            assert!(b.notes("kernel-1").is_empty());
            w.hand_over("audio-1", &[1, 2], T0 + 200).unwrap();
            w.expire_queue("audio-1", T0 + 200 + HAND_LEASE).unwrap();
            assert_eq!(b.state_of(1, "audio-1"), "expired", "the second lapse: given up");
            assert_eq!(b.state_of(2, "audio-1"), "queued", "only an ask is given up");
            assert_eq!(
                b.notes("kernel-1"),
                [(unseen_ask_note(1, "audio-1"), false)],
                "the sender is told it was not seen"
            );
        });
    }

    sweep_queue_reports_an_ask_nobody_saw => |s| {
        s.queue_ways(queue, |b, m| {
            m.hand_over("audio-1", &[1], T0 + 10).unwrap();
            m.sweep_queue(T0 + 10 + HAND_LEASE).unwrap();
            m.hand_over("audio-1", &[1], T0 + 200).unwrap();
            m.sweep_queue(T0 + 200 + HAND_LEASE).unwrap();
            assert_eq!(b.state_of(1, "audio-1"), "expired");
            assert_eq!(b.notes("kernel-1"), [(unseen_ask_note(1, "audio-1"), false)]);
        });
    }

    deliveries_move_on => |s| {
        s.queue_ways(queue, |b, w| {
            w.hand_over("audio-1", &[1, 2], T0 + 10).unwrap();
            assert_eq!(b.delivery(1, "audio-1").unwrap(), ("handed".to_string(), Some(T0 + 10), None));
            assert_eq!(w.settle_handed("audio-1", &[1, 9], T0 + 11).unwrap(), 1, "an unknown id counts none");
            assert_eq!(b.delivery(1, "audio-1").unwrap(), ("delivered".to_string(), Some(T0 + 10), Some(T0 + 11)));
            assert_eq!(w.settle_handed("audio-1", &[1], T0 + 12).unwrap(), 0, "settled once");
            w.mark_delivered("audio-1", &[2], T0 + 13).unwrap();
            assert_eq!(b.state_of(2, "audio-1"), "handed", "only a queued one is marked delivered");
            w.mark_delivered("video-1", &[3], T0 + 14).unwrap();
            assert_eq!(b.delivery(3, "video-1").unwrap(), ("delivered".to_string(), None, Some(T0 + 14)));
            assert_eq!(b.state_of(3, "left-1"), "queued", "only that session's delivery");
        });
    }

    notes_are_left_and_taken_once => |s| {
        s.queue_ways(queue, |b, w| {
            w.leave_note("audio-1", "first", T0).unwrap();
            w.leave_note("video-1", "other", T0).unwrap();
            w.leave_note("audio-1", "second", T0 + 1).unwrap();
            assert_eq!(w.take_notes("audio-1", T0 + 2).unwrap(), ["first", "second"]);
            assert_eq!(w.take_notes("audio-1", T0 + 3).unwrap(), Vec::<String>::new());
            assert_eq!(b.notes("audio-1"), [("first".to_string(), true), ("second".to_string(), true)]);
            assert_eq!(b.notes("video-1"), [("other".to_string(), false)]);
        });
    }

    take_notes_closes_the_asks_whose_time_ran_out => |s| {
        let seed = |s: &Backend| {
            queue(s);
            let ask = |id, reply_by| crate::storage::fake::FakeMessage {
                reply_by: Some(reply_by),
                to_handle: Some("video-1".into()),
                ..message(id, Kind::Ask, "audio-1", T0)
            };
            s.add_message(&ask(10, T0 + 100));
            s.add_delivery(10, "video-1");
            s.add_message(&ask(11, T0 + 100));
            s.add_delivery(11, "video-1");
            s.add_message(&ask(12, T0 + 100));
            s.add_message(&crate::storage::fake::FakeMessage { answers: Some(12), ..message(13, Kind::Answer, "video-1", T0 + 50) });
            s.add_message(&ask(14, T0 + 100));
            s.add_message(&ask(15, T0 + 5000));
            s.add_message(&ask(16, T0 - 8 * DAY));
        };
        s.queue_ways(seed, |b, w| {
            w.mark_delivered("video-1", &[10], T0 + 10).unwrap();
            w.mark_ask_told(14, T0 + 20).unwrap();
            w.mark_ask_told(14, T0 + 21).unwrap();
            assert!(b.ask_told(14));
            let notes = w.take_notes("audio-1", T0 + 200).unwrap();
            assert_eq!(
                notes,
                [
                    closed_ask_note(10, "video-1", T0 + 100, true),
                    closed_ask_note(11, "video-1", T0 + 100, false),
                ],
                "answered, already told, not yet due and too old asks are left"
            );
            assert!(b.ask_told(10) && b.ask_told(11));
            assert!(!b.ask_told(12) && !b.ask_told(15) && !b.ask_told(16));
            assert!(w.take_notes("audio-1", T0 + 300).unwrap().is_empty(), "closed once");
        });
    }

    queue_message_queues_once_per_session => |s| {
        s.queue_ways(queue, |b, m| {
            m.queue_message(3, &["audio-1".to_string(), "video-1".to_string()]).unwrap();
            assert_eq!(b.state_of(3, "audio-1"), "queued");
            m.mark_delivered("video-1", &[3], T0 + 5).unwrap();
            m.queue_message(3, &["video-1".to_string()]).unwrap();
            assert_eq!(b.state_of(3, "video-1"), "delivered", "a session that has it keeps it");
            let got: Vec<i64> = m.queued("audio-1").unwrap().iter().map(|q| q.id).collect();
            assert_eq!(got, [1, 2, 3]);
        });
    }

    queue_role_messages_gives_the_next_holder_what_nobody_was_given => |s| {
        s.queue_ways(queue, |b, m| {
            let to = |target: &str, at: i64| {
                m.add_message(&crate::storage::NewRecord {
                    target: Some(target),
                    ..crate::storage::NewRecord::plain("p", "general", "kernel-1", Kind::Notice, "n", at)
                })
                .unwrap()
            };
            let now = T0 + 2 * DAY;
            let fresh = to("@coordinator", now - 5);
            let old = to("@coordinator", now - DAY - 1);
            let other = to("@dev", now - 5);
            let given = to("@coordinator", now - 5);
            m.queue_message(given, &["video-1".to_string()]).unwrap();
            m.queue_role_messages("audio-1", None, "coordinator", now).unwrap();
            assert_eq!(m.delivery_handles(fresh).unwrap(), ["audio-1"]);
            assert_eq!(b.state_of(fresh, "audio-1"), "queued");
            assert!(m.delivery_handles(old).unwrap().is_empty(), "past the TTL");
            assert!(m.delivery_handles(other).unwrap().is_empty(), "another role");
            assert_eq!(m.delivery_handles(given).unwrap(), ["video-1"], "already given");
            m.queue_role_messages("kernel-1", None, "coordinator", now).unwrap();
            assert_eq!(m.delivery_handles(fresh).unwrap(), ["audio-1"], "only the first holder");
        });
    }

    queue_role_messages_keeps_to_the_project_and_to_other_senders => |s| {
        s.queue_ways(queue, |_, m| {
            let to = |project: &str, sender: &str, at: i64| {
                m.add_message(&crate::storage::NewRecord {
                    target: Some("@kernel"),
                    ..crate::storage::NewRecord::plain(project, "general", sender, Kind::Notice, "n", at)
                })
                .unwrap()
            };
            m.ensure_project("q").unwrap();
            let now = T0 + 5;
            let here = to("p", "audio-1", now - 5);
            let there = to("q", "audio-1", now - 5);
            let own = to("p", "kernel-1", now - 5);
            m.queue_role_messages("kernel-1", Some("p"), "kernel", now).unwrap();
            assert_eq!(m.delivery_handles(here).unwrap(), ["kernel-1"]);
            assert!(m.delivery_handles(there).unwrap().is_empty(), "another project");
            assert!(m.delivery_handles(own).unwrap().is_empty(), "its own message");
        });
    }

    delivery_handles_are_every_session_the_message_was_queued_for => |s| {
        s.queue_ways(queue, |_, m| {
            m.queue_message(3, &["video-1".to_string(), "audio-1".to_string()]).unwrap();
            m.mark_delivered("video-1", &[3], T0 + 5).unwrap();
            assert_eq!(m.delivery_handles(3).unwrap(), ["audio-1", "left-1", "video-1"], "by handle, delivered too");
            assert_eq!(m.delivery_handles(2).unwrap(), ["audio-1"]);
            assert!(m.delivery_handles(99).unwrap().is_empty());
        });
    }

    last_delivered_is_the_latest_delivery_of_the_session => |s| {
        s.queue_ways(queue, |_, m| {
            assert_eq!(m.last_delivered("audio-1").unwrap(), None);
            m.mark_delivered("audio-1", &[2], T0 + 7).unwrap();
            m.mark_delivered("audio-1", &[1], T0 + 5).unwrap();
            m.mark_delivered("video-1", &[3], T0 + 9).unwrap();
            assert_eq!(m.last_delivered("audio-1").unwrap(), Some(T0 + 7));
        });
    }

    sweep_queue_expires_every_session_s_queue => |s| {
        s.queue_ways(queue, |b, m| {
            m.hand_over("video-1", &[3], T0 + 10).unwrap();
            assert_eq!(m.sweep_queue(T0 + 10 + HAND_LEASE - 1).unwrap(), 0, "within the lease");
            assert_eq!(m.sweep_queue(T0 + 10 + HAND_LEASE).unwrap(), 1, "a lost handover returns");
            assert_eq!(b.delivery(3, "video-1").unwrap(), ("queued".to_string(), None, None));
            assert_eq!(m.sweep_queue(T0 + 3601).unwrap(), 1, "the ask ran out");
            assert_eq!(b.state_of(1, "audio-1"), "expired");
            assert_eq!(m.sweep_queue(T0 + 2 + DAY + 1).unwrap(), 3, "older than a day, the one of a session that left too");
            assert_eq!(b.state_of(3, "left-1"), "expired");
            assert_eq!(m.sweep_queue(T0 + 2 * DAY).unwrap(), 0);
        });
    }
}
