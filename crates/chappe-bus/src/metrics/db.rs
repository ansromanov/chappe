//! The series read from the database at scrape time: what the service stores already, so a
//! restart does not lose it and nothing has to be instrumented (docs/adr/0003-observability.md).
//! They are counters only while nobody deletes the rows they count.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::{SERIES, escape, num};
use crate::registry::Filter;
use crate::storage::{Counted, DatabaseFacts, MetricCounts, MetricTimes, TimeBuckets};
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

/// Rows sorted by their label values.
fn sorted(mut rows: Counted) -> Counted {
    rows.sort();
    rows
}

/// One histogram series of whole seconds, written when it has rows, sorted by its labels.
fn histogram(out: &mut String, name: &str, mut rows: Vec<TimeBuckets>) {
    let Some(s) = SERIES.iter().find(|s| s.name == name) else {
        return;
    };
    rows.sort_by(|a, b| a.labels.cmp(&b.labels));
    let bounds = s.buckets.bounds();
    let mut body = String::new();
    for row in rows.iter().filter(|r| r.count > 0) {
        let labelled = |extra: Option<(&str, String)>| {
            let mut parts: Vec<String> = s
                .labels
                .iter()
                .zip(&row.labels)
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
        for (bound, n) in bounds.iter().zip(&row.buckets) {
            let _ = writeln!(
                body,
                "{name}_bucket{} {n}",
                labelled(Some(("le", num(*bound))))
            );
        }
        let _ = writeln!(
            body,
            "{name}_bucket{} {}",
            labelled(Some(("le", "+Inf".into()))),
            row.count
        );
        let _ = writeln!(body, "{name}_sum{} {}", labelled(None), num(row.sum as f64));
        let _ = writeln!(body, "{name}_count{} {}", labelled(None), row.count);
    }
    if !body.is_empty() {
        let _ = writeln!(out, "# HELP {name} {}", s.help);
        let _ = writeln!(out, "# TYPE {name} histogram");
        out.push_str(&body);
    }
}

/// Sessions counted by `(state, tool)`, sorted. The state is the one the page shows, so it
/// is computed, not stored.
fn session_rows<'a>(sessions: impl IntoIterator<Item = (&'a str, &'a str)>) -> Counted {
    let mut counts: BTreeMap<(&str, &str), i64> = BTreeMap::new();
    for key in sessions {
        *counts.entry(key).or_insert(0) += 1;
    }
    counts
        .into_iter()
        .map(|((state, tool), n)| (vec![state.to_string(), tool.to_string()], n))
        .collect()
}

/// The text of the series read from the database, in their order.
fn render(
    counts: MetricCounts,
    times: MetricTimes,
    sessions: Counted,
    db: DatabaseFacts,
) -> String {
    let mut out = String::new();
    for (name, rows) in [
        ("chappe_messages_total", counts.messages),
        ("chappe_rejections_total", counts.rejections),
        ("chappe_asks_closed_total", counts.asks_closed),
        ("chappe_deliveries", counts.deliveries),
        ("chappe_wakes", counts.wakes),
        ("chappe_approvals", counts.approvals),
    ] {
        emit(&mut out, name, &sorted(rows));
    }
    histogram(&mut out, "chappe_delivery_seconds", times.deliveries);
    histogram(&mut out, "chappe_answer_seconds", times.answers);
    emit(&mut out, "chappe_sessions", &sorted(sessions));
    emit(
        &mut out,
        "chappe_database_size_bytes",
        &[(vec![], db.size_bytes)],
    );
    emit(
        &mut out,
        "chappe_database_schema_version",
        &[(vec![], db.schema_version)],
    );
    out
}

/// The bucket bounds of a histogram series.
fn bounds(name: &str) -> &'static [f64] {
    SERIES
        .iter()
        .find(|s| s.name == name)
        .map_or(&[], |s| s.buckets.bounds())
}

impl Store {
    /// The series read from the database: read in one transaction, then shaped.
    fn read_db_series(&self, now: i64) -> Result<String> {
        let (counts, times, db) = self.atomic(|tx| {
            Ok((
                tx.metric_counts()?,
                tx.metric_times(
                    bounds("chappe_delivery_seconds"),
                    bounds("chappe_answer_seconds"),
                )?,
                tx.database_facts()?,
            ))
        })?;
        let sessions = match self.registry().live_sessions(Filter::default(), now) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("chappe-bus: metrics: sessions: {e}");
                Vec::new()
            }
        };
        let sessions = session_rows(
            sessions
                .iter()
                .map(|s| (s.state(now).as_str(), s.tool.as_str())),
        );
        let mut out = render(counts, times, sessions, db);
        let usage = self.usage_series(now)?;
        emit(&mut out, "chappe_usage_tokens_total", &usage.tokens);
        emit(&mut out, "chappe_usage_messages_total", &usage.messages);
        emit(&mut out, "chappe_usage_limit_used_percent", &usage.limits);
        Ok(out)
    }

    /// The whole text of `/metrics`: the series counted in the process, and the ones read from
    /// the database (as of at most ten seconds ago).
    pub fn scrape(&self, now: i64) -> Result<String> {
        let mut out = self.metrics().render();
        let db = self.metrics().cached(now, || {
            self.read_db_series(now)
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
#[allow(
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "tests seed and read rows directly (ADR 0004)"
)]
mod tests;
