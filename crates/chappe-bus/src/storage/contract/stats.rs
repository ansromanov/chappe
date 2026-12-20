//! The contract of [`StatsStore`]. Each test seeds a backend, then runs its checks once
//! called directly and once, on a fresh backend seeded the same way, inside `atomic`.
//! The lists come in no particular order, so the checks sort them.

use super::wake::T0;
use super::*;
use crate::message::{CHAPPE, FORGE, GENERAL, Kind, OWNER};
use crate::registry::NewSession;
use crate::stats::{MessageCount, Pair, TopicCount, WebhookHealth};
use crate::storage::stats::METHODS;
use crate::storage::{
    Counted, DatabaseFacts, MessageStore, MetricCounts, MetricTimes, NewApproval, NewRecord,
    Rejection, StatsStore, TimeBuckets, WakeState,
};
use crate::store::Agent;

/// The messages [`seed`] posts.
pub(super) struct Seeded {
    pub(super) ask: i64,
    pub(super) late_ask: i64,
}

impl Backend {
    pub(super) fn stats(&self) -> &dyn StatsStore {
        match self {
            Backend::Sqlite(s) => s,
            Backend::Fake(s) => s,
            Backend::Postgres(p) => &p.pg,
        }
    }

    /// Seeds this backend and runs `check` on it, then seeds a fresh one and runs `check`
    /// on it inside `atomic`.
    fn stats_ways(&self, check: impl Fn(&dyn StatsStore, &Seeded)) {
        let seeded = seed(self);
        check(self.stats(), &seeded);
        let fresh = self.fresh();
        let seeded = seed(&fresh);
        fresh
            .atomic(|tx| {
                check(&*tx, &seeded);
                Ok(())
            })
            .unwrap();
    }
}

/// Two sessions of two tools and a little of everything: asks (one answered, one run out),
/// an owner's message, a forge line, an old announcement, an approval card, deliveries,
/// refusals, a wake and the two logs.
pub(super) fn seed(s: &Backend) -> Seeded {
    let m = s.messages();
    m.ensure_project("demo").unwrap();
    let new = NewSession {
        roles: vec!["dev".into()],
        project: "demo".into(),
        ..NewSession::default()
    };
    for (handle, machine, tool) in [
        ("audio-1", "host-a", "claude"),
        ("kernel-1", "mac", "codex"),
    ] {
        let agent = Agent {
            machine: machine.into(),
            tool: tool.into(),
        };
        s.registry()
            .insert_session(handle, &agent, &new, false, T0 - 2000)
            .unwrap();
    }
    let post = |sender: &str,
                kind: Kind,
                at: i64,
                to: Option<&str>,
                reply_by: Option<i64>,
                answers: Option<i64>| {
        m.add_message(&NewRecord {
            to_handle: to,
            reply_by,
            answers,
            ..NewRecord::plain("demo", GENERAL, sender, kind, "x", at)
        })
        .unwrap()
    };
    post("audio-1", Kind::Announce, T0 - 1000, None, None, None);
    let ask = post(
        "audio-1",
        Kind::Ask,
        T0,
        Some("kernel-1"),
        Some(T0 + 100),
        None,
    );
    post(FORGE, Kind::Notice, T0 + 5, None, None, None);
    post(CHAPPE, Kind::Notice, T0 + 6, None, None, None);
    let late_ask = post(
        "audio-1",
        Kind::Ask,
        T0 + 10,
        Some("kernel-1"),
        Some(T0 + 50),
        None,
    );
    post(OWNER, Kind::Owner, T0 + 20, Some("audio-1"), None, None);
    let card = post("audio-1", Kind::Approve, T0 + 25, None, None, None);
    post("kernel-1", Kind::Answer, T0 + 30, None, None, Some(ask));
    m.queue_message(ask, &["kernel-1".into()]).unwrap();
    m.mark_delivered("kernel-1", &[ask], T0 + 15).unwrap();
    m.queue_message(late_ask, &["kernel-1".into()]).unwrap();
    m.mark_ask_told(late_ask, T0 + 60).unwrap();
    for (at, reason) in [(T0 - 1000, "loop"), (T0 + 1, "secret")] {
        m.add_rejection(&Rejection {
            at,
            sender: "audio-1",
            project: "demo",
            kind: Kind::Announce,
            reason,
        })
        .unwrap();
    }
    s.approvals()
        .add_approval(&NewApproval {
            id: card,
            handle: "audio-1",
            project: "demo",
            action: "merge",
            target: "acme/demo#1",
            head: None,
            created_at: T0 + 25,
            expires_at: T0 + 3600,
        })
        .unwrap();
    s.wakes()
        .add_wake("kernel-1", WakeState::Pending, None, T0 + 2)
        .unwrap();
    s.wakes().log_wake("host-a", "woken", T0 + 3).unwrap();
    s.wakes().log_wake("host-a", "woken", T0 + 4).unwrap();
    s.wakes().log_wake("mac", "failed", T0 + 4).unwrap();
    let f = s.forge();
    f.log_webhook("gitea", "acme/demo", "comment", "accepted", T0)
        .unwrap();
    f.log_webhook("gitea", "acme/demo", "merged", "error", T0 + 5)
        .unwrap();
    f.log_webhook("github", "?", "unknown", "bad_signature", T0 + 10)
        .unwrap();
    f.log_webhook("github", "acme/old", "run", "ignored", T0 - 1000)
        .unwrap();
    Seeded { ask, late_ask }
}

