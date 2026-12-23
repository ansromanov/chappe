//! The numbers of the `/stats` page (docs/adr/0003-observability.md): read from the database, so
//! they survive a restart. Webhook deliveries and wake outcomes were not kept before; they are
//! now, in two small logs that are pruned after thirty days.
//!
//! Nothing here names a handle: who talks to whom is by tool.

use crate::messaging::percentile;
use crate::storage::{PeriodFacts, TrafficFacts};
use crate::store::{Result, Store};

const DAY: i64 = 86_400;
/// How long the two logs are kept.
pub(crate) const KEEP_LOGS_SECS: i64 = 30 * DAY;

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct MessageCount {
    pub project: String,
    pub kind: String,
    pub count: i64,
}

#[derive(Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Latency {
    pub count: i64,
    pub median: Option<i64>,
    pub p95: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct TopicCount {
    pub project: String,
    pub topic: String,
    pub count: i64,
}

/// What happened in one window: the last day, or the last seven.
#[derive(Debug, Default, serde::Serialize)]
pub struct Period {
    pub messages: Vec<MessageCount>,
    pub deliveries: Latency,
    pub answers: Latency,
    pub asks: i64,
    pub answered: i64,
    /// Asks whose time passed without an answer.
    pub expired: i64,
    /// Refusals by reason: the budgets.
    pub rejections: Vec<(String, i64)>,
    pub topics: Vec<TopicCount>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct WebhookHealth {
    pub repo: String,
    pub forge: String,
    pub last_at: i64,
    pub ok: i64,
    pub failed: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct WakeCount {
    pub machine: String,
    pub outcome: String,
    pub count: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pair {
    pub from: String,
    pub to: String,
    pub count: i64,
}

#[derive(Debug, Default)]
pub struct Stats {
    pub today: Period,
    pub week: Period,
    /// The last seven days.
    pub webhooks: Vec<WebhookHealth>,
    pub wakes: Vec<WakeCount>,
    pub pairs: Vec<Pair>,
}

fn latency(mut taken: Vec<i64>) -> Latency {
    taken.sort_unstable();
    Latency {
        count: taken.len() as i64,
        median: percentile(&taken, 50),
        p95: percentile(&taken, 95),
    }
}

/// The numbers of one window, ordered for the page: the most first, then by name; the ten
/// busiest topics.
fn period(f: PeriodFacts) -> Period {
    let mut messages = f.messages;
    messages.sort_by(|a, b| (b.count, &a.project, &a.kind).cmp(&(a.count, &b.project, &b.kind)));
    let mut rejections = f.rejections;
    rejections.sort_by(|a, b| (b.1, &a.0).cmp(&(a.1, &b.0)));
    let mut topics = f.topics;
    topics.sort_by(|a, b| (b.count, &a.project, &a.topic).cmp(&(a.count, &b.project, &b.topic)));
    topics.truncate(10);
    Period {
        messages,
        deliveries: latency(f.delivery_times),
        answers: latency(f.answer_times),
        asks: f.asks,
        answered: f.answered,
        expired: f.expired,
        rejections,
        topics,
    }
}

/// The whole page: the two windows, and the logs and pairs ordered for it.
fn shape(today: PeriodFacts, week: PeriodFacts, traffic: TrafficFacts) -> Stats {
    let TrafficFacts {
        mut webhooks,
        mut wakes,
        mut pairs,
    } = traffic;
    webhooks.sort_by(|a, b| (&a.repo, &a.forge).cmp(&(&b.repo, &b.forge)));
    wakes.sort_by(|a, b| (&a.machine, b.count, &a.outcome).cmp(&(&b.machine, a.count, &b.outcome)));
    pairs.sort_by(|a, b| (b.count, &a.from, &a.to).cmp(&(a.count, &b.from, &b.to)));
    Stats {
        today: period(today),
        week: period(week),
        webhooks,
        wakes,
        pairs,
    }
}

impl Store {
    /// The messages of the window from `since`, and the webhooks and wakes in it.
    pub(crate) fn activity_since(
        &self,
        since: i64,
        now: i64,
    ) -> Result<(Period, Vec<WebhookHealth>, Vec<WakeCount>)> {
        let (facts, traffic) =
            self.atomic(|tx| Ok((tx.period_facts(since, now)?, tx.traffic_since(since)?)))?;
        let shaped = shape(facts, PeriodFacts::default(), traffic);
        Ok((shaped.today, shaped.webhooks, shaped.wakes))
    }

    pub fn stats(&self, now: i64) -> Result<Stats> {
        let (today, week, traffic) = self.atomic(|tx| {
            Ok((
                tx.period_facts(now - DAY, now)?,
                tx.period_facts(now - 7 * DAY, now)?,
                tx.traffic_since(now - 7 * DAY)?,
            ))
        })?;
        Ok(shape(today, week, traffic))
    }

    /// Keeps a webhook delivery: what came and how it ended, never what it said. `repo` is `?`
    /// before the body is read.
    pub fn log_webhook(
        &self,
        forge: &str,
        repo: &str,
        event: &str,
        outcome: &str,
        now: i64,
    ) -> Result<()> {
        self.forge().log_webhook(forge, repo, event, outcome, now)
    }

    /// Keeps the outcome of a wake with the machine that reported it.
    pub fn log_wake(&self, machine: &str, outcome: &str, now: i64) -> Result<()> {
        self.wakes().log_wake(machine, outcome, now)
    }
}

#[cfg(test)]
mod tests;
