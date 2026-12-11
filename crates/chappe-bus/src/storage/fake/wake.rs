//! [`WakeStore`] over the fake's collections, for both the store and its transaction,
//! with the few messaging records the wake area reads and writes.

use super::{Fake, FakeNote, FakeTx, FakeWake, State};
use crate::message::Kind;
use crate::messaging::{CLOSE_ASKS_WITHIN, HAND_LEASE, QUEUE_TTL, closed_ask_note};
use crate::stats::KEEP_LOGS_SECS;
use crate::storage::{
    ProcessRecord, QueuedMessage, StoredWake, WaiterSeen, WakeState, WakeStore, WakeUpdate,
};
use crate::store::Result;

/// A stored message, as far as the wake area reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FakeMessage {
    pub id: i64,
    pub kind: Kind,
    pub sender: String,
    pub sender_name: Option<String>,
    pub project: String,
    pub topic: String,
    pub text: String,
    pub created_at: i64,
    pub reply_by: Option<i64>,
    /// The ask this message answers.
    pub answers: Option<i64>,
    /// An ask sent with `--wait`.
    pub wait: bool,
    pub to_handle: Option<String>,
    pub target: Option<String>,
}

/// A delivery of a message to a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FakeDelivery {
    pub message_id: i64,
    pub handle: String,
    /// `queued`, `handed`, `delivered` or `expired`.
    pub state: &'static str,
    pub handed_at: Option<i64>,
    pub delivered_at: Option<i64>,
}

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

fn queued_message(st: &State, m: &FakeMessage) -> QueuedMessage {
    let kind = Kind::parse(m.kind.stored()).unwrap_or(m.kind);
    QueuedMessage {
        id: m.id,
        kind,
        sender: m.sender.clone(),
        sender_name: m.sender_name.clone(),
        agent: st.sessions.get(&m.sender).map(|f| f.session.agent()),
        project: m.project.clone(),
        topic: m.topic.clone(),
        text: m.text.clone(),
        created_at: m.created_at,
        reply_by: m.reply_by,
        answers_waiting_ask: kind == Kind::Answer
            && m.answers
                .and_then(|q| st.messages.get(&q))
                .is_some_and(|q| q.wait),
    }
}

/// The queued messages of the deliveries `which` picks, as `(handle, message)`.
fn queued_where(st: &State, which: impl Fn(&str) -> bool) -> Vec<(String, QueuedMessage)> {
    st.deliveries
        .iter()
        .filter(|d| d.state == "queued" && which(&d.handle))
        .filter_map(|d| {
            let m = st.messages.get(&d.message_id)?;
            Some((d.handle.clone(), queued_message(st, m)))
        })
        .collect()
}

fn add_note(st: &mut State, handle: &str, text: String) {
    let id = st.notes.last().map_or(1, |n| n.id + 1);
    st.notes.push(FakeNote {
        id,
        handle: handle.to_string(),
        text,
        delivered_at: None,
    });
}

/// Closes the asks of `handle` whose time ran out unanswered (see `messaging::close_unanswered`).
fn close_unanswered(st: &mut State, handle: &str, now: i64) {
    let due: Vec<(i64, String, i64, bool)> = st
        .messages
        .values()
        .filter(|m| {
            m.sender == handle
                && m.kind.stored() == "ask"
                && m.reply_by
                    .is_some_and(|b| b < now && b > now - CLOSE_ASKS_WITHIN)
                && !st.messages.values().any(|a| a.answers == Some(m.id))
                && !st.ask_closed.contains_key(&m.id)
        })
        .map(|m| {
            let to = m
                .to_handle
                .clone()
                .or(m.target.clone())
                .unwrap_or("?".into());
            let delivered = st
                .deliveries
                .iter()
                .find(|d| d.message_id == m.id)
                .is_some_and(|d| d.state == "delivered");
            (m.id, to, m.reply_by.unwrap_or_default(), delivered)
        })
        .collect();
    for (id, to, reply_by, delivered) in due {
        st.ask_closed.insert(id, now);
        add_note(st, handle, closed_ask_note(id, &to, reply_by, delivered));
    }
}

