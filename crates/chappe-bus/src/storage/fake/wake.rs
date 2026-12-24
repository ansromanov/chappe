//! [`WakeStore`] over the fake's collections, for both the store and its transaction.

use super::{Fake, FakeTx, FakeWake};
use crate::stats::KEEP_LOGS_SECS;
use crate::storage::{ProcessRecord, StoredWake, WaiterSeen, WakeState, WakeStore, WakeUpdate};
use crate::store::Result;

fn open(w: &FakeWake) -> bool {
    matches!(w.state, WakeState::Pending | WakeState::Claimed)
}

fn stored(id: i64, w: &FakeWake) -> StoredWake {
    StoredWake {
        id,
        handle: w.handle.clone(),
        state: w.state,
        attempts: w.attempts,
    }
}

macro_rules! wake_over_state {
    ($ty:ty) => {
        impl WakeStore for $ty {
            fn host_seen(&self, machine: &str, now: i64) -> Result<()> {
                self.with(|st| st.hosts.insert(machine.to_string(), now));
                Ok(())
            }

            fn host_last_poll(&self, machine: &str) -> Result<Option<i64>> {
                Ok(self.with(|st| st.hosts.get(machine).copied()))
            }

            fn waiter(&self, handle: &str) -> Result<Option<WaiterSeen>> {
                Ok(self.with(|st| {
                    st.sessions
                        .get(handle)
                        .filter(|f| f.session.left_at.is_none())
                        .map(|f| WaiterSeen {
                            waiter_seen: f.waiter_seen,
                            idle_since: f.idle_since,
                            last_seen: f.session.last_seen,
                        })
                }))
            }

            fn waiter_started(&self, handle: &str, now: i64) -> Result<()> {
                self.with(|st| {
                    if let Some(f) = st.sessions.get_mut(handle) {
                        f.session.last_seen = now;
                        f.idle_since = Some(now);
                        f.waiter_seen = Some(now);
                        f.session.process_gone_at = None;
                        f.session.ephemeral = false;
                    }
                });
                Ok(())
            }

            fn waiter_polled(&self, handle: &str, now: i64) -> Result<()> {
                self.with(|st| {
                    if let Some(f) = st.sessions.get_mut(handle) {
                        f.waiter_seen = Some(now);
                    }
                });
                Ok(())
            }

            fn end_idle(&self, handle: &str) -> Result<()> {
                self.with(|st| {
                    if let Some(f) = st.sessions.get_mut(handle) {
                        f.idle_since = None;
                    }
                });
                Ok(())
            }

            fn process_records(
                &self,
                machine: &str,
                tool: &str,
                seen_after: i64,
            ) -> Result<Vec<ProcessRecord>> {
                Ok(self.with(|st| {
                    st.sessions
                        .values()
                        .map(|f| &f.session)
                        .filter(|s| {
                            s.machine == machine
                                && s.tool == tool
                                && s.left_at.is_none()
                                && (s.last_seen > seen_after
                                    || s.alive_at.is_some_and(|t| t > seen_after))
                                && !s.steward
                        })
                        .filter_map(|s| {
                            Some(ProcessRecord {
                                handle: s.handle.clone(),
                                session_id: s.session_id.clone()?,
                                process_gone_at: s.process_gone_at,
                            })
                        })
                        .collect()
                }))
            }

            fn set_alive(&self, handle: &str, now: i64) -> Result<()> {
                self.with(|st| {
                    if let Some(f) = st.sessions.get_mut(handle) {
                        f.session.alive_at = Some(now);
                    }
                });
                Ok(())
            }

            fn set_process_gone(&self, handle: &str, at: Option<i64>) -> Result<()> {
                self.with(|st| {
                    if let Some(f) = st.sessions.get_mut(handle) {
                        f.session.process_gone_at = at;
                    }
                });
                Ok(())
            }

            fn wake_blocked(&self, handle: &str) -> Result<Option<String>> {
                Ok(self.with(|st| st.sessions.get(handle).and_then(|f| f.wake_blocked.clone())))
            }

            fn set_wake_blocked(&self, handle: &str, reason: Option<&str>) -> Result<()> {
                self.with(|st| {
                    if let Some(f) = st.sessions.get_mut(handle) {
                        f.wake_blocked = reason.map(str::to_string);
                    }
                });
                Ok(())
            }

            fn last_wake_at(&self, handle: &str) -> Result<Option<i64>> {
                Ok(self.with(|st| {
                    st.wakes
                        .values()
                        .filter(|w| w.handle == handle)
                        .map(|w| w.created_at)
                        .max()
                }))
            }

            fn purge_wakes(&self, before: i64) -> Result<usize> {
                Ok(self.with(|st| {
                    let had = st.wakes.len();
                    st.wakes.retain(|_, w| {
                        w.created_at >= before
                            || !matches!(w.state, WakeState::Done | WakeState::Expired)
                    });
                    had - st.wakes.len()
                }))
            }

            fn open_wake(&self, handle: &str) -> Result<Option<StoredWake>> {
                Ok(self.with(|st| {
                    st.wakes
                        .iter()
                        .find(|(_, w)| w.handle == handle && open(w))
                        .map(|(id, w)| stored(*id, w))
                }))
            }

            fn wakes_since(&self, handle: &str, since: i64) -> Result<i64> {
                Ok(self.with(|st| {
                    st.wakes
                        .values()
                        .filter(|w| {
                            w.handle == handle
                                && w.created_at > since
                                && w.state != WakeState::Expired
                        })
                        .count() as i64
                }))
            }

            fn add_wake(
                &self,
                handle: &str,
                state: WakeState,
                note: Option<&str>,
                now: i64,
            ) -> Result<()> {
                self.with(|st| {
                    let id = st.wakes.keys().next_back().map_or(1, |id| id + 1);
                    st.wakes.insert(
                        id,
                        FakeWake {
                            handle: handle.to_string(),
                            created_at: now,
                            not_before: now,
                            state,
                            attempts: 0,
                            note: note.map(str::to_string),
                        },
                    );
                });
                Ok(())
            }

            fn stale_wakes(&self, created_by: i64) -> Result<Vec<StoredWake>> {
                Ok(self.with(|st| {
                    st.wakes
                        .iter()
                        .filter(|(_, w)| open(w) && w.created_at <= created_by)
                        .map(|(id, w)| stored(*id, w))
                        .collect()
                }))
            }

            fn due_wakes(&self, machine: &str, now: i64, limit: usize) -> Result<Vec<StoredWake>> {
                Ok(self.with(|st| {
                    st.wakes
                        .iter()
                        .filter(|(_, w)| {
                            open(w)
                                && w.not_before <= now
                                && st
                                    .sessions
                                    .get(&w.handle)
                                    .is_some_and(|f| f.session.machine == machine)
                        })
                        .take(limit)
                        .map(|(id, w)| stored(*id, w))
                        .collect()
                }))
            }

            fn wake(&self, id: i64) -> Result<Option<StoredWake>> {
                Ok(self.with(|st| st.wakes.get(&id).map(|w| stored(id, w))))
            }

            fn update_wake(&self, id: i64, u: WakeUpdate<'_>) -> Result<()> {
                self.with(|st| {
                    if let Some(w) = st.wakes.get_mut(&id) {
                        w.state = u.state;
                        if let Some(note) = u.note {
                            w.note = Some(note.to_string());
                        }
                        w.attempts = u.attempts.unwrap_or(w.attempts);
                        w.not_before = u.not_before.unwrap_or(w.not_before);
                    }
                });
                Ok(())
            }

            fn log_wake(&self, machine: &str, outcome: &str, now: i64) -> Result<()> {
                self.with(|st| {
                    st.wake_log.retain(|(at, _, _)| *at >= now - KEEP_LOGS_SECS);
                    st.wake_log
                        .push((now, machine.to_string(), outcome.to_string()));
                });
                Ok(())
            }
        }
    };
}

wake_over_state!(Fake);
wake_over_state!(FakeTx);

/// Reading the fake's wake records, for the contract suite.
#[cfg(test)]
impl Fake {
    pub(crate) fn wake_log(&self) -> Vec<(i64, String, String)> {
        self.with(|st| st.wake_log.clone())
    }

    /// `(created_at, not_before, note)` of the wake.
    pub(crate) fn wake_times(&self, id: i64) -> Option<(i64, i64, Option<String>)> {
        self.with(|st| {
            st.wakes
                .get(&id)
                .map(|w| (w.created_at, w.not_before, w.note.clone()))
        })
    }
}
