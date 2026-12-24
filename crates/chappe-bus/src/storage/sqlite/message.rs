//! The SQL of the messaging area: projects, topics, messages, deliveries and notes. Each
//! function runs on a connection or an open transaction; one blanket impl over [`OnConn`]
//! exposes them as [`MessageStore`] for both `Sqlite` and `SqliteTx`.

use rusqlite::{Connection, OptionalExtension, Row, ToSql, params};

use super::OnConn;
use crate::chat::{AskInfo, Message, TopicInfo};
use crate::message::{GENERAL, Kind};
use crate::messaging::{
    CLOSE_ASKS_WITHIN, HAND_LEASE, ThreadState, closed_ask_note, gives_up_unseen, unseen_ask_note,
};
use crate::storage::{
    AnsweredAsk, AskRecord, BudgetFacts, BudgetQuery, MessageStore, NewRecord, QueuedMessage,
    Rejection, SentCounts, StewardFacts, StewardNotice, TopicFacts,
};
use crate::store::Result;

mod send;

/// Makes sure the project and its `general` and `events` topics exist.
fn ensure_project(conn: &Connection, project: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO projects (name) VALUES (?1)",
        [project],
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO topics (project, name, about, created_by, created_at)
         VALUES (?1, ?2, 'Project-wide topic, open to everyone', 'system', 0)",
        params![project, GENERAL],
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO topics (project, name, about, created_by, created_at)
         VALUES (?1, 'events', 'Forge events: leases, red main, releases, daily summary', 'system', 0)",
        [project],
    )?;
    Ok(())
}

fn topics(conn: &Connection) -> rusqlite::Result<Vec<(String, TopicInfo)>> {
    let mut stmt = conn.prepare(
        "SELECT t.project, t.name, t.about, COUNT(m.id), MAX(m.created_at),
                COALESCE(SUM(m.sender != 'owner' AND (m.kind = 'owner' OR m.target = 'owner')
                             AND m.id > COALESCE(r.last_id, 0)), 0)
         FROM topics t
         LEFT JOIN messages m ON m.project = t.project AND m.topic = t.name
         LEFT JOIN owner_reads r ON r.project = t.project AND r.topic = t.name
         GROUP BY t.project, t.name
         ORDER BY t.project <> 'all', t.project, t.name <> 'general', t.name",
    )?;
    stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            TopicInfo {
                name: row.get(1)?,
                about: row.get(2)?,
                messages: row.get(3)?,
                last_at: row.get(4)?,
                unread: row.get(5)?,
            },
        ))
    })?
    .collect()
}

fn topic(conn: &Connection, project: &str, name: &str) -> rusqlite::Result<Option<TopicInfo>> {
    conn.query_row(
        "SELECT t.name, t.about, COUNT(m.id), MAX(m.created_at)
         FROM topics t LEFT JOIN messages m ON m.project = t.project AND m.topic = t.name
         WHERE t.project = ?1 AND t.name = ?2 GROUP BY t.name",
        params![project, name],
        |row| {
            Ok(TopicInfo {
                name: row.get(0)?,
                about: row.get(1)?,
                messages: row.get(2)?,
                last_at: row.get(3)?,
                unread: 0,
            })
        },
    )
    .optional()
}

fn topic_facts(
    conn: &Connection,
    project: &str,
    name: &str,
    created_by: &str,
    since: i64,
) -> rusqlite::Result<TopicFacts> {
    let project_exists = conn
        .query_row("SELECT 1 FROM projects WHERE name = ?1", [project], |_| {
            Ok(())
        })
        .optional()?
        .is_some();
    let exists = conn
        .query_row(
            "SELECT 1 FROM topics WHERE project = ?1 AND name = ?2",
            params![project, name],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    let created_lately = conn.query_row(
        "SELECT COUNT(*) FROM topics WHERE created_by = ?1 AND created_at > ?2",
        params![created_by, since],
        |r| r.get(0),
    )?;
    let in_project = conn.query_row(
        "SELECT COUNT(*) FROM topics WHERE project = ?1",
        [project],
        |r| r.get(0),
    )?;
    Ok(TopicFacts {
        project_exists,
        exists,
        created_lately,
        in_project,
    })
}

fn add_topic(
    conn: &Connection,
    project: &str,
    name: &str,
    about: Option<&str>,
    created_by: &str,
    now: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO topics (project, name, about, created_by, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![project, name, about, created_by, now],
    )?;
    Ok(())
}

fn mark_read(conn: &Connection, project: &str, topic: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO owner_reads (project, topic, last_id)
         SELECT ?1, ?2, COALESCE(MAX(id), 0) FROM messages WHERE project = ?1 AND topic = ?2
         ON CONFLICT (project, topic) DO UPDATE SET last_id = MAX(last_id, excluded.last_id)",
        params![project, topic],
    )?;
    Ok(())
}

