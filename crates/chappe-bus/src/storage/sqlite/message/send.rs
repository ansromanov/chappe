//! The SQL of sending: what routing and the budgets read, rejections and the steward's
//! notices, the noise numbers, and the threads and direct messages of the owner.

use rusqlite::{Connection, OptionalExtension, params};

use super::messages_where;
use crate::chat::Message;
use crate::message::Kind;
use crate::messaging::ThreadState;
use crate::storage::{
    AnsweredAsk, AskRecord, BudgetFacts, BudgetQuery, Rejection, SentCounts, StewardFacts,
    StewardNotice,
};

fn exists(conn: &Connection, sql: &str, args: impl rusqlite::Params) -> rusqlite::Result<bool> {
    Ok(conn.query_row(sql, args, |_| Ok(())).optional()?.is_some())
}

pub(super) fn topic_exists(
    conn: &Connection,
    project: &str,
    topic: &str,
) -> rusqlite::Result<bool> {
    exists(
        conn,
        "SELECT 1 FROM topics WHERE project = ?1 AND name = ?2",
        params![project, topic],
    )
}

pub(super) fn project_exists(conn: &Connection, project: &str) -> rusqlite::Result<bool> {
    exists(conn, "SELECT 1 FROM projects WHERE name = ?1", [project])
}

pub(super) fn ask_record(conn: &Connection, id: i64) -> rusqlite::Result<Option<AskRecord>> {
    conn.query_row(
        "SELECT kind, sender, to_handle, project, topic, reply_by, wait,
                EXISTS (SELECT 1 FROM messages a WHERE a.answers = m.id)
         FROM messages m WHERE id = ?1",
        [id],
        |r| {
            let kind: String = r.get(0)?;
            Ok(AskRecord {
                kind: Kind::parse(&kind).ok_or(rusqlite::Error::InvalidColumnType(
                    0,
                    "kind".into(),
                    rusqlite::types::Type::Text,
                ))?,
                sender: r.get(1)?,
                to_handle: r.get(2)?,
                project: r.get(3)?,
                topic: r.get(4)?,
                reply_by: r.get(5)?,
                wait: r.get(6)?,
                answered: r.get(7)?,
            })
        },
    )
    .optional()
}

fn count(conn: &Connection, sql: &str, args: impl rusqlite::Params) -> rusqlite::Result<i64> {
    conn.query_row(sql, args, |r| r.get(0))
}

pub(super) fn budget_facts(
    conn: &Connection,
    q: &BudgetQuery<'_>,
) -> rusqlite::Result<BudgetFacts> {
    let duplicate = count(
        conn,
        "SELECT COUNT(*) FROM messages WHERE sender = ?1 AND target = ?2 AND text = ?3 AND created_at > ?4",
        params![q.sender, q.target, q.text, q.duplicate_since],
    )? > 0;
    let (sent_in_hour, oldest_in_hour) = conn.query_row(
        "SELECT COUNT(*), MIN(created_at) FROM messages WHERE sender = ?1 AND created_at > ?2",
        params![q.sender, q.hour_since],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let asks_in_hour = count(
        conn,
        "SELECT COUNT(*) FROM messages WHERE sender = ?1 AND kind = 'ask' AND created_at > ?2",
        params![q.sender, q.hour_since],
    )?;
    let announced_in_day = count(
        conn,
        "SELECT COUNT(*) FROM messages WHERE sender = ?1 AND kind = 'announce' AND project = ?2 AND topic = ?3 AND created_at > ?4",
        params![q.sender, q.project, q.topic, q.day_since],
    )?;
    let pair = match q.peer {
        Some(peer) => count(
            conn,
            "SELECT COUNT(*) FROM messages
             WHERE project = ?1 AND topic = ?2 AND kind IN ('ask', 'answer', 'notice')
               AND ((sender = ?3 AND to_handle = ?4) OR (sender = ?4 AND to_handle = ?3))
               AND id > COALESCE((SELECT MAX(id) FROM messages WHERE project = ?1 AND topic = ?2 AND sender = 'owner'), 0)",
            params![q.project, q.topic, q.sender, peer],
        )?,
        None => 0,
    };
    Ok(BudgetFacts {
        duplicate,
        sent_in_hour,
        oldest_in_hour,
        asks_in_hour,
        announced_in_day,
        pair,
        agent_run: agent_run(conn, q.project, q.topic)?,
    })
}

/// Messages of agents (not stewards) in a topic since the last message of the owner.
pub(crate) fn agent_run(conn: &Connection, project: &str, topic: &str) -> rusqlite::Result<i64> {
    count(
        conn,
        "SELECT COUNT(*) FROM messages
         WHERE project = ?1 AND topic = ?2 AND sender != 'owner'
           AND sender NOT IN (SELECT handle FROM sessions WHERE steward = 1)
           AND id > COALESCE((SELECT MAX(id) FROM messages WHERE project = ?1 AND topic = ?2 AND sender = 'owner'), 0)",
        params![project, topic],
    )
}

pub(super) fn add_rejection(conn: &Connection, r: &Rejection<'_>) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO rejections (at, sender, project, kind, reason) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![r.at, r.sender, r.project, r.kind.as_str(), r.reason],
    )?;
    Ok(())
}

pub(super) fn steward_facts(
    conn: &Connection,
    n: &StewardNotice<'_>,
    since: i64,
) -> rusqlite::Result<StewardFacts> {
    let told_at = conn
        .query_row(
            "SELECT at FROM steward_notices WHERE agent = ?1 AND pull = ?2 AND head = ?3 AND reason = ?4",
            params![n.agent, n.pull, n.head, n.reason],
            |r| r.get(0),
        )
        .optional()?;
    let in_hour = count(
        conn,
        "SELECT COUNT(*) FROM steward_notices WHERE agent = ?1 AND at > ?2",
        params![n.agent, since],
    )?;
    Ok(StewardFacts { told_at, in_hour })
}

