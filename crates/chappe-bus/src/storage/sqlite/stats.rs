//! The SQL of the stats area. One blanket impl over [`OnConn`] exposes it as
//! [`StatsStore`] for both `Sqlite` and `SqliteTx`.

use rusqlite::{Connection, params};

use super::{OnConn, schema_version};
use crate::stats::{MessageCount, Pair, TopicCount, WakeCount, WebhookHealth};
use crate::storage::{
    Counted, DatabaseFacts, MetricCounts, MetricTimes, PeriodFacts, StatsStore, TimeBuckets,
    TrafficFacts,
};
use crate::store::Result;

/// Rows of `(label values..., count)`.
fn grouped(conn: &Connection, sql: &str, labels: usize) -> rusqlite::Result<Counted> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |r| {
        let mut values = Vec::with_capacity(labels);
        for i in 0..labels {
            values.push(r.get::<_, String>(i)?);
        }
        Ok((values, r.get::<_, i64>(labels)?))
    })?;
    rows.collect()
}

fn metric_counts(conn: &Connection) -> rusqlite::Result<MetricCounts> {
    let by_state = |table: &str| {
        grouped(
            conn,
            &format!("SELECT state, COUNT(*) FROM {table} GROUP BY 1"),
            1,
        )
    };
    Ok(MetricCounts {
        messages: grouped(
            conn,
            "SELECT project, kind, source, SUM(n) FROM (
                 SELECT project, kind,
                        CASE sender WHEN 'owner' THEN 'owner' WHEN 'forge' THEN 'forge' WHEN 'chappe' THEN 'chappe'
                        ELSE 'agent' END AS source,
                        COUNT(*) AS n
                 FROM messages GROUP BY 1, 2, 3
                 UNION ALL SELECT project, kind, source, n FROM message_rollup)
             GROUP BY 1, 2, 3",
            3,
        )?,
        rejections: grouped(
            conn,
            "SELECT project, reason, COUNT(*) FROM rejections GROUP BY 1, 2",
            2,
        )?,
        asks_closed: grouped(
            conn,
            "SELECT project, SUM(n) FROM (
                 SELECT m.project AS project, COUNT(*) AS n
                 FROM ask_closed c JOIN messages m ON m.id = c.message_id GROUP BY 1
                 UNION ALL SELECT project, closed FROM message_rollup WHERE closed > 0)
             GROUP BY 1",
            1,
        )?,
        deliveries: by_state("deliveries")?,
        wakes: by_state("wakes")?,
        approvals: by_state("approvals")?,
    })
}

/// Durations of whole seconds counted into `bounds` by the database: `inner` selects
/// `labels` label columns named `l0`, `l1`... then `d`, the duration, and `w`, how many
/// times it happened (a row of the rollup stands for many).
fn time_buckets(
    conn: &Connection,
    inner: &str,
    labels: usize,
    bounds: &[f64],
) -> rusqlite::Result<Vec<TimeBuckets>> {
    let cols: String = bounds
        .iter()
        .map(|b| format!(", COALESCE(SUM(w * (d <= {b})), 0)"))
        .collect();
    let select = (0..labels).map(|i| format!("l{i}, ")).collect::<String>();
    let group = (1..=labels)
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT {select}COALESCE(SUM(w), 0), COALESCE(SUM(d * w), 0){cols} FROM ({inner}) {}",
        if labels == 0 {
            String::new()
        } else {
            format!("GROUP BY {group}")
        }
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query([])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let count: i64 = r.get(labels)?;
        if count == 0 {
            continue;
        }
        out.push(TimeBuckets {
            labels: (0..labels)
                .map(|i| r.get::<_, String>(i))
                .collect::<rusqlite::Result<_>>()?,
            count,
            sum: r.get(labels + 1)?,
            buckets: (0..bounds.len())
                .map(|i| r.get::<_, i64>(labels + 2 + i))
                .collect::<rusqlite::Result<_>>()?,
        });
    }
    Ok(out)
}

fn metric_times(
    conn: &Connection,
    delivery_bounds: &[f64],
    answer_bounds: &[f64],
) -> rusqlite::Result<MetricTimes> {
    Ok(MetricTimes {
        deliveries: time_buckets(
            conn,
            "SELECT d.delivered_at - m.created_at AS d, 1 AS w FROM deliveries d
             JOIN messages m ON m.id = d.message_id
             WHERE d.state = 'delivered' AND d.delivered_at IS NOT NULL
             UNION ALL SELECT secs, n FROM latency_rollup WHERE kind = 'delivery'",
            0,
            delivery_bounds,
        )?,
        answers: time_buckets(
            conn,
            "SELECT m.project AS l0, a.created_at - m.created_at AS d, 1 AS w FROM messages a
             JOIN messages m ON m.id = a.answers
             UNION ALL SELECT project, secs, n FROM latency_rollup WHERE kind = 'answer'",
            1,
            answer_bounds,
        )?,
    })
}

fn database_facts(conn: &Connection) -> rusqlite::Result<DatabaseFacts> {
    let pages: i64 = conn.query_row("PRAGMA page_count", [], |r| r.get(0))?;
    let size: i64 = conn.query_row("PRAGMA page_size", [], |r| r.get(0))?;
    Ok(DatabaseFacts {
        size_bytes: pages * size,
        schema_version: schema_version(conn)? as i64,
    })
}

