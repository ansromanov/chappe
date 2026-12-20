//! The SQL of sending on PostgreSQL: what routing and the budgets read, rejections and the
//! steward's notices, the noise numbers, and the threads and direct messages of the owner.

use postgres::Client;

use super::{KindColumn, messages_where};
use crate::chat::Message;
use crate::message::Kind;
use crate::messaging::ThreadState;
use crate::storage::{
    AnsweredAsk, AskRecord, BudgetFacts, BudgetQuery, Rejection, SentCounts, StewardFacts,
    StewardNotice,
};
use crate::store::Result;

/// The owned form of a [`BudgetQuery`], to take to the connection thread.
pub(super) struct OwnedBudgetQuery {
    sender: String,
    target: String,
    text: String,
    project: String,
    topic: String,
    peer: Option<String>,
    duplicate_since: i64,
    hour_since: i64,
    day_since: i64,
}

impl From<&BudgetQuery<'_>> for OwnedBudgetQuery {
    fn from(q: &BudgetQuery<'_>) -> Self {
        OwnedBudgetQuery {
            sender: q.sender.into(),
            target: q.target.into(),
            text: q.text.into(),
            project: q.project.into(),
            topic: q.topic.into(),
            peer: q.peer.map(str::to_string),
            duplicate_since: q.duplicate_since,
            hour_since: q.hour_since,
            day_since: q.day_since,
        }
    }
}

/// The owned form of a [`Rejection`].
pub(super) struct OwnedRejection {
    at: i64,
    sender: String,
    project: String,
    kind: Kind,
    reason: String,
}

impl From<&Rejection<'_>> for OwnedRejection {
    fn from(r: &Rejection<'_>) -> Self {
        OwnedRejection {
            at: r.at,
            sender: r.sender.into(),
            project: r.project.into(),
            kind: r.kind,
            reason: r.reason.into(),
        }
    }
}

/// The owned form of a [`StewardNotice`].
pub(super) struct OwnedNotice {
    agent: String,
    pull: String,
    head: String,
    reason: String,
}

impl From<&StewardNotice<'_>> for OwnedNotice {
    fn from(n: &StewardNotice<'_>) -> Self {
        OwnedNotice {
            agent: n.agent.into(),
            pull: n.pull.into(),
            head: n.head.into(),
            reason: n.reason.into(),
        }
    }
}

pub(super) fn topic_exists(c: &mut Client, project: &str, topic: &str) -> Result<bool> {
    let r = c.query_one(
        "SELECT EXISTS (SELECT 1 FROM topics WHERE project = $1 AND name = $2)",
        &[&project, &topic],
    )?;
    Ok(r.try_get(0)?)
}

pub(super) fn project_exists(c: &mut Client, project: &str) -> Result<bool> {
    let r = c.query_one(
        "SELECT EXISTS (SELECT 1 FROM projects WHERE name = $1)",
        &[&project],
    )?;
    Ok(r.try_get(0)?)
}

pub(super) fn ask_record(c: &mut Client, id: i64) -> Result<Option<AskRecord>> {
    let Some(r) = c.query_opt(
        "SELECT kind, sender, to_handle, project, topic, reply_by, wait,
                EXISTS (SELECT 1 FROM messages a WHERE a.answers = m.id)
         FROM messages m WHERE id = $1",
        &[&id],
    )?
    else {
        return Ok(None);
    };
    Ok(Some(AskRecord {
        kind: r.try_get::<_, KindColumn>(0)?.0,
        sender: r.try_get(1)?,
        to_handle: r.try_get(2)?,
        project: r.try_get(3)?,
        topic: r.try_get(4)?,
        reply_by: r.try_get(5)?,
        wait: r.try_get::<_, i64>(6)? != 0,
        answered: r.try_get(7)?,
    }))
}

