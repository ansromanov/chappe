//! The SQL of the stats area on PostgreSQL. [`on_both!`] exposes it as [`StatsStore`] for
//! `Postgres` and `PostgresTx`.
//!
//! What SQLite sums over a comparison (`SUM(x <= b)`) is a `COUNT(*) FILTER (...)` here, and
//! a `SUM` of integers (a `numeric` on PostgreSQL) is cast back to `bigint`.

use postgres::Client;
use postgres::types::ToSql;

use super::{OnClient, on_both, schema_version};
use crate::stats::{MessageCount, Pair, TopicCount, WakeCount, WebhookHealth};
use crate::storage::{
    Counted, DatabaseFacts, MetricCounts, MetricTimes, PeriodFacts, StatsStore, TimeBuckets,
    TrafficFacts,
};
use crate::store::Result;

/// Rows of `(label values..., count)`.
fn grouped(c: &mut Client, sql: &str, labels: usize) -> Result<Counted> {
    c.query(sql, &[])?
        .iter()
        .map(|r| {
            let values = (0..labels)
                .map(|i| r.try_get::<_, String>(i))
                .collect::<std::result::Result<_, _>>()?;
            Ok((values, r.try_get::<_, i64>(labels)?))
        })
        .collect()
}

fn metric_counts(c: &mut Client) -> Result<MetricCounts> {
    let mut by_state = |table: &str| {
        grouped(
            c,
            &format!("SELECT state, COUNT(*) FROM {table} GROUP BY 1"),
            1,
        )
    };
    let deliveries = by_state("deliveries")?;
    let wakes = by_state("wakes")?;
    let approvals = by_state("approvals")?;
    Ok(MetricCounts {
        messages: grouped(
            c,
            "SELECT project, kind, source, SUM(n)::bigint FROM (
                 SELECT project, kind,
                        CASE sender WHEN 'owner' THEN 'owner' WHEN 'forge' THEN 'forge' WHEN 'chappe' THEN 'chappe'
                        ELSE 'agent' END AS source,
                        COUNT(*) AS n
                 FROM messages GROUP BY 1, 2, 3
                 UNION ALL SELECT project, kind, source, n FROM message_rollup) t
             GROUP BY 1, 2, 3",
            3,
        )?,
        rejections: grouped(
            c,
            "SELECT project, reason, COUNT(*) FROM rejections GROUP BY 1, 2",
            2,
        )?,
        asks_closed: grouped(
            c,
            "SELECT project, SUM(n)::bigint FROM (
                 SELECT m.project AS project, COUNT(*) AS n
                 FROM ask_closed a JOIN messages m ON m.id = a.message_id GROUP BY 1
                 UNION ALL SELECT project, closed FROM message_rollup WHERE closed > 0) t
             GROUP BY 1",
            1,
        )?,
        deliveries,
        wakes,
        approvals,
    })
}

/// Durations of whole seconds counted into `bounds` by the database: `inner` selects
/// `labels` label columns named `l0`, `l1`... then `d`, the duration, and `w`, how many times
/// it happened (a row of the rollup stands for many). The bounds are parameters.
fn time_buckets(
    c: &mut Client,
    inner: &str,
    labels: usize,
    bounds: &[f64],
) -> Result<Vec<TimeBuckets>> {
    let cols: String = (1..=bounds.len())
        .map(|i| format!(", COALESCE(SUM(w) FILTER (WHERE d <= ${i}::float8), 0)::bigint"))
        .collect();
    let select = (0..labels).map(|i| format!("l{i}, ")).collect::<String>();
    let group = (1..=labels)
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT {select}COALESCE(SUM(w), 0)::bigint, COALESCE(SUM(d * w), 0)::bigint{cols} FROM ({inner}) t {}",
        if labels == 0 {
            String::new()
        } else {
            format!("GROUP BY {group}")
        }
    );
    let params: Vec<&(dyn ToSql + Sync)> =
        bounds.iter().map(|b| b as &(dyn ToSql + Sync)).collect();
    let mut out = Vec::new();
    for r in c.query(&sql, &params)? {
        let count: i64 = r.try_get(labels)?;
        if count == 0 {
            continue;
        }
        out.push(TimeBuckets {
            labels: (0..labels)
                .map(|i| r.try_get::<_, String>(i))
                .collect::<std::result::Result<_, _>>()?,
            count,
            sum: r.try_get(labels + 1)?,
            buckets: (0..bounds.len())
                .map(|i| r.try_get::<_, i64>(labels + 2 + i))
                .collect::<std::result::Result<_, _>>()?,
        });
    }
    Ok(out)
}

