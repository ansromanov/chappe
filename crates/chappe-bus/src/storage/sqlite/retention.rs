//! The SQL of the retention area. One blanket impl over [`OnConn`] exposes it as
//! [`RetentionStore`] for both `Sqlite` and `SqliteTx`.

use rusqlite::{Connection, params, params_from_iter};

use super::OnConn;
use crate::retention::{BATCH, PruneRow};
use crate::storage::RetentionStore;
use crate::store::Result;

const DAY: i64 = 86_400;

fn prune_rows(
    conn: &Connection,
    before: i64,
    now: i64,
    below: i64,
    limit: usize,
) -> rusqlite::Result<Vec<PruneRow>> {
    let mut stmt = conn.prepare(
        "WITH top AS (SELECT id FROM messages WHERE created_at < ?1 AND id < ?3
                      ORDER BY id DESC LIMIT ?4),
              b AS (SELECT id FROM top
                    UNION SELECT a.answers FROM messages a
                          WHERE a.id IN (SELECT id FROM top) AND a.answers IS NOT NULL)
         SELECT m.id, m.created_at,
                (m.kind = 'ask' AND (m.reply_by IS NULL OR m.reply_by >= ?2)
                    AND NOT EXISTS (SELECT 1 FROM messages a WHERE a.answers = m.id))
                OR EXISTS (SELECT 1 FROM approvals p
                           WHERE p.id = m.id AND p.state = 'pending' AND p.expires_at >= ?2)
                OR EXISTS (SELECT 1 FROM deliveries d
                           WHERE d.message_id = m.id AND d.state IN ('queued', 'handed')),
                EXISTS (SELECT 1 FROM messages x
                        WHERE (x.answers = m.id OR x.reply_to = m.id)
                          AND x.id NOT IN (SELECT id FROM b)),
                m.answers, m.reply_to, m.id NOT IN (SELECT id FROM top)
         FROM messages m WHERE m.id IN (SELECT id FROM b) ORDER BY m.id",
    )?;
    stmt.query_map(params![before, now, below, limit as i64], |r| {
        Ok(PruneRow {
            id: r.get(0)?,
            created_at: r.get(1)?,
            open: r.get(2)?,
            pinned: r.get(3)?,
            answers: r.get(4)?,
            reply_to: r.get(5)?,
            pulled: r.get(6)?,
        })
    })?
    .collect()
}

/// `?2, ?3, ...` for `n` ids; `?1` is the time.
fn placeholders(n: usize) -> String {
    (2..n + 2)
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// What the stats count of messages `ids` goes into the rollup: the same expressions as the
/// reads in `stats.rs`, so what was counted live is counted the same from the rollup.
fn fold(conn: &Connection, ids: &[i64], now: i64) -> rusqlite::Result<()> {
    let marks = placeholders(ids.len());
    let args = || params_from_iter(std::iter::once(now).chain(ids.iter().copied()));
    conn.execute(
        &format!(
            "INSERT INTO message_rollup (day, project, topic, kind, source, from_tool, to_tool,
                                         n, answered, expired, closed)
             SELECT m.created_at / {DAY}, m.project, m.topic, m.kind,
                    CASE m.sender WHEN 'owner' THEN 'owner' WHEN 'forge' THEN 'forge'
                                  WHEN 'chappe' THEN 'chappe' ELSE 'agent' END,
                    CASE WHEN m.to_handle IS NULL THEN ''
                         WHEN m.sender IN ('owner', 'forge') THEN m.sender
                         ELSE COALESCE(s.tool, '?') END,
                    CASE WHEN m.to_handle IS NULL THEN '' ELSE COALESCE(r.tool, '?') END,
                    COUNT(*),
                    COALESCE(SUM(m.kind = 'ask'
                                 AND EXISTS (SELECT 1 FROM messages a WHERE a.answers = m.id)), 0),
                    COALESCE(SUM(m.kind = 'ask' AND m.reply_by < ?1
                                 AND NOT EXISTS (SELECT 1 FROM messages a WHERE a.answers = m.id)), 0),
                    COALESCE(SUM(EXISTS (SELECT 1 FROM ask_closed c WHERE c.message_id = m.id)), 0)
             FROM messages m
             LEFT JOIN sessions s ON s.handle = m.sender
             LEFT JOIN sessions r ON r.handle = m.to_handle
             WHERE m.id IN ({marks})
             GROUP BY 1, 2, 3, 4, 5, 6, 7
             ON CONFLICT (day, project, topic, kind, source, from_tool, to_tool) DO UPDATE SET
                 n = n + excluded.n, answered = answered + excluded.answered,
                 expired = expired + excluded.expired, closed = closed + excluded.closed"
        ),
        args(),
    )?;
    conn.execute(
        &format!(
            "INSERT INTO latency_rollup (day, kind, project, secs, n)
             SELECT d.delivered_at / {DAY}, 'delivery', '', d.delivered_at - m.created_at, COUNT(*)
             FROM deliveries d JOIN messages m ON m.id = d.message_id
             WHERE m.id IN ({marks}) AND d.state = 'delivered' AND d.delivered_at IS NOT NULL
             GROUP BY 1, 4
             ON CONFLICT (day, kind, project, secs) DO UPDATE SET n = n + excluded.n"
        ),
        args(),
    )?;
    conn.execute(
        &format!(
            "INSERT INTO latency_rollup (day, kind, project, secs, n)
             SELECT a.created_at / {DAY}, 'answer', ask.project, a.created_at - ask.created_at,
                    COUNT(*)
             FROM messages a JOIN messages ask ON ask.id = a.answers
             WHERE a.id IN ({marks})
             GROUP BY 1, 3, 4
             ON CONFLICT (day, kind, project, secs) DO UPDATE SET n = n + excluded.n"
        ),
        args(),
    )?;
    Ok(())
}

/// Deletes messages `ids` and every row that points at them.
fn delete(conn: &Connection, ids: &[i64]) -> rusqlite::Result<usize> {
    let marks = (1..=ids.len())
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    for (table, column) in [
        ("deliveries", "message_id"),
        ("threads", "root_id"),
        ("approvals", "id"),
        ("pull_offers", "message_id"),
        ("steward_notices", "message_id"),
        ("ask_closed", "message_id"),
    ] {
        conn.execute(
            &format!("DELETE FROM {table} WHERE {column} IN ({marks})"),
            params_from_iter(ids),
        )?;
    }
    conn.execute(
        &format!("DELETE FROM messages WHERE id IN ({marks})"),
        params_from_iter(ids),
    )
}

/// Everything is folded before anything is deleted: an ask counts as answered by the answer
/// that is deleted in the same call.
fn prune_messages(conn: &Connection, ids: &[i64], now: i64) -> rusqlite::Result<usize> {
    for chunk in ids.chunks(BATCH) {
        fold(conn, chunk, now)?;
    }
    let mut gone = 0;
    for chunk in ids.chunks(BATCH) {
        gone += delete(conn, chunk)?;
    }
    Ok(gone)
}

impl<T: OnConn> RetentionStore for T {
    fn prune_rows(&self, before: i64, now: i64, below: i64, limit: usize) -> Result<Vec<PruneRow>> {
        self.on(|c| prune_rows(c, before, now, below, limit))
    }
    fn prune_messages(&self, ids: &[i64], now: i64) -> Result<usize> {
        self.in_tx(|c| prune_messages(c, ids, now))
    }
}
