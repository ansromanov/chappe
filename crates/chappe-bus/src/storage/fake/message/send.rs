//! The fake's sending: what routing and the budgets read, rejections and the steward's
//! notices, the noise numbers, and the threads and direct messages of the owner.

use super::{FakeMessage, State, page_message};
use crate::chat::Message;
use crate::message::{Kind, OWNER};
use crate::messaging::ThreadState;
use crate::storage::{
    AnsweredAsk, AskRecord, BudgetFacts, BudgetQuery, Rejection, SentCounts, StewardFacts,
    StewardNotice,
};

/// Whether the message is stored as `kind` (an approval request is stored as a message to
/// the owner).
fn stored_as(m: &FakeMessage, kind: Kind) -> bool {
    m.kind.stored() == kind.as_str()
}

fn answered(st: &State, id: i64) -> bool {
    st.messages.values().any(|a| a.answers == Some(id))
}

pub(super) fn ask_record(st: &State, id: i64) -> Option<AskRecord> {
    st.messages.get(&id).map(|m| AskRecord {
        kind: Kind::parse(m.kind.stored()).unwrap_or(m.kind),
        sender: m.sender.clone(),
        to_handle: m.to_handle.clone(),
        project: m.project.clone(),
        topic: m.topic.clone(),
        reply_by: m.reply_by,
        wait: m.wait,
        answered: answered(st, id),
    })
}

/// The id of the owner's last message in the topic, or 0.
fn owner_last(st: &State, project: &str, topic: &str) -> i64 {
    st.messages
        .values()
        .filter(|m| m.project == project && m.topic == topic && m.sender == OWNER)
        .map(|m| m.id)
        .max()
        .unwrap_or(0)
}

pub(super) fn agent_run(st: &State, project: &str, topic: &str) -> i64 {
    let since = owner_last(st, project, topic);
    let steward = |h: &str| st.sessions.get(h).is_some_and(|f| f.session.steward);
    st.messages
        .values()
        .filter(|m| {
            m.project == project
                && m.topic == topic
                && m.sender != OWNER
                && !steward(&m.sender)
                && m.id > since
        })
        .count() as i64
}

pub(super) fn budget_facts(st: &State, q: &BudgetQuery<'_>) -> BudgetFacts {
    let mine: Vec<&FakeMessage> = st
        .messages
        .values()
        .filter(|m| m.sender == q.sender)
        .collect();
    let in_hour: Vec<&&FakeMessage> = mine
        .iter()
        .filter(|m| m.created_at > q.hour_since)
        .collect();
    let pair = q.peer.map_or(0, |peer| {
        let since = owner_last(st, q.project, q.topic);
        let between = |m: &FakeMessage| {
            let to = m.to_handle.as_deref();
            (m.sender == q.sender && to == Some(peer)) || (m.sender == peer && to == Some(q.sender))
        };
        st.messages
            .values()
            .filter(|m| {
                m.project == q.project
                    && m.topic == q.topic
                    && [Kind::Ask, Kind::Answer, Kind::Notice]
                        .iter()
                        .any(|k| stored_as(m, *k))
                    && between(m)
                    && m.id > since
            })
            .count() as i64
    });
    BudgetFacts {
        duplicate: mine.iter().any(|m| {
            m.target.as_deref() == Some(q.target)
                && m.text == q.text
                && m.created_at > q.duplicate_since
        }),
        sent_in_hour: in_hour.len() as i64,
        oldest_in_hour: in_hour.iter().map(|m| m.created_at).min(),
        asks_in_hour: in_hour.iter().filter(|m| stored_as(m, Kind::Ask)).count() as i64,
        announced_in_day: mine
            .iter()
            .filter(|m| {
                stored_as(m, Kind::Announce)
                    && m.project == q.project
                    && m.topic == q.topic
                    && m.created_at > q.day_since
            })
            .count() as i64,
        pair,
        agent_run: agent_run(st, q.project, q.topic),
    }
}

pub(super) fn add_rejection(st: &mut State, r: &Rejection<'_>) {
    st.rejections
        .push((r.at, r.project.to_string(), r.reason.to_string()));
}

fn is_key(k: &(String, String, String, String, i64, i64), n: &StewardNotice<'_>) -> bool {
    k.0 == n.agent && k.1 == n.pull && k.2 == n.head && k.3 == n.reason
}

pub(super) fn steward_facts(st: &State, n: &StewardNotice<'_>, since: i64) -> StewardFacts {
    StewardFacts {
        told_at: st
            .steward_notices
            .iter()
            .find(|k| is_key(k, n))
            .map(|k| k.4),
        in_hour: st
            .steward_notices
            .iter()
            .filter(|k| k.0 == n.agent && k.4 > since)
            .count() as i64,
    }
}

