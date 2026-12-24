//! Reading the facts the views are made of.

use std::collections::{BTreeMap, BTreeSet};

use super::model::{Activity, Facts, Need, QuietFacts, Thresholds, needs, repo_name};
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

/// The sums of a line of a spend table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sums {
    pub share: Option<i64>,
    pub total: i64,
    pub output: i64,
    pub subagents: i64,
    pub bus: i64,
    pub direct: Option<i64>,
}

impl Sums {
    pub fn of(r: &report::Row) -> Sums {
        Sums {
            share: r.share_cents,
            total: r.total,
            output: r.output,
            subagents: r.subagent_tokens,
            bus: r.bus,
            direct: r.direct,
        }
    }

    pub fn add(&mut self, other: &Sums) {
        let plus = |a: Option<i64>, b: Option<i64>| match (a, b) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(0) + b.unwrap_or(0)),
        };
        self.share = plus(self.share, other.share);
        self.direct = plus(self.direct, other.direct);
        self.total += other.total;
        self.output += other.output;
        self.subagents += other.subagents;
        self.bus += other.bus;
    }

    pub fn of_all<'a>(rows: impl IntoIterator<Item = &'a Sums>) -> Sums {
        rows.into_iter().fold(Sums::default(), |mut all, r| {
            all.add(r);
            all
        })
    }
}

#[derive(Clone, Debug)]
pub struct AgentRow {
    /// The name of the session; `None` for a session that never registered.
    pub name: Option<String>,
    pub account: String,
    /// Empty outside a repository.
    pub project: String,
    pub sums: Sums,
}

/// One day of the charts.
#[derive(Clone, Copy, Debug, Default)]
pub struct DayRow {
    pub day: i64,
    pub cached: i64,
    pub fresh: i64,
    pub bus: i64,
    pub direct: i64,
}

/// The sessions of one tool on one machine that used something in the window.
#[derive(Debug, PartialEq, Eq)]
pub struct MachineRow {
    pub machine: String,
    pub tool: String,
    pub sessions: usize,
    pub tokens: i64,
}

#[derive(Debug, Default)]
pub struct UsageView {
    pub enabled: bool,
    pub currency: Option<String>,
    pub total: std::sync::Arc<report::Row>,
    pub days: Vec<DayRow>,
    pub accounts: Vec<AccountView>,
    /// The sessions, the dearest first, without those of test projects.
    pub agents: Vec<AgentRow>,
    /// Project and its sums, without test projects.
    pub projects: Vec<(String, Sums)>,
    /// Sessions by machine and tool, without test projects.
    pub machines: Vec<MachineRow>,
    /// What test projects used, when they used anything.
    pub tests: Option<Sums>,
}

impl Store {
    pub fn thresholds(&self) -> Thresholds {
        Thresholds::of(&self.policy())
    }

    /// How many things wait for the owner: the one number of every counter.
    pub fn waiting_count(&self, now: i64) -> Result<i64> {
        let facts = self.dash_facts(now)?;
        Ok(needs(&facts, &self.thresholds()).len() as i64)
    }

    /// The owner marks everything read: asks that went unanswered or undelivered are not
    /// listed again. Questions and approvals stay until they are answered.
    pub fn dismiss_waiting(&self, now: i64) -> Result<()> {
        let keys: Vec<String> = needs(&self.dash_facts(now)?, &self.thresholds())
            .iter()
            .filter_map(|n| match n {
                Need::Overdue { id, .. } | Need::Undelivered { id, .. } => {
                    Some(format!("closed:{id}"))
                }
                _ => None,
            })
            .collect();
        let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
        self.atomic(|tx| tx.mark_seen(&keys, now))
    }

    /// The facts at `now`, without the test projects.
    pub fn dash_facts(&self, now: i64) -> Result<Facts> {
        self.dash_facts_with(now, &self.thresholds())
    }