fn metric_times(
    c: &mut Client,
    delivery_bounds: &[f64],
    answer_bounds: &[f64],
) -> Result<MetricTimes> {
    Ok(MetricTimes {
        deliveries: time_buckets(
            c,
            "SELECT d.delivered_at - m.created_at AS d, 1::bigint AS w FROM deliveries d
             JOIN messages m ON m.id = d.message_id
             WHERE d.state = 'delivered' AND d.delivered_at IS NOT NULL
             UNION ALL SELECT secs, n FROM latency_rollup WHERE kind = 'delivery'",
            0,
            delivery_bounds,
        )?,
        answers: time_buckets(
            c,
            "SELECT m.project AS l0, a.created_at - m.created_at AS d, 1::bigint AS w FROM messages a
             JOIN messages m ON m.id = a.answers
             UNION ALL SELECT project, secs, n FROM latency_rollup WHERE kind = 'answer'",
            1,
            answer_bounds,
        )?,
    })
}

/// The size is what the server reports for the whole database, in bytes.
fn database_facts(c: &mut Client) -> Result<DatabaseFacts> {
    let size_bytes: i64 = c
        .query_one("SELECT pg_database_size(current_database())", &[])?
        .try_get(0)?;
    Ok(DatabaseFacts {
        size_bytes,
        schema_version: schema_version(c)? as i64,
    })
}

fn durations(c: &mut Client, sql: &str, since: i64) -> Result<Vec<i64>> {
    c.query(sql, &[&since])?
        .iter()
        .map(|r| Ok(r.try_get(0)?))
        .collect()
}

/// The seconds of the deleted deliveries or answers (`kind`) made in a day that ends after
/// `since`, at least 0, each as many times as it happened.
fn rolled(c: &mut Client, kind: &str, since: i64) -> Result<Vec<i64>> {
    let mut out = Vec::new();
    for r in c.query(
        "SELECT GREATEST(0, secs), n FROM latency_rollup
         WHERE kind = $2 AND (day + 1) * 86400 > $1",
        &[&since, &kind],
    )? {
        let (secs, n): (i64, i64) = (r.try_get(0)?, r.try_get(1)?);
        out.extend(std::iter::repeat_n(secs, n as usize));
    }
    Ok(out)
}

fn period_facts(c: &mut Client, since: i64, now: i64) -> Result<PeriodFacts> {
    // The rollup is by UTC day: a day counts in the window when it ends after `since`.
    let messages = c
        .query(
            "SELECT project, kind, SUM(n)::bigint FROM (
                 SELECT project, kind, COUNT(*) AS n FROM messages WHERE created_at > $1 GROUP BY 1, 2
                 UNION ALL SELECT project, kind, n FROM message_rollup
                           WHERE (day + 1) * 86400 > $1) t
             GROUP BY 1, 2",
            &[&since],
        )?
        .iter()
        .map(|r| {
            Ok(MessageCount {
                project: r.try_get(0)?,
                kind: r.try_get(1)?,
                count: r.try_get(2)?,
            })
        })
        .collect::<Result<_>>()?;
    let mut delivery_times = durations(
        c,
        "SELECT GREATEST(0, d.delivered_at - m.created_at) FROM deliveries d
         JOIN messages m ON m.id = d.message_id
         WHERE d.state = 'delivered' AND d.delivered_at IS NOT NULL AND d.delivered_at > $1",
        since,
    )?;
    let mut answer_times = durations(
        c,
        "SELECT GREATEST(0, a.created_at - m.created_at) FROM messages a
         JOIN messages m ON m.id = a.answers WHERE a.created_at > $1",
        since,
    )?;
    let row = c.query_one(
        "SELECT COUNT(*),
                COUNT(*) FILTER (WHERE EXISTS (SELECT 1 FROM messages a WHERE a.answers = m.id)),
                COUNT(*) FILTER (WHERE m.reply_by < $2
                                   AND NOT EXISTS (SELECT 1 FROM messages a WHERE a.answers = m.id))
         FROM messages m WHERE m.kind = 'ask' AND m.created_at > $1",
        &[&since, &now],
    )?;
    delivery_times.extend(rolled(c, "delivery", since)?);
    answer_times.extend(rolled(c, "answer", since)?);
    let rolled_asks = c.query_one(
        "SELECT COALESCE(SUM(n), 0)::bigint, COALESCE(SUM(answered), 0)::bigint,
                COALESCE(SUM(expired), 0)::bigint
         FROM message_rollup WHERE kind = 'ask' AND (day + 1) * 86400 > $1",
        &[&since],
    )?;
    let (asks, answered, expired): (i64, i64, i64) = (
        row.try_get::<_, i64>(0)? + rolled_asks.try_get::<_, i64>(0)?,
        row.try_get::<_, i64>(1)? + rolled_asks.try_get::<_, i64>(1)?,
        row.try_get::<_, i64>(2)? + rolled_asks.try_get::<_, i64>(2)?,
    );
    let rejections = c
        .query(
            "SELECT reason, COUNT(*) FROM rejections WHERE at > $1 GROUP BY 1",
            &[&since],
        )?
        .iter()
        .map(|r| Ok((r.try_get(0)?, r.try_get(1)?)))
        .collect::<Result<_>>()?;
    let topics = c
        .query(
            "SELECT project, topic, SUM(n)::bigint FROM (
                 SELECT project, topic, COUNT(*) AS n FROM messages WHERE created_at > $1 GROUP BY 1, 2
                 UNION ALL SELECT project, topic, n FROM message_rollup
                           WHERE (day + 1) * 86400 > $1) t
             GROUP BY 1, 2",
            &[&since],
        )?
        .iter()
        .map(|r| {
            Ok(TopicCount {
                project: r.try_get(0)?,
                topic: r.try_get(1)?,
                count: r.try_get(2)?,
            })
        })
        .collect::<Result<_>>()?;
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

