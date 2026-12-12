//! The contract of the reading methods of [`MessageStore`] the owner's page uses: the noise
//! numbers, threads and direct messages. Each test runs its checks once called directly and
//! once with every call in its own `atomic` (see `Backend::queue_ways`).

use super::wake::T0;
use super::*;
use crate::message::{GENERAL, Kind, OWNER};
use crate::messaging::ThreadState;
use crate::storage::{MessageStore, NewRecord, Rejection, SentCounts};

fn projects(s: &Backend) {
    s.messages().ensure_project("demo").unwrap();
    s.messages().ensure_project("core").unwrap();
}

/// A message in `demo/general` from `sender`.
fn rec<'a>(sender: &'a str, kind: Kind, text: &'a str, at: i64) -> NewRecord<'a> {
    NewRecord::plain("demo", GENERAL, sender, kind, text, at)
}

fn add(m: &dyn MessageStore, new: NewRecord<'_>) -> i64 {
    m.add_message(&new).unwrap()
}

/// From `sender` to the session `to`.
fn between<'a>(sender: &'a str, to: &'a str, kind: Kind, text: &'a str, at: i64) -> NewRecord<'a> {
    NewRecord {
        target: Some(to),
        to_handle: Some(to),
        ..rec(sender, kind, text, at)
    }
}

fn ids(messages: Vec<crate::chat::Message>) -> Vec<i64> {
    messages.into_iter().map(|m| m.id).collect()
}

