//! The SQL of the messaging area on PostgreSQL: projects, topics, messages, deliveries and
//! notes. Each function runs on the connection, in a transaction of its own or the open one
//! of `atomic`; [`on_both!`] exposes them as [`MessageStore`] for `Postgres` and
//! `PostgresTx`.
//!
//! Where SQLite counts with `SUM` of a comparison, this counts with `COUNT(*) FILTER`, which
//! is a `BIGINT` (a `SUM` of `BIGINT` is a `NUMERIC` here). Text is sorted with `COLLATE "C"`,
//! the byte order SQLite uses, and every list has an `ORDER BY` of its own.

use std::error::Error;

use postgres::types::{FromSql, ToSql, Type};
use postgres::{Client, Row};

use super::{OnClient, on_both};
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
use send::{OwnedBudgetQuery, OwnedNotice, OwnedRejection};

/// A kind of message read from its text; a text that is not a kind is an error of the row,
/// not a panic on the connection thread.
pub(super) struct KindColumn(pub(super) Kind);

impl<'a> FromSql<'a> for KindColumn {
    fn from_sql(
        ty: &Type,
        raw: &'a [u8],
    ) -> std::result::Result<Self, Box<dyn Error + Sync + Send>> {
        let text = <&str>::from_sql(ty, raw)?;
        Kind::parse(text)
            .map(KindColumn)
            .ok_or_else(|| format!("not a kind of message: {text:?}").into())
    }

    fn accepts(ty: &Type) -> bool {
        <&str as FromSql>::accepts(ty)
    }
}

/// Makes sure the project and its `general` and `events` topics exist.
fn ensure_project(c: &mut Client, project: &str) -> Result<()> {
    c.execute(
        "INSERT INTO projects (name) VALUES ($1) ON CONFLICT DO NOTHING",
        &[&project],
    )?;
    c.execute(
        "INSERT INTO topics (project, name, about, created_by, created_at)
         VALUES ($1, $2, 'Project-wide topic, open to everyone', 'system', 0)
         ON CONFLICT DO NOTHING",
        &[&project, &GENERAL],
    )?;
    c.execute(
        "INSERT INTO topics (project, name, about, created_by, created_at)
         VALUES ($1, 'events', 'Forge events: leases, red main, releases, daily summary', 'system', 0)
         ON CONFLICT DO NOTHING",
        &[&project],
    )?;
    Ok(())
}

fn topics(c: &mut Client) -> Result<Vec<(String, TopicInfo)>> {
    c.query(
        "SELECT t.project, t.name, t.about, COUNT(m.id), MAX(m.created_at),
                COUNT(m.id) FILTER (WHERE m.sender <> 'owner' AND m.id > COALESCE(r.last_id, 0))
         FROM topics t
         LEFT JOIN messages m ON m.project = t.project AND m.topic = t.name
         LEFT JOIN owner_reads r ON r.project = t.project AND r.topic = t.name
         GROUP BY t.project, t.name
         ORDER BY t.project <> 'all', t.project COLLATE \"C\", t.name <> 'general',
                  t.name COLLATE \"C\"",
        &[],
    )?
    .iter()
    .map(|r| {
        Ok((
            r.try_get(0)?,
            TopicInfo {
                name: r.try_get(1)?,
                about: r.try_get(2)?,
                messages: r.try_get(3)?,
                last_at: r.try_get(4)?,
                unread: r.try_get(5)?,
            },
        ))
    })
    .collect()
}

fn topic(c: &mut Client, project: &str, name: &str) -> Result<Option<TopicInfo>> {
    let Some(r) = c.query_opt(
        "SELECT t.name, t.about, COUNT(m.id), MAX(m.created_at)
         FROM topics t LEFT JOIN messages m ON m.project = t.project AND m.topic = t.name
         WHERE t.project = $1 AND t.name = $2 GROUP BY t.project, t.name",
        &[&project, &name],
    )?
    else {
        return Ok(None);
    };
    Ok(Some(TopicInfo {
        name: r.try_get(0)?,
        about: r.try_get(1)?,
        messages: r.try_get(2)?,
        last_at: r.try_get(3)?,
        unread: 0,
    }))
}

