//! What a host daemon reports, checked: a fixed schema of counters and short identifiers.
//! An unknown field, a free text or a negative number refuses the whole report.

use serde::Deserialize;

use crate::storage::{AccountRow, FormatRow, LimitRow, UsageRow};

const DAY: i64 = 86_400;
/// How long the counters stay per hour; older ones are one row a day.
pub const HOURLY_SECS: i64 = 30 * DAY;
/// Limits are kept long enough for three whole weeks.
pub const LIMITS_SECS: i64 = 35 * DAY;
/// Rows in one report.
const MAX_ROWS: usize = 5000;
const MAX_COUNT: i64 = 1_000_000_000_000_000;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub version: u32,
    #[serde(default)]
    pub accounts: Vec<Account>,
    #[serde(default)]
    pub rows: Vec<Row>,
    #[serde(default)]
    pub limits: Vec<Limit>,
    /// Log formats the daemon did not know.
    #[serde(default)]
    pub unknown: Vec<Unknown>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    pub account: String,
    pub tool: String,
    #[serde(default)]
    pub plan: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub account: String,
    pub tool: String,
    pub project: String,
    pub session: String,
    pub subagent: String,
    pub model: String,
    pub at: i64,
    pub input: i64,
    pub cache_read: i64,
    pub cache_write: i64,
    pub output: i64,
    pub calls: i64,
    pub direct: i64,
    /// Absent in reports of an older daemon.
    #[serde(default)]
    pub cache_write_1h: i64,
    #[serde(default)]
    pub direct_sub: i64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limit {
    pub account: String,
    pub tool: String,
    pub window: String,
    pub used_permille: i64,
    pub resets_at: i64,
    pub observed_at: i64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Unknown {
    pub tool: String,
    pub version: String,
}

/// What a report turns into.
#[derive(Debug, Default)]
pub struct Stored {
    pub rows: Vec<UsageRow>,
    pub accounts: Vec<AccountRow>,
    pub limits: Vec<LimitRow>,
    pub formats: Vec<FormatRow>,
}

/// A short identifier: no space, no path, no text. Empty only where `empty` allows it.
fn name(what: &str, value: &str, empty: bool) -> Result<String, String> {
    let ok = value.len() <= 80
        && (empty || !value.is_empty())
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-:[]@".contains(c));
    if ok {
        Ok(value.to_string())
    } else {
        Err(format!("{what}: not an identifier"))
    }
}

fn count(what: &str, value: i64) -> Result<i64, String> {
    if (0..=MAX_COUNT).contains(&value) {
        Ok(value)
    } else {
        Err(format!("{what}: not a count"))
    }
}

/// The start of the day of `now` less the hourly retention: rows before it are rolled up.
pub fn hourly_from(now: i64) -> i64 {
    (now - HOURLY_SECS).div_euclid(DAY) * DAY
}

/// The report of `machine` as rows. Hours that are rolled up already, and ones of the
/// future, are left out.
pub fn check(machine: &str, report: &Report, now: i64) -> Result<Stored, String> {
    if report.version != 1 {
        return Err("version: this service reads version 1".into());
    }
    let sizes = [
        report.rows.len(),
        report.accounts.len(),
        report.limits.len(),
        report.unknown.len(),
    ];
    if sizes.iter().any(|n| *n > MAX_ROWS) {
        return Err(format!("more than {MAX_ROWS} rows in one report"));
    }
    let mut out = Stored::default();
    for r in &report.rows {
        let at = count("at", r.at)?;
        let row = UsageRow {
            machine: machine.to_string(),
            tool: name("tool", &r.tool, false)?,
            session: name("session", &r.session, false)?,
            subagent: name("subagent", &r.subagent, true)?,
            model: name("model", &r.model, false)?,
            at: at - at % 3600,
            account: name("account", &r.account, true)?,
            project: name("project", &r.project, true)?,
            handle: String::new(),
            input: count("input", r.input)?,
            cache_read: count("cache_read", r.cache_read)?,
            cache_write: count("cache_write", r.cache_write)?,
            output: count("output", r.output)?,
            calls: count("calls", r.calls)?,
            direct: count("direct", r.direct)?,
            cache_write_1h: count("cache_write_1h", r.cache_write_1h)?.min(r.cache_write),
            direct_sub: count("direct_sub", r.direct_sub)?.min(r.direct),
        };
        if row.at >= hourly_from(now) && row.at <= now + DAY {
            out.rows.push(row);
        }
    }
    for a in &report.accounts {
        out.accounts.push(AccountRow {
            account: name("account", &a.account, false)?,
            tool: name("tool", &a.tool, false)?,
            plan: name("plan", &a.plan, true)?,
            seen_at: now,
        });
    }
    for l in &report.limits {
        let observed_at = count("observed_at", l.observed_at)?.min(now);
        if !["five_hour", "seven_day"].contains(&l.window.as_str()) {
            return Err("window: five_hour or seven_day".into());
        }
        out.limits.push(LimitRow {
            account: name("account", &l.account, true)?,
            tool: name("tool", &l.tool, false)?,
            window: l.window.clone(),
            at: observed_at - observed_at % 3600,
            used_permille: count("used_permille", l.used_permille)?.min(10_000),
            resets_at: count("resets_at", l.resets_at)?,
            observed_at,
        });
    }
    for u in &report.unknown {
        out.formats.push(FormatRow {
            machine: machine.to_string(),
            tool: name("tool", &u.tool, false)?,
            version: name("version", &u.version, false)?,
            seen_at: now,
        });
    }
    Ok(out)
}
