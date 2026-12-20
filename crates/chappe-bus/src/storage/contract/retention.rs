//! The contract of [`RetentionStore`]: what a prune deletes, what it keeps, and that what
//! [`StatsStore`] counts reads the same before and after. Each test runs on every backend.

use super::stats::seed;
use super::wake::T0;
use super::*;
use crate::message::{GENERAL, Kind};
use crate::messaging::ThreadState;
use crate::retention::{PruneRow, expired};
use crate::storage::retention::METHODS;
use crate::storage::{
    MessageStore, MetricCounts, MetricTimes, NewApproval, NewOffer, NewRecord, PeriodFacts,
    RetentionStore, StewardNotice,
};

const DAY: i64 = 86_400;
const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

impl Backend {
    fn retention(&self) -> &dyn RetentionStore {
        match self {
            Backend::Sqlite(s) => s,
            Backend::Fake(s) => s,
            Backend::Postgres(p) => &p.pg,
        }
    }

    /// Deletes what the rules allow among the messages created before `before`, as the
    /// store does, in one transaction; says how many went.
    fn prune(&self, before: i64, now: i64) -> usize {
        self.atomic(|tx| {
            let ids = expired(&tx.prune_rows(before, now, i64::MAX, 10_000)?, before);
            tx.prune_messages(&ids, now)
        })
        .unwrap()
    }

    /// The messages older than `before` that are left, by id.
    fn left(&self, before: i64, now: i64) -> Vec<i64> {
        let mut rows = self
            .retention()
            .prune_rows(before, now, i64::MAX, 10_000)
            .unwrap();
        rows.sort_by_key(|r| r.id);
        rows.iter().map(|r| r.id).collect()
    }
}

/// Everything `/metrics` and `/stats` count of messages, in a fixed order, as of `now`.
type Totals = (
    MetricCounts,
    MetricTimes,
    Vec<(String, String, i64)>,
    PeriodFacts,
);

fn totals(s: &Backend, now: i64) -> Totals {
    let st = s.stats();
    let mut counts = st.metric_counts().unwrap();
    // The queue and the approval cards are live state, not counted history.
    counts.deliveries.clear();
    counts.approvals.clear();
    counts.messages.sort();
    counts.asks_closed.sort();
    let times = st.metric_times(&[10.0, 20.0], &[20.0, 60.0]).unwrap();
    let mut period = st.period_facts(T0 - 10 * DAY, now).unwrap();
    period
        .messages
        .sort_by(|a, b| (&a.project, &a.kind).cmp(&(&b.project, &b.kind)));
    period
        .topics
        .sort_by(|a, b| (&a.project, &a.topic).cmp(&(&b.project, &b.topic)));
    period.delivery_times.sort_unstable();
    period.answer_times.sort_unstable();
    period.rejections.sort();
    let mut pairs: Vec<_> = st
        .traffic_since(T0 - 10 * DAY)
        .unwrap()
        .pairs
        .into_iter()
        .map(|p| (p.from, p.to, p.count))
        .collect();
    pairs.sort();
    (counts, times, pairs, period)
}

