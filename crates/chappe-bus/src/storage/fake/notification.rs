//! [`NotificationStore`] over the fake's collections, for both the store and its transaction.

use std::collections::HashSet;

use super::{Fake, FakeTx};
use crate::message::{Kind, OWNER};
use crate::storage::{ClosedAsk, NotificationStore, OwnerQuestion, SilentHost, TopicMark};
use crate::store::Result;

macro_rules! notification_over_state {
    ($ty:ty) => {
        impl NotificationStore for $ty {
            fn open_owner_questions(&self, since: i64) -> Result<Vec<OwnerQuestion>> {
                Ok(self.with(|st| {
                    let answered = |m: &super::FakeMessage| {
                        st.messages.values().any(|o| {
                            o.project == m.project
                                && o.topic == m.topic
                                && o.sender == OWNER
                                && o.id > m.id
                        })
                    };
                    st.messages
                        .values()
                        .filter(|m| {
                            m.kind.stored() == Kind::Owner.as_str()
                                && m.created_at > since
                                && !st.approvals.contains_key(&m.id)
                                && !answered(m)
                        })
                        .map(|m| OwnerQuestion {
                            id: m.id,
                            project: m.project.clone(),
                            topic: m.topic.clone(),
                            who: m.sender_name.clone().unwrap_or_else(|| m.sender.clone()),
                            text: m.text.clone(),
                            at: m.created_at,
                        })
                        .collect()
                }))
            }

            fn topic_marks(&self) -> Result<Vec<TopicMark>> {
                Ok(self.with(|st| {
                    st.topics
                        .keys()
                        .map(|(project, topic)| {
                            let in_topic = || {
                                st.messages
                                    .values()
                                    .filter(|m| &m.project == project && &m.topic == topic)
                            };
                            TopicMark {
                                project: project.clone(),
                                topic: topic.clone(),
                                owner_last: in_topic()
                                    .filter(|m| m.sender == OWNER)
                                    .map(|m| m.id)
                                    .max()
                                    .unwrap_or(0),
                                last_at: in_topic().map(|m| m.created_at).max(),
                            }
                        })
                        .collect()
                }))
            }

            fn closed_asks(&self, since: i64) -> Result<Vec<ClosedAsk>> {
                Ok(self.with(|st| {
                    st.ask_closed
                        .iter()
                        .filter(|(_, at)| **at > since)
                        .filter_map(|(id, at)| {
                            let m = st.messages.get(id)?;
                            Some(ClosedAsk {
                                id: *id,
                                from: m.sender_name.clone().unwrap_or_else(|| m.sender.clone()),
                                to: m
                                    .to_handle
                                    .clone()
                                    .or_else(|| m.target.clone())
                                    .unwrap_or_else(|| "?".into()),
                                at: *at,
                            })
                        })
                        .collect()
                }))
            }

            fn silent_hosts(&self, quiet_before: i64, live_since: i64) -> Result<Vec<SilentHost>> {
                Ok(self.with(|st| {
                    st.hosts
                        .iter()
                        .filter(|(machine, last_poll)| {
                            **last_poll < quiet_before
                                && st.sessions.values().any(|f| {
                                    let s = &f.session;
                                    s.machine == **machine
                                        && s.left_at.is_none()
                                        && !s.steward
                                        && s.last_seen > live_since
                                })
                        })
                        .map(|(machine, last_poll)| SilentHost {
                            machine: machine.clone(),
                            last_poll: *last_poll,
                        })
                        .collect()
                }))
            }

            fn seen_keys(&self) -> Result<HashSet<String>> {
                Ok(self.with(|st| st.owner_seen.keys().cloned().collect()))
            }

            fn mark_seen(&self, keys: &[&str], at: i64) -> Result<()> {
                self.with(|st| {
                    for key in keys {
                        st.owner_seen.insert(key.to_string(), at);
                    }
                });
                Ok(())
            }

            fn forget_seen(&self, before: i64) -> Result<()> {
                self.with(|st| st.owner_seen.retain(|_, at| *at >= before));
                Ok(())
            }
        }
    };
}

notification_over_state!(Fake);
notification_over_state!(FakeTx);
