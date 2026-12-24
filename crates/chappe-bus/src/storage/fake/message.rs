//! [`MessageStore`] over the fake's collections, for both the store and its transaction.

use super::{Fake, FakeNote, FakeTopic, FakeTx, State};
use crate::chat::{AskInfo, Message, TopicInfo};
use crate::message::{GENERAL, Kind, OWNER};
use crate::messaging::{
    CLOSE_ASKS_WITHIN, HAND_LEASE, ThreadState, closed_ask_note, gives_up_unseen, unseen_ask_note,
};
use crate::storage::{
    AnsweredAsk, AskRecord, BudgetFacts, BudgetQuery, MessageStore, NewRecord, QueuedMessage,
    Rejection, SentCounts, StewardFacts, StewardNotice, TopicFacts,
};
use crate::store::Result;

mod send;

/// A stored message.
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
    pub from_project: Option<String>,
    /// For a reply of the owner: the first message of its thread.
    pub reply_to: Option<i64>,
    /// For a message to a branch: where it went and the address it was meant for.
    pub route: Option<String>,
    pub meant_for: Option<String>,
    pub wakes: bool,
}

/// A delivery of a message to a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FakeDelivery {
    pub message_id: i64,
    pub handle: String,
    /// `queued`, `handed`, `delivered` or `expired`.
    pub state: &'static str,
    pub handed_at: Option<i64>,
    /// How often it was handed to a waiter's hook.
    pub hands: i64,
    pub delivered_at: Option<i64>,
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
        open_offer: st
            .pull_offers
            .get(&m.id)
            .is_some_and(|o| o.take.is_none() && o.fell_back_at.is_none()),
        wakes: m.wakes,
        kept: m.route.as_deref() == Some("kept"),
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
                    "handed" => {
                        d.handed_at = Some(now);
                        d.hands += 1;
                    }
                    _ => d.delivered_at = Some(now),
                }
                moved += 1;
            }
        }
    }
    moved
}

/// Adds topic `name` to `project` unless it is there.
fn add_topic(st: &mut State, project: &str, name: &str, topic: FakeTopic) {
    st.topics
        .entry((project.to_string(), name.to_string()))
        .or_insert(topic);
}

/// What the topic holds: its messages, the time of the last, and how many of agents
/// came after `read`.
fn topic_info(
    st: &State,
    project: &str,
    name: &str,
    about: Option<String>,
    read: i64,
) -> TopicInfo {
    let messages: Vec<&FakeMessage> = st
        .messages
        .values()
        .filter(|m| m.project == project && m.topic == name)
        .collect();
    TopicInfo {
        name: name.to_string(),
        about,
        messages: messages.len() as i64,
        last_at: messages.iter().map(|m| m.created_at).max(),
        unread: messages
            .iter()
            .filter(|m| {
                let for_owner =
                    m.kind.stored() == Kind::Owner.as_str() || m.target.as_deref() == Some(OWNER);
                m.sender != OWNER && for_owner && m.id > read
            })
            .count() as i64,
    }
}

/// A stored message as the page reads it.
fn page_message(st: &State, m: &FakeMessage) -> Message {
    let kind = Kind::parse(m.kind.stored()).unwrap_or(m.kind);
    let delivery = st.deliveries.iter().find(|d| d.message_id == m.id);
    Message {
        id: m.id,
        project: m.project.clone(),
        topic: m.topic.clone(),
        sender: m.sender.clone(),
        sender_name: m.sender_name.clone(),
        kind,
        text: m.text.clone(),
        created_at: m.created_at,
        target: m.target.clone(),
        ask: (kind == Kind::Ask).then(|| AskInfo {
            delivery: delivery.map(|d| d.state.to_string()),
            delivered_at: delivery.and_then(|d| d.delivered_at),
            answered_at: st
                .messages
                .values()
                .find(|a| a.answers == Some(m.id))
                .map(|a| a.created_at),
            reply_by: m.reply_by,
        }),
        answers: m.answers,
        reply_to: m.reply_to,
        to_handle: m.to_handle.clone(),
        route: m
            .route
            .as_deref()
            .and_then(crate::messaging::BranchRoute::parse),
        meant_for: m.meant_for.clone(),
    }
}

/// A queued delivery of a message that nobody can read in time any more.
fn too_late(st: &State, d: &FakeDelivery, now: i64) -> bool {
    d.state == "queued"
        && st.messages.get(&d.message_id).is_some_and(|m| {
            m.reply_by.is_some_and(|b| b < now)
                || m.created_at < now - crate::policy::globals::queue_ttl()
        })
}