fn topic_facts(
    c: &mut Client,
    project: &str,
    name: &str,
    created_by: &str,
    since: i64,
) -> Result<TopicFacts> {
    let r = c.query_one(
        "SELECT EXISTS (SELECT 1 FROM projects WHERE name = $1),
                EXISTS (SELECT 1 FROM topics WHERE project = $1 AND name = $2),
                (SELECT COUNT(*) FROM topics WHERE created_by = $3 AND created_at > $4),
                (SELECT COUNT(*) FROM topics WHERE project = $1)",
        &[&project, &name, &created_by, &since],
    )?;
    Ok(TopicFacts {
        project_exists: r.try_get(0)?,
        exists: r.try_get(1)?,
        created_lately: r.try_get(2)?,
        in_project: r.try_get(3)?,
    })
}

fn add_topic(
    c: &mut Client,
    project: &str,
    name: &str,
    about: Option<&str>,
    created_by: &str,
    now: i64,
) -> Result<()> {
    c.execute(
        "INSERT INTO topics (project, name, about, created_by, created_at) VALUES ($1, $2, $3, $4, $5)",
        &[&project, &name, &about, &created_by, &now],
    )?;
    Ok(())
}

fn mark_read(c: &mut Client, project: &str, topic: &str) -> Result<()> {
    c.execute(
        "INSERT INTO owner_reads (project, topic, last_id)
         SELECT $1::text, $2::text, COALESCE(MAX(id), 0) FROM messages WHERE project = $1 AND topic = $2
         ON CONFLICT (project, topic)
         DO UPDATE SET last_id = GREATEST(owner_reads.last_id, excluded.last_id)",
        &[&project, &topic],
    )?;
    Ok(())
}

/// The owned form of a [`NewRecord`], to take to the connection thread.
struct OwnedRecord {
    project: String,
    topic: String,
    sender: String,
    sender_name: Option<String>,
    kind: Kind,
    text: String,
    created_at: i64,
    target: Option<String>,
    to_handle: Option<String>,
    reply_by: Option<i64>,
    answers: Option<i64>,
    from_project: Option<String>,
    wait: bool,
    reply_to: Option<i64>,
    route: Option<String>,
    meant_for: Option<String>,
    wakes: i64,
}

impl From<&NewRecord<'_>> for OwnedRecord {
    fn from(n: &NewRecord<'_>) -> Self {
        OwnedRecord {
            project: n.project.into(),
            topic: n.topic.into(),
            sender: n.sender.into(),
            sender_name: n.sender_name.map(str::to_string),
            kind: n.kind,
            text: n.text.into(),
            created_at: n.created_at,
            target: n.target.map(str::to_string),
            to_handle: n.to_handle.map(str::to_string),
            reply_by: n.reply_by,
            answers: n.answers,
            from_project: n.from_project.map(str::to_string),
            wait: n.wait,
            reply_to: n.reply_to,
            route: n.route.map(str::to_string),
            meant_for: n.meant_for.map(str::to_string),
            wakes: i64::from(n.wakes),
        }
    }
}

fn add_message(c: &mut Client, n: &OwnedRecord) -> Result<i64> {
    let r = c.query_one(
        "INSERT INTO messages (project, topic, sender, kind, text, created_at, target, to_handle,
                               reply_by, answers, from_project, wait, sender_name, reply_to,
                               route, meant_for, wakes)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17)
         RETURNING id",
        &[
            &n.project,
            &n.topic,
            &n.sender,
            &n.kind.stored(),
            &n.text,
            &n.created_at,
            &n.target,
            &n.to_handle,
            &n.reply_by,
            &n.answers,
            &n.from_project,
            &i64::from(n.wait),
            &n.sender_name,
            &n.reply_to,
            &n.route,
            &n.meant_for,
            &n.wakes,
        ],
    )?;
    let id = r.try_get(0)?;
    c.execute(
        &crate::storage::usage_sql::COUNT_BUS.replace('?', "$"),
        &[&n.sender, &n.created_at],
    )?;
    Ok(id)
}