fn add_message(conn: &Connection, n: &NewRecord<'_>) -> rusqlite::Result<i64> {
    conn.execute(
        "INSERT INTO messages (project, topic, sender, kind, text, created_at, target, to_handle,
                               reply_by, answers, from_project, wait, sender_name, reply_to,
                               route, meant_for, wakes)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
        params![
            n.project,
            n.topic,
            n.sender,
            n.kind.stored(),
            n.text,
            n.created_at,
            n.target,
            n.to_handle,
            n.reply_by,
            n.answers,
            n.from_project,
            n.wait,
            n.sender_name,
            n.reply_to,
            n.route,
            n.meant_for,
            n.wakes
        ],
    )?;
    let id = conn.last_insert_rowid();
    conn.execute(
        crate::storage::usage_sql::COUNT_BUS,
        params![n.sender, n.created_at, n.to_handle],
    )?;
    Ok(id)
}

fn message_place(conn: &Connection, id: i64) -> rusqlite::Result<Option<(String, String)>> {
    conn.query_row(
        "SELECT project, topic FROM messages WHERE id = ?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
}

/// The last `limit` messages that match `cond` (SQL on `messages`, with `?1...` for `args`),
/// oldest first.
fn messages_where(
    conn: &Connection,
    cond: &str,
    args: &[&dyn ToSql],
    limit: usize,
) -> rusqlite::Result<Vec<Message>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT id, project, topic, sender, kind, text, created_at, target, sender_name,
                (SELECT d.state FROM deliveries d WHERE d.message_id = x.id LIMIT 1),
                (SELECT d.delivered_at FROM deliveries d WHERE d.message_id = x.id LIMIT 1),
                (SELECT a.created_at FROM messages a WHERE a.answers = x.id LIMIT 1),
                reply_by, answers, reply_to, to_handle, route, meant_for
         FROM (
             SELECT * FROM messages WHERE {cond} ORDER BY id DESC LIMIT {limit}
         ) x ORDER BY id"
    ))?;
    stmt.query_map(args, |row| {
        let kind: String = row.get(4)?;
        Ok(Message {
            id: row.get(0)?,
            project: row.get(1)?,
            topic: row.get(2)?,
            sender: row.get(3)?,
            kind: Kind::parse(&kind).ok_or(rusqlite::Error::InvalidColumnType(
                4,
                "kind".into(),
                rusqlite::types::Type::Text,
            ))?,
            text: row.get(5)?,
            created_at: row.get(6)?,
            target: row.get(7)?,
            sender_name: row.get(8)?,
            ask: (kind == "ask")
                .then(|| -> rusqlite::Result<AskInfo> {
                    Ok(AskInfo {
                        delivery: row.get(9)?,
                        delivered_at: row.get(10)?,
                        answered_at: row.get(11)?,
                        reply_by: row.get(12)?,
                    })
                })
                .transpose()?,
            answers: row.get(13)?,
            reply_to: row.get(14)?,
            to_handle: row.get(15)?,
            route: row
                .get::<_, Option<String>>(16)?
                .as_deref()
                .and_then(crate::messaging::BranchRoute::parse),
            meant_for: row.get(17)?,
        })
    })?
    .collect()
}

fn recent_messages(
    conn: &Connection,
    project: &str,
    topic: &str,
    limit: usize,
) -> rusqlite::Result<Vec<Message>> {
    messages_where(
        conn,
        "project = ?1 AND topic = ?2
         AND COALESCE(reply_to, id) NOT IN (SELECT root_id FROM threads WHERE state = 'archived')",
        &[&project, &topic],
        limit,
    )
}

fn sent_ask(conn: &Connection, handle: &str, id: i64) -> rusqlite::Result<Option<Message>> {
    Ok(messages_where(
        conn,
        "sender = ?1 AND id = ?2 AND kind = 'ask'",
        &[&handle, &id],
        1,
    )?
    .into_iter()
    .next())
}

