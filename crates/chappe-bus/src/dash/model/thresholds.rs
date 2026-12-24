//! The `dashboard.*` settings, the statistics window of the Metrics page and the periods it
//! offers.

use super::DAY;
use crate::policy::{self, Policy};

/// The `dashboard.*` settings in force.
#[derive(Clone, Debug)]
pub struct Thresholds {
    pub live_messages: usize,
    pub pulse_hours: i64,
    pub line_chars: usize,
    pub refresh: i64,
    pub quiet_after: i64,
    pub stuck_after: i64,
    pub host_silent: i64,
    pub lease_long: i64,
    pub limit_stale: i64,
    pub attention_window: i64,
    pub stats_window: i64,
    pub delivery_target: i64,
    pub delivery_goal: i64,
    pub answer_goal: i64,
    pub wake_goal: i64,
    pub far_from_goal: i64,
    pub active_within: i64,
    pub live_max_age: i64,
    pub table_rows: usize,
    /// The shorter and the longer period the Metrics section offers next to `stats_window`.
    pub period_default: i64,
    pub period_short: i64,
    pub period_long: i64,
    pub retention: i64,
    /// How long a subagent counts after it was last heard of.
    pub subagent_live: i64,
    /// An account at this share of its weekly limit gets advice to move work away.
    pub account_full: i64,
    /// Work is moved only to an account under this share of its weekly limit.
    pub account_room: i64,
    /// How long the queue keeps a message (`messaging.queue_ttl`).
    pub queue_ttl: i64,
}

impl Thresholds {
    pub fn of(p: &Policy) -> Thresholds {
        let get = |name| p.global(name);
        Thresholds {
            live_messages: get(policy::DASH_LIVE_MESSAGES) as usize,
            pulse_hours: get(policy::DASH_PULSE_HOURS),
            line_chars: get(policy::DASH_LINE_CHARS) as usize,
            refresh: get(policy::DASH_REFRESH),
            quiet_after: get(policy::DASH_QUIET_AFTER),
            stuck_after: get(policy::DASH_STUCK_AFTER),
            host_silent: get(policy::DASH_HOST_SILENT),
            lease_long: get(policy::DASH_LEASE_LONG),
            limit_stale: get(policy::DASH_LIMIT_STALE),
            attention_window: get(policy::DASH_ATTENTION_WINDOW),
            stats_window: get(policy::DASH_STATS_WINDOW),
            delivery_target: get(policy::DASH_DELIVERY_TARGET),
            delivery_goal: get(policy::DASH_DELIVERY_GOAL),
            answer_goal: get(policy::DASH_ANSWER_GOAL),
            wake_goal: get(policy::DASH_WAKE_GOAL),
            far_from_goal: get(policy::DASH_FAR_FROM_GOAL),
            active_within: get(policy::DASH_ACTIVE_WITHIN),
            live_max_age: get(policy::DASH_LIVE_MAX_AGE),
            table_rows: get(policy::DASH_TABLE_ROWS) as usize,
            subagent_live: get(policy::DASH_SUBAGENT_LIVE),
            account_full: get(policy::REVIEW_WEEK_FULL),
            account_room: get(policy::REVIEW_WEEK_HALF),
            queue_ttl: get(policy::QUEUE_TTL),
            period_default: get(policy::DASH_STATS_WINDOW),
            period_short: get(policy::DASH_PERIOD_SHORT),
            period_long: get(policy::DASH_PERIOD_LONG),
            retention: get(policy::RETENTION),
        }
    }
}

impl Thresholds {
    /// The periods the Metrics section offers, shortest first, with their names in the address.
    pub fn periods(&self) -> Vec<(String, i64)> {
        let mut all = [self.period_short, self.period_default, self.period_long];
        all.sort_unstable();
        let mut out: Vec<(String, i64)> = all.map(|s| (period_key(s), s)).into();
        out.dedup();
        out
    }

    /// The first second of the statistics window. A window of a day or less is the last
    /// hours (usage is kept by the hour), a longer one whole UTC days, today included.
    pub fn window_start(&self, now: i64) -> i64 {
        if self.stats_window <= DAY {
            let start = now - self.stats_window;
            return start - start.rem_euclid(3600);
        }
        let days = (self.stats_window + DAY - 1) / DAY;
        (now.div_euclid(DAY) - (days - 1)) * DAY
    }
}

/// `24h`, `7d`; minutes (`90m`) where it is not a whole number of hours.
fn period_key(secs: i64) -> String {
    match secs {
        s if s % 3600 != 0 => format!("{}m", s / 60),
        s if s <= DAY || s % DAY != 0 => format!("{}h", s / 3600),
        s => format!("{}d", s / DAY),
    }
}