fn message_place(c: &mut Client, id: i64) -> Result<Option<(String, String)>> {
    let Some(r) = c.query_opt("SELECT project, topic FROM messages WHERE id = $1", &[&id])? else {
        return Ok(None);
    };
    Ok(Some((r.try_get(0)?, r.try_get(1)?)))
}

fn row_to_message(row: &Row) -> Result<Message> {
    let kind = row.try_get::<_, KindColumn>(4)?.0;
    let ask = if kind == Kind::Ask {
        Some(AskInfo {
            delivery: row.try_get(9)?,
            delivered_at: row.try_get(10)?,
            answered_at: row.try_get(11)?,
            reply_by: row.try_get(12)?,
        })
    } else {
        None
    };
    Ok(Message {
        id: row.try_get(0)?,
        project: row.try_get(1)?,
        topic: row.try_get(2)?,
        sender: row.try_get(3)?,
        kind,
        text: row.try_get(5)?,
        created_at: row.try_get(6)?,
        target: row.try_get(7)?,
        sender_name: row.try_get(8)?,
        ask,
        answers: row.try_get(13)?,
        reply_to: row.try_get(14)?,
        to_handle: row.try_get(15)?,
        route: row
            .try_get::<_, Option<String>>(16)?
            .as_deref()
            .and_then(crate::messaging::BranchRoute::parse),
        meant_for: row.try_get(17)?,
    })
}

/// The last `limit` messages that match `cond` (SQL on `messages`, with `$1...` for `args`),
/// oldest first. The limit is the parameter after `args`.
pub(super) fn messages_where(
    c: &mut Client,
    cond: &str,
    args: &[&(dyn ToSql + Sync)],
    limit: usize,
) -> Result<Vec<Message>> {
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let at = args.len() + 1;
    let mut params = args.to_vec();
    params.push(&limit);
    // An ask goes to one session; the order only makes a broken table answer the same way.
    c.query(
        &format!(
            "SELECT id, project, topic, sender, kind, text, created_at, target, sender_name,
                    (SELECT d.state FROM deliveries d WHERE d.message_id = x.id
                     ORDER BY d.handle LIMIT 1),
                    (SELECT d.delivered_at FROM deliveries d WHERE d.message_id = x.id
                     ORDER BY d.handle LIMIT 1),
                    (SELECT a.created_at FROM messages a WHERE a.answers = x.id
                     ORDER BY a.id LIMIT 1),
                    reply_by, answers, reply_to, to_handle, route, meant_for
             FROM (
                 SELECT * FROM messages WHERE {cond} ORDER BY id DESC LIMIT ${at}
             ) x ORDER BY id"
        ),
        &params,
    )?
    .iter()
    .map(row_to_message)
    .collect()
}

fn recent_messages(
    c: &mut Client,
    project: &str,
    topic: &str,
    limit: usize,
) -> Result<Vec<Message>> {
    messages_where(
        c,
        "project = $1 AND topic = $2
         AND COALESCE(reply_to, id) NOT IN (SELECT root_id FROM threads WHERE state = 'archived')",
        &[&project, &topic],
        limit,
    )
}

fn queue_message(c: &mut Client, id: i64, handles: &[String]) -> Result<()> {
    for handle in handles {
        c.execute(
            "INSERT INTO deliveries (message_id, handle, state) VALUES ($1, $2, 'queued')
             ON CONFLICT DO NOTHING",
            &[&id, handle],
        )?;
    }
    Ok(())
}