/// Moves the queue of the sessions `which` picks on: lost handovers back, late
/// messages out. Says how many deliveries changed.
fn expire(st: &mut State, which: impl Fn(&str) -> bool, now: i64) -> usize {
    let mut changed = 0;
    for i in 0..st.deliveries.len() {
        let d = &st.deliveries[i];
        if !(which(&d.handle)
            && d.state == "handed"
            && d.handed_at.is_some_and(|h| h <= now - HAND_LEASE))
        {
            continue;
        }
        let (id, hands) = (d.message_id, d.hands);
        let ask = st
            .messages
            .get(&id)
            .filter(|m| gives_up_unseen(m.kind, hands));
        let note = ask.map(|m| {
            let to = m.to_handle.clone().or(m.target.clone());
            (
                m.sender.clone(),
                unseen_ask_note(id, &to.unwrap_or_else(|| d.handle.clone())),
            )
        });
        let d = &mut st.deliveries[i];
        d.state = if note.is_some() { "expired" } else { "queued" };
        d.handed_at = None;
        changed += 1;
        if let Some((sender, text)) = note {
            add_note(st, &sender, text);
        }
    }
    let late: Vec<usize> = (0..st.deliveries.len())
        .filter(|&i| which(&st.deliveries[i].handle) && too_late(st, &st.deliveries[i], now))
        .collect();
    for i in &late {
        st.deliveries[*i].state = "expired";
    }
    changed + late.len()
}