fn post(
    m: &dyn MessageStore,
    kind: Kind,
    at: i64,
    extra: impl FnOnce(&mut NewRecord<'static>),
) -> i64 {
    let mut rec = NewRecord::plain("demo", GENERAL, "audio-1", kind, "x", at);
    extra(&mut rec);
    m.add_message(&rec).unwrap()
}

contract_tests! {
    pruning_folds_the_messages_so_the_totals_stay => |s| {
        seed(&s);
        let now = T0 + 100;
        let before = totals(&s, now);
        assert_eq!(s.prune(i64::MAX, now), 6, "all but the card that waits for a decision and the ask still queued");
        assert_eq!(s.left(i64::MAX, now).len(), 2);
        assert_eq!(totals(&s, now), before, "the same figures from the rollup and what is left");
        assert_eq!(s.retention().prune_messages(&[], now).unwrap(), 0, "no ids, no change");
        assert_eq!(s.prune(i64::MAX, now), 0, "nothing is counted twice");
        assert_eq!(totals(&s, now), before);
    }

    a_window_after_the_day_of_the_rollup_does_not_see_it => |s| {
        seed(&s);
        s.prune(i64::MAX, T0 + 100);
        let p = s.stats().period_facts(T0 + 3 * DAY, T0 + 4 * DAY).unwrap();
        assert!(p.messages.is_empty() && p.topics.is_empty());
        assert_eq!((p.asks, p.answered, p.expired), (0, 0, 0));
        assert!(p.delivery_times.is_empty() && p.answer_times.is_empty());
        assert!(s.stats().traffic_since(T0 + 3 * DAY).unwrap().pairs.is_empty());
    }

    a_prune_deletes_what_refers_to_a_message_and_keeps_what_is_waited_on => |s| {
        let m = s.messages();
        m.ensure_project("demo").unwrap();
        let old = post(m, Kind::Announce, T0, |_| {});
        let ask = post(m, Kind::Ask, T0 + 1, |r| { r.reply_by = Some(T0 + 50); r.to_handle = Some("kernel-1"); });
        let answer = post(m, Kind::Answer, T0 + 2, |r| r.answers = Some(ask));
        let open = post(m, Kind::Ask, T0 + 3, |r| { r.reply_by = Some(T0 + 10_000); r.to_handle = Some("kernel-1"); });
        let root = post(m, Kind::Owner, T0 + 4, |_| {});
        m.set_thread_state(root, ThreadState::Closed, T0 + 5).unwrap();
        let reply = post(m, Kind::Owner, T0 + 1000, |r| r.reply_to = Some(root));
        m.queue_message(ask, &["kernel-1".into()]).unwrap();
        m.mark_delivered("kernel-1", &[ask], T0 + 3).unwrap();
        m.queue_message(open, &["kernel-1".into()]).unwrap();
        let now = T0 + 100;
        assert_eq!(s.left(i64::MAX, now), [old, ask, answer, open, root, reply]);

        // The reply is newer than the cutoff: its root stays with its thread row.
        assert_eq!(s.prune(T0 + 500, now), 3, "the old line, the ask and its answer");
        assert_eq!(s.left(i64::MAX, now), [open, root, reply]);
        assert_eq!(m.thread_state(root).unwrap(), ThreadState::Closed);
        let c = s.stats().metric_counts().unwrap();
        assert_eq!(c.deliveries, [(vec!["queued".to_string()], 1)], "only the open ask is queued still");

        // Everything but the ask somebody still waits on.
        assert_eq!(s.prune(i64::MAX, now), 2);
        assert_eq!(s.left(i64::MAX, now), [open]);
        assert_eq!(m.thread_state(root).unwrap(), ThreadState::Open, "its thread row went with it");
        // Once its time is up, it goes too.
        m.mark_delivered("kernel-1", &[open], T0 + 30).unwrap();
        assert_eq!(s.prune(i64::MAX, T0 + 20_000), 1);
        assert!(s.left(i64::MAX, T0 + 20_000).is_empty());
    }

    a_message_nobody_received_yet_is_never_pruned => |s| {
        let m = s.messages();
        m.ensure_project("demo").unwrap();
        let queued = post(m, Kind::Notice, T0, |_| {});
        let handed = post(m, Kind::Notice, T0 + 1, |_| {});
        let delivered = post(m, Kind::Notice, T0 + 2, |_| {});
        let unsent = post(m, Kind::Notice, T0 + 3, |_| {});
        for id in [queued, handed, delivered] {
            m.queue_message(id, &["kernel-1".into()]).unwrap();
        }
        m.hand_over("kernel-1", &[handed], T0 + 10).unwrap();
        m.mark_delivered("kernel-1", &[delivered], T0 + 10).unwrap();
        let _ = unsent;
        let now = T0 + 100;
        assert_eq!(s.prune(i64::MAX, now), 2, "the delivered one, and the one nobody was to get");
        assert_eq!(s.left(i64::MAX, now), [queued, handed], "queued or handed: somebody has yet to receive it");
    }

    a_prune_takes_the_rows_that_point_at_a_message_with_it => |s| {
        let m = s.messages();
        m.ensure_project("demo").unwrap();
        let notice = post(m, Kind::Notice, T0, |_| {});
        let card = post(m, Kind::Approve, T0 + 1, |_| {});
        let pending = post(m, Kind::Approve, T0 + 2, |_| {});
        let key = StewardNotice { agent: "lineworker@ci", pull: "acme/app#7", head: HEAD, reason: "checks-red" };
        m.record_steward_notice(&key, notice, T0).unwrap();
        s.pulls()
            .add_offer(&NewOffer { message_id: notice, notice: key, project: "demo", topic: GENERAL, sender: "steward-1", text: "t", at: T0 })
            .unwrap();
        for (id, expires_at) in [(card, T0 + 50), (pending, T0 + 5000)] {
            s.approvals()
                .add_approval(&NewApproval {
                    id, handle: "audio-1", project: "demo", action: "merge", target: "acme/app#7",
                    head: None, created_at: T0, expires_at,
                })
                .unwrap();
        }
        let now = T0 + 100;
        assert_eq!(s.prune(i64::MAX, now), 2, "the notice with its offer and key, the lapsed card");
        assert_eq!(s.left(i64::MAX, now), [pending], "a card that still waits for a decision stays");
        assert!(m.steward_notices_of("acme/app#7").unwrap().is_empty());
        assert!(s.pulls().open_offers().unwrap().is_empty());
        assert_eq!(s.stats().metric_counts().unwrap().approvals, [(vec!["pending".to_string()], 1)]);
    }

    prune_rows_lists_the_messages_before_the_cutoff_with_what_decides => |s| {
        let m = s.messages();
        m.ensure_project("demo").unwrap();
        let open = post(m, Kind::Ask, T0, |r| r.reply_by = Some(T0 + 10_000));
        let answered = post(m, Kind::Ask, T0 + 1, |r| r.reply_by = Some(T0 + 10_000));
        let answer = post(m, Kind::Answer, T0 + 2, |r| r.answers = Some(answered));
        post(m, Kind::Notice, T0 + 100, |r| r.reply_to = Some(open));
        let mut rows = s.retention().prune_rows(T0 + 50, T0 + 60, i64::MAX, 10_000).unwrap();
        rows.sort_by_key(|r| r.id);
        let row = |id, created_at, open, pinned, answers| PruneRow { id, created_at, open, pinned, answers, reply_to: None, pulled: false };
        assert_eq!(
            rows,
            [
                row(open, T0, true, true, None),
                row(answered, T0 + 1, false, false, None),
                row(answer, T0 + 2, false, false, Some(answered)),
            ],
            "an ask waited on, pinned by the later reply; an answered ask is not open"
        );
        let rows = s.retention().prune_rows(T0 + 50, T0 + 20_000, i64::MAX, 10_000).unwrap();
        assert!(rows.iter().all(|r| !r.open), "its time ran out");
        // A batch of one: the newest message, and the ask its answer answers, marked as pulled in.
        let one = s.retention().prune_rows(T0 + 50, T0 + 60, i64::MAX, 1).unwrap();
        let flags: Vec<(i64, bool)> = one.iter().map(|r| (r.id, r.pulled)).collect();
        assert_eq!(flags, [(answered, true), (answer, false)]);
    }
}

/// ADR 0004: every trait method has a contract test.
#[test]
fn every_retention_store_method_has_a_contract_test() {
    let source = include_str!("../retention.rs");
    let start = source.find("pub trait RetentionStore").unwrap();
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
    let tests = include_str!("retention.rs");
    let tests = &tests[tests.find("contract_tests! {").unwrap()..];
    let untested: Vec<&&str> = METHODS
        .iter()
        .filter(|m| !tests.contains(&format!(".{m}(")))
        .collect();
    assert!(untested.is_empty(), "no contract test calls {untested:?}");
}
