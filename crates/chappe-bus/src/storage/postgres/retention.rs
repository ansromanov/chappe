//! The SQL of the retention area on PostgreSQL. [`on_both!`] exposes it as [`RetentionStore`]
//! for `Postgres` and `PostgresTx`. The same statements as `sqlite/retention.rs`; the ids go
//! as one array parameter, and a `SUM` is cast back to `bigint`.

use postgres::Client;

use super::{OnClient, on_both};
use crate::retention::{BATCH, PruneRow};
use crate::storage::RetentionStore;
use crate::store::Result;

const DAY: i64 = 86_400;

fn prune_rows(
    c: &mut Client,
    before: i64,
    now: i64,
    below: i64,
    limit: i64,
) -> Result<Vec<PruneRow>> {
    c.query(
        "WITH top AS (SELECT id FROM messages WHERE created_at < $1 AND id < $3
                      ORDER BY id DESC LIMIT $4),
              b AS (SELECT id FROM top
                    UNION SELECT a.answers FROM messages a
                          WHERE a.id IN (SELECT id FROM top) AND a.answers IS NOT NULL)
         SELECT m.id, m.created_at,
                (m.kind = 'ask' AND (m.reply_by IS NULL OR m.reply_by >= $2)
                    AND NOT EXISTS (SELECT 1 FROM messages a WHERE a.answers = m.id))
                OR EXISTS (SELECT 1 FROM approvals p
                           WHERE p.id = m.id AND p.state = 'pending' AND p.expires_at >= $2)
                OR EXISTS (SELECT 1 FROM deliveries d
                           WHERE d.message_id = m.id AND d.state IN ('queued', 'handed')),
                EXISTS (SELECT 1 FROM messages x
                        WHERE (x.answers = m.id OR x.reply_to = m.id)
                          AND x.id NOT IN (SELECT id FROM b)),
                m.answers, m.reply_to, m.id NOT IN (SELECT id FROM top)
         FROM messages m WHERE m.id IN (SELECT id FROM b) ORDER BY m.id",
        &[&before, &now, &below, &limit],
    )?
    .iter()
    .map(|r| {
        Ok(PruneRow {
            id: r.try_get(0)?,
            created_at: r.try_get(1)?,
            open: r.try_get(2)?,
            pinned: r.try_get(3)?,
            answers: r.try_get(4)?,
            reply_to: r.try_get(5)?,
            pulled: r.try_get(6)?,
        })
    })
    .collect()
}

/// What the stats count of messages `ids` goes into the rollup: the same expressions as the
/// reads in `stats.rs`.
fn fold(c: &mut Client, ids: &[i64], now: i64) -> Result<()> {
    c.execute(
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
                    COUNT(*) FILTER (WHERE m.kind = 'ask'
                                     AND EXISTS (SELECT 1 FROM messages a WHERE a.answers = m.id)),
                    COUNT(*) FILTER (WHERE m.kind = 'ask' AND m.reply_by < $1
                                     AND NOT EXISTS (SELECT 1 FROM messages a WHERE a.answers = m.id)),
                    COUNT(*) FILTER (WHERE EXISTS (SELECT 1 FROM ask_closed k WHERE k.message_id = m.id))
             FROM messages m
             LEFT JOIN sessions s ON s.handle = m.sender
             LEFT JOIN sessions r ON r.handle = m.to_handle
             WHERE m.id = ANY($2)
             GROUP BY 1, 2, 3, 4, 5, 6, 7
             ON CONFLICT (day, project, topic, kind, source, from_tool, to_tool) DO UPDATE SET
                 n = message_rollup.n + excluded.n,
                 answered = message_rollup.answered + excluded.answered,
                 expired = message_rollup.expired + excluded.expired,
                 closed = message_rollup.closed + excluded.closed"
        ),
        &[&now, &ids],
    )?;
    c.execute(
        &format!(
            "INSERT INTO latency_rollup (day, kind, project, secs, n)
             SELECT d.delivered_at / {DAY}, 'delivery', '', d.delivered_at - m.created_at, COUNT(*)
             FROM deliveries d JOIN messages m ON m.id = d.message_id
             WHERE m.id = ANY($1) AND d.state = 'delivered' AND d.delivered_at IS NOT NULL
             GROUP BY 1, 4
             ON CONFLICT (day, kind, project, secs) DO UPDATE
                 SET n = latency_rollup.n + excluded.n"
        ),
        &[&ids],
    )?;
    c.execute(
        &format!(
            "INSERT INTO latency_rollup (day, kind, project, secs, n)
             SELECT a.created_at / {DAY}, 'answer', ask.project, a.created_at - ask.created_at,
                    COUNT(*)
             FROM messages a JOIN messages ask ON ask.id = a.answers
             WHERE a.id = ANY($1)
             GROUP BY 1, 3, 4
             ON CONFLICT (day, kind, project, secs) DO UPDATE
                 SET n = latency_rollup.n + excluded.n"
        ),
        &[&ids],
    )?;
    Ok(())
}

/// Deletes messages `ids` and every row that points at them.
fn delete(c: &mut Client, ids: &[i64]) -> Result<usize> {
    for (table, column) in [
        ("deliveries", "message_id"),
        ("threads", "root_id"),
        ("approvals", "id"),
        ("pull_offers", "message_id"),
        ("steward_notices", "message_id"),
        ("ask_closed", "message_id"),
    ] {
        c.execute(
            &format!("DELETE FROM {table} WHERE {column} = ANY($1)"),
            &[&ids],
        )?;
    }
    Ok(c.execute("DELETE FROM messages WHERE id = ANY($1)", &[&ids])? as usize)
}

/// Everything is folded before anything is deleted: an ask counts as answered by the answer
/// that is deleted in the same call.
fn prune_messages(c: &mut Client, ids: &[i64], now: i64) -> Result<usize> {
    for chunk in ids.chunks(BATCH) {
        fold(c, chunk, now)?;
    }
    let mut gone = 0;
    for chunk in ids.chunks(BATCH) {
        gone += delete(c, chunk)?;
    }
    Ok(gone)
}

on_both! {
    impl RetentionStore {
        fn prune_rows(&self, before: i64, now: i64, below: i64, limit: usize) -> Result<Vec<PruneRow>> {
            self.on(move |c| prune_rows(c, before, now, below, limit as i64))
        }
        fn prune_messages(&self, ids: &[i64], now: i64) -> Result<usize> {
            let ids = ids.to_vec();
            self.in_tx(move |c| prune_messages(c, &ids, now))
        }
    }
}