fn queue_message(conn: &Connection, id: i64, handles: &[String]) -> rusqlite::Result<()> {
    for handle in handles {
        conn.execute(
            "INSERT OR IGNORE INTO deliveries (message_id, handle, state) VALUES (?1, ?2, 'queued')",
            params![id, handle],
        )?;
    }
    Ok(())
}

fn queue_role_messages(
    conn: &Connection,
    handle: &str,
    project: Option<&str>,
    role: &str,
    now: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO deliveries (message_id, handle, state)
         SELECT m.id, ?1, 'queued' FROM messages m
         WHERE m.target = ?2 AND m.created_at >= ?3 AND m.sender <> ?1
           AND (?4 IS NULL OR m.project = ?4)
           AND NOT EXISTS (SELECT 1 FROM deliveries d WHERE d.message_id = m.id)",
        params![
            handle,
            format!("@{role}"),
            now - crate::policy::globals::queue_ttl(),
            project
        ],
    )?;
    Ok(())
}

fn delivery_handles(conn: &Connection, id: i64) -> rusqlite::Result<Vec<String>> {
    let mut stmt =
        conn.prepare("SELECT handle FROM deliveries WHERE message_id = ?1 ORDER BY handle")?;
    stmt.query_map([id], |r| r.get(0))?.collect()
}

const QUEUED_COLUMNS: &str =
    "m.id, m.kind, m.sender, m.sender_name, s.tool, s.machine, m.project, m.topic, m.text,
     m.created_at, m.reply_by,
     m.kind = 'answer' AND EXISTS (SELECT 1 FROM messages q WHERE q.id = m.answers AND q.wait = 1),
     EXISTS (SELECT 1 FROM pull_offers o WHERE o.message_id = m.id
             AND o.taken_by IS NULL AND o.fell_back_at IS NULL), m.wakes, COALESCE(m.route = 'kept', 0)";

fn row_to_queued(r: &Row<'_>, at: usize) -> rusqlite::Result<QueuedMessage> {
    let kind: String = r.get(at + 1)?;
    let tool: Option<String> = r.get(at + 4)?;
    let machine: Option<String> = r.get(at + 5)?;
    Ok(QueuedMessage {
        id: r.get(at)?,
        kind: Kind::parse(&kind).ok_or(rusqlite::Error::InvalidColumnType(
            at + 1,
            "kind".into(),
            rusqlite::types::Type::Text,
        ))?,
        sender: r.get(at + 2)?,
        sender_name: r.get(at + 3)?,
        agent: tool.zip(machine).map(|(t, m)| format!("{t}@{m}")),
        project: r.get(at + 6)?,
        topic: r.get(at + 7)?,
        text: r.get(at + 8)?,
        created_at: r.get(at + 9)?,
        reply_by: r.get(at + 10)?,
        answers_waiting_ask: r.get(at + 11)?,
        open_offer: r.get(at + 12)?,
        wakes: r.get(at + 13)?,
        kept: r.get(at + 14)?,
    })
}

fn queued(conn: &Connection, handle: &str) -> rusqlite::Result<Vec<QueuedMessage>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {QUEUED_COLUMNS}
         FROM deliveries d JOIN messages m ON m.id = d.message_id LEFT JOIN sessions s ON s.handle = m.sender
         WHERE d.handle = ?1 AND d.state = 'queued' ORDER BY m.id"
    ))?;
    stmt.query_map([handle], |r| row_to_queued(r, 0))?.collect()
}

fn queued_on(conn: &Connection, machine: &str) -> rusqlite::Result<Vec<(String, QueuedMessage)>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT r.handle, {QUEUED_COLUMNS}
         FROM deliveries d JOIN messages m ON m.id = d.message_id
         JOIN sessions r ON r.handle = d.handle
         LEFT JOIN sessions s ON s.handle = m.sender
         WHERE d.state = 'queued' AND r.machine = ?1
         ORDER BY r.handle, m.id"
    ))?;
    stmt.query_map([machine], |r| Ok((r.get(0)?, row_to_queued(r, 1)?)))?
        .collect()
}

fn leave_note(conn: &Connection, handle: &str, text: &str, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO notes (handle, text, created_at) VALUES (?1, ?2, ?3)",
        params![handle, text, now],
    )?;
    Ok(())
}

fn mark_ask_told(conn: &Connection, message_id: i64, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO ask_closed (message_id, at) VALUES (?1, ?2)",
        params![message_id, now],
    )?;
    Ok(())
}