pub(super) fn steward_notices_of(st: &State, pull: &str) -> Vec<(i64, String)> {
    let mut found: Vec<(i64, String)> = st
        .steward_notices
        .iter()
        .filter(|k| k.1 == pull)
        .map(|k| (k.5, k.2.clone()))
        .collect();
    found.sort_by_key(|k| k.0);
    found
}

pub(super) fn record_steward_notice(
    st: &mut State,
    n: &StewardNotice<'_>,
    message_id: i64,
    now: i64,
) {
    st.steward_notices.push((
        n.agent.to_string(),
        n.pull.to_string(),
        n.head.to_string(),
        n.reason.to_string(),
        now,
        message_id,
    ));
}

pub(super) fn answered_asks(st: &State, since: i64) -> Vec<AnsweredAsk> {
    st.messages
        .values()
        .rev()
        .filter(|q| stored_as(q, Kind::Ask) && q.created_at > since)
        .flat_map(|q| {
            st.messages
                .values()
                .filter(|a| a.answers == Some(q.id))
                .map(|a| AnsweredAsk {
                    id: q.id,
                    question: q.text.clone(),
                    answer: a.text.clone(),
                })
        })
        .take(300)
        .collect()
}

/// The asks of agents sent after `since`.
fn asks_of_agents(st: &State, since: i64) -> impl Iterator<Item = &FakeMessage> {
    st.messages.values().filter(move |m| {
        stored_as(m, Kind::Ask) && m.from_project.is_some() && m.created_at > since
    })
}

pub(super) fn answer_times(st: &State, since: i64) -> Vec<Option<i64>> {
    asks_of_agents(st, since)
        .map(|q| {
            st.messages
                .values()
                .filter(|a| a.answers == Some(q.id))
                .map(|a| a.created_at)
                .min()
                .map(|at| at - q.created_at)
        })
        .collect()
}

pub(super) fn sent_counts(st: &State, since: i64) -> Vec<SentCounts> {
    let mut out: Vec<SentCounts> = Vec::new();
    for m in st.messages.values() {
        let Some(project) = m.from_project.as_ref().filter(|_| m.created_at > since) else {
            continue;
        };
        let at = match out.iter().position(|c| c.project == *project) {
            Some(at) => at,
            None => {
                out.push(SentCounts {
                    project: project.clone(),
                    sent: 0,
                    asks: 0,
                    answered: 0,
                });
                out.len() - 1
            }
        };
        let ask = stored_as(m, Kind::Ask);
        out[at].sent += 1;
        out[at].asks += i64::from(ask);
        out[at].answered += i64::from(ask && answered(st, m.id));
    }
    out.sort_by(|a, b| a.project.cmp(&b.project));
    out
}

pub(super) fn rejection_counts(st: &State, since: i64) -> Vec<(String, i64)> {
    let mut out: Vec<(String, i64)> = Vec::new();
    for (at, project, _) in &st.rejections {
        if *at <= since {
            continue;
        }
        match out.iter_mut().find(|(p, _)| p == project) {
            Some((_, n)) => *n += 1,
            None => out.push((project.clone(), 1)),
        }
    }
    out.sort();
    out
}

/// The last `limit` messages that `which` picks, oldest first, as the page reads them.
fn last_where(st: &State, limit: usize, which: impl Fn(&FakeMessage) -> bool) -> Vec<Message> {
    let found: Vec<&FakeMessage> = st.messages.values().filter(|m| which(m)).collect();
    let skip = found.len().saturating_sub(limit);
    found[skip..].iter().map(|m| page_message(st, m)).collect()
}

pub(super) fn dm_messages(st: &State, handle: &str, limit: usize) -> Vec<Message> {
    last_where(st, limit, |m| {
        (m.sender == handle && m.target.as_deref() == Some(OWNER))
            || (m.sender == OWNER && m.to_handle.as_deref() == Some(handle))
    })
}

pub(super) fn session_messages(st: &State, handle: &str, limit: usize) -> Vec<Message> {
    last_where(st, limit, |m| {
        m.sender == handle || (m.sender == OWNER && m.to_handle.as_deref() == Some(handle))
    })
}

pub(super) fn thread_root(st: &State, id: i64) -> Option<i64> {
    st.messages.get(&id).map(|m| m.reply_to.unwrap_or(m.id))
}

pub(super) fn thread_state(st: &State, root: i64) -> ThreadState {
    st.threads.get(&root).copied().unwrap_or(ThreadState::Open)
}

pub(super) fn thread_messages(st: &State, root: i64, limit: usize) -> Vec<Message> {
    // The root has the lowest id: keep it and the newest `limit - 1` replies.
    let mut found = last_where(st, limit.saturating_sub(1), |m| m.reply_to == Some(root));
    found.splice(0..0, last_where(st, limit.min(1), |m| m.id == root));
    found
}

pub(super) fn set_thread_state(st: &mut State, root: i64, state: ThreadState) {
    match state {
        ThreadState::Open => st.threads.remove(&root),
        _ => st.threads.insert(root, state),
    };
}
