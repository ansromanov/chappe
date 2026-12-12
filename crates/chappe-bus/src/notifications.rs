//! What the owner has to look at: a short, closed list of critical conditions, derived from what
//! the service already stores. Ordinary messages, activity and collisions are not here, so the
//! list stays quiet (see docs/adr/0001).
//!
//! 1. an agent asked the owner something (`chappe owner`) and the owner has not written in that
//!    topic since;
//! 2. a topic is paused by the loop guard;
//! 3. an ask was closed unanswered in the last day;
//! 4. the host daemon of a machine with live sessions stopped asking for work;
//! 5. an agent asks the owner to approve an action and nobody has decided yet.
//!
//! An item is "seen" once the owner opened the page while it was listed; the same condition coming
//! back has a new key, so it is new again.

use std::collections::HashSet;

use rusqlite::{Connection, params};

use crate::messaging::MAX_AGENT_RUN;
use crate::store::{Result, Store};

/// A host that has not asked for work for this long, with sessions on its machine, is a problem.
const HOST_SILENT_SECS: i64 = 10 * 60;
const DAY: i64 = 86_400;
const SESSION_LIVE_SECS: i64 = 2 * 3600;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    /// Names the condition and its occasion; the same key is the same item.
    pub key: String,
    pub text: String,
    /// Where the page leads for it.
    pub link: String,
    pub at: i64,
    pub seen: bool,
}

/// The critical conditions now, newest first; `seen` is filled by the store.
fn collect(conn: &Connection, now: i64) -> rusqlite::Result<Vec<Notification>> {
    let mut out: Vec<Notification> = Vec::new();
    let item = |key: String, text: String, link: String, at: i64| Notification {
        key,
        text,
        link,
        at,
        seen: false,
    };

    // 1. A question to the owner that is still open.
    let mut stmt = conn.prepare(
        "SELECT m.id, m.project, m.topic, COALESCE(m.sender_name, m.sender), m.text, m.created_at
         FROM messages m
         WHERE m.kind = 'owner' AND m.created_at > ?1
           AND m.id NOT IN (SELECT id FROM approvals)
           AND NOT EXISTS (SELECT 1 FROM messages o
                           WHERE o.project = m.project AND o.topic = m.topic
                             AND o.sender = 'owner' AND o.id > m.id)",
    )?;
    let rows = stmt.query_map([now - 7 * DAY], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, i64>(5)?,
        ))
    })?;
    for row in rows {
        let (id, project, topic, who, text, at) = row?;
        let first = text
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(120)
            .collect::<String>();
        out.push(item(
            format!("owner:{id}"),
            format!("{who} asks you in {project}/{topic}: {first}"),
            format!("/m/{id}"),
            at,
        ));
    }

    // 2. Topics the loop guard paused.
    let mut stmt = conn.prepare(
        "SELECT t.project, t.name, COALESCE((SELECT MAX(id) FROM messages o
                    WHERE o.project = t.project AND o.topic = t.name AND o.sender = 'owner'), 0),
                (SELECT MAX(created_at) FROM messages x WHERE x.project = t.project AND x.topic = t.name)
         FROM topics t",
    )?;
    let topics = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Option<i64>>(3)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for (project, topic, owner_id, last) in topics {
        let run = crate::storage::sqlite_message::agent_run(conn, &project, &topic)?;
        if run >= MAX_AGENT_RUN {
            out.push(item(
                format!("paused:{project}/{topic}:{owner_id}"),
                format!("{project}/{topic} is paused: {run} messages of agents without you"),
                format!("/p/{project}/{topic}"),
                last.unwrap_or(now),
            ));
        }
    }

    // 3. Asks closed unanswered.
    let mut stmt = conn.prepare(
        "SELECT m.id, COALESCE(m.sender_name, m.sender), COALESCE(m.to_handle, m.target, '?'), c.at
         FROM ask_closed c JOIN messages m ON m.id = c.message_id
         WHERE c.at > ?1",
    )?;
    let rows = stmt.query_map([now - DAY], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, i64>(3)?,
        ))
    })?;
    for row in rows {
        let (id, from, to, at) = row?;
        out.push(item(
            format!("closed:{id}"),
            format!("Request #{id} of {from} to {to} was closed without an answer"),
            format!("/m/{id}"),
            at,
        ));
    }

    // 4. A host that went quiet while its machine has sessions.
    let mut stmt = conn.prepare(
        "SELECT h.machine, h.last_poll FROM hosts h
         WHERE h.last_poll < ?1
           AND EXISTS (SELECT 1 FROM sessions s WHERE s.machine = h.machine AND s.left_at IS NULL
                       AND s.steward = 0 AND s.last_seen > ?2)",
    )?;
    let rows = stmt.query_map(
        params![now - HOST_SILENT_SECS, now - SESSION_LIVE_SECS],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
    )?;
    for row in rows {
        let (machine, last) = row?;
        out.push(item(
            format!("host:{machine}:{last}"),
            format!("The host daemon of {machine} has not answered since {} UTC: sessions there cannot be woken", crate::message::format_hm(last)),
            "/".to_string(),
            last,
        ));
    }
    // 5. Approval requests that wait for a decision.
    let mut stmt = conn.prepare(
        "SELECT a.id, a.handle, a.action, a.target, a.created_at FROM approvals a
         WHERE a.state = 'pending' AND a.expires_at > ?1",
    )?;
    let rows = stmt.query_map([now], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, i64>(4)?,
        ))
    })?;
    for row in rows {
        let (id, handle, action, target, at) = row?;
        out.push(item(
            format!("approve:{id}"),
            format!("{handle} asks you to approve: {action} {target}"),
            format!("/t/{id}"),
            at,
        ));
    }
    out.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.key.cmp(&b.key)));
    Ok(out)
}

impl Store {
    /// The critical conditions now, newest first, each marked seen or new.
    pub fn notifications(&self, now: i64) -> Result<Vec<Notification>> {
        self.atomic(|tx| crate::messaging::expire_approvals(tx, now))?;
        let conn = self.conn();
        let mut items = collect(&conn, now)?;
        let seen = seen_keys(&conn)?;
        for i in &mut items {
            i.seen = seen.contains(&i.key);
        }
        Ok(items)
    }

    /// How many of them the owner has not seen.
    pub fn unseen_notifications(&self, now: i64) -> Result<i64> {
        Ok(self.notifications(now)?.iter().filter(|n| !n.seen).count() as i64)
    }

    /// The owner looked at these items: they are seen. Only what was shown is marked, so an item
    /// that appeared meanwhile stays new.
    pub fn mark_notifications_seen(&self, shown: &[Notification], now: i64) -> Result<()> {
        let conn = self.conn();
        for item in shown {
            conn.execute(
                "INSERT INTO owner_seen (key, at) VALUES (?1, ?2)
                 ON CONFLICT (key) DO UPDATE SET at = excluded.at",
                params![item.key, now],
            )?;
        }
        // What was seen long ago and is not listed any more does not need a row.
        conn.execute("DELETE FROM owner_seen WHERE at < ?1", [now - 14 * DAY])?;
        Ok(())
    }
}

fn seen_keys(conn: &Connection) -> rusqlite::Result<HashSet<String>> {
    let mut stmt = conn.prepare("SELECT key FROM owner_seen")?;
    let keys = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<std::result::Result<HashSet<_>, _>>()?;
    Ok(keys)
}

#[cfg(test)]
mod tests;