fn period_facts(conn: &Connection, since: i64, now: i64) -> rusqlite::Result<PeriodFacts> {
    let durations = |sql: &str| -> rusqlite::Result<Vec<i64>> {
        conn.prepare(sql)?
            .query_map([since], |r| r.get::<_, i64>(0))?
            .collect()
    };
    // The rollup is by UTC day: a day counts in the window when it ends after `since`.
    let rolled = |kind: &str| -> rusqlite::Result<Vec<i64>> {
        let mut out = Vec::new();
        let mut stmt = conn.prepare(
            "SELECT MAX(0, secs), n FROM latency_rollup
             WHERE kind = ?2 AND (day + 1) * 86400 > ?1",
        )?;
        let rows = stmt.query_map(params![since, kind], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (secs, n) = row?;
            out.extend(std::iter::repeat_n(secs, n as usize));
        }
        Ok(out)
    };
    let messages = conn
        .prepare(
            "SELECT project, kind, SUM(n) FROM (
                 SELECT project, kind, COUNT(*) AS n FROM messages WHERE created_at > ?1 GROUP BY 1, 2
                 UNION ALL SELECT project, kind, n FROM message_rollup
                           WHERE (day + 1) * 86400 > ?1)
             GROUP BY 1, 2",
        )?
        .query_map([since], |r| {
            Ok(MessageCount {
                project: r.get(0)?,
                kind: r.get(1)?,
                count: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut delivery_times = durations(
        "SELECT MAX(0, d.delivered_at - m.created_at) FROM deliveries d
         JOIN messages m ON m.id = d.message_id
         WHERE d.state = 'delivered' AND d.delivered_at IS NOT NULL AND d.delivered_at > ?1",
    )?;
    let mut answer_times = durations(
        "SELECT MAX(0, a.created_at - m.created_at) FROM messages a
         JOIN messages m ON m.id = a.answers WHERE a.created_at > ?1",
    )?;
    delivery_times.extend(rolled("delivery")?);
    answer_times.extend(rolled("answer")?);
    let (asks, answered, expired): (i64, i64, i64) = conn.query_row(
        "SELECT COUNT(*),
                COALESCE(SUM(EXISTS (SELECT 1 FROM messages a WHERE a.answers = m.id)), 0),
                COALESCE(SUM(m.reply_by < ?2 AND NOT EXISTS (SELECT 1 FROM messages a WHERE a.answers = m.id)), 0)
         FROM messages m WHERE m.kind = 'ask' AND m.created_at > ?1",
        params![since, now],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let (r_asks, r_answered, r_expired): (i64, i64, i64) = conn.query_row(
        "SELECT COALESCE(SUM(n), 0), COALESCE(SUM(answered), 0), COALESCE(SUM(expired), 0)
         FROM message_rollup WHERE kind = 'ask' AND (day + 1) * 86400 > ?1",
        [since],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let (asks, answered, expired) = (asks + r_asks, answered + r_answered, expired + r_expired);
    let rejections = conn
        .prepare("SELECT reason, COUNT(*) FROM rejections WHERE at > ?1 GROUP BY 1")?
        .query_map([since], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let topics = conn
        .prepare(
            "SELECT project, topic, SUM(n) FROM (
                 SELECT project, topic, COUNT(*) AS n FROM messages WHERE created_at > ?1 GROUP BY 1, 2
                 UNION ALL SELECT project, topic, n FROM message_rollup
                           WHERE (day + 1) * 86400 > ?1)
             GROUP BY 1, 2",
        )?
        .query_map([since], |r| {
            Ok(TopicCount {
                project: r.get(0)?,
                topic: r.get(1)?,
                count: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(PeriodFacts {
        messages,
        delivery_times,
        answer_times,
        asks,
        answered,
        expired,
        rejections,
        topics,
    })
}

fn traffic_since(conn: &Connection, since: i64) -> rusqlite::Result<TrafficFacts> {
    let webhooks = conn
        .prepare(
            "SELECT repo, forge, MAX(at),
                    SUM(outcome IN ('accepted', 'ignored')), SUM(outcome NOT IN ('accepted', 'ignored'))
             FROM webhook_log WHERE at > ?1 GROUP BY repo, forge",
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
        .prepare("SELECT machine, outcome, COUNT(*) FROM wake_log WHERE at > ?1 GROUP BY 1, 2")?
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
            "SELECT f, t, SUM(n) FROM (
                 SELECT CASE WHEN m.sender IN ('owner', 'forge') THEN m.sender ELSE COALESCE(s.tool, '?') END AS f,
                        COALESCE(r.tool, '?') AS t, COUNT(*) AS n
                 FROM messages m
                 LEFT JOIN sessions s ON s.handle = m.sender
                 LEFT JOIN sessions r ON r.handle = m.to_handle
                 WHERE m.created_at > ?1 AND m.to_handle IS NOT NULL
                 GROUP BY 1, 2
                 UNION ALL SELECT from_tool, to_tool, n FROM message_rollup
                           WHERE to_tool <> '' AND (day + 1) * 86400 > ?1)
             GROUP BY 1, 2",
        )?
        .query_map([since], |r| {
            Ok(Pair {
                from: r.get(0)?,
                to: r.get(1)?,
                count: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(TrafficFacts {
        webhooks,
        wakes,
        pairs,
    })
}

impl<T: OnConn> StatsStore for T {
    fn metric_counts(&self) -> Result<MetricCounts> {
        self.in_tx(metric_counts)
    }
    fn metric_times(&self, delivery_bounds: &[f64], answer_bounds: &[f64]) -> Result<MetricTimes> {
        self.in_tx(|c| metric_times(c, delivery_bounds, answer_bounds))
    }
    fn database_facts(&self) -> Result<DatabaseFacts> {
        self.in_tx(database_facts)
    }
    fn period_facts(&self, since: i64, now: i64) -> Result<PeriodFacts> {
        self.in_tx(|c| period_facts(c, since, now))
    }
    fn traffic_since(&self, since: i64) -> Result<TrafficFacts> {
        self.in_tx(|c| traffic_since(c, since))
    }
}
