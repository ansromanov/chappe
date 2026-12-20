//! [`StatsStore`] over the fake's collections, for both the store and its transaction.

use std::collections::BTreeMap;

use super::{Fake, FakeTx, State};
use crate::message::{CHAPPE, FORGE, Kind, OWNER};
use crate::stats::{MessageCount, Pair, TopicCount, WakeCount, WebhookHealth};
use crate::storage::{
    Counted, DatabaseFacts, MetricCounts, MetricTimes, PeriodFacts, StatsStore, TimeBuckets,
    TrafficFacts,
};
use crate::store::Result;

/// The fake keeps no file; it says it takes one page.
const NOMINAL_SIZE_BYTES: i64 = 4096;

/// Counts `keys` by value.
fn count<K: Ord>(keys: impl IntoIterator<Item = K>) -> BTreeMap<K, i64> {
    let mut out = BTreeMap::new();
    for k in keys {
        *out.entry(k).or_insert(0) += 1;
    }
    out
}

fn counted<'a>(keys: impl IntoIterator<Item = Vec<&'a str>>) -> Counted {
    count(keys)
        .into_iter()
        .map(|(k, n)| (k.into_iter().map(str::to_string).collect(), n))
        .collect()
}

fn source(sender: &str) -> &'static str {
    match sender {
        OWNER => OWNER,
        FORGE => FORGE,
        CHAPPE => CHAPPE,
        _ => "agent",
    }
}

fn metric_counts(st: &State) -> MetricCounts {
    let msgs = || st.messages.values();
    MetricCounts {
        messages: counted(
            msgs().map(|m| vec![m.project.as_str(), m.kind.stored(), source(&m.sender)]),
        ),
        rejections: counted(
            st.rejections
                .iter()
                .map(|(_, project, reason)| vec![project.as_str(), reason.as_str()]),
        ),
        asks_closed: counted(
            st.ask_closed
                .keys()
                .filter_map(|id| st.messages.get(id))
                .map(|m| vec![m.project.as_str()]),
        ),
        deliveries: counted(st.deliveries.iter().map(|d| vec![d.state])),
        wakes: counted(st.wakes.values().map(|w| vec![w.state.as_str()])),
        approvals: counted(st.approvals.values().map(|a| vec![a.state.as_str()])),
    }
}

/// Durations by their label values, counted into `bounds`.
fn buckets(
    times: impl IntoIterator<Item = (Vec<String>, i64)>,
    bounds: &[f64],
) -> Vec<TimeBuckets> {
    let mut by: BTreeMap<Vec<String>, TimeBuckets> = BTreeMap::new();
    for (labels, d) in times {
        let b = by.entry(labels.clone()).or_insert_with(|| TimeBuckets {
            labels,
            buckets: vec![0; bounds.len()],
            ..TimeBuckets::default()
        });
        b.count += 1;
        b.sum += d;
        for (n, bound) in b.buckets.iter_mut().zip(bounds) {
            if d as f64 <= *bound {
                *n += 1;
            }
        }
    }
    by.into_values().collect()
}

/// Seconds from each message to its delivery, of the deliveries made after `since`.
fn delivery_times(st: &State, since: i64) -> impl Iterator<Item = i64> + '_ {
    st.deliveries.iter().filter_map(move |d| {
        let at = d
            .delivered_at
            .filter(|at| d.state == "delivered" && *at > since)?;
        Some(at - st.messages.get(&d.message_id)?.created_at)
    })
}

/// Each answer written after `since` with its ask.
fn answers(st: &State, since: i64) -> impl Iterator<Item = (&super::FakeMessage, i64)> + '_ {
    st.messages.values().filter_map(move |a| {
        let ask = st.messages.get(&a.answers?)?;
        (a.created_at > since).then_some((ask, a.created_at - ask.created_at))
    })
}

fn metric_times(st: &State, delivery_bounds: &[f64], answer_bounds: &[f64]) -> MetricTimes {
    MetricTimes {
        deliveries: buckets(
            delivery_times(st, i64::MIN).map(|d| (vec![], d)),
            delivery_bounds,
        ),
        answers: buckets(
            answers(st, i64::MIN).map(|(ask, d)| (vec![ask.project.clone()], d)),
            answer_bounds,
        ),
    }
}

