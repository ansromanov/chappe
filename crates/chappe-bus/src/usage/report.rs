//! The query layer. Pure: rows in, the report out. Every dimension groups the same rows, so
//! the sums are the same however the usage is split.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::money::{day_cents, split};
use super::prices::Prices;
use crate::storage::{AccountRow, BusRow, LimitRow, UsageRow};

const DAY: i64 = 86_400;
/// The version of the `--json` output.
pub const VERSION: u32 = 1;

/// What the usage is grouped by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum By {
    Account,
    Tool,
    Machine,
    Project,
    #[default]
    Session,
    Subagent,
    Model,
    Day,
}

impl By {
    pub const ALL: [By; 8] = [
        By::Account,
        By::Tool,
        By::Machine,
        By::Project,
        By::Session,
        By::Subagent,
        By::Model,
        By::Day,
    ];

    pub fn name(self) -> &'static str {
        match self {
            By::Account => "account",
            By::Tool => "tool",
            By::Machine => "machine",
            By::Project => "project",
            By::Session => "session",
            By::Subagent => "subagent",
            By::Model => "model",
            By::Day => "day",
        }
    }

    pub fn parse(name: &str) -> Option<By> {
        By::ALL.into_iter().find(|by| by.name() == name)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Data {
    pub usage: Vec<UsageRow>,
    pub bus: Vec<BusRow>,
    pub limits: Vec<LimitRow>,
    pub accounts: Vec<AccountRow>,
}

#[derive(Clone, Debug, Default)]
pub struct Query {
    pub by: By,
    /// Rows from this time on are counted. Money is split per whole UTC day.
    pub since: i64,
    pub now: i64,
    pub project: Option<String>,
    /// A handle, or the tool's session id.
    pub session: Option<String>,
}

#[derive(Debug, Default, Serialize)]
pub struct Row {
    pub key: String,
    pub input: i64,
    pub cache_read: i64,
    /// All tokens written to the cache.
    pub cache_write: i64,
    /// Of `cache_write`, what is kept for an hour.
    pub cache_write_1h: i64,
    pub output: i64,
    pub total: i64,
    pub calls: i64,
    /// Of `total`, what subagents used.
    pub subagent_tokens: i64,
    /// Direct messages; `None` where the tool's log does not tell ("no data").
    pub direct: Option<i64>,
    /// Messages between a session and its subagents, not counted in `direct`.
    pub direct_subagent: Option<i64>,
    /// Messages through chappe.
    pub bus: i64,
    /// The usage weighted by the list prices per class of token.
    pub weighted: f64,
    /// USD at list prices; `None` when no model of the row has a list price.
    pub list_price: Option<f64>,
    /// The share of the subscriptions, in cents of the configured currency.
    pub share_cents: Option<i64>,
    /// Some weight of this row is assumed: a model without a price.
    pub weight_assumed: bool,
}

impl Row {
    fn add(&mut self, part: &Part) {
        let r = part.row;
        let tokens = r.input + r.cache_read + r.cache_write + r.output;
        self.input += r.input;
        self.cache_read += r.cache_read;
        self.cache_write += r.cache_write;
        self.cache_write_1h += r.cache_write_1h;
        self.output += r.output;
        self.total += tokens;
        self.calls += r.calls;
        if !r.subagent.is_empty() {
            self.subagent_tokens += tokens;
        }
        if r.tool == "claude" {
            self.direct = Some(self.direct.unwrap_or(0) + r.direct - r.direct_sub);
            self.direct_subagent = Some(self.direct_subagent.unwrap_or(0) + r.direct_sub);
        }
        self.weighted += part.weighted;
        if let Some(p) = part.list {
            self.list_price = Some(self.list_price.unwrap_or(0.0) + p);
        }
        if let Some(s) = part.share {
            self.share_cents = Some(self.share_cents.unwrap_or(0) + s);
        }
        self.weight_assumed |= part.assumed;
    }
}

/// The part of a subscription nobody used.
#[derive(Debug, Default, Serialize)]
pub struct Unused {
    pub account: String,
    pub cents: i64,
}

/// The last known use of a limit window that has not reset.
#[derive(Debug, Serialize)]
pub struct Limit {
    pub account: String,
    pub tool: String,
    pub window: String,
    pub used_percent: f64,
    pub resets_at: i64,
    pub observed_at: i64,
}

#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub version: u32,
    pub by: &'static str,
    pub since: i64,
    pub until: i64,
    pub currency: Option<String>,
    pub rows: Vec<Row>,
    pub total: Row,
    /// Paid and not used: days without usage of an account with a price.
    pub unused: Vec<Unused>,
    pub limits: Vec<Limit>,
}

