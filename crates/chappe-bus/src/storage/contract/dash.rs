//! The contract of [`DashStore`].

use super::wake::T0;
use super::*;
use crate::message::{GENERAL, Kind};
use crate::storage::dash::METHODS;
use crate::storage::{CoordStore, DashStore, NewRecord, PullSeen};

impl Backend {
    fn dash(&self) -> &dyn DashStore {
        match self {
            Backend::Sqlite(s) => s,
            Backend::Fake(s) => s,
            Backend::Postgres(p) => &p.pg,
        }
    }

    fn coord_store(&self) -> &dyn CoordStore {
        match self {
            Backend::Sqlite(s) => s,
            Backend::Fake(s) => s,
            Backend::Postgres(p) => &p.pg,
        }
    }
}

/// An ask to `dev-2` and `dev-3`, one of whom read it, with an answer to it.
fn seed(s: &Backend) -> (i64, i64) {
    let m = s.messages();
    m.ensure_project("demo").unwrap();
    let ask = m
        .add_message(&NewRecord {
            to_handle: Some("dev-2"),
            target: Some("@dev"),
            reply_by: Some(T0 + 600),
            sender_name: Some("Builder"),
            ..NewRecord::plain("demo", GENERAL, "dev-1", Kind::Ask, "Need: x", T0 + 1)
        })
        .unwrap();
    m.queue_message(ask, &["dev-2".into(), "dev-3".into()])
        .unwrap();
    m.mark_delivered("dev-2", &[ask], T0 + 5).unwrap();
    let answer = m
        .add_message(&NewRecord {
            answers: Some(ask),
            to_handle: Some("dev-1"),
            ..NewRecord::plain("demo", GENERAL, "dev-2", Kind::Answer, "Done", T0 + 40)
        })
        .unwrap();
    (ask, answer)
}

contract_tests! {
    dash_messages_carry_what_became_of_them => |s| {
        let (ask, answer) = seed(&s);
        let got = s.dash().dash_messages(T0).unwrap();
        assert_eq!(got.iter().map(|m| m.id).collect::<Vec<_>>(), [ask, answer]);
        let a = &got[0];
        assert_eq!((a.kind.as_str(), a.sender_name.as_deref(), a.reply_by), ("ask", Some("Builder"), Some(T0 + 600)));
        assert_eq!((a.deliveries, a.delivered, a.expired), (2, 1, 0));
        assert_eq!((a.delivered_at, a.answered_at), (Some(T0 + 5), Some(T0 + 40)));
        assert_eq!((got[1].answers, got[1].deliveries), (Some(ask), 0));
        assert_eq!(s.dash().dash_messages(T0 + 1).unwrap().len(), 1, "after the time only");
    }
    dash_queued_counts_what_waits => |s| {
        let (ask, _) = seed(&s);
        assert_eq!(s.dash().dash_queued().unwrap(), [("dev-3".to_string(), 1)]);
        s.messages().mark_delivered("dev-3", &[ask], T0 + 9).unwrap();
        assert!(s.dash().dash_queued().unwrap().is_empty());
    }
    requeue_returns_what_can_still_be_delivered_to_the_queue => |s| {
        let (ask, _) = seed(&s);
        s.messages().hand_over("dev-3", &[ask], T0 + 2).unwrap();
        assert_eq!(s.dash().requeue(ask, T0 + 60).unwrap(), ["dev-3".to_string()]);
        assert_eq!(s.dash().dash_queued().unwrap(), [("dev-3".to_string(), 1)]);
        // Past the deadline the queue would expire it again at once: nothing to do.
        assert!(s.dash().requeue(ask, T0 + 601).unwrap().is_empty());
        assert!(s.dash().requeue(ask + 100, T0).unwrap().is_empty());
    }
    dash_pulls_lists_the_recent_ones => |s| {
        for (number, at) in [(2, T0 + 10), (1, T0 - 10)] {
            s.coord_store()
                .put_pull_seen(&PullSeen {
                    repo: "acme/demo".into(),
                    number,
                    branch: "fix/x".into(),
                    state: "red".into(),
                    at,
                })
                .unwrap();
        }
        let got = s.dash().dash_pulls(T0).unwrap();
        assert_eq!(got.iter().map(|p| (p.number, p.state.as_str())).collect::<Vec<_>>(), [(2, "red")]);
    }
    mark_all_read_reads_every_topic => |s| {
        let m = s.messages();
        m.ensure_project("demo").unwrap();
        m.add_message(&NewRecord::plain("demo", GENERAL, "dev-1", Kind::Owner, "?", T0)).unwrap();
        m.add_message(&NewRecord::plain("demo", "events", "dev-1", Kind::Owner, "?", T0)).unwrap();
        s.dash().mark_all_read().unwrap();
        assert!(m.topics().unwrap().iter().all(|(_, t)| t.unread == 0));
    }
}

#[test]
fn every_method_has_a_contract_test() {
    let source = include_str!("dash.rs");
    for method in METHODS {
        assert!(
            source.contains(&format!(".{method}(")),
            "{method} has no test"
        );
    }
}

mod more {
    use super::*;
    use crate::registry::NewSession;
    use crate::store::Agent;

    contract_tests! {
        dash_forge_events_are_the_accepted_events_of_pull_requests => |s| {
            for (event, outcome) in [("pull", "accepted"), ("merged", "accepted"), ("other", "ignored"), ("comment", "accepted"), ("run", "error")] {
                s.atomic(|tx| tx.log_webhook("gitea", "acme/demo", event, outcome, T0 + 5)).unwrap();
            }
            assert_eq!(s.dash().dash_forge_events(T0).unwrap(), [("acme/demo".to_string(), T0 + 5), ("acme/demo".to_string(), T0 + 5)]);
            assert!(s.dash().dash_forge_events(T0 + 5).unwrap().is_empty());
        }
        dash_names_are_of_every_session_ever => |s| {
            let agent = Agent { machine: "host-a".into(), tool: "claude".into() };
            let new = NewSession { project: "demo".into(), name: Some("Builder".into()), ..NewSession::default() };
            s.messages().ensure_project("demo").unwrap();
            s.atomic(|tx| {
                tx.insert_session("dev-1", &agent, &new, false, T0)?;
                tx.end_session("dev-1", T0 + 1)
            }).unwrap();
            assert_eq!(s.dash().dash_names().unwrap(), [("dev-1".to_string(), Some("Builder".to_string()), "demo".to_string())]);
        }
    }
}

mod wake_counts {
    use super::*;
    use crate::storage::WakeStore;

    impl Backend {
        fn wake_store(&self) -> &dyn WakeStore {
            match self {
                Backend::Sqlite(s) => s,
                Backend::Fake(s) => s,
                Backend::Postgres(p) => &p.pg,
            }
        }
    }

    contract_tests! {
        dash_wakes_count_from_the_first_wake_through_a_listener => |s| {
            let log = |outcome, at| s.wake_store().log_wake("host-a", outcome, at).unwrap();
            log("failed", T0);
            assert!(s.dash().dash_wakes(0).unwrap().is_empty());
            log("listener", T0 + 10);
            log("failed", T0 + 11);
            let got: Vec<(String, i64)> = s.dash().dash_wakes(0).unwrap().into_iter().map(|w| (w.outcome, w.count)).collect();
            assert_eq!(got, [("failed".to_string(), 1), ("listener".to_string(), 1)]);
            assert_eq!(s.dash().dash_wakes(T0 + 11).unwrap().len(), 1, "and from the time asked");
        }
    }
}
