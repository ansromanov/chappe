//! [`HostStore`] over the fake's collections, for both the store and its transaction.

use std::collections::BTreeMap;

use super::{Fake, FakeTx};
use crate::storage::{HostPoll, HostStore, LastWake, StoredHostReport, ToolSignal};
use crate::store::Result;

macro_rules! host_over_state {
    ($ty:ty) => {
        impl HostStore for $ty {
            fn put_host_report(&self, machine: &str, body: &str, now: i64) -> Result<()> {
                self.with(|st| {
                    st.host_reports
                        .insert(machine.to_string(), (now, body.to_string()))
                });
                Ok(())
            }

            fn host_reports(&self) -> Result<Vec<StoredHostReport>> {
                Ok(self.with(|st| {
                    st.host_reports
                        .iter()
                        .map(|(machine, (at, body))| StoredHostReport {
                            machine: machine.clone(),
                            reported_at: *at,
                            body: body.clone(),
                        })
                        .collect()
                }))
            }

            fn host_polls(&self) -> Result<Vec<HostPoll>> {
                Ok(self.with(|st| {
                    st.hosts
                        .iter()
                        .map(|(machine, at)| HostPoll {
                            machine: machine.clone(),
                            last_poll: *at,
                        })
                        .collect()
                }))
            }

            fn last_wakes(&self) -> Result<Vec<LastWake>> {
                Ok(self.with(|st| {
                    let mut newest: BTreeMap<(String, String), (i64, i64, LastWake)> =
                        BTreeMap::new();
                    for (id, w) in &st.wakes {
                        let Some(s) = st.sessions.get(&w.handle) else {
                            continue;
                        };
                        let key = (s.session.machine.clone(), s.session.tool.clone());
                        let order = (w.created_at, *id);
                        if newest.get(&key).is_some_and(|(at, i, _)| (*at, *i) > order) {
                            continue;
                        }
                        let last = LastWake {
                            machine: key.0.clone(),
                            tool: key.1.clone(),
                            at: w.created_at,
                            state: w.state,
                            attempts: w.attempts,
                            note: w.note.clone(),
                        };
                        newest.insert(key, (order.0, order.1, last));
                    }
                    newest.into_values().map(|(_, _, w)| w).collect()
                }))
            }

            fn tool_signals(&self) -> Result<Vec<ToolSignal>> {
                Ok(self.with(|st| {
                    let mut last: BTreeMap<(String, String), i64> = BTreeMap::new();
                    for s in st.sessions.values() {
                        let key = (s.session.machine.clone(), s.session.tool.clone());
                        let seen = last.entry(key).or_insert(s.session.last_seen);
                        *seen = (*seen).max(s.session.last_seen);
                    }
                    last.into_iter()
                        .map(|((machine, tool), last_seen)| ToolSignal {
                            machine,
                            tool,
                            last_seen,
                        })
                        .collect()
                }))
            }
        }
    };
}

host_over_state!(Fake);
host_over_state!(FakeTx);