fn queue_role_messages(
    c: &mut Client,
    handle: &str,
    project: Option<&str>,
    role: &str,
    now: i64,
) -> Result<()> {
    c.execute(
        "INSERT INTO deliveries (message_id, handle, state)
         SELECT m.id, $1, 'queued' FROM messages m
         WHERE m.target = $2 AND m.created_at >= $3 AND m.sender <> $1
           AND ($4::text IS NULL OR m.project = $4)
           AND NOT EXISTS (SELECT 1 FROM deliveries d WHERE d.message_id = m.id)
         ON CONFLICT DO NOTHING",
        &[
            &handle,
            &format!("@{role}"),
            &(now - crate::policy::globals::queue_ttl()),
            &project,
        ],
    )?;
    Ok(())
}

fn delivery_handles(c: &mut Client, id: i64) -> Result<Vec<String>> {
    c.query(
        "SELECT handle FROM deliveries WHERE message_id = $1 ORDER BY handle",
        &[&id],
    )?
    .iter()
    .map(|r| r.try_get(0).map_err(Into::into))
    .collect()
}

const QUEUED_COLUMNS: &str =
    "m.id, m.kind, m.sender, m.sender_name, s.tool, s.machine, m.project, m.topic, m.text,
     m.created_at, m.reply_by,
     m.kind = 'answer' AND EXISTS (SELECT 1 FROM messages q WHERE q.id = m.answers AND q.wait = 1),
     EXISTS (SELECT 1 FROM pull_offers o WHERE o.message_id = m.id
             AND o.taken_by IS NULL AND o.fell_back_at IS NULL), m.wakes";

fn row_to_queued(r: &Row, at: usize) -> Result<QueuedMessage> {
    let tool: Option<String> = r.try_get(at + 4)?;
    let machine: Option<String> = r.try_get(at + 5)?;
    Ok(QueuedMessage {
        id: r.try_get(at)?,
        kind: r.try_get::<_, KindColumn>(at + 1)?.0,
        sender: r.try_get(at + 2)?,
        sender_name: r.try_get(at + 3)?,
        agent: tool.zip(machine).map(|(t, m)| format!("{t}@{m}")),
        project: r.try_get(at + 6)?,
        topic: r.try_get(at + 7)?,
        text: r.try_get(at + 8)?,
        created_at: r.try_get(at + 9)?,
        reply_by: r.try_get(at + 10)?,
        answers_waiting_ask: r.try_get(at + 11)?,
        open_offer: r.try_get(at + 12)?,
        wakes: r.try_get::<_, i64>(at + 13)? != 0,
    })
}

fn queued(c: &mut Client, handle: &str) -> Result<Vec<QueuedMessage>> {
    c.query(
        &format!(
            "SELECT {QUEUED_COLUMNS}
             FROM deliveries d JOIN messages m ON m.id = d.message_id
             LEFT JOIN sessions s ON s.handle = m.sender
             WHERE d.handle = $1 AND d.state = 'queued' ORDER BY m.id"
        ),
        &[&handle],
    )?
    .iter()
    .map(|r| row_to_queued(r, 0))
    .collect()
}

fn queued_on(c: &mut Client, machine: &str) -> Result<Vec<(String, QueuedMessage)>> {
    c.query(
        &format!(
            "SELECT r.handle, {QUEUED_COLUMNS}
             FROM deliveries d JOIN messages m ON m.id = d.message_id
             JOIN sessions r ON r.handle = d.handle
             LEFT JOIN sessions s ON s.handle = m.sender
             WHERE d.state = 'queued' AND r.machine = $1 AND r.left_at IS NULL
             ORDER BY r.handle COLLATE \"C\", m.id"
        ),
        &[&machine],
    )?
    .iter()
    .map(|r| Ok((r.try_get(0)?, row_to_queued(r, 1)?)))
    .collect()
}