pub(super) fn budget_facts(c: &mut Client, q: &OwnedBudgetQuery) -> Result<BudgetFacts> {
    let r = c.query_one(
        "SELECT EXISTS (SELECT 1 FROM messages
                        WHERE sender = $1 AND target = $2 AND text = $3 AND created_at > $4),
                COUNT(*), MIN(created_at), COUNT(*) FILTER (WHERE kind = 'ask')
         FROM messages WHERE sender = $1 AND created_at > $5",
        &[
            &q.sender,
            &q.target,
            &q.text,
            &q.duplicate_since,
            &q.hour_since,
        ],
    )?;
    let (duplicate, sent_in_hour, oldest_in_hour, asks_in_hour) =
        (r.try_get(0)?, r.try_get(1)?, r.try_get(2)?, r.try_get(3)?);
    let announced_in_day = c
        .query_one(
            "SELECT COUNT(*) FROM messages
             WHERE sender = $1 AND kind = 'announce' AND project = $2 AND topic = $3
               AND created_at > $4",
            &[&q.sender, &q.project, &q.topic, &q.day_since],
        )?
        .try_get(0)?;
    let pair = match &q.peer {
        Some(peer) => c
            .query_one(
                "SELECT COUNT(*) FROM messages
                 WHERE project = $1 AND topic = $2 AND kind IN ('ask', 'answer', 'notice')
                   AND ((sender = $3 AND to_handle = $4) OR (sender = $4 AND to_handle = $3))
                   AND id > COALESCE((SELECT MAX(id) FROM messages
                                      WHERE project = $1 AND topic = $2 AND sender = 'owner'), 0)",
                &[&q.project, &q.topic, &q.sender, peer],
            )?
            .try_get(0)?,
        None => 0,
    };
    Ok(BudgetFacts {
        duplicate,
        sent_in_hour,
        oldest_in_hour,
        asks_in_hour,
        announced_in_day,
        pair,
        agent_run: agent_run(c, &q.project, &q.topic)?,
    })
}

/// Messages of agents (not stewards) in a topic since the last message of the owner.
pub(super) fn agent_run(c: &mut Client, project: &str, topic: &str) -> Result<i64> {
    let r = c.query_one(
        "SELECT COUNT(*) FROM messages
         WHERE project = $1 AND topic = $2 AND sender <> 'owner'
           AND sender NOT IN (SELECT handle FROM sessions WHERE steward = 1)
           AND id > COALESCE((SELECT MAX(id) FROM messages
                              WHERE project = $1 AND topic = $2 AND sender = 'owner'), 0)",
        &[&project, &topic],
    )?;
    Ok(r.try_get(0)?)
}

pub(super) fn add_rejection(c: &mut Client, r: &OwnedRejection) -> Result<()> {
    c.execute(
        "INSERT INTO rejections (at, sender, project, kind, reason) VALUES ($1, $2, $3, $4, $5)",
        &[&r.at, &r.sender, &r.project, &r.kind.as_str(), &r.reason],
    )?;
    Ok(())
}

pub(super) fn steward_facts(c: &mut Client, n: &OwnedNotice, since: i64) -> Result<StewardFacts> {
    let r = c.query_one(
        "SELECT (SELECT at FROM steward_notices
                 WHERE agent = $1 AND pull = $2 AND head = $3 AND reason = $4),
                (SELECT COUNT(*) FROM steward_notices WHERE agent = $1 AND at > $5)",
        &[&n.agent, &n.pull, &n.head, &n.reason, &since],
    )?;
    Ok(StewardFacts {
        told_at: r.try_get(0)?,
        in_hour: r.try_get(1)?,
    })
}

pub(super) fn steward_notices_of(c: &mut Client, pull: &str) -> Result<Vec<(i64, String)>> {
    c.query(
        "SELECT message_id, head FROM steward_notices WHERE pull = $1 ORDER BY message_id",
        &[&pull],
    )?
    .iter()
    .map(|r| Ok((r.try_get(0)?, r.try_get(1)?)))
    .collect()
}

pub(super) fn record_steward_notice(
    c: &mut Client,
    n: &OwnedNotice,
    message_id: i64,
    now: i64,
) -> Result<()> {
    c.execute(
        "INSERT INTO steward_notices (agent, pull, head, reason, message_id, at)
         VALUES ($1, $2, $3, $4, $5, $6)",
        &[&n.agent, &n.pull, &n.head, &n.reason, &message_id, &now],
    )?;
    Ok(())
}

pub(super) fn answered_asks(c: &mut Client, since: i64) -> Result<Vec<AnsweredAsk>> {
    c.query(
        "SELECT q.id, q.text, a.text FROM messages q JOIN messages a ON a.answers = q.id
         WHERE q.kind = 'ask' AND q.created_at > $1 ORDER BY q.id DESC LIMIT 300",
        &[&since],
    )?
    .iter()
    .map(|r| {
        Ok(AnsweredAsk {
            id: r.try_get(0)?,
            question: r.try_get(1)?,
            answer: r.try_get(2)?,
        })
    })
    .collect()
}

