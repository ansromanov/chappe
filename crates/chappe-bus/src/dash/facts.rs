//! Reading the facts the views are made of.

use std::collections::BTreeMap;

use super::model::{Facts, QuietFacts, Thresholds};
use crate::registry::Filter;
use crate::store::{Result, Store};
use crate::usage::ingest::LIMITS_SECS;
use crate::usage::report::{self, By, Query, Report, account_name};

const DAY: i64 = 86_400;

/// The last reading of one limit window of an account.
#[derive(Clone, Debug, PartialEq)]
pub struct LimitReading {
    pub account: String,
    pub tool: String,
    pub window: String,
    pub used_percent: i64,
    pub resets_at: i64,
    pub observed_at: i64,
    /// Read too long ago, or its window has reset since.
    pub stale: bool,
}

#[derive(Clone, Debug, Default)]
pub struct AccountView {
    pub name: String,
    pub plan: String,
    /// USD or the configured currency, in cents a month.
    pub monthly: Option<i64>,
    pub limits: Vec<LimitReading>,
    pub share: Option<i64>,
    pub unused: Option<i64>,
    pub list_price: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct AgentRow {
    pub name: String,
    pub account: String,
    pub project: String,
    pub row: std::sync::Arc<report::Row>,
}

#[derive(Debug, Default)]
pub struct UsageView {
    pub enabled: bool,
    pub currency: Option<String>,
    pub total: std::sync::Arc<report::Row>,
    pub days: Vec<report::Row>,
    pub accounts: Vec<AccountView>,
    pub agents: Vec<AgentRow>,
    pub projects: Vec<report::Row>,
}

impl Store {
    pub fn thresholds(&self) -> Thresholds {
        Thresholds::of(&self.policy())
    }

    /// The facts at `now`, without the test projects.
    pub fn dash_facts(&self, now: i64) -> Result<Facts> {
        let th = self.thresholds();
        let span = th
            .stats_window
            .max(th.attention_window)
            .max(th.pulse_hours * 3600);
        let since = now - span;
        let mut facts = self.atomic(|tx| {
            let quiets = tx
                .quiets(now - th.attention_window)?
                .into_iter()
                .map(|quiet| {
                    Ok(QuietFacts {
                        members: tx.quiet_members(quiet.id)?,
                        quiet,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(Facts {
                now,
                messages: tx.dash_messages(since)?,
                questions: tx.open_owner_questions(since)?,
                approvals: tx.pending_approvals()?,
                leases: tx.bus_leases()?,
                waits: tx.lease_waits()?,
                quiets,
                pulls: tx.dash_pulls(since)?,
                queued: tx.dash_queued()?,
                wakes: tx.traffic_since(now - th.stats_window)?.wakes,
                ..Facts::default()
            })
        })?;
        facts.sessions = self.registry().live_sessions(Filter::default(), now)?;
        facts.hosts = self.hosts(now)?.hosts;
        facts.projects = self.nav()?.projects.into_iter().map(|p| p.name).collect();
        Ok(facts.without_tests(self.test_projects()))
    }

    /// The usage of the statistics window: by account, agent, project and day.
    pub fn dash_usage(&self, now: i64) -> Result<UsageView> {
        let th = self.thresholds();
        let since = now - th.stats_window;
        let report = |by| -> Result<Report> {
            self.usage_report(&Query {
                by,
                since,
                now,
                ..Query::default()
            })
        };
        let by_account = report(By::Account)?;
        let by_session = report(By::Session)?;
        let by_project = report(By::Project)?;
        let days = report(By::Day)?.rows;
        let prices = self.usage_prices();
        let (rows, limits, accounts) = self.atomic(|tx| {
            Ok((
                tx.usage_since(since.div_euclid(DAY) * DAY)?,
                tx.limits_since(now - LIMITS_SECS)?,
                tx.accounts()?,
            ))
        })?;
        let tests = self.test_projects();

        let mut latest = BTreeMap::new();
        for l in &limits {
            let entry = latest
                .entry((l.account.clone(), l.tool.clone(), l.window.clone()))
                .or_insert(l);
            if l.observed_at > entry.observed_at {
                *entry = l;
            }
        }
        let mut views: BTreeMap<String, AccountView> = BTreeMap::new();
        fn view<'a>(
            views: &'a mut BTreeMap<String, AccountView>,
            name: &str,
        ) -> &'a mut AccountView {
            views
                .entry(name.to_string())
                .or_insert_with(|| AccountView {
                    name: name.to_string(),
                    ..AccountView::default()
                })
        }
        for (hash, account) in &prices.accounts {
            let name = account_name(&prices, hash);
            view(&mut views, &name).monthly = account.monthly_on(now.div_euclid(DAY));
        }
        for a in &accounts {
            view(&mut views, &account_name(&prices, &a.account)).plan = a.plan.clone();
        }
        for l in latest.values() {
            let name = account_name(&prices, &l.account);
            view(&mut views, &name).limits.push(LimitReading {
                account: name.clone(),
                tool: l.tool.clone(),
                window: l.window.clone(),
                used_percent: (l.used_permille + 5) / 10,
                resets_at: l.resets_at,
                observed_at: l.observed_at,
                stale: l.resets_at <= now || now - l.observed_at > th.limit_stale,
            });
        }
        for r in &by_account.rows {
            let v = view(&mut views, &r.key);
            v.share = r.share_cents;
            v.list_price = r.list_price;
        }
        for u in &by_account.unused {
            view(&mut views, &u.account).unused = Some(u.cents);
        }

        // The account and project of each session, from its latest row.
        let mut of_session = BTreeMap::new();
        for r in &rows {
            of_session.insert(
                report::session_of(r),
                (account_name(&prices, &r.account), r.project.clone()),
            );
        }
        let names: BTreeMap<String, String> = self
            .registry()
            .live_sessions(Filter::default(), now)?
            .into_iter()
            .filter_map(|s| Some((s.handle, s.name?)))
            .collect();
        let agents = by_session
            .rows
            .into_iter()
            .filter_map(|row| {
                let (account, project) = of_session.get(&row.key).cloned().unwrap_or_default();
                if tests.is_test(&project) {
                    return None;
                }
                Some(AgentRow {
                    name: names
                        .get(&row.key)
                        .cloned()
                        .unwrap_or_else(|| row.key.clone()),
                    account,
                    project,
                    row: row.into(),
                })
            })
            .collect();
        Ok(UsageView {
            enabled: self.usage_enabled(),
            currency: by_account.currency,
            total: by_account.total.into(),
            days,
            // Messages of sessions whose account is not known make a row with nothing to say.
            accounts: views
                .into_values()
                .filter(|a| {
                    a.monthly.is_some()
                        || a.share.is_some()
                        || !a.plan.is_empty()
                        || !a.limits.is_empty()
                })
                .collect(),
            agents,
            projects: by_project
                .rows
                .into_iter()
                .filter(|r| !tests.is_test(&r.key))
                .collect(),
        })
    }
}
