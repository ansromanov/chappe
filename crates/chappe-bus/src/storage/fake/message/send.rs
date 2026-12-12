//! The fake's sending: what routing and the budgets read, rejections and the steward's
//! notices.

use super::{FakeMessage, State};
use crate::message::{Kind, OWNER};
use crate::storage::{
    AnsweredAsk, AskRecord, BudgetFacts, BudgetQuery, Rejection, StewardFacts, StewardNotice,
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

fn is_key(k: &(String, String, String, String, i64), n: &StewardNotice<'_>) -> bool {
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

pub(super) fn record_steward_notice(st: &mut State, n: &StewardNotice<'_>, now: i64) {
    st.steward_notices.push((
        n.agent.to_string(),
        n.pull.to_string(),
        n.head.to_string(),
        n.reason.to_string(),
        now,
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