pub(super) fn answer_times(c: &mut Client, since: i64) -> Result<Vec<Option<i64>>> {
    c.query(
        "SELECT (SELECT MIN(a.created_at) FROM messages a WHERE a.answers = m.id) - m.created_at
         FROM messages m WHERE m.kind = 'ask' AND m.from_project IS NOT NULL AND m.created_at > $1
         ORDER BY m.id",
        &[&since],
    )?
    .iter()
    .map(|r| Ok(r.try_get(0)?))
    .collect()
}

pub(super) fn sent_counts(c: &mut Client, since: i64) -> Result<Vec<SentCounts>> {
    c.query(
        "SELECT m.from_project, COUNT(*), COUNT(*) FILTER (WHERE m.kind = 'ask'),
                COUNT(*) FILTER (WHERE m.kind = 'ask'
                                   AND EXISTS (SELECT 1 FROM messages a WHERE a.answers = m.id))
         FROM messages m WHERE m.from_project IS NOT NULL AND m.created_at > $1
         GROUP BY m.from_project ORDER BY m.from_project COLLATE \"C\"",
        &[&since],
    )?
    .iter()
    .map(|r| {
        Ok(SentCounts {
            project: r.try_get(0)?,
            sent: r.try_get(1)?,
            asks: r.try_get(2)?,
            answered: r.try_get(3)?,
        })
    })
    .collect()
}

pub(super) fn rejection_counts(c: &mut Client, since: i64) -> Result<Vec<(String, i64)>> {
    c.query(
        "SELECT project, COUNT(*) FROM rejections WHERE at > $1
         GROUP BY project ORDER BY project COLLATE \"C\"",
        &[&since],
    )?
    .iter()
    .map(|r| Ok((r.try_get(0)?, r.try_get(1)?)))
    .collect()
}

pub(super) fn dm_messages(c: &mut Client, handle: &str, limit: usize) -> Result<Vec<Message>> {
    messages_where(
        c,
        "(sender = $1 AND target = 'owner') OR (sender = 'owner' AND to_handle = $1)",
        &[&handle],
        limit,
    )
}

pub(super) fn session_messages(c: &mut Client, handle: &str, limit: usize) -> Result<Vec<Message>> {
    messages_where(
        c,
        "sender = $1 OR (sender = 'owner' AND to_handle = $1)",
        &[&handle],
        limit,
    )
}

pub(super) fn thread_root(c: &mut Client, id: i64) -> Result<Option<i64>> {
    c.query_opt(
        "SELECT COALESCE(reply_to, id) FROM messages WHERE id = $1",
        &[&id],
    )?
    .map(|r| r.try_get(0))
    .transpose()
    .map_err(Into::into)
}

pub(super) fn thread_state(c: &mut Client, root: i64) -> Result<ThreadState> {
    let s: Option<String> = c
        .query_opt("SELECT state FROM threads WHERE root_id = $1", &[&root])?
        .map(|r| r.try_get(0))
        .transpose()?;
    Ok(s.as_deref()
        .and_then(ThreadState::parse)
        .unwrap_or(ThreadState::Open))
}

pub(super) fn thread_messages(c: &mut Client, root: i64, limit: usize) -> Result<Vec<Message>> {
    // The root has the lowest id: keep it and the newest `limit - 1` replies.
    let replies = i64::try_from(limit.saturating_sub(1)).unwrap_or(i64::MAX);
    messages_where(
        c,
        "id = $1 OR id IN (SELECT id FROM messages WHERE reply_to = $1 ORDER BY id DESC LIMIT $2)",
        &[&root, &replies],
        limit,
    )
}

pub(super) fn set_thread_state(
    c: &mut Client,
    root: i64,
    state: ThreadState,
    now: i64,
) -> Result<()> {
    if state == ThreadState::Open {
        c.execute("DELETE FROM threads WHERE root_id = $1", &[&root])?;
    } else {
        c.execute(
            "INSERT INTO threads (root_id, state, at) VALUES ($1, $2, $3)
             ON CONFLICT (root_id) DO UPDATE SET state = excluded.state, at = excluded.at",
            &[&root, &state.as_str(), &now],
        )?;
    }
    Ok(())
}