struct Part<'a> {
    row: &'a UsageRow,
    weighted: f64,
    assumed: bool,
    list: Option<f64>,
    share: Option<i64>,
}

fn parts<'a>(rows: &'a [UsageRow], prices: &Prices) -> Vec<Part<'a>> {
    rows.iter()
        .map(|row| {
            let day = row.at.div_euclid(DAY);
            let (weights, assumed) = prices.weights(&row.model, day);
            let weighted = weights.of(row);
            Part {
                row,
                weighted,
                assumed,
                list: (!assumed).then_some(weighted),
                share: None,
            }
        })
        .collect()
}

/// Gives each row its share of its account's price of its day, and returns what nobody used,
/// by account, over the days from `since` to `now`.
fn share_out(parts: &mut [Part], prices: &Prices, since: i64, now: i64) -> BTreeMap<String, i64> {
    let mut days: BTreeMap<(&str, i64), Vec<usize>> = BTreeMap::new();
    for (i, p) in parts.iter().enumerate() {
        days.entry((p.row.account.as_str(), p.row.at.div_euclid(DAY)))
            .or_default()
            .push(i);
    }
    let mut shares = Vec::new();
    let mut unused = BTreeMap::new();
    for (hash, account) in &prices.accounts {
        for day in since.div_euclid(DAY)..=now.div_euclid(DAY) {
            let Some(monthly) = account.monthly_on(day) else {
                continue;
            };
            let cents = day_cents(monthly, day * DAY);
            let of_day = days.get(&(hash.as_str(), day));
            let members = of_day.map_or(&[][..], Vec::as_slice);
            let weights: Vec<f64> = members.iter().map(|i| parts[*i].weighted).collect();
            let split = split(cents, &weights);
            let left = cents - split.iter().sum::<i64>();
            *unused.entry(hash.clone()).or_insert(0) += left;
            shares.extend(members.iter().copied().zip(split));
        }
    }
    for (i, share) in shares {
        parts[i].share = Some(share);
    }
    unused
}

pub(crate) fn account_name(prices: &Prices, account: &str) -> String {
    match prices.label(account) {
        Some(label) => label.to_string(),
        None if account.is_empty() => "not known".into(),
        None => account.to_string(),
    }
}

fn session_name(handle: &str, project: &str) -> String {
    if handle.is_empty() {
        format!("not registered ({project})")
    } else {
        handle.to_string()
    }
}

/// The name of the session of a row, as the reports and findings show it.
pub fn session_of(row: &UsageRow) -> String {
    session_name(&row.handle, &row.project)
}

/// The session of a row in a finding: one that never registered is told apart by the start
/// of its id.
pub fn finding_name(row: &UsageRow) -> String {
    let name = session_of(row);
    if row.handle.is_empty() {
        let id: String = row.session.chars().take(8).collect();
        format!("{name} {id}")
    } else {
        name
    }
}

fn key(by: By, r: &UsageRow, prices: &Prices) -> String {
    match by {
        By::Account => account_name(prices, &r.account),
        By::Tool => r.tool.clone(),
        By::Machine => r.machine.clone(),
        By::Project => r.project.clone(),
        By::Session => session_of(r),
        By::Subagent if r.subagent.is_empty() => "-".into(),
        By::Subagent => r.subagent.clone(),
        By::Model => r.model.clone(),
        By::Day => {
            let (y, m, d) = super::money::date(r.at.div_euclid(DAY));
            format!("{y:04}-{m:02}-{d:02}")
        }
    }
}