fn period_facts(st: &State, since: i64, now: i64) -> PeriodFacts {
    let recent = || st.messages.values().filter(|m| m.created_at > since);
    let answered = |id: i64| st.messages.values().any(|a| a.answers == Some(id));
    let asks: Vec<_> = recent()
        .filter(|m| m.kind.stored() == Kind::Ask.stored())
        .collect();
    PeriodFacts {
        messages: count(recent().map(|m| (m.project.clone(), m.kind.stored())))
            .into_iter()
            .map(|((project, kind), count)| MessageCount {
                project,
                kind: kind.to_string(),
                count,
            })
            .collect(),
        delivery_times: delivery_times(st, since).map(|d| d.max(0)).collect(),
        answer_times: answers(st, since).map(|(_, d)| d.max(0)).collect(),
        asks: asks.len() as i64,
        answered: asks.iter().filter(|m| answered(m.id)).count() as i64,
        expired: asks
            .iter()
            .filter(|m| m.reply_by.is_some_and(|r| r < now) && !answered(m.id))
            .count() as i64,
        rejections: count(
            st.rejections
                .iter()
                .filter(|(at, ..)| *at > since)
                .map(|(_, _, reason)| reason.clone()),
        )
        .into_iter()
        .collect(),
        topics: count(recent().map(|m| (m.project.clone(), m.topic.clone())))
            .into_iter()
            .map(|((project, topic), count)| TopicCount {
                project,
                topic,
                count,
            })
            .collect(),
    }
}

fn traffic_since(st: &State, since: i64) -> TrafficFacts {
    let mut webhooks: BTreeMap<(String, String), WebhookHealth> = BTreeMap::new();
    for (at, forge, repo, _, outcome) in st.forge.webhook_log.iter().filter(|e| e.0 > since) {
        let w = webhooks
            .entry((repo.clone(), forge.clone()))
            .or_insert_with(|| WebhookHealth {
                repo: repo.clone(),
                forge: forge.clone(),
                last_at: *at,
                ok: 0,
                failed: 0,
            });
        w.last_at = w.last_at.max(*at);
        if matches!(outcome.as_str(), "accepted" | "ignored") {
            w.ok += 1;
        } else {
            w.failed += 1;
        }
    }
    let tool = |handle: &str| {
        st.sessions
            .get(handle)
            .map_or_else(|| "?".to_string(), |s| s.session.tool.clone())
    };
    TrafficFacts {
        webhooks: webhooks.into_values().collect(),
        wakes: count(
            st.wake_log
                .iter()
                .filter(|(at, ..)| *at > since)
                .map(|(_, machine, outcome)| (machine.clone(), outcome.clone())),
        )
        .into_iter()
        .map(|((machine, outcome), count)| WakeCount {
            machine,
            outcome,
            count,
        })
        .collect(),
        pairs: count(
            st.messages
                .values()
                .filter(|m| m.created_at > since)
                .filter_map(|m| {
                    let to = m.to_handle.as_deref()?;
                    let from = match m.sender.as_str() {
                        OWNER | FORGE => m.sender.clone(),
                        s => tool(s),
                    };
                    Some((from, tool(to)))
                }),
        )
        .into_iter()
        .map(|((from, to), count)| Pair { from, to, count })
        .collect(),
    }
}

macro_rules! stats_over_state {
    ($ty:ty) => {
        impl StatsStore for $ty {
            fn metric_counts(&self) -> Result<MetricCounts> {
                Ok(self.with(|st| metric_counts(st)))
            }

            fn metric_times(
                &self,
                delivery_bounds: &[f64],
                answer_bounds: &[f64],
            ) -> Result<MetricTimes> {
                Ok(self.with(|st| metric_times(st, delivery_bounds, answer_bounds)))
            }

            fn database_facts(&self) -> Result<DatabaseFacts> {
                Ok(DatabaseFacts {
                    size_bytes: NOMINAL_SIZE_BYTES,
                    schema_version: crate::storage::schema::MIGRATIONS.len() as i64,
                })
            }

            fn period_facts(&self, since: i64, now: i64) -> Result<PeriodFacts> {
                Ok(self.with(|st| period_facts(st, since, now)))
            }

            fn traffic_since(&self, since: i64) -> Result<TrafficFacts> {
                Ok(self.with(|st| traffic_since(st, since)))
            }
        }
    };
}

stats_over_state!(Fake);
stats_over_state!(FakeTx);