fn mark_delivered(conn: &Connection, handle: &str, ids: &[i64], now: i64) -> rusqlite::Result<()> {
    for m in ids {
        conn.execute(
            "UPDATE deliveries SET state = 'delivered', delivered_at = ?3
             WHERE message_id = ?1 AND handle = ?2 AND state = 'queued'",
            params![m, handle, now],
        )?;
    }
    Ok(())
}

fn hand_over(conn: &Connection, handle: &str, ids: &[i64], now: i64) -> rusqlite::Result<()> {
    for id in ids {
        conn.execute(
            "UPDATE deliveries SET state = 'handed', handed_at = ?3, hands = hands + 1 WHERE message_id = ?1 AND handle = ?2",
            params![id, handle, now],
        )?;
    }
    Ok(())
}

fn settle_handed(
    conn: &Connection,
    handle: &str,
    ids: &[i64],
    now: i64,
) -> rusqlite::Result<usize> {
    let mut settled = 0;
    for id in ids {
        settled += conn.execute(
            "UPDATE deliveries SET state = 'delivered', delivered_at = ?3
             WHERE message_id = ?1 AND handle = ?2 AND state = 'handed'",
            params![id, handle, now],
        )?;
    }
    Ok(settled)
}

fn last_delivered(conn: &Connection, handle: &str) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT MAX(delivered_at) FROM deliveries WHERE handle = ?1",
        [handle],
        |r| r.get(0),
    )
}

/// A handover the hook never acknowledged was lost with it: back to the queue, unless it is
/// an ask handed twice already ([`gives_up_unseen`]): that one is given up and its sender
/// told. Says how many deliveries changed; `only` limits it to one session's.
fn lapse_handed(conn: &Connection, only: Option<&str>, now: i64) -> rusqlite::Result<usize> {
    let mut stmt = conn.prepare(
        "SELECT d.message_id, d.handle, d.hands, m.kind, m.sender, COALESCE(m.to_handle, m.target, d.handle)
         FROM deliveries d JOIN messages m ON m.id = d.message_id
         WHERE d.state = 'handed' AND d.handed_at <= ?1 AND (?2 IS NULL OR d.handle = ?2)",
    )?;
    let lapsed = stmt
        .query_map(params![now - HAND_LEASE, only], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, handle, hands, kind, sender, to) in &lapsed {
        let unseen = Kind::ALL
            .into_iter()
            .find(|k| k.stored() == kind)
            .is_some_and(|k| gives_up_unseen(k, *hands));
        let state = if unseen { "expired" } else { "queued" };
        conn.execute(
            "UPDATE deliveries SET state = ?3, handed_at = NULL WHERE message_id = ?1 AND handle = ?2",
            params![id, handle, state],
        )?;
        if unseen {
            leave_note(conn, sender, &unseen_ask_note(*id, to), now)?;
        }
    }
    Ok(lapsed.len())
}

/// Drops what nobody read in time: an ask the sender stopped waiting for, and
/// anything older than a day.
fn expire_queue(conn: &Connection, handle: &str, now: i64) -> rusqlite::Result<()> {
    lapse_handed(conn, Some(handle), now)?;
    conn.execute(
        "UPDATE deliveries SET state = 'expired'
         WHERE handle = ?1 AND state = 'queued' AND message_id IN (
             SELECT id FROM messages WHERE (reply_by IS NOT NULL AND reply_by < ?2) OR created_at < ?3)",
        params![handle, now, now - crate::policy::globals::queue_ttl()],
    )?;
    Ok(())
}

fn drop_queued(conn: &Connection, handle: &str, ids: &[i64]) -> rusqlite::Result<()> {
    for id in ids {
        conn.execute(
            "UPDATE deliveries SET state = 'expired'
             WHERE message_id = ?1 AND handle = ?2 AND state = 'queued'",
            params![id, handle],
        )?;
    }
    Ok(())
}

fn sweep_queue(conn: &Connection, now: i64) -> rusqlite::Result<usize> {
    let back = lapse_handed(conn, None, now)?;
    let expired = conn.execute(
        "UPDATE deliveries SET state = 'expired'
         WHERE state = 'queued' AND message_id IN (
             SELECT id FROM messages WHERE (reply_by IS NOT NULL AND reply_by < ?1) OR created_at < ?2)",
        params![now, now - crate::policy::globals::queue_ttl()],
    )?;
    Ok(back + expired)
}