macro_rules! message_over_state {
    ($ty:ty) => {
        impl MessageStore for $ty {
            fn ensure_project(&self, project: &str) -> Result<()> {
                self.with(|st| {
                    st.projects.insert(project.to_string());
                    let system = |about: &str| FakeTopic {
                        about: Some(about.to_string()),
                        created_by: "system".into(),
                        created_at: 0,
                    };
                    add_topic(
                        st,
                        project,
                        GENERAL,
                        system("Project-wide topic, open to everyone"),
                    );
                    add_topic(
                        st,
                        project,
                        "events",
                        system("Forge events: leases, red main, releases, daily summary"),
                    );
                });
                Ok(())
            }

            fn topics(&self) -> Result<Vec<(String, TopicInfo)>> {
                Ok(self.with(|st| {
                    let mut out: Vec<(String, TopicInfo)> = st
                        .topics
                        .iter()
                        .map(|((project, name), t)| {
                            let read = st
                                .owner_reads
                                .get(&(project.clone(), name.clone()))
                                .copied()
                                .unwrap_or(0);
                            (
                                project.clone(),
                                topic_info(st, project, name, t.about.clone(), read),
                            )
                        })
                        .collect();
                    out.sort_by(|(pa, a), (pb, b)| {
                        (pa != "all", pa, a.name != GENERAL, &a.name).cmp(&(
                            pb != "all",
                            pb,
                            b.name != GENERAL,
                            &b.name,
                        ))
                    });
                    out
                }))
            }

            fn topic(&self, project: &str, name: &str) -> Result<Option<TopicInfo>> {
                Ok(self.with(|st| {
                    let t = st.topics.get(&(project.to_string(), name.to_string()))?;
                    let mut info = topic_info(st, project, name, t.about.clone(), 0);
                    info.unread = 0;
                    Some(info)
                }))
            }

            fn topic_facts(
                &self,
                project: &str,
                name: &str,
                created_by: &str,
                since: i64,
            ) -> Result<TopicFacts> {
                Ok(self.with(|st| TopicFacts {
                    project_exists: st.projects.contains(project),
                    exists: st
                        .topics
                        .contains_key(&(project.to_string(), name.to_string())),
                    created_lately: st
                        .topics
                        .values()
                        .filter(|t| t.created_by == created_by && t.created_at > since)
                        .count() as i64,
                    in_project: st.topics.keys().filter(|(p, _)| p == project).count() as i64,
                }))
            }

            fn add_topic(
                &self,
                project: &str,
                name: &str,
                about: Option<&str>,
                created_by: &str,
                now: i64,
            ) -> Result<()> {
                self.with(|st| {
                    let topic = FakeTopic {
                        about: about.map(str::to_string),
                        created_by: created_by.to_string(),
                        created_at: now,
                    };
                    add_topic(st, project, name, topic)
                });
                Ok(())
            }

            fn mark_read(&self, project: &str, topic: &str) -> Result<()> {
                self.with(|st| {
                    let last = st
                        .messages
                        .values()
                        .filter(|m| m.project == project && m.topic == topic)
                        .map(|m| m.id)
                        .max()
                        .unwrap_or(0);
                    let read = st
                        .owner_reads
                        .entry((project.to_string(), topic.to_string()))
                        .or_insert(last);
                    *read = (*read).max(last);
                });
                Ok(())
            }

            fn add_message(&self, n: &NewRecord<'_>) -> Result<i64> {
                Ok(self.with(|st| {
                    let id = st.messages.keys().next_back().map_or(1, |id| id + 1);
                    let own = |s: Option<&str>| s.map(str::to_string);
                    st.messages.insert(
                        id,
                        FakeMessage {
                            id,
                            kind: n.kind,
                            sender: n.sender.to_string(),
                            sender_name: own(n.sender_name),
                            project: n.project.to_string(),
                            topic: n.topic.to_string(),
                            text: n.text.to_string(),
                            created_at: n.created_at,
                            reply_by: n.reply_by,
                            answers: n.answers,
                            wait: n.wait,
                            to_handle: own(n.to_handle),
                            target: own(n.target),
                            from_project: own(n.from_project),
                            reply_to: n.reply_to,
                            route: own(n.route),
                            meant_for: own(n.meant_for),
                            wakes: n.wakes,
                        },
                    );
                    super::usage::count_bus(st, n.sender, n.to_handle, n.created_at);
                    id
                }))
            }

            fn message_place(&self, id: i64) -> Result<Option<(String, String)>> {
                Ok(self.with(|st| {
                    st.messages
                        .get(&id)
                        .map(|m| (m.project.clone(), m.topic.clone()))
                }))
            }

            fn recent_messages(
                &self,
                project: &str,
                topic: &str,
                limit: usize,
            ) -> Result<Vec<Message>> {
                Ok(self.with(|st| {
                    let found: Vec<&FakeMessage> = st
                        .messages
                        .values()
                        .filter(|m| {
                            m.project == project
                                && m.topic == topic
                                && send::thread_state(st, m.reply_to.unwrap_or(m.id))
                                    != ThreadState::Archived
                        })
                        .collect();
                    let skip = found.len().saturating_sub(limit);
                    found[skip..].iter().map(|m| page_message(st, m)).collect()
                }))
            }

            fn queue_message(&self, id: i64, handles: &[String]) -> Result<()> {
                self.with(|st| {
                    for handle in handles {
                        let has = st
                            .deliveries
                            .iter()
                            .any(|d| d.message_id == id && d.handle == *handle);
                        if !has {
                            st.deliveries.push(FakeDelivery {
                                message_id: id,
                                handle: handle.clone(),
                                state: "queued",
                                handed_at: None,
                                hands: 0,
                                delivered_at: None,
                            });
                        }
                    }
                });
                Ok(())
            }

            fn queue_role_messages(
                &self,
                handle: &str,
                project: Option<&str>,
                role: &str,
                now: i64,
            ) -> Result<()> {
                self.with(|st| {
                    let target = format!("@{role}");
                    let ids: Vec<i64> = st
                        .messages
                        .values()
                        .filter(|m| {
                            m.target.as_deref() == Some(target.as_str())
                                && m.created_at >= now - crate::policy::globals::queue_ttl()
                                && m.sender != handle
                                && project.is_none_or(|p| m.project == p)
                                && !st.deliveries.iter().any(|d| d.message_id == m.id)
                        })
                        .map(|m| m.id)
                        .collect();
                    for id in ids {
                        st.deliveries.push(FakeDelivery {
                            message_id: id,
                            handle: handle.to_string(),
                            state: "queued",
                            handed_at: None,
                            hands: 0,
                            delivered_at: None,
                        });
                    }
                });
                Ok(())
            }

            fn delivery_handles(&self, id: i64) -> Result<Vec<String>> {
                Ok(self.with(|st| {
                    let mut out: Vec<String> = st
                        .deliveries
                        .iter()
                        .filter(|d| d.message_id == id)
                        .map(|d| d.handle.clone())
                        .collect();
                    out.sort();
                    out
                }))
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
                        st.sessions
                            .get(h)
                            .is_some_and(|f| f.session.machine == machine)
                    });
                    out.sort_by(|a, b| (&a.0, a.1.id).cmp(&(&b.0, b.1.id)));
                    out
                }))
            }

            fn last_delivered(&self, handle: &str) -> Result<Option<i64>> {
                Ok(self.with(|st| {
                    st.deliveries
                        .iter()
                        .filter(|d| d.handle == handle)
                        .filter_map(|d| d.delivered_at)
                        .max()
                }))
            }

            fn drop_queued(&self, handle: &str, ids: &[i64]) -> Result<()> {
                self.with(|st| {
                    for d in st.deliveries.iter_mut() {
                        if d.handle == handle && ids.contains(&d.message_id) && d.state == "queued"
                        {
                            d.state = "expired".into();
                        }
                    }
                });
                Ok(())
            }

            fn expire_queue(&self, handle: &str, now: i64) -> Result<()> {
                self.with(|st| expire(st, |h| h == handle, now));
                Ok(())
            }

            fn sweep_queue(&self, now: i64) -> Result<usize> {
                Ok(self.with(|st| expire(st, |_| true, now)))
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

            fn topic_exists(&self, project: &str, topic: &str) -> Result<bool> {
                Ok(self.with(|st| {
                    st.topics
                        .contains_key(&(project.to_string(), topic.to_string()))
                }))
            }

            fn project_exists(&self, project: &str) -> Result<bool> {
                Ok(self.with(|st| st.projects.contains(project)))
            }

            fn ask_record(&self, id: i64) -> Result<Option<AskRecord>> {
                Ok(self.with(|st| send::ask_record(st, id)))
            }

            fn budget_facts(&self, q: &BudgetQuery<'_>) -> Result<BudgetFacts> {
                Ok(self.with(|st| send::budget_facts(st, q)))
            }

            fn add_rejection(&self, r: &Rejection<'_>) -> Result<()> {
                self.with(|st| send::add_rejection(st, r));
                Ok(())
            }

            fn steward_facts(&self, n: &StewardNotice<'_>, since: i64) -> Result<StewardFacts> {
                Ok(self.with(|st| send::steward_facts(st, n, since)))
            }

            fn steward_notices_of(&self, pull: &str) -> Result<Vec<(i64, String)>> {
                Ok(self.with(|st| send::steward_notices_of(st, pull)))
            }

            fn record_steward_notice(
                &self,
                n: &StewardNotice<'_>,
                message_id: i64,
                now: i64,
            ) -> Result<()> {
                self.with(|st| send::record_steward_notice(st, n, message_id, now));
                Ok(())
            }

            fn answered_asks(&self, since: i64) -> Result<Vec<AnsweredAsk>> {
                Ok(self.with(|st| send::answered_asks(st, since)))
            }

            fn answer_times(&self, since: i64) -> Result<Vec<Option<i64>>> {
                Ok(self.with(|st| send::answer_times(st, since)))
            }

            fn sent_counts(&self, since: i64) -> Result<Vec<SentCounts>> {
                Ok(self.with(|st| send::sent_counts(st, since)))
            }

            fn rejection_counts(&self, since: i64) -> Result<Vec<(String, i64)>> {
                Ok(self.with(|st| send::rejection_counts(st, since)))
            }

            fn dm_messages(&self, handle: &str, limit: usize) -> Result<Vec<Message>> {
                Ok(self.with(|st| send::dm_messages(st, handle, limit)))
            }

            fn session_messages(&self, handle: &str, limit: usize) -> Result<Vec<Message>> {
                Ok(self.with(|st| send::session_messages(st, handle, limit)))
            }

            fn sent_ask(&self, handle: &str, id: i64) -> Result<Option<Message>> {
                Ok(self.with(|st| {
                    st.messages
                        .get(&id)
                        .filter(|message| {
                            message.sender == handle && message.kind == crate::message::Kind::Ask
                        })
                        .map(|message| page_message(st, message))
                }))
            }

            fn thread_root(&self, id: i64) -> Result<Option<i64>> {
                Ok(self.with(|st| send::thread_root(st, id)))
            }

            fn thread_state(&self, root: i64) -> Result<ThreadState> {
                Ok(self.with(|st| send::thread_state(st, root)))
            }

            fn thread_messages(&self, root: i64, limit: usize) -> Result<Vec<Message>> {
                Ok(self.with(|st| send::thread_messages(st, root, limit)))
            }

            fn set_thread_state(&self, root: i64, state: ThreadState, _now: i64) -> Result<()> {
                self.with(|st| send::set_thread_state(st, root, state));
                Ok(())
            }
        }
    };
}

message_over_state!(Fake);
message_over_state!(FakeTx);

/// Seeding and reading the fake's messaging records past the trait, for the contract suite.
#[cfg(test)]
impl Fake {
    pub(crate) fn seed_message(&self, m: FakeMessage) {
        self.with(|st| st.messages.insert(m.id, m));
    }

    pub(crate) fn add_delivery(&self, message_id: i64, handle: &str) {
        self.with(|st| {
            st.deliveries.push(FakeDelivery {
                message_id,
                handle: handle.to_string(),
                state: "queued",
                handed_at: None,
                hands: 0,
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

    /// The refused messages: when, the sender's project and the reason.
    pub(crate) fn rejections(&self) -> Vec<(i64, String, String)> {
        self.with(|st| st.rejections.clone())
    }

    /// Archives the thread that starts with message `root`.
    pub(crate) fn archive_thread(&self, root: i64) {
        self.with(|st| st.threads.insert(root, ThreadState::Archived));
    }
}
