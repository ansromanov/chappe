//! The contract of the sending methods of [`MessageStore`]: what routing and the budgets
//! read, rejections and the steward's notices. Each test runs its checks once called
//! directly and once with every call in its own `atomic` (see `Backend::queue_ways`).
//! Rejections are read back past the trait.

use super::wake::T0;
use super::*;
use crate::message::{GENERAL, Kind, OWNER};
use crate::registry::NewSession;
use crate::storage::{
    AnsweredAsk, AskRecord, BudgetFacts, BudgetQuery, MessageStore, NewRecord, Rejection,
    StewardFacts, StewardNotice,
};
use crate::store::Agent;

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

/// `bot-1` is a steward.
fn with_steward(s: &Backend) {
    projects(s);
    let agent = Agent {
        machine: "ci".into(),
        tool: "lineworker".into(),
    };
    let new = NewSession {
        roles: vec!["steward".into()],
        project: "demo".into(),
        ..NewSession::default()
    };
    s.registry()
        .insert_session("bot-1", &agent, &new, true, T0)
        .unwrap();
}

impl Backend {
    /// The refused messages, oldest first: when, the sender's project and the reason.
    fn rejections(&self) -> Vec<(i64, String, String)> {
        match self {
            Backend::Sqlite(s) => {
                let conn = s.conn();
                let mut stmt = conn
                    .prepare("SELECT at, project, reason FROM rejections ORDER BY id")
                    .unwrap();
                stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .unwrap()
                    .map(|r| r.unwrap())
                    .collect()
            }
            Backend::Fake(s) => s.rejections(),
            Backend::Postgres(p) => {
                p.db.client()
                    .query(
                        "SELECT at, project, reason FROM rejections ORDER BY id",
                        &[],
                    )
                    .unwrap()
                    .iter()
                    .map(|r| (r.get(0), r.get(1), r.get(2)))
                    .collect()
            }
        }
    }
}