fn rows(list: &[(&[&str], i64)]) -> Counted {
    list.iter()
        .map(|(l, n)| (l.iter().map(|s| s.to_string()).collect(), *n))
        .collect()
}

fn sorted<T: Ord>(mut v: Vec<T>) -> Vec<T> {
    v.sort();
    v
}

fn counts_sorted(c: MetricCounts) -> MetricCounts {
    MetricCounts {
        messages: sorted(c.messages),
        rejections: sorted(c.rejections),
        asks_closed: sorted(c.asks_closed),
        deliveries: sorted(c.deliveries),
        wakes: sorted(c.wakes),
        approvals: sorted(c.approvals),
    }
}

fn messages(v: Vec<MessageCount>) -> Vec<(String, String, i64)> {
    sorted(
        v.into_iter()
            .map(|m| (m.project, m.kind, m.count))
            .collect(),
    )
}

fn topics(v: Vec<TopicCount>) -> Vec<(String, String, i64)> {
    sorted(
        v.into_iter()
            .map(|t| (t.project, t.topic, t.count))
            .collect(),
    )
}

fn owned(v: &[(&str, &str, i64)]) -> Vec<(String, String, i64)> {
    v.iter()
        .map(|(a, b, n)| (a.to_string(), b.to_string(), *n))
        .collect()
}

