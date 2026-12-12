//! The activity area on PostgreSQL: not implemented yet (#126). Every method fails loudly.

use crate::activity::Activity;
use crate::storage::activity::*;
use crate::storage::postgres::{Postgres, PostgresTx, not_yet};
use crate::store::Result;

macro_rules! pending {
    ($backend:ty) => {
        impl ActivityStore for $backend {
            fn set_activity(&self, _handle: &str, _record: &Activity) -> Result<()> {
                not_yet("activity", "set_activity")
            }

            fn reported_edits(
                &self,
                _project: &str,
                _live_since: i64,
                _active_since: i64,
            ) -> Result<Vec<ReportedEdits>> {
                not_yet("activity", "reported_edits")
            }

            fn collision_told(&self, _key: &CollisionKey<'_>) -> Result<Option<i64>> {
                not_yet("activity", "collision_told")
            }

            fn record_collision(&self, _key: &CollisionKey<'_>, _at: i64) -> Result<()> {
                not_yet("activity", "record_collision")
            }

            fn forget_collisions(&self, _before: i64) -> Result<()> {
                not_yet("activity", "forget_collisions")
            }
        }
    };
}

pending!(Postgres);
pending!(PostgresTx<'_>);
