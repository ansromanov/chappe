//! The approval area on PostgreSQL: not implemented yet (#126). Every method fails loudly.

use crate::messaging::{Approval, ApprovalState};
use crate::storage::approval::*;
use crate::storage::postgres::{Postgres, PostgresTx, not_yet};
use crate::store::Result;

macro_rules! pending {
    ($backend:ty) => {
        impl ApprovalStore for $backend {
            fn due_approvals(&self, _now: i64) -> Result<Vec<Approval>> {
                not_yet("approval", "due_approvals")
            }

            fn set_approval_state(&self, _id: i64, _state: ApprovalState, _now: i64) -> Result<()> {
                not_yet("approval", "set_approval_state")
            }

            fn approval_counts(&self, _handle: &str, _since: i64) -> Result<ApprovalCounts> {
                not_yet("approval", "approval_counts")
            }

            fn add_approval(&self, _new: &NewApproval<'_>) -> Result<()> {
                not_yet("approval", "add_approval")
            }

            fn approval(&self, _id: i64) -> Result<Option<Approval>> {
                not_yet("approval", "approval")
            }

            fn pending_approvals(&self) -> Result<Vec<Approval>> {
                not_yet("approval", "pending_approvals")
            }
        }
    };
}

pending!(Postgres);
pending!(PostgresTx<'_>);