contract_tests! {
    metric_counts_count_rows_by_their_labels => |s| {
        assert_eq!(s.stats().metric_counts().unwrap(), MetricCounts::default(), "nothing stored, no rows");
        s.stats_ways(|st, _| {
            assert_eq!(
                counts_sorted(st.metric_counts().unwrap()),
                MetricCounts {
                    messages: rows(&[
                        (&["demo", "announce", "agent"], 1),
                        (&["demo", "answer", "agent"], 1),
                        (&["demo", "ask", "agent"], 2),
                        (&["demo", "notice", "chappe"], 1),
                        (&["demo", "notice", "forge"], 1),
                        (&["demo", "owner", "agent"], 1),
                        (&["demo", "owner", "owner"], 1),
                    ]),
                    rejections: rows(&[(&["demo", "loop"], 1), (&["demo", "secret"], 1)]),
                    asks_closed: rows(&[(&["demo"], 1)]),
                    deliveries: rows(&[(&["delivered"], 1), (&["queued"], 1)]),
                    wakes: rows(&[(&["pending"], 1)]),
                    approvals: rows(&[(&["pending"], 1)]),
                }
            );
        });
    }

    metric_times_count_delivery_and_answer_seconds_into_buckets => |s| {
        assert_eq!(
            s.stats().metric_times(&[10.0], &[10.0]).unwrap(),
            MetricTimes::default(),
            "no rows, no buckets"
        );
        s.stats_ways(|st, _| {
            let t = st.metric_times(&[10.0, 15.0, 20.0], &[20.0, 60.0]).unwrap();
            assert_eq!(
                t.deliveries,
                [TimeBuckets { labels: vec![], count: 1, sum: 15, buckets: vec![0, 1, 1] }],
                "15 s from the ask to its delivery; a bound is inclusive"
            );
            assert_eq!(
                t.answers,
                [TimeBuckets { labels: vec!["demo".into()], count: 1, sum: 30, buckets: vec![0, 1] }],
                "30 s from the ask to its answer, by the project of the ask"
            );
        });
    }

    database_facts_give_a_size_and_the_schema_version => |s| {
        s.stats_ways(|st, _| {
            let DatabaseFacts { size_bytes, schema_version } = st.database_facts().unwrap();
            assert!(size_bytes > 0, "{size_bytes}");
            assert_eq!(schema_version, crate::storage::MIGRATIONS.len() as i64);
        });
    }

    period_facts_count_what_happened_after_since => |s| {
        let empty = s.stats().period_facts(T0, T0 + 60).unwrap();
        assert_eq!((empty.asks, empty.answered, empty.expired), (0, 0, 0));
        assert!(empty.messages.is_empty() && empty.topics.is_empty() && empty.delivery_times.is_empty());
        s.stats_ways(|st, ids| {
            let p = st.period_facts(T0 - 1, T0 + 60).unwrap();
            assert_eq!(
                messages(p.messages),
                owned(&[("demo", "answer", 1), ("demo", "ask", 2), ("demo", "notice", 2), ("demo", "owner", 2)]),
                "the announcement is older; an approval card is stored as the owner's kind"
            );
            assert_eq!(p.delivery_times, [15]);
            assert_eq!(p.answer_times, [30]);
            assert_eq!((p.asks, p.answered, p.expired), (2, 1, 1), "ask {} answered, {} ran out", ids.ask, ids.late_ask);
            assert_eq!(p.rejections, [("secret".to_string(), 1)]);
            assert_eq!(topics(p.topics), owned(&[("demo", GENERAL, 7)]));
            let p = st.period_facts(T0 - 1, T0 + 50).unwrap();
            assert_eq!(p.expired, 0, "its time is not before now yet");
            let p = st.period_facts(T0 + 12, T0 + 60).unwrap();
            assert_eq!(messages(p.messages), owned(&[("demo", "answer", 1), ("demo", "owner", 2)]));
            assert_eq!((p.delivery_times, p.answer_times), (vec![15], vec![30]), "by when delivered and answered");
            assert_eq!((p.asks, p.answered, p.expired), (0, 0, 0));
        });
    }

    traffic_since_reads_the_logs_and_the_pairs_of_tools => |s| {
        s.stats_ways(|st, _| {
            let t = st.traffic_since(T0 - 1).unwrap();
            let mut webhooks = t.webhooks;
            webhooks.sort_by(|a, b| (&a.repo, &a.forge).cmp(&(&b.repo, &b.forge)));
            assert_eq!(
                webhooks,
                [
                    WebhookHealth { repo: "?".into(), forge: "github".into(), last_at: T0 + 10, ok: 0, failed: 1 },
                    WebhookHealth { repo: "acme/demo".into(), forge: "gitea".into(), last_at: T0 + 5, ok: 1, failed: 1 },
                ]
            );
            let mut wakes: Vec<_> = t.wakes.into_iter().map(|w| (w.machine, w.outcome, w.count)).collect();
            wakes.sort();
            assert_eq!(wakes, owned(&[("host-a", "woken", 2), ("mac", "failed", 1)]));
            let pairs: Vec<_> = t.pairs.into_iter().map(|p| (p.from, p.to, p.count)).collect();
            assert_eq!(
                sorted(pairs),
                owned(&[("claude", "codex", 2), ("owner", "claude", 1)]),
                "by the tools of the sender and the recipient, the owner as itself"
            );
            let later = st.traffic_since(T0 + 6).unwrap();
            assert_eq!(later.webhooks.len(), 1);
            assert!(later.wakes.is_empty());
            let pairs: Vec<_> = later.pairs.into_iter().map(|p| (p.from, p.to, p.count)).collect();
            assert_eq!(sorted(pairs), owned(&[("claude", "codex", 1), ("owner", "claude", 1)]), "the first ask is older");
        });
    }

    a_message_to_a_handle_nobody_has_pairs_with_a_question_mark => |s| {
        let check = |m: &dyn MessageStore, st: &dyn StatsStore| {
            m.ensure_project("demo").unwrap();
            m.add_message(&NewRecord {
                to_handle: Some("ghost-1"),
                ..NewRecord::plain("demo", GENERAL, "nobody-1", Kind::Ask, "x", T0)
            })
            .unwrap();
            let pairs = st.traffic_since(T0 - 1).unwrap().pairs;
            assert_eq!(pairs, [Pair { from: "?".into(), to: "?".into(), count: 1 }]);
        };
        check(s.messages(), s.stats());
        s.fresh()
            .atomic(|tx| {
                check(&*tx, &*tx);
                Ok(())
            })
            .unwrap();
    }
}

/// ADR 0004: every trait method has a contract test.
#[test]
fn every_stats_store_method_has_a_contract_test() {
    let source = include_str!("../stats.rs");
    let start = source.find("pub trait StatsStore").unwrap();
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
    let tests = include_str!("stats.rs");
    let tests = &tests[tests.find("contract_tests! {").unwrap()..];
    let untested: Vec<&&str> = METHODS
        .iter()
        .filter(|m| !tests.contains(&format!(".{m}(")))
        .collect();
    assert!(untested.is_empty(), "no contract test calls {untested:?}");
}
