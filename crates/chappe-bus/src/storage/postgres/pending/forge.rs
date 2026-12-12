//! The forge area on PostgreSQL: not implemented yet (#126). Every method fails loudly.

use crate::forge::{Claim, Lease};
use crate::storage::forge::*;
use crate::storage::postgres::{Postgres, PostgresTx, not_yet};
use crate::store::Result;
use std::collections::HashMap;

macro_rules! pending {
    ($backend:ty) => {
        impl ForgeStore for $backend {
            fn forget_forge_before(&self, _horizon: &ForgeHorizon) -> Result<()> {
                not_yet("forge", "forget_forge_before")
            }

            fn note_delivery(&self, _id: &str, _at: i64) -> Result<bool> {
                not_yet("forge", "note_delivery")
            }

            fn forget_comment(&self, _repo: &str, _comment_id: i64) -> Result<()> {
                not_yet("forge", "forget_comment")
            }

            fn record_claim(&self, _claim: &NewClaim<'_>) -> Result<()> {
                not_yet("forge", "record_claim")
            }

            fn release_claims(&self, _repo: &str, _issue: i64, _agent: Option<&str>) -> Result<()> {
                not_yet("forge", "release_claims")
            }

            fn count_activity(
                &self,
                _kind: ForgeActivity,
                _repo: &str,
                _reference: &str,
                _project: &str,
                _at: i64,
            ) -> Result<()> {
                not_yet("forge", "count_activity")
            }

            fn lease_facts(
                &self,
                _repo: &str,
                _issue: i64,
                _agent: &str,
                _comment_id: i64,
            ) -> Result<LeaseFacts> {
                not_yet("forge", "lease_facts")
            }

            fn record_lease(&self, _lease: &NewLease<'_>) -> Result<()> {
                not_yet("forge", "record_lease")
            }

            fn mark_branch_merged(&self, _repo: &str, _branch: &str) -> Result<usize> {
                not_yet("forge", "mark_branch_merged")
            }

            fn red_workflows(&self, _repo: &str) -> Result<Vec<String>> {
                not_yet("forge", "red_workflows")
            }

            fn set_main_state(
                &self,
                _repo: &str,
                _workflow: &str,
                _red: bool,
                _since: i64,
            ) -> Result<()> {
                not_yet("forge", "set_main_state")
            }

            fn leases_in_force(&self, _now: i64) -> Result<Vec<Lease>> {
                not_yet("forge", "leases_in_force")
            }

            fn open_claims(&self) -> Result<Vec<Claim>> {
                not_yet("forge", "open_claims")
            }

            fn due_digests(&self, _today: i64, _from_day: i64) -> Result<Vec<DueDigest>> {
                not_yet("forge", "due_digests")
            }

            fn record_digest(&self, _project: &str, _day: i64) -> Result<()> {
                not_yet("forge", "record_digest")
            }

            fn activity_counts(&self, _since: i64) -> Result<HashMap<String, (i64, i64)>> {
                not_yet("forge", "activity_counts")
            }

            fn log_webhook(
                &self,
                _forge: &str,
                _repo: &str,
                _event: &str,
                _outcome: &str,
                _now: i64,
            ) -> Result<()> {
                not_yet("forge", "log_webhook")
            }
        }
    };
}

pending!(Postgres);
pending!(PostgresTx<'_>);
