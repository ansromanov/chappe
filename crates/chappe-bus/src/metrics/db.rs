//! The series read from the database at scrape time: what the service stores already, so a
//! restart does not lose it and nothing has to be instrumented (docs/adr/0003-observability.md).
//! They are counters only while nobody deletes the rows they count.

use std::fmt::Write as _;

use rusqlite::Connection;

use super::{SERIES, escape, num};
use crate::registry::Filter;
use crate::store::{Result, Store};

/// One series, written when it has rows.
fn emit(out: &mut String, name: &str, rows: &[(Vec<String>, i64)]) {
    let Some(s) = SERIES.iter().find(|s| s.name == name) else {
        return;
    };
    if rows.is_empty() {
        return;
    }
    let kind = match s.kind {
        super::Kind::Counter => "counter",
        super::Kind::Gauge => "gauge",
        super::Kind::Histogram => "histogram",
    };
    let _ = writeln!(out, "# HELP {name} {}", s.help);
    let _ = writeln!(out, "# TYPE {name} {kind}");
    for (values, n) in rows {
        let labels: Vec<String> = s
            .labels
            .iter()
            .zip(values)
            .map(|(l, v)| format!("{l}=\"{}\"", escape(v)))
            .collect();
        if labels.is_empty() {
            let _ = writeln!(out, "{name} {n}");
        } else {
            let _ = writeln!(out, "{name}{{{}}} {n}", labels.join(","));
        }
    }
}

