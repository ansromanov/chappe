//! The numbers of the `/stats` page (docs/adr/0003-observability.md): read from the database, so
//! they survive a restart. Webhook deliveries and wake outcomes were not kept before; they are
//! now, in two small logs that are pruned after thirty days.
//!
//! Nothing here names a handle: who talks to whom is by tool.

use rusqlite::{Connection, params};

use crate::messaging::percentile;
use crate::store::{Result, Store};

const DAY: i64 = 86_400;
/// How long the two logs are kept.
const KEEP_LOGS_SECS: i64 = 30 * DAY;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct MessageCount {
    pub project: String,
    pub kind: String,
    pub count: i64,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Latency {
    pub count: i64,
    pub median: Option<i64>,
    pub p95: Option<i64>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct TopicCount {
    pub project: String,
    pub topic: String,
    pub count: i64,
}

/// What happened in one window: the last day, or the last seven.
#[derive(Debug, Default)]
pub struct Period {
    pub messages: Vec<MessageCount>,
    pub deliveries: Latency,
    pub answers: Latency,
    pub asks: i64,
    pub answered: i64,
    /// Asks whose time passed without an answer.
    pub expired: i64,
    /// Refusals by reason: the budgets and the loop guard.
    pub rejections: Vec<(String, i64)>,
    pub topics: Vec<TopicCount>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct WebhookHealth {
    pub repo: String,
    pub forge: String,
    pub last_at: i64,
    pub ok: i64,
    pub failed: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct WakeCount {
    pub machine: String,
    pub outcome: String,
    pub count: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Pair {
    pub from: String,
    pub to: String,
    pub count: i64,
}

#[derive(Debug, Default)]
pub struct Stats {
    pub today: Period,
    pub week: Period,
    /// The last seven days.
    pub webhooks: Vec<WebhookHealth>,
    pub wakes: Vec<WakeCount>,
    pub pairs: Vec<Pair>,
}

fn latency(mut taken: Vec<i64>) -> Latency {
    taken.sort_unstable();
    Latency {
        count: taken.len() as i64,
        median: percentile(&taken, 50),
        p95: percentile(&taken, 95),
    }
}

fn period(conn: &Connection, now: i64, window: i64) -> rusqlite::Result<Period> {
    let since = now - window;
    let mut p = Period::default();
    let mut stmt = conn.prepare(
        "SELECT project, kind, COUNT(*) FROM messages WHERE created_at > ?1
         GROUP BY 1, 2 ORDER BY 3 DESC, 1, 2",
    )?;
    p.messages = stmt
        .query_map([since], |r| {
            Ok(MessageCount {
                project: r.get(0)?,
                kind: r.get(1)?,
                count: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let durations = |sql: &str| -> rusqlite::Result<Vec<i64>> {
        conn.prepare(sql)?
            .query_map([since], |r| r.get::<_, i64>(0))?
            .collect()
    };
    p.deliveries = latency(durations(
        "SELECT MAX(0, d.delivered_at - m.created_at) FROM deliveries d
         JOIN messages m ON m.id = d.message_id
         WHERE d.state = 'delivered' AND d.delivered_at IS NOT NULL AND d.delivered_at > ?1",
    )?);
    p.answers = latency(durations(
        "SELECT MAX(0, a.created_at - m.created_at) FROM messages a
         JOIN messages m ON m.id = a.answers WHERE a.created_at > ?1",
    )?);
    (p.asks, p.answered, p.expired) = conn.query_row(
        "SELECT COUNT(*),
                COALESCE(SUM(EXISTS (SELECT 1 FROM messages a WHERE a.answers = m.id)), 0),
                COALESCE(SUM(m.reply_by < ?2 AND NOT EXISTS (SELECT 1 FROM messages a WHERE a.answers = m.id)), 0)
         FROM messages m WHERE m.kind = 'ask' AND m.created_at > ?1",
        params![since, now],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    p.rejections = conn
        .prepare(
            "SELECT reason, COUNT(*) FROM rejections WHERE at > ?1 GROUP BY 1 ORDER BY 2 DESC, 1",
        )?
        .query_map([since], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    p.topics = conn
        .prepare(
            "SELECT project, topic, COUNT(*) FROM messages WHERE created_at > ?1
             GROUP BY 1, 2 ORDER BY 3 DESC, 1, 2 LIMIT 10",
        )?
        .query_map([since], |r| {
            Ok(TopicCount {
                project: r.get(0)?,
                topic: r.get(1)?,
                count: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(p)
}

fn read(conn: &Connection, now: i64) -> rusqlite::Result<Stats> {
    let since = now - 7 * DAY;
    let webhooks = conn
        .prepare(
            "SELECT repo, forge, MAX(at),
                    SUM(outcome IN ('accepted', 'ignored')), SUM(outcome NOT IN ('accepted', 'ignored'))
             FROM webhook_log WHERE at > ?1 GROUP BY repo, forge ORDER BY repo, forge",
        )?
        .query_map([since], |r| {
            Ok(WebhookHealth {
                repo: r.get(0)?,
                forge: r.get(1)?,
                last_at: r.get(2)?,
                ok: r.get(3)?,
                failed: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let wakes = conn
        .prepare(
            "SELECT machine, outcome, COUNT(*) FROM wake_log WHERE at > ?1
             GROUP BY 1, 2 ORDER BY 1, 3 DESC, 2",
        )?
        .query_map([since], |r| {
            Ok(WakeCount {
                machine: r.get(0)?,
                outcome: r.get(1)?,
                count: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let pairs = conn
        .prepare(
            "SELECT CASE WHEN m.sender IN ('owner', 'forge') THEN m.sender ELSE COALESCE(s.tool, '?') END,
                    COALESCE(r.tool, '?'), COUNT(*)
             FROM messages m
             LEFT JOIN sessions s ON s.handle = m.sender
             LEFT JOIN sessions r ON r.handle = m.to_handle
             WHERE m.created_at > ?1 AND m.to_handle IS NOT NULL
             GROUP BY 1, 2 ORDER BY 3 DESC, 1, 2",
        )?
        .query_map([since], |r| {
            Ok(Pair {
                from: r.get(0)?,
                to: r.get(1)?,
                count: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Stats {
        today: period(conn, now, DAY)?,
        week: period(conn, now, 7 * DAY)?,
        webhooks,
        wakes,
        pairs,
    })
}

/// The same, on a connection the caller already holds.
pub(crate) fn log_wake_on(
    conn: &Connection,
    machine: &str,
    outcome: &str,
    now: i64,
) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM wake_log WHERE at < ?1", [now - KEEP_LOGS_SECS])?;
    conn.execute(
        "INSERT INTO wake_log (at, machine, outcome) VALUES (?1, ?2, ?3)",
        params![now, machine, outcome],
    )?;
    Ok(())
}

impl Store {
    pub fn stats(&self, now: i64) -> Result<Stats> {
        Ok(read(&self.conn(), now)?)
    }

    /// Keeps a webhook delivery: what came and how it ended, never what it said. `repo` is `?`
    /// before the body is read.
    pub fn log_webhook(
        &self,
        forge: &str,
        repo: &str,
        event: &str,
        outcome: &str,
        now: i64,
    ) -> Result<()> {
        let conn = self.conn();
        conn.execute(
            "DELETE FROM webhook_log WHERE at < ?1",
            [now - KEEP_LOGS_SECS],
        )?;
        conn.execute(
            "INSERT INTO webhook_log (at, forge, repo, event, outcome) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![now, forge, repo, event, outcome],
        )?;
        Ok(())
    }

    /// Keeps the outcome of a wake with the machine that reported it.
    pub fn log_wake(&self, machine: &str, outcome: &str, now: i64) -> Result<()> {
        Ok(log_wake_on(&self.conn(), machine, outcome, now)?)
    }
}

#[cfg(test)]
mod tests;