/// Moves the deliveries `ids` of `handle` in state `from` (any, for `None`) to `to`.
fn move_deliveries(
    st: &mut State,
    handle: &str,
    ids: &[i64],
    from: Option<&str>,
    to: &'static str,
    now: i64,
) -> usize {
    let mut moved = 0;
    for id in ids {
        for d in st.deliveries.iter_mut() {
            if d.message_id == *id && d.handle == handle && from.is_none_or(|f| d.state == f) {
                d.state = to;
                match to {
                    "handed" => d.handed_at = Some(now),
                    _ => d.delivered_at = Some(now),
                }
                moved += 1;
            }
        }
    }
    moved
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
                                && s.last_seen > seen_after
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

            fn set_process_gone(&self, handle: &str, at: Option<i64>) -> Result<()> {
                self.with(|st| {
                    if let Some(f) = st.sessions.get_mut(handle) {
                        f.session.process_gone_at = at;
                    }
                });
                Ok(())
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

            fn queued(&self, handle: &str) -> Result<Vec<QueuedMessage>> {
                Ok(self.with(|st| {
                    let mut out: Vec<QueuedMessage> = queued_where(st, |h| h == handle)
                        .into_iter()
                        .map(|(_, m)| m)
                        .collect();
                    out.sort_by_key(|m| m.id);
                    out
                }))
            }

            fn queued_on(&self, machine: &str) -> Result<Vec<(String, QueuedMessage)>> {
                Ok(self.with(|st| {
                    let mut out = queued_where(st, |h| {
                        st.sessions.get(h).is_some_and(|f| {
                            f.session.machine == machine && f.session.left_at.is_none()
                        })
                    });
                    out.sort_by(|a, b| (&a.0, a.1.id).cmp(&(&b.0, b.1.id)));
                    out
                }))
            }

            fn expire_queue(&self, handle: &str, now: i64) -> Result<()> {
                self.with(|st| {
                    for d in st.deliveries.iter_mut().filter(|d| d.handle == handle) {
                        if d.state == "handed" && d.handed_at.is_some_and(|h| h <= now - HAND_LEASE)
                        {
                            d.state = "queued";
                            d.handed_at = None;
                        }
                    }
                    let messages = &st.messages;
                    for d in st.deliveries.iter_mut().filter(|d| d.handle == handle) {
                        let old = messages.get(&d.message_id).is_some_and(|m| {
                            m.reply_by.is_some_and(|b| b < now) || m.created_at < now - QUEUE_TTL
                        });
                        if d.state == "queued" && old {
                            d.state = "expired";
                        }
                    }
                });
                Ok(())
            }

            fn take_notes(&self, handle: &str, now: i64) -> Result<Vec<String>> {
                Ok(self.with(|st| {
                    close_unanswered(st, handle, now);
                    st.notes
                        .iter_mut()
                        .filter(|n| n.handle == handle && n.delivered_at.is_none())
                        .map(|n| {
                            n.delivered_at = Some(now);
                            n.text.clone()
                        })
                        .collect()
                }))
            }

            fn leave_note(&self, handle: &str, text: &str, _now: i64) -> Result<()> {
                self.with(|st| add_note(st, handle, text.to_string()));
                Ok(())
            }

            fn mark_ask_told(&self, message_id: i64, now: i64) -> Result<()> {
                self.with(|st| {
                    st.ask_closed.entry(message_id).or_insert(now);
                });
                Ok(())
            }

            fn mark_delivered(&self, handle: &str, ids: &[i64], now: i64) -> Result<()> {
                self.with(|st| move_deliveries(st, handle, ids, Some("queued"), "delivered", now));
                Ok(())
            }

            fn hand_over(&self, handle: &str, ids: &[i64], now: i64) -> Result<()> {
                self.with(|st| move_deliveries(st, handle, ids, None, "handed", now));
                Ok(())
            }

            fn settle_handed(&self, handle: &str, ids: &[i64], now: i64) -> Result<usize> {
                Ok(self
                    .with(|st| move_deliveries(st, handle, ids, Some("handed"), "delivered", now)))
            }
        }
    };
}

wake_over_state!(Fake);
wake_over_state!(FakeTx);

/// Seeding and reading the fake's messaging records, for the contract suite.
#[cfg(test)]
impl Fake {
    pub(crate) fn add_message(&self, m: FakeMessage) {
        self.with(|st| st.messages.insert(m.id, m));
    }

    pub(crate) fn add_delivery(&self, message_id: i64, handle: &str) {
        self.with(|st| {
            st.deliveries.push(FakeDelivery {
                message_id,
                handle: handle.to_string(),
                state: "queued",
                handed_at: None,
                delivered_at: None,
            })
        });
    }

    pub(crate) fn delivery(&self, message_id: i64, handle: &str) -> Option<FakeDelivery> {
        self.with(|st| {
            st.deliveries
                .iter()
                .find(|d| d.message_id == message_id && d.handle == handle)
                .cloned()
        })
    }

    /// The notes of `handle`, oldest first, with whether each was taken.
    pub(crate) fn notes_of(&self, handle: &str) -> Vec<(String, bool)> {
        self.with(|st| {
            st.notes
                .iter()
                .filter(|n| n.handle == handle)
                .map(|n| (n.text.clone(), n.delivered_at.is_some()))
                .collect()
        })
    }

    pub(crate) fn ask_told(&self, message_id: i64) -> bool {
        self.with(|st| st.ask_closed.contains_key(&message_id))
    }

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