    /// [`Store::dash_facts`] for another statistics window than the configured one.
    pub fn dash_facts_with(&self, now: i64, th: &Thresholds) -> Result<Facts> {
        let span = th.attention_window.max(th.pulse_hours * 3600);
        let since = (now - span).min(th.window_start(now) - 1);
        let mut facts = self.atomic(|tx| {
            crate::messaging::expire_approvals(tx, now)?;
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
            let seen: BTreeSet<i64> = tx
                .seen_keys()?
                .iter()
                .filter_map(|k| k.strip_prefix("closed:")?.parse().ok())
                .collect();
            let mut activity: BTreeMap<(String, i64), (i64, i64)> = BTreeMap::new();
            for r in tx.usage_since(since.div_euclid(DAY) * DAY)? {
                let a = activity.entry((r.project, r.at)).or_default();
                a.0 += r.calls;
                a.1 += r.direct;
            }
            let mut projects: Vec<String> = tx.topics()?.into_iter().map(|t| t.0).collect();
            projects.dedup();
            Ok(Facts {
                now,
                projects,
                messages: tx.dash_messages(since)?,
                questions: tx.open_owner_questions(since)?,
                approvals: tx.pending_approvals()?,
                leases: tx.bus_leases()?,
                waits: tx.lease_waits()?,
                quiets,
                pulls: tx.dash_pulls(since)?,
                queued: tx.dash_queued()?,
                wakes: tx.dash_wakes(th.window_start(now))?,
                recent_wakes: tx.dash_wakes(now - th.attention_window)?,
                activity: activity
                    .into_iter()
                    .map(|((project, at), (replies, direct))| Activity {
                        project,
                        at,
                        replies,
                        direct,
                    })
                    .collect(),
                events: tx
                    .dash_forge_events(since)?
                    .into_iter()
                    .map(|(repo, at)| (repo_name(&repo).to_string(), at))
                    .collect(),
                names: tx.dash_names()?,
                closed: tx
                    .closed_asks(now - DAY)?
                    .into_iter()
                    .filter(|c| !seen.contains(&c.id))
                    .collect(),
                seen,
                ..Facts::default()
            })
        })?;
        facts.sessions = self.registry().live_sessions(Filter::default(), now)?;
        facts.hosts = self.hosts(now)?.hosts;
        facts.subagents = self.live_subagents(now, th.subagent_live);
        Ok(facts.without_tests(self.test_projects()))
    }

    /// The usage of the statistics window: by account, agent, project and day. The money of
    /// test projects stays where it was spent; their messages are left out.
    pub fn dash_usage(&self, now: i64, th: &Thresholds) -> Result<UsageView> {
        let since = th.window_start(now);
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
        let by_day = report(By::Day)?.rows;
        let prices = self.usage_prices();
        let (rows, limits, accounts, sessions) = self.atomic(|tx| {
            Ok((
                tx.usage_since(since)?,
                tx.limits_since(now - LIMITS_SECS)?,
                tx.accounts()?,
                tx.dash_names()?,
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
        let registered: BTreeMap<&str, (Option<&str>, &str)> = sessions
            .iter()
            .map(|(handle, name, project)| (handle.as_str(), (name.as_deref(), project.as_str())))
            .collect();
        let mut tested: Option<Sums> = None;
        let mut agents = Vec::new();
        for row in &by_session.rows {
            let known = registered.get(row.key.as_str());
            let (account, project) = of_session
                .get(&row.key)
                .cloned()
                .unwrap_or_else(|| (String::new(), known.map_or("", |k| k.1).to_string()));
            let sums = Sums::of(row);
            if tests.is_test(&project) {
                tested.get_or_insert_with(Sums::default).add(&sums);
                continue;
            }
            let name = (!row.key.starts_with("not registered ("))
                .then(|| known.and_then(|k| k.0).unwrap_or(&row.key).to_string());
            agents.push(AgentRow {
                name,
                account,
                project,
                sums,
            });
        }
        let projects = by_project
            .rows
            .iter()
            .filter(|r| !tests.is_test(&r.key))
            .map(|r| (r.key.clone(), Sums::of(r)))
            .collect();
        let mut by_machine: BTreeMap<(&str, &str), (BTreeSet<&str>, i64)> = BTreeMap::new();
        for r in rows.iter().filter(|r| !tests.is_test(&r.project)) {
            let entry = by_machine.entry((&r.machine, &r.tool)).or_default();
            entry.0.insert(&r.session);
            entry.1 += r.input + r.cache_read + r.cache_write + r.output;
        }
        let machines = by_machine
            .into_iter()
            .map(|((machine, tool), (sessions, tokens))| MachineRow {
                machine: machine.to_string(),
                tool: tool.to_string(),
                sessions: sessions.len(),
                tokens,
            })
            .collect();
        let days = (since.div_euclid(DAY)..=now.div_euclid(DAY))
            .map(|day| {
                let (y, m, d) = crate::usage::money::date(day);
                let key = format!("{y:04}-{m:02}-{d:02}");
                by_day.iter().find(|r| r.key == key).map_or(
                    DayRow {
                        day,
                        ..DayRow::default()
                    },
                    |r| DayRow {
                        day,
                        cached: r.cache_read,
                        fresh: r.input + r.cache_write + r.output,
                        bus: r.bus,
                        direct: r.direct.unwrap_or(0),
                    },
                )
            })
            .collect();
        Ok(UsageView {
            enabled: self.usage_enabled(),
            currency: by_account.currency,
            total: by_account.total.into(),
            days,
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
            projects,
            machines,
            tests: tested,
        })
    }
}