/// Rows of `(label values..., count)`.
fn grouped(
    conn: &Connection,
    sql: &str,
    labels: usize,
) -> rusqlite::Result<Vec<(Vec<String>, i64)>> {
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

/// A histogram of whole seconds, counted by the database: `inner` selects the label columns
/// (as many as the series has) and `d`, the duration.
fn emit_hist(conn: &Connection, out: &mut String, name: &str, inner: &str) -> rusqlite::Result<()> {
    let Some(s) = SERIES.iter().find(|s| s.name == name) else {
        return Ok(());
    };
    let bounds = s.buckets.bounds();
    let cols: String = bounds
        .iter()
        .map(|b| format!(", COALESCE(SUM(d <= {b}), 0)"))
        .collect();
    let labels = s.labels.len();
    let group = (1..=labels)
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let select = (0..labels).map(|i| format!("l{i}, ")).collect::<String>();
    let sql = format!(
        "SELECT {select}COUNT(*), COALESCE(SUM(d), 0){cols} FROM ({inner}) {}",
        if labels == 0 {
            String::new()
        } else {
            format!("GROUP BY {group} ORDER BY {group}")
        }
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut body = String::new();
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let values: Vec<String> = (0..labels)
            .map(|i| r.get::<_, String>(i))
            .collect::<rusqlite::Result<_>>()?;
        let count: i64 = r.get(labels)?;
        if count == 0 {
            continue;
        }
        let sum: i64 = r.get(labels + 1)?;
        let labelled = |extra: Option<(&str, String)>| {
            let mut parts: Vec<String> = s
                .labels
                .iter()
                .zip(&values)
                .map(|(l, v)| format!("{l}=\"{}\"", escape(v)))
                .collect();
            if let Some((k, v)) = extra {
                parts.push(format!("{k}=\"{v}\""));
            }
            if parts.is_empty() {
                String::new()
            } else {
                format!("{{{}}}", parts.join(","))
            }
        };
        for (i, bound) in bounds.iter().enumerate() {
            let n: i64 = r.get(labels + 2 + i)?;
            let _ = writeln!(
                body,
                "{name}_bucket{} {n}",
                labelled(Some(("le", num(*bound))))
            );
        }
        let _ = writeln!(
            body,
            "{name}_bucket{} {count}",
            labelled(Some(("le", "+Inf".into())))
        );
        let _ = writeln!(body, "{name}_sum{} {}", labelled(None), num(sum as f64));
        let _ = writeln!(body, "{name}_count{} {count}", labelled(None));
    }
    if !body.is_empty() {
        let _ = writeln!(out, "# HELP {name} {}", s.help);
        let _ = writeln!(out, "# TYPE {name} histogram");
        out.push_str(&body);
    }
    Ok(())
}

fn read(conn: &Connection, now: i64) -> rusqlite::Result<String> {
    let mut out = String::new();
    emit(
        &mut out,
        "chappe_messages_total",
        &grouped(
            conn,
            "SELECT project, kind,
                    CASE sender WHEN 'owner' THEN 'owner' WHEN 'forge' THEN 'forge' ELSE 'agent' END,
                    COUNT(*)
             FROM messages GROUP BY 1, 2, 3 ORDER BY 1, 2, 3",
            3,
        )?,
    );
    emit(
        &mut out,
        "chappe_rejections_total",
        &grouped(
            conn,
            "SELECT project, reason, COUNT(*) FROM rejections GROUP BY 1, 2 ORDER BY 1, 2",
            2,
        )?,
    );
    emit(
        &mut out,
        "chappe_asks_closed_total",
        &grouped(
            conn,
            "SELECT m.project, COUNT(*) FROM ask_closed c JOIN messages m ON m.id = c.message_id
             GROUP BY 1 ORDER BY 1",
            1,
        )?,
    );
    for (name, sql) in [
        (
            "chappe_deliveries",
            "SELECT state, COUNT(*) FROM deliveries GROUP BY 1 ORDER BY 1",
        ),
        (
            "chappe_wakes",
            "SELECT state, COUNT(*) FROM wakes GROUP BY 1 ORDER BY 1",
        ),
        (
            "chappe_approvals",
            "SELECT state, COUNT(*) FROM approvals GROUP BY 1 ORDER BY 1",
        ),
    ] {
        emit(&mut out, name, &grouped(conn, sql, 1)?);
    }
    emit_hist(
        conn,
        &mut out,
        "chappe_delivery_seconds",
        "SELECT d.delivered_at - m.created_at AS d FROM deliveries d
         JOIN messages m ON m.id = d.message_id
         WHERE d.state = 'delivered' AND d.delivered_at IS NOT NULL",
    )?;
    emit_hist(
        conn,
        &mut out,
        "chappe_answer_seconds",
        "SELECT m.project AS l0, a.created_at - m.created_at AS d FROM messages a
         JOIN messages m ON m.id = a.answers",
    )?;
    // Sessions: the state is the one the page shows, so it is computed, not stored.
    let sessions = match crate::registry::live_sessions(conn, Filter::default(), now) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("chappe-bus: metrics: sessions: {e}");
            Vec::new()
        }
    };
    let mut counts: std::collections::BTreeMap<(String, String), i64> = Default::default();
    for s in &sessions {
        *counts
            .entry((s.state(now).as_str().to_string(), s.tool.clone()))
            .or_insert(0) += 1;
    }
    let rows: Vec<_> = counts
        .into_iter()
        .map(|((state, tool), n)| (vec![state, tool], n))
        .collect();
    emit(&mut out, "chappe_sessions", &rows);
    let pages: i64 = conn.query_row("PRAGMA page_count", [], |r| r.get(0))?;
    let size: i64 = conn.query_row("PRAGMA page_size", [], |r| r.get(0))?;
    emit(
        &mut out,
        "chappe_database_size_bytes",
        &[(vec![], pages * size)],
    );
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    emit(
        &mut out,
        "chappe_database_schema_version",
        &[(vec![], version)],
    );
    Ok(out)
}

impl Store {
    /// The whole text of `/metrics`: the series counted in the process, and the ones read from
    /// the database (as of at most ten seconds ago).
    pub fn scrape(&self, now: i64) -> Result<String> {
        let mut out = self.metrics().render();
        let db = self.metrics().cached(now, || {
            read(&self.conn(), now)
                .map_err(|e| eprintln!("chappe-bus: metrics: {e}"))
                .ok()
        });
        if let Some(text) = db {
            out.push_str(&text);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests;
