//! The stats area on PostgreSQL: not implemented yet (#126). Every method fails loudly.

use crate::storage::postgres::{Postgres, PostgresTx, not_yet};
use crate::storage::stats::*;
use crate::store::Result;

macro_rules! pending {
    ($backend:ty) => {
        impl StatsStore for $backend {
            fn metric_counts(&self) -> Result<MetricCounts> {
                not_yet("stats", "metric_counts")
            }

            fn metric_times(
                &self,
                _delivery_bounds: &[f64],
                _answer_bounds: &[f64],
            ) -> Result<MetricTimes> {
                not_yet("stats", "metric_times")
            }

            fn database_facts(&self) -> Result<DatabaseFacts> {
                not_yet("stats", "database_facts")
            }

            fn period_facts(&self, _since: i64, _now: i64) -> Result<PeriodFacts> {
                not_yet("stats", "period_facts")
            }

            fn traffic_since(&self, _since: i64) -> Result<TrafficFacts> {
                not_yet("stats", "traffic_since")
            }
        }
    };
}

pending!(Postgres);
pending!(PostgresTx<'_>);