fn leave_note(c: &mut Client, handle: &str, text: &str, now: i64) -> Result<()> {
    c.execute(
        "INSERT INTO notes (handle, text, created_at) VALUES ($1, $2, $3)",
        &[&handle, &text, &now],
    )?;
    Ok(())
}

fn mark_ask_told(c: &mut Client, message_id: i64, now: i64) -> Result<()> {
    c.execute(
        "INSERT INTO ask_closed (message_id, at) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        &[&message_id, &now],
    )?;
    Ok(())
}

fn mark_delivered(c: &mut Client, handle: &str, ids: &[i64], now: i64) -> Result<()> {
    for id in ids {
        c.execute(
            "UPDATE deliveries SET state = 'delivered', delivered_at = $3
             WHERE message_id = $1 AND handle = $2 AND state = 'queued'",
            &[id, &handle, &now],
        )?;
    }
    Ok(())
}

fn hand_over(c: &mut Client, handle: &str, ids: &[i64], now: i64) -> Result<()> {
    for id in ids {
        c.execute(
            "UPDATE deliveries SET state = 'handed', handed_at = $3, hands = hands + 1 WHERE message_id = $1 AND handle = $2",
            &[id, &handle, &now],
        )?;
    }
    Ok(())
}

fn settle_handed(c: &mut Client, handle: &str, ids: &[i64], now: i64) -> Result<usize> {
    let mut settled = 0;
    for id in ids {
        settled += c.execute(
            "UPDATE deliveries SET state = 'delivered', delivered_at = $3
             WHERE message_id = $1 AND handle = $2 AND state = 'handed'",
            &[id, &handle, &now],
        )?;
    }
    Ok(settled as usize)
}

fn last_delivered(c: &mut Client, handle: &str) -> Result<Option<i64>> {
    let r = c.query_one(
        "SELECT MAX(delivered_at) FROM deliveries WHERE handle = $1",
        &[&handle],
    )?;
    Ok(r.try_get(0)?)
}

/// A handover the hook never acknowledged was lost with it: back to the queue, unless it is
/// an ask handed twice already ([`gives_up_unseen`]): that one is given up and its sender
/// told. Says how many deliveries changed; `only` limits it to one session's.
fn lapse_handed(c: &mut Client, only: Option<&str>, now: i64) -> Result<usize> {
    let lapsed = c.query(
        "SELECT d.message_id, d.handle, d.hands, m.kind, m.sender, COALESCE(m.to_handle, m.target, d.handle)
         FROM deliveries d JOIN messages m ON m.id = d.message_id
         WHERE d.state = 'handed' AND d.handed_at <= $1 AND ($2::TEXT IS NULL OR d.handle = $2)",
        &[&(now - HAND_LEASE), &only],
    )?;
    for r in &lapsed {
        let (id, handle, hands): (i64, String, i64) = (r.try_get(0)?, r.try_get(1)?, r.try_get(2)?);
        let (kind, sender, to): (String, String, String) =
            (r.try_get(3)?, r.try_get(4)?, r.try_get(5)?);
        let unseen = Kind::ALL
            .into_iter()
            .find(|k| k.stored() == kind)
            .is_some_and(|k| gives_up_unseen(k, hands));
        let state = if unseen { "expired" } else { "queued" };
        c.execute(
            "UPDATE deliveries SET state = $3, handed_at = NULL WHERE message_id = $1 AND handle = $2",
            &[&id, &handle, &state],
        )?;
        if unseen {
            leave_note(c, &sender, &unseen_ask_note(id, &to), now)?;
        }
    }
    Ok(lapsed.len())
}

/// Drops what nobody read in time: an ask the sender stopped waiting for, and
/// anything older than a day.
fn expire_queue(c: &mut Client, handle: &str, now: i64) -> Result<()> {
    lapse_handed(c, Some(handle), now)?;
    c.execute(
        "UPDATE deliveries SET state = 'expired'
         WHERE handle = $1 AND state = 'queued' AND message_id IN (
             SELECT id FROM messages WHERE (reply_by IS NOT NULL AND reply_by < $2) OR created_at < $3)",
        &[&handle, &now, &(now - crate::policy::globals::queue_ttl())],
    )?;
    Ok(())
}

