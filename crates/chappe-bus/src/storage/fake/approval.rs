//! [`ApprovalStore`] over the fake's collections, for both the store and its transaction.

use super::{Fake, FakeTx};
use crate::messaging::{Approval, ApprovalState};
use crate::storage::{ApprovalCounts, ApprovalStore, NewApproval};
use crate::store::Result;

macro_rules! approval_over_state {
    ($ty:ty) => {
        impl ApprovalStore for $ty {
            fn due_approvals(&self, now: i64) -> Result<Vec<Approval>> {
                Ok(self.with(|st| {
                    st.approvals
                        .values()
                        .filter(|a| a.state == ApprovalState::Pending && a.expires_at <= now)
                        .cloned()
                        .collect()
                }))
            }

            fn set_approval_state(&self, id: i64, state: ApprovalState, _now: i64) -> Result<()> {
                self.with(|st| {
                    if let Some(a) = st.approvals.get_mut(&id) {
                        a.state = state;
                    }
                });
                Ok(())
            }

            fn approval_counts(&self, handle: &str, since: i64) -> Result<ApprovalCounts> {
                Ok(self.with(|st| {
                    let mine = || st.approvals.values().filter(|a| a.handle == handle);
                    ApprovalCounts {
                        pending: mine().filter(|a| a.state == ApprovalState::Pending).count()
                            as i64,
                        lately: mine().filter(|a| a.created_at > since).count() as i64,
                    }
                }))
            }

            fn add_approval(&self, n: &NewApproval<'_>) -> Result<()> {
                self.with(|st| {
                    st.approvals.insert(
                        n.id,
                        Approval {
                            id: n.id,
                            handle: n.handle.to_string(),
                            project: n.project.to_string(),
                            action: n.action.to_string(),
                            target: n.target.to_string(),
                            head: n.head.map(str::to_string),
                            state: ApprovalState::Pending,
                            created_at: n.created_at,
                            expires_at: n.expires_at,
                        },
                    )
                });
                Ok(())
            }

            fn approval(&self, id: i64) -> Result<Option<Approval>> {
                Ok(self.with(|st| st.approvals.get(&id).cloned()))
            }

            fn pending_approvals(&self) -> Result<Vec<Approval>> {
                Ok(self.with(|st| {
                    st.approvals
                        .values()
                        .filter(|a| a.state == ApprovalState::Pending)
                        .cloned()
                        .collect()
                }))
            }
        }
    };
}

approval_over_state!(Fake);
approval_over_state!(FakeTx);