/// Asks of `handle` whose time ran out without an answer are closed, once, and
/// the sender finds one note about each in its inbox: silence of the other side
/// is not left for the sender to guess. Only recent asks count.
fn close_unanswered(conn: &Connection, handle: &str, now: i64) -> rusqlite::Result<()> {
    let mut stmt = conn.prepare(
        "SELECT m.id, COALESCE(m.to_handle, m.target, '?'), m.reply_by,
                COALESCE((SELECT d.state FROM deliveries d WHERE d.message_id = m.id LIMIT 1), 'queued')
         FROM messages m
         WHERE m.sender = ?1 AND m.kind = 'ask' AND m.reply_by < ?2 AND m.reply_by > ?3
           AND NOT EXISTS (SELECT 1 FROM messages a WHERE a.answers = m.id)
           AND NOT EXISTS (SELECT 1 FROM ask_closed c WHERE c.message_id = m.id)",
    )?;
    let due = stmt
        .query_map(params![handle, now, now - CLOSE_ASKS_WITHIN], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, to, reply_by, delivery) in due {
        let text = closed_ask_note(id, &to, reply_by, delivery == "delivered");
        conn.execute(
            "INSERT INTO ask_closed (message_id, at) VALUES (?1, ?2)",
            params![id, now],
        )?;
        leave_note(conn, handle, &text, now)?;
    }
    Ok(())
}

/// The notes the service left for the session, marked as read.
fn take_notes(conn: &Connection, handle: &str, now: i64) -> rusqlite::Result<Vec<String>> {
    close_unanswered(conn, handle, now)?;
    let mut stmt = conn.prepare(
        "SELECT id, text FROM notes WHERE handle = ?1 AND delivered_at IS NULL ORDER BY id",
    )?;
    let rows = stmt
        .query_map([handle], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, _) in &rows {
        conn.execute(
            "UPDATE notes SET delivered_at = ?2 WHERE id = ?1",
            params![id, now],
        )?;
    }
    Ok(rows.into_iter().map(|(_, text)| text).collect())
}