contract_tests! {
    rejections_are_counted_by_project_after_a_time => |s| {
        s.queue_ways(projects, |_, m| {
            let reject = |at, project, reason| {
                m.add_rejection(&Rejection { at, sender: "audio-1", project, kind: Kind::Ask, reason }).unwrap();
            };
            reject(T0 - 100, "demo", "hour");
            reject(T0, "demo", "hour");
            reject(T0 + 1, "demo", "duplicate");
            reject(T0 + 2, "core", "secret");
            assert_eq!(
                m.rejection_counts(T0 - 1).unwrap(),
                [("core".to_string(), 1), ("demo".to_string(), 2)]
            );
            assert!(m.rejection_counts(T0 + 2).unwrap().is_empty());
        });
    }

    answer_times_and_sent_counts_count_the_messages_of_agents => |s| {
        s.queue_ways(projects, |_, m| {
            let of = |project, new: NewRecord<'static>| NewRecord { from_project: Some(project), ..new };
            add(m, of("demo", rec("audio-1", Kind::Ask, "before", T0 - 10)));
            let quick = add(m, of("demo", rec("audio-1", Kind::Ask, "quick", T0)));
            add(m, of("demo", rec("audio-1", Kind::Ask, "open", T0 + 1)));
            add(m, rec("audio-1", Kind::Ask, "of nobody", T0 + 2));
            add(m, of("core", NewRecord { answers: Some(quick), ..rec("kernel-1", Kind::Answer, "y", T0 + 30) }));
            add(m, of("demo", rec("audio-1", Kind::Notice, "note", T0 + 3)));
            let mut times = m.answer_times(T0 - 1).unwrap();
            times.sort();
            assert_eq!(times, [None, Some(30)]);
            assert_eq!(
                m.sent_counts(T0 - 1).unwrap(),
                [
                    SentCounts { project: "core".into(), sent: 1, asks: 0, answered: 0 },
                    SentCounts { project: "demo".into(), sent: 3, asks: 2, answered: 1 },
                ]
            );
            assert!(m.answer_times(T0 + 30).unwrap().is_empty());
            assert!(m.sent_counts(T0 + 30).unwrap().is_empty());
        });
    }

    a_thread_longer_than_the_limit_keeps_its_root_and_the_newest_replies => |s| {
        s.queue_ways(projects, |_, m| {
            let root = add(m, rec("audio-1", Kind::Owner, "help", T0));
            let replies: Vec<i64> = (1..=5)
                .map(|i| add(m, NewRecord { reply_to: Some(root), ..between(OWNER, "audio-1", Kind::Announce, "ok", T0 + i) }))
                .collect();
            add(m, rec("kernel-1", Kind::Announce, "x", T0 + 9));
            assert_eq!(
                ids(m.thread_messages(root, 3).unwrap()),
                [root, replies[3], replies[4]],
                "the root first, then the newest replies"
            );
            assert_eq!(ids(m.thread_messages(root, 6).unwrap()).len(), 6);
        });
    }

    dm_messages_are_between_the_owner_and_one_session => |s| {
        s.queue_ways(projects, |_, m| {
            let to_owner = add(m, NewRecord { target: Some(OWNER), ..rec("audio-1", Kind::Owner, "help", T0) });
            let from_owner = add(m, between(OWNER, "audio-1", Kind::Announce, "ok", T0 + 1));
            add(m, between(OWNER, "kernel-1", Kind::Announce, "other", T0 + 2));
            add(m, between("audio-1", "kernel-1", Kind::Notice, "peer", T0 + 3));
            assert_eq!(ids(m.dm_messages("audio-1", 10).unwrap()), [to_owner, from_owner]);
            assert_eq!(ids(m.dm_messages("audio-1", 1).unwrap()), [from_owner], "the last ones");
            assert!(m.dm_messages("nobody", 10).unwrap().is_empty());
        });
    }

    session_messages_are_what_it_wrote_and_what_the_owner_wrote_to_it => |s| {
        s.queue_ways(projects, |_, m| {
            let to_owner = add(m, NewRecord { target: Some(OWNER), ..rec("audio-1", Kind::Owner, "help", T0) });
            let from_owner = add(m, between(OWNER, "audio-1", Kind::Announce, "ok", T0 + 1));
            add(m, between(OWNER, "kernel-1", Kind::Announce, "other", T0 + 2));
            let peer = add(m, between("audio-1", "kernel-1", Kind::Notice, "peer", T0 + 3));
            let topic = add(m, rec("audio-1", Kind::Announce, "in a topic", T0 + 4));
            add(m, rec("kernel-1", Kind::Announce, "not its own", T0 + 5));
            assert_eq!(
                ids(m.session_messages("audio-1", 10).unwrap()),
                [to_owner, from_owner, peer, topic]
            );
            assert_eq!(ids(m.session_messages("audio-1", 2).unwrap()), [peer, topic], "the last ones");
            assert!(m.session_messages("nobody", 10).unwrap().is_empty());
        });
    }

    a_thread_is_a_root_and_its_replies_with_a_state => |s| {
        s.queue_ways(projects, |_, m| {
            let root = add(m, rec("audio-1", Kind::Owner, "help", T0));
            let reply = add(m, NewRecord { reply_to: Some(root), ..between(OWNER, "audio-1", Kind::Announce, "ok", T0 + 1) });
            let other = add(m, rec("kernel-1", Kind::Announce, "x", T0 + 2));
            assert_eq!(m.thread_root(reply).unwrap(), Some(root));
            assert_eq!(m.thread_root(root).unwrap(), Some(root));
            assert_eq!(m.thread_root(other + 1).unwrap(), None);
            assert_eq!(ids(m.thread_messages(root, 10).unwrap()), [root, reply]);
            assert_eq!(ids(m.thread_messages(root, 1).unwrap()), [root], "the root first");
            assert_eq!(ids(m.thread_messages(other, 10).unwrap()), [other]);
            assert_eq!(m.thread_state(root).unwrap(), ThreadState::Open);
            m.set_thread_state(root, ThreadState::Closed, T0 + 5).unwrap();
            assert_eq!(m.thread_state(root).unwrap(), ThreadState::Closed);
            m.set_thread_state(root, ThreadState::Archived, T0 + 6).unwrap();
            assert_eq!(m.thread_state(root).unwrap(), ThreadState::Archived);
            assert_eq!(ids(m.recent_messages("demo", GENERAL, 10).unwrap()), [other], "archived");
            m.set_thread_state(root, ThreadState::Open, T0 + 7).unwrap();
            assert_eq!(m.thread_state(root).unwrap(), ThreadState::Open);
            assert_eq!(m.recent_messages("demo", GENERAL, 10).unwrap().len(), 3);
        });
    }

    a_thread_state_inside_a_failed_atomic_is_rolled_back => |s| {
        projects(&s);
        let root = add(s.messages(), rec("audio-1", Kind::Owner, "help", T0));
        let err = s
            .atomic(|tx| {
                tx.set_thread_state(root, ThreadState::Closed, T0 + 1)?;
                Err::<(), _>(StoreError::NoSuchTopic)
            })
            .unwrap_err();
        assert!(matches!(err, StoreError::NoSuchTopic));
        assert_eq!(s.messages().thread_state(root).unwrap(), ThreadState::Open, "rolled back");
    }
}
