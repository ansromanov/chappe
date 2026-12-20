//! The SQL of the notification area. One blanket impl over [`OnConn`] exposes it as
//! [`NotificationStore`] for both `Sqlite` and `SqliteTx`.

use std::collections::HashSet;

use rusqlite::{Connection, params};

use super::OnConn;
use crate::storage::{ClosedAsk, NotificationStore, OwnerQuestion, SilentHost};
use crate::store::Result;

fn open_owner_questions(conn: &Connection, since: i64) -> rusqlite::Result<Vec<OwnerQuestion>> {
    let mut stmt = conn.prepare(
        "SELECT m.id, m.project, m.topic, COALESCE(m.sender_name, m.sender), m.text, m.created_at
         FROM messages m
         WHERE m.kind = 'owner' AND m.created_at > ?1
           AND m.id NOT IN (SELECT id FROM approvals)
           AND NOT EXISTS (SELECT 1 FROM messages o
                           WHERE o.project = m.project AND o.topic = m.topic
                             AND o.sender = 'owner' AND o.id > m.id)
         ORDER BY m.id",
    )?;
    stmt.query_map([since], |r| {
        Ok(OwnerQuestion {
            id: r.get(0)?,
            project: r.get(1)?,
            topic: r.get(2)?,
            who: r.get(3)?,
            text: r.get(4)?,
            at: r.get(5)?,
        })
    })?
    .collect()
}

fn closed_asks(conn: &Connection, since: i64) -> rusqlite::Result<Vec<ClosedAsk>> {
    let mut stmt = conn.prepare(
        "SELECT m.id, COALESCE(m.sender_name, m.sender), COALESCE(m.to_handle, m.target, '?'), c.at
         FROM ask_closed c JOIN messages m ON m.id = c.message_id
         WHERE c.at > ?1 ORDER BY m.id",
    )?;
    stmt.query_map([since], |r| {
        Ok(ClosedAsk {
            id: r.get(0)?,
            from: r.get(1)?,
            to: r.get(2)?,
            at: r.get(3)?,
        })
    })?
    .collect()
}

fn silent_hosts(
    conn: &Connection,
    quiet_before: i64,
    live_since: i64,
) -> rusqlite::Result<Vec<SilentHost>> {
    let mut stmt = conn.prepare(
        "SELECT h.machine, h.last_poll FROM hosts h
         WHERE h.last_poll < ?1
           AND EXISTS (SELECT 1 FROM sessions s WHERE s.machine = h.machine AND s.left_at IS NULL
                       AND s.steward = 0 AND s.last_seen > ?2)
         ORDER BY h.machine",
    )?;
    stmt.query_map(params![quiet_before, live_since], |r| {
        Ok(SilentHost {
            machine: r.get(0)?,
            last_poll: r.get(1)?,
        })
    })?
    .collect()
}

fn seen_keys(conn: &Connection) -> rusqlite::Result<HashSet<String>> {
    let mut stmt = conn.prepare("SELECT key FROM owner_seen")?;
    stmt.query_map([], |r| r.get::<_, String>(0))?.collect()
}

fn mark_seen(conn: &Connection, keys: &[&str], at: i64) -> rusqlite::Result<()> {
    for key in keys {
        conn.execute(
            "INSERT INTO owner_seen (key, at) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET at = excluded.at",
            params![key, at],
        )?;
    }
    Ok(())
}

fn forget_seen(conn: &Connection, before: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM owner_seen WHERE at < ?1", [before])?;
    Ok(())
}

impl<T: OnConn> NotificationStore for T {
    fn open_owner_questions(&self, since: i64) -> Result<Vec<OwnerQuestion>> {
        self.on(|c| open_owner_questions(c, since))
    }
    fn closed_asks(&self, since: i64) -> Result<Vec<ClosedAsk>> {
        self.on(|c| closed_asks(c, since))
    }
    fn silent_hosts(&self, quiet_before: i64, live_since: i64) -> Result<Vec<SilentHost>> {
        self.on(|c| silent_hosts(c, quiet_before, live_since))
    }
    fn seen_keys(&self) -> Result<HashSet<String>> {
        self.on(seen_keys)
    }
    fn mark_seen(&self, keys: &[&str], at: i64) -> Result<()> {
        self.in_tx(|c| mark_seen(c, keys, at))
    }
    fn forget_seen(&self, before: i64) -> Result<()> {
        self.on(|c| forget_seen(c, before))
    }
}
