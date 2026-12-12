//! The notification area on PostgreSQL: not implemented yet (#126). Every method fails loudly.

use crate::storage::notification::*;
use crate::storage::postgres::{Postgres, PostgresTx, not_yet};
use crate::store::Result;
use std::collections::HashSet;

macro_rules! pending {
    ($backend:ty) => {
        impl NotificationStore for $backend {
            fn open_owner_questions(&self, _since: i64) -> Result<Vec<OwnerQuestion>> {
                not_yet("notification", "open_owner_questions")
            }

            fn topic_marks(&self) -> Result<Vec<TopicMark>> {
                not_yet("notification", "topic_marks")
            }

            fn closed_asks(&self, _since: i64) -> Result<Vec<ClosedAsk>> {
                not_yet("notification", "closed_asks")
            }

            fn silent_hosts(
                &self,
                _quiet_before: i64,
                _live_since: i64,
            ) -> Result<Vec<SilentHost>> {
                not_yet("notification", "silent_hosts")
            }

            fn seen_keys(&self) -> Result<HashSet<String>> {
                not_yet("notification", "seen_keys")
            }

            fn mark_seen(&self, _keys: &[&str], _at: i64) -> Result<()> {
                not_yet("notification", "mark_seen")
            }

            fn forget_seen(&self, _before: i64) -> Result<()> {
                not_yet("notification", "forget_seen")
            }
        }
    };
}

pending!(Postgres);
pending!(PostgresTx<'_>);
