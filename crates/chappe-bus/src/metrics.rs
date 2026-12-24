//! Metrics in the Prometheus text format (docs/adr/0003-observability.md).
//!
//! What the service stores is read from the database at scrape time; what nothing stores is
//! counted here, in the process. Every series is declared once in [`SERIES`] with its labels: a
//! label that is not listed there is refused, so a handle, a person or a message text cannot become
//! a label by a slip. The list is also the reference of the documentation.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Mutex;
use std::time::Instant;

use axum::Router;
use axum::extract::{MatchedPath, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::get;

use crate::web::Shared;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Counter,
    Gauge,
    Histogram,
}

/// Bucket bounds, in seconds.
#[derive(Clone, Copy)]
pub enum Buckets {
    /// A request: milliseconds to seconds.
    Fast,
    /// A delivery or an answer: seconds to a day.
    Slow,
}

impl Buckets {
    fn bounds(self) -> &'static [f64] {
        match self {
            Buckets::Fast => &[
                0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
            ],
            Buckets::Slow => &[
                1.0, 5.0, 15.0, 60.0, 300.0, 900.0, 3600.0, 14_400.0, 86_400.0,
            ],
        }
    }
}

pub struct Series {
    pub name: &'static str,
    pub kind: Kind,
    pub help: &'static str,
    /// The labels, in the order they are written.
    pub labels: &'static [&'static str],
    pub buckets: Buckets,
}

const fn gauge(name: &'static str, help: &'static str, labels: &'static [&'static str]) -> Series {
    Series {
        name,
        kind: Kind::Gauge,
        help,
        labels,
        buckets: Buckets::Fast,
    }
}

const fn counter(
    name: &'static str,
    help: &'static str,
    labels: &'static [&'static str],
) -> Series {
    Series {
        name,
        kind: Kind::Counter,
        help,
        labels,
        buckets: Buckets::Fast,
    }
}

/// Every series of the service that is counted in the process or written by [`Metrics::render`].
pub const SERIES: &[Series] = &[
    // Read from the database at scrape time (see `metrics/db.rs`).
    counter(
        "chappe_usage_tokens_total",
        "Tokens the sessions used, by tool, machine, project, model and class (input, cache_read, cache_write, cache_write_1h, output).",
        &["tool", "machine", "project", "model", "class"],
    ),
    counter(
        "chappe_usage_messages_total",
        "Messages of the sessions, by tool, machine, project and way (direct, subagent or chappe).",
        &["tool", "machine", "project", "way"],
    ),
    gauge(
        "chappe_usage_limit_used_percent",
        "The used share of a subscription limit window that has not reset, by account, tool and window.",
        &["account", "tool", "window"],
    ),
    Series {
        name: "chappe_delivery_seconds",
        kind: Kind::Histogram,
        help: "Time from a message being stored to its delivery to a session.",
        labels: &[],
        buckets: Buckets::Slow,
    },
    Series {
        name: "chappe_answer_seconds",
        kind: Kind::Histogram,
        help: "Time from an ask to its answer, by project.",
        labels: &["project"],
        buckets: Buckets::Slow,
    },
    counter(
        "chappe_messages_total",
        "Messages stored, by project, kind and who wrote them (agent, owner or forge).",
        &["project", "kind", "source"],
    ),
    counter(
        "chappe_rejections_total",
        "Messages the rules turned away, by project and reason (secret, hour, asks, duplicate, announce).",
        &["project", "reason"],
    ),
    counter(
        "chappe_asks_closed_total",
        "Asks whose time ran out unanswered, by project.",
        &["project"],
    ),
    gauge(
        "chappe_deliveries",
        "Deliveries to sessions now, by state (queued, handed, delivered, expired).",
        &["state"],
    ),
    gauge(
        "chappe_sessions",
        "Sessions that have not ended, by state (active, idle) and tool.",
        &["state", "tool"],
    ),
    gauge(
        "chappe_wakes",
        "Wake requests, by state (pending, claimed, done, expired).",
        &["state"],
    ),
    gauge(
        "chappe_approvals",
        "Approval requests, by state (pending, approved, denied, expired).",
        &["state"],
    ),
    gauge(
        "chappe_database_size_bytes",
        "Size of the database in bytes.",
        &[],
    ),
    gauge(
        "chappe_database_schema_version",
        "The schema version of the database.",
        &[],
    ),
    // Counted in the process.
    counter(
        "chappe_webhooks_total",
        "Forge webhooks by forge, event (comment, merged, release, run, other, unknown) and outcome (accepted, ignored, bad_signature, bad_request, error).",
        &["forge", "event", "outcome"],
    ),
    counter(
        "chappe_wake_outcomes_total",
        "Reported outcomes of wake requests (woken, deferred, failed, unsupported).",
        &["outcome"],
    ),
    counter(
        "chappe_session_ends_total",
        "Sessions that ended, by reason (leave, steward_replace, steward_removed) and tool.",
        &["reason", "tool"],
    ),
    counter(
        "chappe_policy_reload_errors_total",
        "Policy files rejected on reload; the previous policy stays.",
        &[],
    ),
    counter(
        "chappe_collision_notes_total",
        "Collisions told to a pair of sessions (two notes each).",
        &[],
    ),
    counter(
        "chappe_http_requests_total",
        "HTTP requests by route (the route pattern, not the path) and status.",
        &["route", "status"],
    ),
    Series {
        name: "chappe_http_request_duration_seconds",
        kind: Kind::Histogram,
        help: "Time to answer an HTTP request, by route.",
        labels: &["route"],
        buckets: Buckets::Fast,
    },
    Series {
        name: "chappe_build_info",
        kind: Kind::Gauge,
        help: "The version of the service; the value is always 1.",
        labels: &["version"],
        buckets: Buckets::Fast,
    },
];