contract_tests! {
    topic_exists_and_project_exists_answer_for_one => |s| {
        s.queue_ways(projects, |_, m| {
            assert!(m.topic_exists("demo", GENERAL).unwrap());
            assert!(!m.topic_exists("demo", "audio").unwrap());
            assert!(!m.topic_exists("nope", GENERAL).unwrap());
            m.add_topic("demo", "audio", None, OWNER, T0).unwrap();
            assert!(m.topic_exists("demo", "audio").unwrap());
            assert!(!m.topic_exists("core", "audio").unwrap(), "in that project only");
            assert!(m.project_exists("demo").unwrap());
            assert!(!m.project_exists("nope").unwrap());
        });
    }

    ask_record_reads_an_ask_and_whether_it_was_answered => |s| {
        s.queue_ways(projects, |_, m| {
            let ask = add(m, NewRecord {
                reply_by: Some(T0 + 600),
                wait: true,
                ..between("audio-1", "kernel-1", Kind::Ask, "Need: x", T0)
            });
            let expected = AskRecord {
                kind: Kind::Ask,
                sender: "audio-1".into(),
                to_handle: Some("kernel-1".into()),
                project: "demo".into(),
                topic: GENERAL.into(),
                reply_by: Some(T0 + 600),
                wait: true,
                answered: false,
            };
            assert_eq!(m.ask_record(ask).unwrap(), Some(expected.clone()));
            add(m, NewRecord { answers: Some(ask), ..between("kernel-1", "audio-1", Kind::Answer, "y", T0 + 5) });
            assert_eq!(m.ask_record(ask).unwrap(), Some(AskRecord { answered: true, ..expected }));
            let approve = add(m, rec("audio-1", Kind::Approve, "allow", T0));
            assert_eq!(m.ask_record(approve).unwrap().unwrap().kind, Kind::Owner, "stored as a message to the owner");
            assert_eq!(m.ask_record(approve + 100).unwrap(), None);
        });
    }

    budget_facts_count_what_the_budgets_need => |s| {
        s.queue_ways(with_steward, |_, m| {
            add(m, between("audio-1", "kernel-1", Kind::Notice, "old", T0 - 4000));
            add(m, rec(OWNER, Kind::Announce, "decide", T0 - 3000));
            add(m, NewRecord { target: Some("@kernel"), ..between("audio-1", "kernel-1", Kind::Ask, "q1", T0) });
            add(m, NewRecord { target: Some("all"), ..rec("audio-1", Kind::Announce, "a1", T0 + 10) });
            add(m, between("kernel-1", "audio-1", Kind::Answer, "a", T0 + 20));
            add(m, between("bot-1", "audio-1", Kind::Notice, "red", T0 + 21));
            add(m, NewRecord { topic: "events", ..rec("audio-1", Kind::Announce, "elsewhere", T0 + 22) });
            let now = T0 + 30;
            let q = BudgetQuery {
                sender: "audio-1",
                target: "@kernel",
                text: "q1",
                project: "demo",
                topic: GENERAL,
                peer: Some("kernel-1"),
                duplicate_since: now - 1800,
                hour_since: now - 3600,
                day_since: now - 86_400,
            };
            assert_eq!(
                m.budget_facts(&q).unwrap(),
                BudgetFacts {
                    duplicate: true,
                    sent_in_hour: 3,
                    oldest_in_hour: Some(T0),
                    asks_in_hour: 1,
                    announced_in_day: 1,
                    pair: 2,
                    agent_run: 3,
                },
                "the pair and the run count from the owner's last message; a steward is not in the run"
            );
            let other = BudgetQuery { text: "q2", peer: None, topic: "events", hour_since: T0 + 21, ..q };
            assert_eq!(
                m.budget_facts(&other).unwrap(),
                BudgetFacts { sent_in_hour: 1, oldest_in_hour: Some(T0 + 22), announced_in_day: 1, agent_run: 1, ..BudgetFacts::default() }
            );
            let quiet = BudgetQuery { sender: "nobody", ..other };
            assert_eq!(m.budget_facts(&quiet).unwrap(), BudgetFacts { agent_run: 1, ..BudgetFacts::default() });
        });
    }

    agent_run_counts_agents_since_the_owner_wrote => |s| {
        s.queue_ways(with_steward, |_, m| {
            assert_eq!(m.agent_run("demo", GENERAL).unwrap(), 0);
            add(m, rec("audio-1", Kind::Announce, "one", T0));
            add(m, rec("bot-1", Kind::Notice, "bot", T0 + 1));
            add(m, rec("kernel-1", Kind::Announce, "two", T0 + 2));
            assert_eq!(m.agent_run("demo", GENERAL).unwrap(), 2, "not the steward");
            assert_eq!(m.agent_run("demo", "events").unwrap(), 0);
            add(m, rec(OWNER, Kind::Announce, "lifted", T0 + 3));
            assert_eq!(m.agent_run("demo", GENERAL).unwrap(), 0);
            add(m, rec("audio-1", Kind::Announce, "three", T0 + 4));
            assert_eq!(m.agent_run("demo", GENERAL).unwrap(), 1);
        });
    }

    add_rejection_notes_a_refused_message => |s| {
        s.queue_ways(projects, |b, m| {
            m.add_rejection(&Rejection { at: T0, sender: "audio-1", project: "demo", kind: Kind::Ask, reason: "hour" }).unwrap();
            m.add_rejection(&Rejection { at: T0 + 1, sender: "kernel-1", project: "core", kind: Kind::Notice, reason: "pair" }).unwrap();
            assert_eq!(
                b.rejections(),
                [(T0, "demo".to_string(), "hour".to_string()), (T0 + 1, "core".to_string(), "pair".to_string())]
            );
        });
    }

    a_steward_notice_is_one_per_key_and_counted_by_hour => |s| {
        s.queue_ways(projects, |_, m| {
            let id = add(m, rec("bot-1", Kind::Notice, "red", T0));
            let key = StewardNotice { agent: "lineworker@ci", pull: "acme/app#7", head: "abc", reason: "checks-red" };
            assert_eq!(m.steward_facts(&key, T0 - 3600).unwrap(), StewardFacts::default());
            m.record_steward_notice(&key, id, T0).unwrap();
            assert_eq!(m.steward_facts(&key, T0 - 3600).unwrap(), StewardFacts { told_at: Some(T0), in_hour: 1 });
            let other = StewardNotice { reason: "main-red", ..key };
            assert_eq!(m.steward_facts(&other, T0 - 3600).unwrap(), StewardFacts { told_at: None, in_hour: 1 });
            assert_eq!(m.steward_facts(&other, T0).unwrap().in_hour, 0, "only after `since`");
            let bot = StewardNotice { agent: "other@ci", ..key };
            assert_eq!(m.steward_facts(&bot, T0 - 3600).unwrap(), StewardFacts::default(), "per bot");
        });
    }

    the_notices_of_a_pull_are_listed_with_their_heads_oldest_first => |s| {
        s.queue_ways(projects, |_, m| {
            let (a, b, c) = (
                add(m, rec("bot-1", Kind::Notice, "one", T0)),
                add(m, rec("bot-1", Kind::Notice, "two", T0 + 1)),
                add(m, rec("bot-1", Kind::Notice, "three", T0 + 2)),
            );
            let key = StewardNotice { agent: "lineworker@ci", pull: "acme/app#7", head: "aaa", reason: "checks-red" };
            assert!(m.steward_notices_of("acme/app#7").unwrap().is_empty());
            m.record_steward_notice(&key, b, T0 + 1).unwrap();
            m.record_steward_notice(&StewardNotice { head: "bbb", ..key }, c, T0 + 2).unwrap();
            m.record_steward_notice(&StewardNotice { pull: "acme/app#8", ..key }, a, T0).unwrap();
            assert_eq!(
                m.steward_notices_of("acme/app#7").unwrap(),
                [(b, "aaa".to_string()), (c, "bbb".to_string())]
            );
        });
    }

    answered_asks_are_the_asks_with_an_answer_newest_first => |s| {
        s.queue_ways(projects, |_, m| {
            let old = add(m, rec("audio-1", Kind::Ask, "Need: old", T0 - 1000));
            let first = add(m, rec("audio-1", Kind::Ask, "Need: first", T0));
            add(m, rec("audio-1", Kind::Ask, "Need: open", T0 + 1));
            let last = add(m, rec("audio-1", Kind::Ask, "Need: last", T0 + 2));
            for (ask, text) in [(old, "Answer: o"), (first, "Answer: f"), (last, "Answer: l")] {
                add(m, NewRecord { answers: Some(ask), ..rec("kernel-1", Kind::Answer, text, T0 + 5) });
            }
            let answered = |id, q: &str, a: &str| AnsweredAsk { id, question: q.into(), answer: a.into() };
            assert_eq!(
                m.answered_asks(T0 - 1).unwrap(),
                [answered(last, "Need: last", "Answer: l"), answered(first, "Need: first", "Answer: f")]
            );
        });
    }

    a_rejection_inside_a_failed_atomic_leaves_nothing => |s| {
        projects(&s);
        let err = s
            .atomic(|tx| {
                tx.add_rejection(&Rejection { at: T0, sender: "audio-1", project: "demo", kind: Kind::Ask, reason: "hour" })?;
                Err::<(), _>(StoreError::NoSuchTopic)
            })
            .unwrap_err();
        assert!(matches!(err, StoreError::NoSuchTopic));
        assert!(s.rejections().is_empty(), "rolled back");
    }
}
