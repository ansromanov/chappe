//! The SQL of the dashboard area on SQLite.

use rusqlite::{Connection, params};

use super::OnConn;
use crate::stats::WakeCount;
use crate::storage::dash::{DashMessage, DashPull, DashStore};
use crate::store::Result;

const MESSAGES: &str = "SELECT m.id, m.project, m.topic, m.kind, m.sender, m.sender_name, m.to_handle,
        m.target, m.text, m.created_at, m.reply_by, m.answers,
        COUNT(d.handle), COALESCE(SUM(d.state = 'delivered'), 0), COALESCE(SUM(d.state = 'expired'), 0),
        MIN(d.handed_at), MIN(CASE WHEN d.state = 'delivered' THEN d.delivered_at END),
        (SELECT MIN(a.created_at) FROM messages a WHERE a.answers = m.id)
 FROM messages m LEFT JOIN deliveries d ON d.message_id = m.id
 WHERE m.created_at > ?1 GROUP BY m.id ORDER BY m.id";

fn dash_messages(conn: &Connection, since: i64) -> rusqlite::Result<Vec<DashMessage>> {
    conn.prepare(MESSAGES)?
        .query_map([since], |r| {
            Ok(DashMessage {
                id: r.get(0)?,
                project: r.get(1)?,
                topic: r.get(2)?,
                kind: r.get(3)?,
                sender: r.get(4)?,
                sender_name: r.get(5)?,
                to_handle: r.get(6)?,
                target: r.get(7)?,
                text: r.get(8)?,
                created_at: r.get(9)?,
                reply_by: r.get(10)?,
                answers: r.get(11)?,
                deliveries: r.get(12)?,
                delivered: r.get(13)?,
                expired: r.get(14)?,
                handed_at: r.get(15)?,
                delivered_at: r.get(16)?,
                answered_at: r.get(17)?,
            })
        })?
        .collect()
}

fn dash_queued(conn: &Connection) -> rusqlite::Result<Vec<(String, i64)>> {
    conn.prepare(
        "SELECT handle, COUNT(*) FROM deliveries WHERE state IN ('queued', 'handed')
         GROUP BY handle ORDER BY handle",
    )?
    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
    .collect()
}

fn dash_pulls(conn: &Connection, since: i64) -> rusqlite::Result<Vec<DashPull>> {
    conn.prepare(
        "SELECT repo, number, branch, state, at FROM pull_seen WHERE at > ?1 ORDER BY repo, number",
    )?
    .query_map([since], |r| {
        Ok(DashPull {
            repo: r.get(0)?,
            number: r.get(1)?,
            branch: r.get(2)?,
            state: r.get(3)?,
            at: r.get(4)?,
        })
    })?
    .collect()
}

fn dash_forge_events(conn: &Connection, since: i64) -> rusqlite::Result<Vec<(String, i64)>> {
    conn.prepare(
        "SELECT repo, at FROM webhook_log
         WHERE at > ?1 AND outcome = 'accepted' AND event IN ('pull', 'pushed', 'run', 'merged')
         ORDER BY at, repo",
    )?
    .query_map([since], |r| Ok((r.get(0)?, r.get(1)?)))?
    .collect()
}

fn dash_names(conn: &Connection) -> rusqlite::Result<Vec<(String, Option<String>, String)>> {
    conn.prepare("SELECT handle, name, project FROM sessions ORDER BY handle")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect()
}

fn dash_wakes(conn: &Connection, since: i64) -> rusqlite::Result<Vec<WakeCount>> {
    conn.prepare(
        "SELECT machine, outcome, COUNT(*) FROM wake_log
         WHERE at >= ?1 AND at >= (SELECT MIN(at) FROM wake_log WHERE outcome = 'listener')
         GROUP BY machine, outcome ORDER BY machine, outcome",
    )?
    .query_map([since], |r| {
        Ok(WakeCount {
            machine: r.get(0)?,
            outcome: r.get(1)?,
            count: r.get(2)?,
        })
    })?
    .collect()
}

fn requeue(conn: &Connection, id: i64, now: i64) -> rusqlite::Result<Vec<String>> {
    let oldest = now - crate::policy::globals::queue_ttl();
    let handles: Vec<String> = conn
        .prepare(
            "SELECT handle FROM deliveries WHERE message_id = ?1 AND state <> 'delivered'
               AND EXISTS (SELECT 1 FROM messages WHERE id = ?1 AND created_at >= ?3
                           AND (reply_by IS NULL OR reply_by >= ?2))
             ORDER BY handle",
        )?
        .query_map(params![id, now, oldest], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for handle in &handles {
        conn.execute(
            "UPDATE deliveries SET state = 'queued', handed_at = NULL, delivered_at = NULL, hands = 0
             WHERE message_id = ?1 AND handle = ?2",
            params![id, handle],
        )?;
    }
    Ok(handles)
}

fn mark_all_read(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO owner_reads (project, topic, last_id)
         SELECT project, topic, MAX(id) FROM messages WHERE true GROUP BY project, topic
         ON CONFLICT (project, topic) DO UPDATE SET last_id = excluded.last_id",
        [],
    )?;
    Ok(())
}

impl<T: OnConn> DashStore for T {
    fn dash_messages(&self, since: i64) -> Result<Vec<DashMessage>> {
        self.on(|c| dash_messages(c, since))
    }
    fn dash_queued(&self) -> Result<Vec<(String, i64)>> {
        self.on(dash_queued)
    }
    fn dash_pulls(&self, since: i64) -> Result<Vec<DashPull>> {
        self.on(|c| dash_pulls(c, since))
    }
    fn dash_forge_events(&self, since: i64) -> Result<Vec<(String, i64)>> {
        self.on(|c| dash_forge_events(c, since))
    }
    fn dash_names(&self) -> Result<Vec<(String, Option<String>, String)>> {
        self.on(dash_names)
    }
    fn dash_wakes(&self, since: i64) -> Result<Vec<WakeCount>> {
        self.on(|c| dash_wakes(c, since))
    }
    fn requeue(&self, id: i64, now: i64) -> Result<Vec<String>> {
        self.in_tx(|c| requeue(c, id, now))
    }
    fn mark_all_read(&self) -> Result<()> {
        self.on(mark_all_read)
    }
}