fn series(name: &str) -> Option<&'static Series> {
    SERIES.iter().find(|s| s.name == name)
}

/// The database is read at most this often, whatever the scrape interval.
const SCRAPE_CACHE_SECS: i64 = 10;

type Key = (&'static str, Vec<String>);

#[derive(Default)]
struct Hist {
    /// Per bucket (not cumulative); the last is the overflow.
    counts: Vec<u64>,
    sum: f64,
    count: u64,
}

#[derive(Default)]
struct Inner {
    counters: BTreeMap<Key, u64>,
    hists: BTreeMap<Key, Hist>,
}

#[derive(Default)]
pub struct Metrics {
    inner: Mutex<Inner>,
    /// The last scrape of the database and when it was made.
    cache: Mutex<Option<(i64, String)>>,
}

/// The values in the order of the declared labels, or none when the call does not name exactly
/// them.
fn ordered(s: &Series, labels: &[(&str, &str)]) -> Option<Vec<String>> {
    if labels.len() != s.labels.len() {
        return None;
    }
    s.labels
        .iter()
        .map(|want| {
            labels
                .iter()
                .find(|(k, _)| k == want)
                .map(|(_, v)| (*v).to_string())
        })
        .collect()
}

pub(super) fn escape(v: &str) -> String {
    v.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

fn labels_text(names: &[&str], values: &[String], extra: Option<(&str, &str)>) -> String {
    let mut parts: Vec<String> = names
        .iter()
        .zip(values)
        .map(|(n, v)| format!("{n}=\"{}\"", escape(v)))
        .collect();
    if let Some((n, v)) = extra {
        parts.push(format!("{n}=\"{v}\""));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("{{{}}}", parts.join(","))
    }
}

/// Seconds as Prometheus wants a float: no exponent for the values we have.
pub(super) fn num(v: f64) -> String {
    let s = format!("{v:.6}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

impl Metrics {
    pub fn new() -> Metrics {
        Metrics::default()
    }

    /// The text read from the database, as of at most [`SCRAPE_CACHE_SECS`] ago.
    pub(crate) fn cached(&self, now: i64, read: impl FnOnce() -> Option<String>) -> Option<String> {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, text)) = cache
            .as_ref()
            .filter(|(at, _)| now - at < SCRAPE_CACHE_SECS)
        {
            return Some(text.clone());
        }
        let text = read()?;
        *cache = Some((now, text.clone()));
        Some(text)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Counts one occurrence. A series that is not declared, or labels that are not exactly its
    /// own, are ignored: a wrong call must not become a new series.
    pub fn inc(&self, name: &str, labels: &[(&str, &str)]) {
        let Some(s) = series(name) else { return };
        let Some(values) = ordered(s, labels) else {
            return;
        };
        *self.lock().counters.entry((s.name, values)).or_insert(0) += 1;
    }

    /// Records a duration, in seconds.
    pub fn observe(&self, name: &str, labels: &[(&str, &str)], secs: f64) {
        let Some(s) = series(name).filter(|s| s.kind == Kind::Histogram) else {
            return;
        };
        let Some(values) = ordered(s, labels) else {
            return;
        };
        let bounds = s.buckets.bounds();
        let mut inner = self.lock();
        let h = inner.hists.entry((s.name, values)).or_default();
        if h.counts.is_empty() {
            h.counts = vec![0; bounds.len() + 1];
        }
        let at = bounds
            .iter()
            .position(|b| secs <= *b)
            .unwrap_or(bounds.len());
        h.counts[at] += 1;
        h.sum += secs;
        h.count += 1;
    }

    /// The text of the series counted in the process.
    pub fn render(&self) -> String {
        let inner = self.lock();
        let mut out = String::new();
        for s in SERIES {
            let kind = match s.kind {
                Kind::Counter => "counter",
                Kind::Gauge => "gauge",
                Kind::Histogram => "histogram",
            };
            let mut body = String::new();
            match s.kind {
                Kind::Counter => {
                    for ((_, values), n) in inner
                        .counters
                        .iter()
                        .filter(|((name, _), _)| *name == s.name)
                    {
                        let _ = writeln!(
                            body,
                            "{}{} {n}",
                            s.name,
                            labels_text(s.labels, values, None)
                        );
                    }
                }
                Kind::Gauge => {
                    if s.name == "chappe_build_info" {
                        let _ = writeln!(
                            body,
                            "{}{{version=\"{}\"}} 1",
                            s.name,
                            escape(env!("CARGO_PKG_VERSION"))
                        );
                    }
                }
                Kind::Histogram => {
                    let bounds = s.buckets.bounds();
                    for ((_, values), h) in
                        inner.hists.iter().filter(|((name, _), _)| *name == s.name)
                    {
                        let mut cumulative = 0;
                        for (i, bound) in bounds.iter().enumerate() {
                            cumulative += h.counts[i];
                            let l = labels_text(s.labels, values, Some(("le", &num(*bound))));
                            let _ = writeln!(body, "{}_bucket{l} {cumulative}", s.name);
                        }
                        let l = labels_text(s.labels, values, Some(("le", "+Inf")));
                        let _ = writeln!(body, "{}_bucket{l} {}", s.name, h.count);
                        let l = labels_text(s.labels, values, None);
                        let _ = writeln!(body, "{}_sum{l} {}", s.name, num(h.sum));
                        let _ = writeln!(body, "{}_count{l} {}", s.name, h.count);
                    }
                }
            }
            if !body.is_empty() {
                let _ = writeln!(out, "# HELP {} {}", s.name, s.help);
                let _ = writeln!(out, "# TYPE {} {kind}", s.name);
                out.push_str(&body);
            }
        }
        out
    }
}

/// Counts a request by the pattern of its route, so a path with an id in it is one series.
pub(crate) async fn http(State(state): State<Shared>, req: Request, next: Next) -> Response {
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map_or("unmatched".to_string(), |p| p.as_str().to_string());
    let started = Instant::now();
    let res = next.run(req).await;
    let status = res.status().as_u16().to_string();
    let m = state.store.metrics();
    m.inc(
        "chappe_http_requests_total",
        &[("route", &route), ("status", &status)],
    );
    m.observe(
        "chappe_http_request_duration_seconds",
        &[("route", &route)],
        started.elapsed().as_secs_f64(),
    );
    res
}

/// The listener of the scraper: `/metrics` and nothing else. It is never the port of the ingress.
pub fn router(state: Shared) -> Router {
    Router::new()
        .route("/metrics", get(scrape))
        .with_state(state)
}

async fn scrape(State(state): State<Shared>) -> Response {
    (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        state.store.scrape(crate::store::now()).unwrap_or_default(),
    )
        .into_response()
}

mod db;

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) mod golden_tests;