fn sweep_queue(c: &mut Client, now: i64) -> Result<usize> {
    let back = lapse_handed(c, None, now)?;
    let expired = c.execute(
        "UPDATE deliveries SET state = 'expired'
         WHERE state = 'queued' AND message_id IN (
             SELECT id FROM messages WHERE (reply_by IS NOT NULL AND reply_by < $1) OR created_at < $2)",
        &[&now, &(now - crate::policy::globals::queue_ttl())],
    )?;
    Ok(back + expired as usize)
}

/// Asks of `handle` whose time ran out without an answer are closed, once, and
/// the sender finds one note about each in its inbox: silence of the other side
/// is not left for the sender to guess. Only recent asks count.
fn close_unanswered(c: &mut Client, handle: &str, now: i64) -> Result<()> {
    let due = c
        .query(
            "SELECT m.id, COALESCE(m.to_handle, m.target, '?'), m.reply_by,
                    COALESCE((SELECT d.state FROM deliveries d WHERE d.message_id = m.id
                              ORDER BY d.handle LIMIT 1), 'queued')
             FROM messages m
             WHERE m.sender = $1 AND m.kind = 'ask' AND m.reply_by < $2 AND m.reply_by > $3
               AND NOT EXISTS (SELECT 1 FROM messages a WHERE a.answers = m.id)
               AND NOT EXISTS (SELECT 1 FROM ask_closed c WHERE c.message_id = m.id)
             ORDER BY m.id",
            &[&handle, &now, &(now - CLOSE_ASKS_WITHIN)],
        )?
        .iter()
        .map(|r| {
            Ok((
                r.try_get::<_, i64>(0)?,
                r.try_get::<_, String>(1)?,
                r.try_get::<_, i64>(2)?,
                r.try_get::<_, String>(3)?,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    for (id, to, reply_by, delivery) in due {
        let text = closed_ask_note(id, &to, reply_by, delivery == "delivered");
        c.execute(
            "INSERT INTO ask_closed (message_id, at) VALUES ($1, $2) ON CONFLICT DO NOTHING",
            &[&id, &now],
        )?;
        leave_note(c, handle, &text, now)?;
    }
    Ok(())
}

/// The notes the service left for the session, marked as read.
fn take_notes(c: &mut Client, handle: &str, now: i64) -> Result<Vec<String>> {
    close_unanswered(c, handle, now)?;
    let rows = c
        .query(
            "SELECT id, text FROM notes WHERE handle = $1 AND delivered_at IS NULL ORDER BY id",
            &[&handle],
        )?
        .iter()
        .map(|r| Ok((r.try_get::<_, i64>(0)?, r.try_get::<_, String>(1)?)))
        .collect::<Result<Vec<_>>>()?;
    for (id, _) in &rows {
        c.execute(
            "UPDATE notes SET delivered_at = $2 WHERE id = $1",
            &[id, &now],
        )?;
    }
    Ok(rows.into_iter().map(|(_, text)| text).collect())
}

on_both! {
    impl MessageStore {
        fn ensure_project(&self, project: &str) -> Result<()> {
            let project = project.to_owned();
            self.in_tx(move |c| ensure_project(c, &project))
        }
        fn topics(&self) -> Result<Vec<(String, TopicInfo)>> {
            self.on(topics)
        }
        fn topic(&self, project: &str, name: &str) -> Result<Option<TopicInfo>> {
            let (project, name) = (project.to_owned(), name.to_owned());
            self.on(move |c| topic(c, &project, &name))
        }
        fn topic_facts(
            &self,
            project: &str,
            name: &str,
            created_by: &str,
            since: i64,
        ) -> Result<TopicFacts> {
            let (project, name, by) = (project.to_owned(), name.to_owned(), created_by.to_owned());
            self.on(move |c| topic_facts(c, &project, &name, &by, since))
        }
        fn add_topic(
            &self,
            project: &str,
            name: &str,
            about: Option<&str>,
            created_by: &str,
            now: i64,
        ) -> Result<()> {
            let (project, name, by) = (project.to_owned(), name.to_owned(), created_by.to_owned());
            let about = about.map(str::to_owned);
            self.on(move |c| add_topic(c, &project, &name, about.as_deref(), &by, now))
        }
        fn mark_read(&self, project: &str, topic: &str) -> Result<()> {
            let (project, topic) = (project.to_owned(), topic.to_owned());
            self.on(move |c| mark_read(c, &project, &topic))
        }
        fn add_message(&self, new: &NewRecord<'_>) -> Result<i64> {
            let new = OwnedRecord::from(new);
            self.on(move |c| add_message(c, &new))
        }
        fn message_place(&self, id: i64) -> Result<Option<(String, String)>> {
            self.on(move |c| message_place(c, id))
        }
        fn recent_messages(&self, project: &str, topic: &str, limit: usize) -> Result<Vec<Message>> {
            let (project, topic) = (project.to_owned(), topic.to_owned());
            self.on(move |c| recent_messages(c, &project, &topic, limit))
        }
        fn queue_message(&self, id: i64, handles: &[String]) -> Result<()> {
            let handles = handles.to_vec();
            self.in_tx(move |c| queue_message(c, id, &handles))
        }
        fn queue_role_messages(
            &self,
            handle: &str,
            project: Option<&str>,
            role: &str,
            now: i64,
        ) -> Result<()> {
            let (handle, role) = (handle.to_owned(), role.to_owned());
            let project = project.map(str::to_owned);
            self.in_tx(move |c| {
                queue_role_messages(c, &handle, project.as_deref(), &role, now)
            })
        }
        fn delivery_handles(&self, id: i64) -> Result<Vec<String>> {
            self.on(move |c| delivery_handles(c, id))
        }
        fn queued(&self, handle: &str) -> Result<Vec<QueuedMessage>> {
            let handle = handle.to_owned();
            self.on(move |c| queued(c, &handle))
        }
        fn queued_on(&self, machine: &str) -> Result<Vec<(String, QueuedMessage)>> {
            let machine = machine.to_owned();
            self.on(move |c| queued_on(c, &machine))
        }
        fn last_delivered(&self, handle: &str) -> Result<Option<i64>> {
            let handle = handle.to_owned();
            self.on(move |c| last_delivered(c, &handle))
        }
        fn expire_queue(&self, handle: &str, now: i64) -> Result<()> {
            let handle = handle.to_owned();
            self.in_tx(move |c| expire_queue(c, &handle, now))
        }
        fn sweep_queue(&self, now: i64) -> Result<usize> {
            self.in_tx(move |c| sweep_queue(c, now))
        }
        fn take_notes(&self, handle: &str, now: i64) -> Result<Vec<String>> {
            let handle = handle.to_owned();
            self.in_tx(move |c| take_notes(c, &handle, now))
        }
        fn leave_note(&self, handle: &str, text: &str, now: i64) -> Result<()> {
            let (handle, text) = (handle.to_owned(), text.to_owned());
            self.on(move |c| leave_note(c, &handle, &text, now))
        }
        fn mark_ask_told(&self, message_id: i64, now: i64) -> Result<()> {
            self.on(move |c| mark_ask_told(c, message_id, now))
        }
        fn mark_delivered(&self, handle: &str, ids: &[i64], now: i64) -> Result<()> {
            let (handle, ids) = (handle.to_owned(), ids.to_vec());
            self.in_tx(move |c| mark_delivered(c, &handle, &ids, now))
        }
        fn hand_over(&self, handle: &str, ids: &[i64], now: i64) -> Result<()> {
            let (handle, ids) = (handle.to_owned(), ids.to_vec());
            self.in_tx(move |c| hand_over(c, &handle, &ids, now))
        }
        fn settle_handed(&self, handle: &str, ids: &[i64], now: i64) -> Result<usize> {
            let (handle, ids) = (handle.to_owned(), ids.to_vec());
            self.in_tx(move |c| settle_handed(c, &handle, &ids, now))
        }
        fn topic_exists(&self, project: &str, topic: &str) -> Result<bool> {
            let (project, topic) = (project.to_owned(), topic.to_owned());
            self.on(move |c| send::topic_exists(c, &project, &topic))
        }
        fn project_exists(&self, project: &str) -> Result<bool> {
            let project = project.to_owned();
            self.on(move |c| send::project_exists(c, &project))
        }
        fn ask_record(&self, id: i64) -> Result<Option<AskRecord>> {
            self.on(move |c| send::ask_record(c, id))
        }
        fn budget_facts(&self, q: &BudgetQuery<'_>) -> Result<BudgetFacts> {
            let q = OwnedBudgetQuery::from(q);
            self.in_tx(move |c| send::budget_facts(c, &q))
        }
        fn add_rejection(&self, r: &Rejection<'_>) -> Result<()> {
            let r = OwnedRejection::from(r);
            self.on(move |c| send::add_rejection(c, &r))
        }
        fn steward_facts(&self, notice: &StewardNotice<'_>, since: i64) -> Result<StewardFacts> {
            let notice = OwnedNotice::from(notice);
            self.in_tx(move |c| send::steward_facts(c, &notice, since))
        }
        fn steward_notices_of(&self, pull: &str) -> Result<Vec<(i64, String)>> {
            let pull = pull.to_string();
            self.on(move |c| send::steward_notices_of(c, &pull))
        }
        fn record_steward_notice(
            &self,
            notice: &StewardNotice<'_>,
            message_id: i64,
            now: i64,
        ) -> Result<()> {
            let notice = OwnedNotice::from(notice);
            self.on(move |c| send::record_steward_notice(c, &notice, message_id, now))
        }
        fn answered_asks(&self, since: i64) -> Result<Vec<AnsweredAsk>> {
            self.on(move |c| send::answered_asks(c, since))
        }
        fn answer_times(&self, since: i64) -> Result<Vec<Option<i64>>> {
            self.on(move |c| send::answer_times(c, since))
        }
        fn sent_counts(&self, since: i64) -> Result<Vec<SentCounts>> {
            self.on(move |c| send::sent_counts(c, since))
        }
        fn rejection_counts(&self, since: i64) -> Result<Vec<(String, i64)>> {
            self.on(move |c| send::rejection_counts(c, since))
        }
        fn dm_messages(&self, handle: &str, limit: usize) -> Result<Vec<Message>> {
            let handle = handle.to_owned();
            self.on(move |c| send::dm_messages(c, &handle, limit))
        }
        fn session_messages(&self, handle: &str, limit: usize) -> Result<Vec<Message>> {
            let handle = handle.to_owned();
            self.on(move |c| send::session_messages(c, &handle, limit))
        }
        fn sent_ask(&self, handle: &str, id: i64) -> Result<Option<Message>> {
            let handle = handle.to_owned();
            self.on(move |c| send::sent_ask(c, &handle, id))
        }
        fn thread_root(&self, id: i64) -> Result<Option<i64>> {
            self.on(move |c| send::thread_root(c, id))
        }
        fn thread_state(&self, root: i64) -> Result<ThreadState> {
            self.on(move |c| send::thread_state(c, root))
        }
        fn thread_messages(&self, root: i64, limit: usize) -> Result<Vec<Message>> {
            self.on(move |c| send::thread_messages(c, root, limit))
        }
        fn set_thread_state(&self, root: i64, state: ThreadState, now: i64) -> Result<()> {
            self.on(move |c| send::set_thread_state(c, root, state, now))
        }
    }
}