fn traffic_since(c: &mut Client, since: i64) -> Result<TrafficFacts> {
    let webhooks = c
        .query(
            "SELECT repo, forge, MAX(at),
                    COUNT(*) FILTER (WHERE outcome IN ('accepted', 'ignored')),
                    COUNT(*) FILTER (WHERE outcome NOT IN ('accepted', 'ignored'))
             FROM webhook_log WHERE at > $1 GROUP BY repo, forge",
            &[&since],
        )?
        .iter()
        .map(|r| {
            Ok(WebhookHealth {
                repo: r.try_get(0)?,
                forge: r.try_get(1)?,
                last_at: r.try_get(2)?,
                ok: r.try_get(3)?,
                failed: r.try_get(4)?,
            })
        })
        .collect::<Result<_>>()?;
    let wakes = c
        .query(
            "SELECT machine, outcome, COUNT(*) FROM wake_log WHERE at > $1 GROUP BY 1, 2",
            &[&since],
        )?
        .iter()
        .map(|r| {
            Ok(WakeCount {
                machine: r.try_get(0)?,
                outcome: r.try_get(1)?,
                count: r.try_get(2)?,
            })
        })
        .collect::<Result<_>>()?;
    let pairs = c
        .query(
            "SELECT f, t, SUM(n)::bigint FROM (
                 SELECT CASE WHEN m.sender IN ('owner', 'forge') THEN m.sender
                             ELSE COALESCE(s.tool, '?') END AS f,
                        COALESCE(r.tool, '?') AS t, COUNT(*) AS n
                 FROM messages m
                 LEFT JOIN sessions s ON s.handle = m.sender
                 LEFT JOIN sessions r ON r.handle = m.to_handle
                 WHERE m.created_at > $1 AND m.to_handle IS NOT NULL
                 GROUP BY 1, 2
                 UNION ALL SELECT from_tool, to_tool, n FROM message_rollup
                           WHERE to_tool <> '' AND (day + 1) * 86400 > $1) u
             GROUP BY 1, 2",
            &[&since],
        )?
        .iter()
        .map(|r| {
            Ok(Pair {
                from: r.try_get(0)?,
                to: r.try_get(1)?,
                count: r.try_get(2)?,
            })
        })
        .collect::<Result<_>>()?;
    Ok(TrafficFacts {
        webhooks,
        wakes,
        pairs,
    })
}

on_both! {
    impl StatsStore {
        fn metric_counts(&self) -> Result<MetricCounts> {
            self.in_tx(metric_counts)
        }
        fn metric_times(&self, delivery_bounds: &[f64], answer_bounds: &[f64]) -> Result<MetricTimes> {
            let (delivery, answer) = (delivery_bounds.to_vec(), answer_bounds.to_vec());
            self.in_tx(move |c| metric_times(c, &delivery, &answer))
        }
        fn database_facts(&self) -> Result<DatabaseFacts> {
            self.in_tx(database_facts)
        }
        fn period_facts(&self, since: i64, now: i64) -> Result<PeriodFacts> {
            self.in_tx(move |c| period_facts(c, since, now))
        }
        fn traffic_since(&self, since: i64) -> Result<TrafficFacts> {
            self.in_tx(move |c| traffic_since(c, since))
        }
    }
}