pub(super) fn steward_notices_of(
    conn: &Connection,
    pull: &str,
) -> rusqlite::Result<Vec<(i64, String)>> {
    let mut stmt = conn.prepare(
        "SELECT message_id, head FROM steward_notices WHERE pull = ?1 ORDER BY message_id",
    )?;
    stmt.query_map([pull], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect()
}

pub(super) fn record_steward_notice(
    conn: &Connection,
    n: &StewardNotice<'_>,
    message_id: i64,
    now: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO steward_notices (agent, pull, head, reason, message_id, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![n.agent, n.pull, n.head, n.reason, message_id, now],
    )?;
    Ok(())
}

pub(super) fn answered_asks(conn: &Connection, since: i64) -> rusqlite::Result<Vec<AnsweredAsk>> {
    let mut stmt = conn.prepare(
        "SELECT q.id, q.text, a.text FROM messages q JOIN messages a ON a.answers = q.id
         WHERE q.kind = 'ask' AND q.created_at > ?1 ORDER BY q.id DESC LIMIT 300",
    )?;
    stmt.query_map([since], |r| {
        Ok(AnsweredAsk {
            id: r.get(0)?,
            question: r.get(1)?,
            answer: r.get(2)?,
        })
    })?
    .collect()
}

pub(super) fn answer_times(conn: &Connection, since: i64) -> rusqlite::Result<Vec<Option<i64>>> {
    let mut stmt = conn.prepare(
        "SELECT (SELECT MIN(a.created_at) FROM messages a WHERE a.answers = m.id) - m.created_at
         FROM messages m WHERE m.kind = 'ask' AND m.from_project IS NOT NULL AND m.created_at > ?1",
    )?;
    stmt.query_map([since], |r| r.get(0))?.collect()
}

pub(super) fn sent_counts(conn: &Connection, since: i64) -> rusqlite::Result<Vec<SentCounts>> {
    let mut stmt = conn.prepare(
        "SELECT m.from_project, COUNT(*), SUM(m.kind = 'ask'),
                SUM(m.kind = 'ask' AND EXISTS (SELECT 1 FROM messages a WHERE a.answers = m.id))
         FROM messages m WHERE m.from_project IS NOT NULL AND m.created_at > ?1
         GROUP BY m.from_project ORDER BY m.from_project",
    )?;
    stmt.query_map([since], |r| {
        Ok(SentCounts {
            project: r.get(0)?,
            sent: r.get(1)?,
            asks: r.get(2)?,
            answered: r.get(3)?,
        })
    })?
    .collect()
}

pub(super) fn rejection_counts(
    conn: &Connection,
    since: i64,
) -> rusqlite::Result<Vec<(String, i64)>> {
    let mut stmt = conn.prepare(
        "SELECT project, COUNT(*) FROM rejections WHERE at > ?1 GROUP BY project ORDER BY project",
    )?;
    stmt.query_map([since], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect()
}

pub(super) fn dm_messages(
    conn: &Connection,
    handle: &str,
    limit: usize,
) -> rusqlite::Result<Vec<Message>> {
    messages_where(
        conn,
        "(sender = ?1 AND target = 'owner') OR (sender = 'owner' AND to_handle = ?1)",
        &[&handle],
        limit,
    )
}

pub(super) fn session_messages(
    conn: &Connection,
    handle: &str,
    limit: usize,
) -> rusqlite::Result<Vec<Message>> {
    messages_where(
        conn,
        "sender = ?1 OR (sender = 'owner' AND to_handle = ?1)",
        &[&handle],
        limit,
    )
}

pub(super) fn thread_root(conn: &Connection, id: i64) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT COALESCE(reply_to, id) FROM messages WHERE id = ?1",
        [id],
        |r| r.get(0),
    )
    .optional()
}

pub(super) fn thread_state(conn: &Connection, root: i64) -> rusqlite::Result<ThreadState> {
    let s: Option<String> = conn
        .query_row(
            "SELECT state FROM threads WHERE root_id = ?1",
            [root],
            |r| r.get(0),
        )
        .optional()?;
    Ok(s.as_deref()
        .and_then(ThreadState::parse)
        .unwrap_or(ThreadState::Open))
}

pub(super) fn thread_messages(
    conn: &Connection,
    root: i64,
    limit: usize,
) -> rusqlite::Result<Vec<Message>> {
    // The root has the lowest id: keep it and the newest `limit - 1` replies.
    let replies = limit.saturating_sub(1);
    messages_where(
        conn,
        &format!(
            "id = ?1 OR id IN (SELECT id FROM messages WHERE reply_to = ?1 ORDER BY id DESC LIMIT {replies})"
        ),
        &[&root],
        limit,
    )
}

pub(super) fn set_thread_state(
    conn: &Connection,
    root: i64,
    state: ThreadState,
    now: i64,
) -> rusqlite::Result<()> {
    if state == ThreadState::Open {
        conn.execute("DELETE FROM threads WHERE root_id = ?1", [root])?;
    } else {
        conn.execute(
            "INSERT INTO threads (root_id, state, at) VALUES (?1, ?2, ?3)
             ON CONFLICT (root_id) DO UPDATE SET state = excluded.state, at = excluded.at",
            params![root, state.as_str(), now],
        )?;
    }
    Ok(())
}
