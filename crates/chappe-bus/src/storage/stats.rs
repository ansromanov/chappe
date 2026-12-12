//! The stats area: what `/metrics` and `/stats` read from the database. The shaping of the
//! numbers (order, percentiles, the text of the series) stays in `metrics/db.rs` and
//! `stats.rs`; this is only what they read. Every list comes in no particular order.

use crate::stats::{MessageCount, Pair, TopicCount, WakeCount, WebhookHealth};
use crate::store::Result;

/// Rows counted by their label values.
pub type Counted = Vec<(Vec<String>, i64)>;

/// The counters and gauges of `/metrics` that count rows, by their labels.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MetricCounts {
    /// Messages by project, kind and source: `owner`, `forge` or `agent`.
    pub messages: Counted,
    /// Refused messages by project and reason.
    pub rejections: Counted,
    /// Closed asks by the project of the ask.
    pub asks_closed: Counted,
    /// Deliveries by state.
    pub deliveries: Counted,
    /// Wakes by state.
    pub wakes: Counted,
    /// Approval requests by state.
    pub approvals: Counted,
}

/// Whole seconds counted into buckets: for one set of label values, how many, their sum,
/// and per bound asked for, how many were at most it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TimeBuckets {
    pub labels: Vec<String>,
    pub count: i64,
    pub sum: i64,
    pub buckets: Vec<i64>,
}

/// The histograms of `/metrics`. A set of label values with no rows is left out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MetricTimes {
    /// From a message being stored to its delivery; no labels.
    pub deliveries: Vec<TimeBuckets>,
    /// From an ask to its answer, by the project of the ask.
    pub answers: Vec<TimeBuckets>,
}

/// What the database says of itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DatabaseFacts {
    pub size_bytes: i64,
    pub schema_version: i64,
}

/// What happened after `since`, as `/stats` counts it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PeriodFacts {
    /// Messages by project and kind.
    pub messages: Vec<MessageCount>,
    /// Seconds from a message to each of its deliveries made after `since`, at least 0.
    pub delivery_times: Vec<i64>,
    /// Seconds from an ask to each of its answers written after `since`, at least 0.
    pub answer_times: Vec<i64>,
    /// Asks sent after `since`.
    pub asks: i64,
    /// Of them, the answered ones.
    pub answered: i64,
    /// Of them, the unanswered ones whose time passed before `now`.
    pub expired: i64,
    /// Refusals by reason.
    pub rejections: Vec<(String, i64)>,
    /// Messages by project and topic.
    pub topics: Vec<TopicCount>,
}

/// The logs and the talk between tools after `since`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrafficFacts {
    /// Webhook deliveries by repository and forge.
    pub webhooks: Vec<WebhookHealth>,
    /// Wake outcomes by machine and outcome.
    pub wakes: Vec<WakeCount>,
    /// Direct messages by the tool of the sender (or `owner`, `forge`) and of the recipient.
    pub pairs: Vec<Pair>,
}

/// The reads of metrics and `/stats`. A method called outside
/// [`crate::store::Store::atomic`] is its own transaction.
pub trait StatsStore {
    /// The row counts of `/metrics`, by their labels.
    fn metric_counts(&self) -> Result<MetricCounts>;
    /// The delivery and answer times of `/metrics`, counted into the given buckets.
    fn metric_times(&self, delivery_bounds: &[f64], answer_bounds: &[f64]) -> Result<MetricTimes>;
    /// The size of the database and the version of its schema.
    fn database_facts(&self) -> Result<DatabaseFacts>;
    /// What happened after `since`; an ask has expired when its time is before `now`.
    fn period_facts(&self, since: i64, now: i64) -> Result<PeriodFacts>;
    /// The webhook and wake logs and who talked to whom, after `since`.
    fn traffic_since(&self, since: i64) -> Result<TrafficFacts>;
}

/// The methods of [`StatsStore`]; the contract suite checks each has a test.
#[cfg(test)]
pub(crate) const METHODS: &[&str] = &[
    "metric_counts",
    "metric_times",
    "database_facts",
    "period_facts",
    "traffic_since",
];
