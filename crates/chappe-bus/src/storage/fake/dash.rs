//! [`DashStore`] over the fake's collections, for both the store and its transaction.

use super::{Fake, FakeTx, State};
use crate::stats::WakeCount;
use crate::storage::dash::{DashMessage, DashPull, DashStore};
use crate::store::Result;

fn dash_messages(st: &State, since: i64) -> Vec<DashMessage> {
    st.messages
        .values()
        .filter(|m| m.created_at > since)
        .map(|m| {
            let of = || st.deliveries.iter().filter(|d| d.message_id == m.id);
            let count = |state: &str| of().filter(|d| d.state == state).count() as i64;
            DashMessage {
                id: m.id,
                project: m.project.clone(),
                topic: m.topic.clone(),
                kind: m.kind.stored().to_string(),
                sender: m.sender.clone(),
                sender_name: m.sender_name.clone(),
                to_handle: m.to_handle.clone(),
                target: m.target.clone(),
                text: m.text.clone(),
                created_at: m.created_at,
                reply_by: m.reply_by,
                answers: m.answers,
                deliveries: of().count() as i64,
                delivered: count("delivered"),
                expired: count("expired"),
                handed_at: of().filter_map(|d| d.handed_at).min(),
                delivered_at: of()
                    .filter(|d| d.state == "delivered")
                    .filter_map(|d| d.delivered_at)
                    .min(),
                answered_at: st
                    .messages
                    .values()
                    .filter(|a| a.answers == Some(m.id))
                    .map(|a| a.created_at)
                    .min(),
            }
        })
        .collect()
}

fn dash_wakes(st: &State, since: i64) -> Vec<WakeCount> {
    let listeners = st.wake_log.iter().filter(|w| w.2 == "listener");
    let Some(first) = listeners.map(|w| w.0).min() else {
        return Vec::new();
    };
    let mut counts = std::collections::BTreeMap::new();
    for (at, machine, outcome) in &st.wake_log {
        if *at >= since && *at >= first {
            *counts
                .entry((machine.clone(), outcome.clone()))
                .or_insert(0) += 1;
        }
    }
    counts
        .into_iter()
        .map(|((machine, outcome), count)| WakeCount {
            machine,
            outcome,
            count,
        })
        .collect()
}

macro_rules! dash_over_state {
    ($ty:ty) => {
        impl DashStore for $ty {
            fn dash_messages(&self, since: i64) -> Result<Vec<DashMessage>> {
                Ok(self.with(|st| dash_messages(st, since)))
            }

            fn dash_queued(&self) -> Result<Vec<(String, i64)>> {
                Ok(self.with(|st| {
                    let mut out = std::collections::BTreeMap::new();
                    for d in &st.deliveries {
                        if d.state == "queued" || d.state == "handed" {
                            *out.entry(d.handle.clone()).or_insert(0) += 1;
                        }
                    }
                    out.into_iter().collect()
                }))
            }

            fn dash_pulls(&self, since: i64) -> Result<Vec<DashPull>> {
                Ok(self.with(|st| {
                    st.coord
                        .pulls
                        .values()
                        .filter(|p| p.at > since)
                        .map(|p| DashPull {
                            repo: p.repo.clone(),
                            number: p.number,
                            branch: p.branch.clone(),
                            state: p.state.clone(),
                            at: p.at,
                        })
                        .collect()
                }))
            }

            fn dash_forge_events(&self, since: i64) -> Result<Vec<(String, i64)>> {
                Ok(self.with(|st| {
                    let mut out: Vec<(i64, String)> = st
                        .forge
                        .webhook_log
                        .iter()
                        .filter(|(at, _, _, event, outcome)| {
                            *at > since
                                && outcome == "accepted"
                                && ["pull", "pushed", "run", "merged"].contains(&event.as_str())
                        })
                        .map(|(at, _, repo, ..)| (*at, repo.clone()))
                        .collect();
                    out.sort();
                    out.into_iter().map(|(at, repo)| (repo, at)).collect()
                }))
            }

            fn dash_names(&self) -> Result<Vec<(String, Option<String>, String)>> {
                Ok(self.with(|st| {
                    st.sessions
                        .values()
                        .map(|s| {
                            let s = &s.session;
                            (s.handle.clone(), s.name.clone(), s.project.clone())
                        })
                        .collect()
                }))
            }

            fn dash_wakes(&self, since: i64) -> Result<Vec<WakeCount>> {
                Ok(self.with(|st| dash_wakes(st, since)))
            }

            fn requeue(&self, id: i64, now: i64) -> Result<Vec<String>> {
                Ok(self.with(|st| {
                    let oldest = now - crate::policy::globals::queue_ttl();
                    let alive = st.messages.get(&id).is_some_and(|m| {
                        m.created_at >= oldest && m.reply_by.is_none_or(|by| by >= now)
                    });
                    let mut handles = Vec::new();
                    for d in &mut st.deliveries {
                        if alive && d.message_id == id && d.state != "delivered" {
                            d.state = "queued";
                            d.handed_at = None;
                            d.delivered_at = None;
                            d.hands = 0;
                            handles.push(d.handle.clone());
                        }
                    }
                    handles.sort();
                    handles
                }))
            }

            fn mark_all_read(&self) -> Result<()> {
                self.with(|st| {
                    for m in st.messages.values() {
                        let key = (m.project.clone(), m.topic.clone());
                        let last = st.owner_reads.entry(key).or_insert(0);
                        *last = (*last).max(m.id);
                    }
                });
                Ok(())
            }
        }
    };
}
dash_over_state!(Fake);
dash_over_state!(FakeTx);