/// The last reading of each window of each account that has not reset.
pub fn current_limits(limits: &[LimitRow], prices: &Prices, now: i64) -> Vec<Limit> {
    let mut last: BTreeMap<(&str, &str, &str), &LimitRow> = BTreeMap::new();
    for l in limits {
        let entry = last.entry((&l.account, &l.tool, &l.window)).or_insert(l);
        if l.observed_at > entry.observed_at {
            *entry = l;
        }
    }
    last.into_values()
        .filter(|l| l.resets_at > now)
        .map(|l| Limit {
            account: account_name(prices, &l.account),
            tool: l.tool.clone(),
            window: l.window.clone(),
            used_percent: l.used_permille as f64 / 10.0,
            resets_at: l.resets_at,
            observed_at: l.observed_at,
        })
        .collect()
}

pub fn build(data: &Data, prices: &Prices, q: &Query) -> Report {
    let mut parts = parts(&data.usage, prices);
    let unused = share_out(&mut parts, prices, q.since, q.now);
    let project = |p: &str| q.project.as_deref().is_none_or(|want| want == p);
    let session = |handle: &str, id: &str| {
        let want = q.session.as_deref();
        want.is_none_or(|want| want == handle || want == id)
    };
    let filtered = q.project.is_some() || q.session.is_some();

    let mut rows: BTreeMap<String, Row> = BTreeMap::new();
    let mut total = Row::default();
    // Per session, the account and the handle its usage shows, for its messages.
    let mut known: BTreeMap<(&str, &str, &str), (&str, &str)> = BTreeMap::new();
    for p in &parts {
        let r = p.row;
        let found = known
            .entry((&r.machine, &r.tool, &r.session))
            .or_insert((&r.account, &r.handle));
        if found.1.is_empty() {
            found.1 = &r.handle;
        }
        if r.at < q.since || !project(&r.project) || !session(&r.handle, &r.session) {
            continue;
        }
        rows.entry(key(q.by, r, prices)).or_default().add(p);
        total.add(p);
    }
    for b in &data.bus {
        if b.at < q.since || !project(&b.project) || !session(&b.handle, &b.session) {
            continue;
        }
        let found = known.get(&(b.machine.as_str(), b.tool.as_str(), b.session.as_str()));
        let account = found.map_or("", |f| f.0);
        // A message has no model and no subagent; it goes into the row "-" of those.
        let row = match q.by {
            By::Model | By::Subagent => "-".into(),
            _ => key(
                q.by,
                &UsageRow {
                    machine: b.machine.clone(),
                    tool: b.tool.clone(),
                    project: b.project.clone(),
                    handle: b.handle.clone(),
                    account: account.to_string(),
                    at: b.at,
                    ..UsageRow::default()
                },
                prices,
            ),
        };
        rows.entry(row).or_default().bus += b.n;
        total.bus += b.n;
    }

    let mut rows: Vec<Row> = rows
        .into_iter()
        .map(|(key, row)| Row { key, ..row })
        .collect();
    if q.by != By::Day {
        rows.sort_by(|a, b| {
            b.weighted
                .total_cmp(&a.weighted)
                .then_with(|| a.key.cmp(&b.key))
        });
    }
    let unused = if filtered {
        Vec::new()
    } else {
        unused
            .into_iter()
            .map(|(account, cents)| Unused {
                account: account_name(prices, &account),
                cents,
            })
            .collect()
    };
    let accounts: BTreeSet<&str> = data.usage.iter().map(|r| r.account.as_str()).collect();
    let limits = if filtered {
        let shown: BTreeSet<String> = accounts.iter().map(|a| account_name(prices, a)).collect();
        current_limits(&data.limits, prices, q.now)
            .into_iter()
            .filter(|l| shown.contains(&l.account))
            .collect()
    } else {
        current_limits(&data.limits, prices, q.now)
    };
    Report {
        version: VERSION,
        by: q.by.name(),
        since: q.since,
        until: q.now,
        currency: prices.currency.clone(),
        rows,
        total,
        unused,
        limits,
    }
}