impl<T: OnConn> MessageStore for T {
    fn ensure_project(&self, project: &str) -> Result<()> {
        self.in_tx(|c| ensure_project(c, project))
    }
    fn topics(&self) -> Result<Vec<(String, TopicInfo)>> {
        self.on(topics)
    }
    fn topic(&self, project: &str, name: &str) -> Result<Option<TopicInfo>> {
        self.on(|c| topic(c, project, name))
    }
    fn topic_facts(
        &self,
        project: &str,
        name: &str,
        created_by: &str,
        since: i64,
    ) -> Result<TopicFacts> {
        self.in_tx(|c| topic_facts(c, project, name, created_by, since))
    }
    fn add_topic(
        &self,
        project: &str,
        name: &str,
        about: Option<&str>,
        created_by: &str,
        now: i64,
    ) -> Result<()> {
        self.on(|c| add_topic(c, project, name, about, created_by, now))
    }
    fn mark_read(&self, project: &str, topic: &str) -> Result<()> {
        self.on(|c| mark_read(c, project, topic))
    }
    fn add_message(&self, new: &NewRecord<'_>) -> Result<i64> {
        self.on(|c| add_message(c, new))
    }
    fn message_place(&self, id: i64) -> Result<Option<(String, String)>> {
        self.on(|c| message_place(c, id))
    }
    fn recent_messages(&self, project: &str, topic: &str, limit: usize) -> Result<Vec<Message>> {
        self.on(|c| recent_messages(c, project, topic, limit))
    }
    fn queue_message(&self, id: i64, handles: &[String]) -> Result<()> {
        self.in_tx(|c| queue_message(c, id, handles))
    }
    fn queue_role_messages(
        &self,
        handle: &str,
        project: Option<&str>,
        role: &str,
        now: i64,
    ) -> Result<()> {
        self.in_tx(|c| queue_role_messages(c, handle, project, role, now))
    }
    fn delivery_handles(&self, id: i64) -> Result<Vec<String>> {
        self.on(|c| delivery_handles(c, id))
    }
    fn queued(&self, handle: &str) -> Result<Vec<QueuedMessage>> {
        self.on(|c| queued(c, handle))
    }
    fn queued_on(&self, machine: &str) -> Result<Vec<(String, QueuedMessage)>> {
        self.on(|c| queued_on(c, machine))
    }
    fn last_delivered(&self, handle: &str) -> Result<Option<i64>> {
        self.on(|c| last_delivered(c, handle))
    }
    fn drop_queued(&self, handle: &str, ids: &[i64]) -> Result<()> {
        self.in_tx(|c| drop_queued(c, handle, ids))
    }
    fn expire_queue(&self, handle: &str, now: i64) -> Result<()> {
        self.in_tx(|c| expire_queue(c, handle, now))
    }
    fn sweep_queue(&self, now: i64) -> Result<usize> {
        self.in_tx(|c| sweep_queue(c, now))
    }
    fn take_notes(&self, handle: &str, now: i64) -> Result<Vec<String>> {
        self.in_tx(|c| take_notes(c, handle, now))
    }
    fn leave_note(&self, handle: &str, text: &str, now: i64) -> Result<()> {
        self.on(|c| leave_note(c, handle, text, now))
    }
    fn mark_ask_told(&self, message_id: i64, now: i64) -> Result<()> {
        self.on(|c| mark_ask_told(c, message_id, now))
    }
    fn mark_delivered(&self, handle: &str, ids: &[i64], now: i64) -> Result<()> {
        self.in_tx(|c| mark_delivered(c, handle, ids, now))
    }
    fn hand_over(&self, handle: &str, ids: &[i64], now: i64) -> Result<()> {
        self.in_tx(|c| hand_over(c, handle, ids, now))
    }
    fn settle_handed(&self, handle: &str, ids: &[i64], now: i64) -> Result<usize> {
        self.in_tx(|c| settle_handed(c, handle, ids, now))
    }
    fn topic_exists(&self, project: &str, topic: &str) -> Result<bool> {
        self.on(|c| send::topic_exists(c, project, topic))
    }
    fn project_exists(&self, project: &str) -> Result<bool> {
        self.on(|c| send::project_exists(c, project))
    }
    fn ask_record(&self, id: i64) -> Result<Option<AskRecord>> {
        self.on(|c| send::ask_record(c, id))
    }
    fn budget_facts(&self, q: &BudgetQuery<'_>) -> Result<BudgetFacts> {
        self.in_tx(|c| send::budget_facts(c, q))
    }
    fn add_rejection(&self, r: &Rejection<'_>) -> Result<()> {
        self.on(|c| send::add_rejection(c, r))
    }
    fn steward_facts(&self, notice: &StewardNotice<'_>, since: i64) -> Result<StewardFacts> {
        self.in_tx(|c| send::steward_facts(c, notice, since))
    }
    fn steward_notices_of(&self, pull: &str) -> Result<Vec<(i64, String)>> {
        self.on(|c| send::steward_notices_of(c, pull))
    }
    fn record_steward_notice(
        &self,
        notice: &StewardNotice<'_>,
        message_id: i64,
        now: i64,
    ) -> Result<()> {
        self.on(|c| send::record_steward_notice(c, notice, message_id, now))
    }
    fn answered_asks(&self, since: i64) -> Result<Vec<AnsweredAsk>> {
        self.on(|c| send::answered_asks(c, since))
    }
    fn answer_times(&self, since: i64) -> Result<Vec<Option<i64>>> {
        self.on(|c| send::answer_times(c, since))
    }
    fn sent_counts(&self, since: i64) -> Result<Vec<SentCounts>> {
        self.on(|c| send::sent_counts(c, since))
    }
    fn rejection_counts(&self, since: i64) -> Result<Vec<(String, i64)>> {
        self.on(|c| send::rejection_counts(c, since))
    }
    fn dm_messages(&self, handle: &str, limit: usize) -> Result<Vec<Message>> {
        self.on(|c| send::dm_messages(c, handle, limit))
    }
    fn session_messages(&self, handle: &str, limit: usize) -> Result<Vec<Message>> {
        self.on(|c| send::session_messages(c, handle, limit))
    }
    fn sent_ask(&self, handle: &str, id: i64) -> Result<Option<Message>> {
        self.on(|c| sent_ask(c, handle, id))
    }
    fn thread_root(&self, id: i64) -> Result<Option<i64>> {
        self.on(|c| send::thread_root(c, id))
    }
    fn thread_state(&self, root: i64) -> Result<ThreadState> {
        self.on(|c| send::thread_state(c, root))
    }
    fn thread_messages(&self, root: i64, limit: usize) -> Result<Vec<Message>> {
        self.on(|c| send::thread_messages(c, root, limit))
    }
    fn set_thread_state(&self, root: i64, state: ThreadState, now: i64) -> Result<()> {
        self.on(|c| send::set_thread_state(c, root, state, now))
    }
}
