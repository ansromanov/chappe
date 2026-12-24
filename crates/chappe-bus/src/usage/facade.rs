//! What the store offers of usage: read the facts in one transaction, then the pure layers.

use std::collections::BTreeMap;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::path::PathBuf;

use serde::Serialize;

use super::ingest::{self, LIMITS_SECS, Report as HostUsage};
use super::prices::Prices;
use super::report::{self, By, Data, Query, VERSION};
use super::review::{Facts, Finding, Limits, findings};
use crate::hosts::health::DaemonStatus;
use crate::stats::{Period, WakeCount, WebhookHealth};
use crate::storage::AskOutcome;
use crate::store::{Result, Store};

const DAY: i64 = 86_400;
/// How long an unknown log format is shown after it was last reported.
pub(crate) const FORMAT_SECS: i64 = 2 * DAY;

/// The switch and the price file of usage.
#[derive(Clone, Debug, Default)]
pub struct UsageSettings {
    pub enabled: bool,
    pub file: Option<PathBuf>,
}

/// The asks of a project, with the share answered.
#[derive(Debug, Serialize)]
pub struct ProjectAsks {
    pub project: String,
    pub asks: i64,
    pub answered: i64,
    pub expired: i64,
    pub late: i64,
    pub answer_percent: i64,
}

impl From<AskOutcome> for ProjectAsks {
    fn from(a: AskOutcome) -> ProjectAsks {
        ProjectAsks {
            answer_percent: a.answered * 100 / a.asks.max(1),
            project: a.project,
            asks: a.asks,
            answered: a.answered,
            expired: a.expired,
            late: a.late,
        }
    }
}

/// Everything the Metrics page shows.
#[derive(Debug, Serialize)]
pub struct StatsReport {
    pub version: u32,
    pub since: i64,
    pub until: i64,
    /// Tokens and messages of each session.
    pub usage: report::Report,
    /// The same, by day.
    pub days: Vec<report::Row>,
    pub projects: Vec<ProjectAsks>,
    pub messages: Period,
    pub webhooks: Vec<WebhookHealth>,
    pub wakes: Vec<WakeCount>,
}

#[derive(Debug, Serialize)]
pub struct ReviewReport {
    pub version: u32,
    pub since: i64,
    pub until: i64,
    pub findings: Vec<Finding>,
}

/// A salt from the random keys the standard library takes from the system.
fn random_salt() -> String {
    (0..4)
        .map(|i| {
            let mut h = RandomState::new().build_hasher();
            h.write_u64(i);
            format!("{:016x}", h.finish())
        })
        .collect()
}

impl Store {
    /// Switches the collection of usage on or off, with the file of the prices.
    pub fn set_usage(&self, enabled: bool, file: Option<PathBuf>) {
        *self
            .usage
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = UsageSettings { enabled, file };
    }

    fn usage_settings(&self) -> UsageSettings {
        self.usage
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn usage_enabled(&self) -> bool {
        self.usage_settings().enabled
    }

    /// The salt of the account hashes, the same for every machine of this service.
    pub fn usage_salt(&self) -> Result<String> {
        self.atomic(|tx| tx.usage_salt(&random_salt()))
    }

    /// The configured prices. A file that cannot be read gives no prices, and is logged.
    pub fn usage_prices(&self) -> Prices {
        let Some(path) = self.usage_settings().file else {
            return Prices::default();
        };
        std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|text| Prices::parse(&text))
            .unwrap_or_else(|e| {
                eprintln!("chappe-bus: usage prices rejected: {e}");
                Prices::default()
            })
    }

    /// Stores a report of the daemon of `machine`. The inner error says what is wrong in it.
    pub fn ingest_usage(
        &self,
        machine: &str,
        report: &HostUsage,
        now: i64,
    ) -> Result<std::result::Result<usize, String>> {
        let stored = match ingest::check(machine, report, now) {
            Ok(s) => s,
            Err(e) => return Ok(Err(e)),
        };
        self.atomic(|tx| {
            tx.put_usage(&stored.rows)?;
            tx.put_accounts(&stored.accounts)?;
            tx.put_limits(&stored.limits)?;
            tx.put_formats(&stored.formats)
        })?;
        Ok(Ok(stored.rows.len()))
    }

    /// Makes one row a day of the hours past their retention, and drops old limits.
    pub fn roll_up_usage(&self, now: i64) -> Result<()> {
        self.atomic(|tx| {
            tx.roll_up_usage(ingest::hourly_from(now))?;
            tx.prune_limits(now - LIMITS_SECS)
        })
    }

    /// The rows from the start of the day of `since` on.
    fn usage_data(&self, since: i64, now: i64) -> Result<Data> {
        let day = since.div_euclid(DAY) * DAY;
        self.atomic(|tx| {
            Ok(Data {
                usage: tx.usage_since(day)?,
                bus: {
                    let tests = self.test_projects();
                    let mut bus = tx.bus_since(day)?;
                    bus.retain(|b| !tests.is_test(&b.project));
                    bus
                },
                limits: tx.limits_since(now - LIMITS_SECS)?,
                accounts: tx.accounts()?,
            })
        })
    }

    pub fn usage_report(&self, query: &Query) -> Result<report::Report> {
        let data = self.usage_data(query.since, query.now)?;
        Ok(report::build(&data, &self.usage_prices(), query))
    }

