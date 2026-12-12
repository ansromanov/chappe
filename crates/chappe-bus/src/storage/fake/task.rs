//! [`TaskStore`] over the fake's collections, for both the store and its transaction.

use super::{Fake, FakeTx};
use crate::storage::{StoredTask, TaskStore};
use crate::store::Result;
use crate::tasks::facts::{ForgeState, TaskFact, TaskKind};

macro_rules! task_over_state {
    ($ty:ty) => {
        impl TaskStore for $ty {
            fn record_task(&self, fact: &TaskFact, at: i64) -> Result<()> {
                self.with(|st| {
                    let key = (
                        fact.forge.clone(),
                        fact.repo.clone(),
                        fact.number,
                        fact.kind,
                    );
                    let first_seen = st.tasks.get(&key).map_or(at, |t| t.first_seen);
                    st.tasks.insert(
                        key,
                        StoredTask {
                            fact: fact.clone(),
                            first_seen,
                            updated_at: at,
                        },
                    );
                });
                Ok(())
            }

            fn forget_task(
                &self,
                forge: &str,
                repo: &str,
                number: i64,
                kind: TaskKind,
            ) -> Result<()> {
                self.with(|st| {
                    st.tasks
                        .remove(&(forge.to_string(), repo.to_string(), number, kind))
                });
                Ok(())
            }

            fn forget_closed_tasks(&self, before: i64) -> Result<()> {
                self.with(|st| {
                    st.tasks
                        .retain(|_, t| t.fact.state == ForgeState::Open || t.updated_at >= before)
                });
                Ok(())
            }

            fn tasks(&self) -> Result<Vec<StoredTask>> {
                // The key orders by forge, repository, number and kind, as the tables do.
                Ok(self.with(|st| st.tasks.values().cloned().collect()))
            }
        }
    };
}

task_over_state!(Fake);
task_over_state!(FakeTx);