    pub fn stats_report(&self, query: &Query) -> Result<StatsReport> {
        let (since, now) = (query.since, query.now);
        let data = self.usage_data(since, now)?;
        let prices = self.usage_prices();
        let usage = report::build(&data, &prices, query);
        let days = report::build(
            &data,
            &prices,
            &Query {
                by: By::Day,
                ..query.clone()
            },
        )
        .rows;
        let (mut messages, webhooks, wakes) = self.activity_since(since, now)?;
        let mut projects: Vec<ProjectAsks> = self
            .atomic(|tx| tx.ask_outcomes(since, now))?
            .into_iter()
            .map(ProjectAsks::from)
            .collect();
        projects
            .sort_by(|a, b| (a.answer_percent, &a.project).cmp(&(b.answer_percent, &b.project)));
        let tests = self.test_projects();
        projects.retain(|p| !tests.is_test(&p.project));
        messages.messages.retain(|m| !tests.is_test(&m.project));
        messages.topics.retain(|m| !tests.is_test(&m.project));
        // The totals of the asks are of the projects that are left.
        if *tests != Default::default() {
            messages.asks = projects.iter().map(|p| p.asks).sum();
            messages.answered = projects.iter().map(|p| p.answered).sum();
            messages.expired = projects.iter().map(|p| p.expired).sum();
        }
        if let Some(only) = &query.project {
            projects.retain(|p| &p.project == only);
            messages.messages.retain(|m| &m.project == only);
            messages.topics.retain(|m| &m.project == only);
        }
        Ok(StatsReport {
            version: VERSION,
            since,
            until: now,
            usage,
            days,
            projects,
            messages,
            webhooks,
            wakes,
        })
    }

    pub fn review_report(&self, since: i64, now: i64) -> Result<ReviewReport> {
        let mut data = self.usage_data(since, now)?;
        let (mut asks, mut refusals, failed_wakes, formats) = self.atomic(|tx| {
            Ok((
                tx.ask_outcomes(since, now)?,
                tx.refusals_since(since)?,
                tx.failed_wakes_since(since)?,
                tx.formats_since(since.max(now - FORMAT_SECS))?,
            ))
        })?;
        let mut hosts = Vec::new();
        for row in self.hosts(now)?.hosts {
            let silent = row.daemon.status == DaemonStatus::Stale;
            for reason in row.reasons {
                if reason.contains("is older than the service")
                    || (silent && reason.starts_with("the host daemon has not asked"))
                {
                    let short = reason.split(": update with").next().unwrap_or(&reason);
                    hosts.push((row.machine.clone(), short.to_string()));
                }
            }
        }
        // Test projects are no noise of the review.
        let tests = self.test_projects();
        data.usage.retain(|r| !tests.is_test(&r.project));
        asks.retain(|a| !tests.is_test(&a.project));
        refusals.retain(|r| !tests.is_test(&r.0));
        let mut waits = self.atomic(|tx| tx.lease_waits())?;
        waits.retain(|w| w.scope.is_empty() || !tests.is_test(&w.scope));
        let facts = Facts {
            data,
            prices: self.usage_prices(),
            since,
            now,
            asks,
            refusals,
            failed_wakes,
            hosts,
            formats,
            waits,
        };
        Ok(ReviewReport {
            version: VERSION,
            since,
            until: now,
            findings: findings(&facts, &Limits::of(&self.policy())),
        })
    }

    /// The series of `/metrics`, from the same rows as the reports: tokens by tool, machine,
    /// project, model and class, messages by way, and the limits in use.
    pub(crate) fn usage_series(&self, now: i64) -> Result<UsageSeries> {
        let data = self.usage_data(0, now)?;
        let mut tokens = BTreeMap::new();
        let mut messages = BTreeMap::new();
        for r in &data.usage {
            let classes = [
                ("input", r.input),
                ("cache_read", r.cache_read),
                ("cache_write", r.cache_write - r.cache_write_1h),
                ("cache_write_1h", r.cache_write_1h),
                ("output", r.output),
            ];
            for (class, n) in classes {
                let labels = [&r.tool, &r.machine, &r.project, &r.model, class];
                *tokens.entry(labels.map(String::from).to_vec()).or_insert(0) += n;
            }
            if r.tool == "claude" {
                for (way, n) in [
                    ("direct", r.direct - r.direct_sub),
                    ("subagent", r.direct_sub),
                ] {
                    let labels = [&r.tool, &r.machine, &r.project, way];
                    *messages
                        .entry(labels.map(String::from).to_vec())
                        .or_insert(0) += n;
                }
            }
        }
        for b in &data.bus {
            let labels = [&b.tool, &b.machine, &b.project, "chappe"];
            *messages
                .entry(labels.map(String::from).to_vec())
                .or_insert(0) += b.n;
        }
        let limits = report::current_limits(&data.limits, &self.usage_prices(), now)
            .into_iter()
            .map(|l| {
                let percent = l.used_percent.round() as i64;
                (vec![l.account, l.tool, l.window], percent)
            })
            .collect();
        Ok(UsageSeries {
            tokens: tokens.into_iter().collect(),
            messages: messages.into_iter().collect(),
            limits,
        })
    }
}

/// Rows of the usage series of `/metrics`.
#[derive(Debug, Default)]
pub(crate) struct UsageSeries {
    pub tokens: crate::storage::Counted,
    pub messages: crate::storage::Counted,
    pub limits: crate::storage::Counted,
}
