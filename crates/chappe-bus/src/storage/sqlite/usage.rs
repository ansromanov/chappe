//! The SQL of the usage area on SQLite. The statements are in `storage/usage_sql.rs`, shared
//! with PostgreSQL where both speak the same SQL.

use rusqlite::{Connection, params};

use super::OnConn;
use crate::storage::usage_sql as sql;
use crate::storage::{
    AccountRow, AskOutcome, BusRow, FailedWakes, FormatRow, LimitRow, UsageRow, UsageStore,
};
use crate::store::Result;

fn all<T>(
    c: &Connection,
    text: &str,
    args: impl rusqlite::Params,
    row: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> rusqlite::Result<Vec<T>> {
    c.prepare(text)?.query_map(args, row)?.collect()
}

impl<T: OnConn> UsageStore for T {
    fn put_usage(&self, rows: &[UsageRow]) -> Result<()> {
        self.in_tx(|c| {
            let mut stmt = c.prepare(&sql::put_usage("MAX"))?;
            for r in rows {
                stmt.execute(params![
                    r.machine,
                    r.tool,
                    r.session,
                    r.subagent,
                    r.model,
                    r.at,
                    r.account,
                    r.project,
                    r.handle,
                    r.input,
                    r.cache_read,
                    r.cache_write,
                    r.output,
                    r.calls,
                    r.direct,
                    r.cache_write_1h,
                    r.direct_sub
                ])?;
            }
            Ok(())
        })
    }
    fn usage_since(&self, since: i64) -> Result<Vec<UsageRow>> {
        self.on(|c| {
            all(c, sql::USAGE_SINCE, [since], |r| {
                Ok(UsageRow {
                    machine: r.get(0)?,
                    tool: r.get(1)?,
                    session: r.get(2)?,
                    subagent: r.get(3)?,
                    model: r.get(4)?,
                    at: r.get(5)?,
                    account: r.get(6)?,
                    project: r.get(7)?,
                    handle: r.get(8)?,
                    input: r.get(9)?,
                    cache_read: r.get(10)?,
                    cache_write: r.get(11)?,
                    output: r.get(12)?,
                    calls: r.get(13)?,
                    direct: r.get(14)?,
                    cache_write_1h: r.get(15)?,
                    direct_sub: r.get(16)?,
                })
            })
        })
    }
    fn bus_since(&self, since: i64) -> Result<Vec<BusRow>> {
        self.on(|c| {
            all(c, sql::BUS_SINCE, [since], |r| {
                Ok(BusRow {
                    machine: r.get(0)?,
                    tool: r.get(1)?,
                    session: r.get(2)?,
                    project: r.get(3)?,
                    handle: r.get(4)?,
                    at: r.get(5)?,
                    n: r.get(6)?,
                })
            })
        })
    }
    fn roll_up_usage(&self, before: i64) -> Result<()> {
        self.in_tx(|c| {
            for text in sql::ROLL_UP {
                c.execute(text, [before])?;
            }
            Ok(())
        })
    }
    fn put_limits(&self, rows: &[LimitRow]) -> Result<()> {
        self.in_tx(|c| {
            for r in rows {
                c.execute(
                    sql::PUT_LIMIT,
                    params![
                        r.account,
                        r.tool,
                        r.window,
                        r.at,
                        r.used_permille,
                        r.resets_at,
                        r.observed_at
                    ],
                )?;
            }
            Ok(())
        })
    }
    fn limits_since(&self, since: i64) -> Result<Vec<LimitRow>> {
        self.on(|c| {
            all(c, sql::LIMITS_SINCE, [since], |r| {
                Ok(LimitRow {
                    account: r.get(0)?,
                    tool: r.get(1)?,
                    window: r.get(2)?,
                    at: r.get(3)?,
                    used_permille: r.get(4)?,
                    resets_at: r.get(5)?,
                    observed_at: r.get(6)?,
                })
            })
        })
    }
    fn prune_limits(&self, before: i64) -> Result<()> {
        self.on(|c| c.execute(sql::PRUNE_LIMITS, [before]).map(|_| ()))
    }
    fn put_accounts(&self, rows: &[AccountRow]) -> Result<()> {
        self.in_tx(|c| {
            for r in rows {
                c.execute(
                    sql::PUT_ACCOUNT,
                    params![r.account, r.tool, r.plan, r.seen_at],
                )?;
            }
            Ok(())
        })
    }
    fn accounts(&self) -> Result<Vec<AccountRow>> {
        self.on(|c| {
            all(c, sql::ACCOUNTS, [], |r| {
                Ok(AccountRow {
                    account: r.get(0)?,
                    tool: r.get(1)?,
                    plan: r.get(2)?,
                    seen_at: r.get(3)?,
                })
            })
        })
    }
    fn put_formats(&self, rows: &[FormatRow]) -> Result<()> {
        self.in_tx(|c| {
            for r in rows {
                c.execute(
                    sql::PUT_FORMAT,
                    params![r.machine, r.tool, r.version, r.seen_at],
                )?;
            }
            Ok(())
        })
    }
    fn formats_since(&self, since: i64) -> Result<Vec<FormatRow>> {
        self.on(|c| {
            all(c, sql::FORMATS_SINCE, [since], |r| {
                Ok(FormatRow {
                    machine: r.get(0)?,
                    tool: r.get(1)?,
                    version: r.get(2)?,
                    seen_at: r.get(3)?,
                })
            })
        })
    }
    fn usage_salt(&self, candidate: &str) -> Result<String> {
        self.in_tx(|c| {
            c.execute(sql::PUT_SALT, [candidate])?;
            c.query_row(sql::SALT, [], |r| r.get(0))
        })
    }
    fn ask_outcomes(&self, since: i64, now: i64) -> Result<Vec<AskOutcome>> {
        self.on(|c| {
            all(c, sql::ASK_OUTCOMES, [since, now], |r| {
                Ok(AskOutcome {
                    project: r.get(0)?,
                    asks: r.get(1)?,
                    answered: r.get(2)?,
                    expired: r.get(3)?,
                    late: r.get(4)?,
                })
            })
        })
    }
    fn refusals_since(&self, since: i64) -> Result<Vec<(String, String, i64)>> {
        self.on(|c| {
            all(c, sql::REFUSALS_SINCE, [since], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
        })
    }
    fn failed_wakes_since(&self, since: i64) -> Result<Vec<FailedWakes>> {
        self.on(|c| {
            all(c, sql::FAILED_WAKES_SINCE, [since], |r| {
                Ok(FailedWakes {
                    machine: r.get(0)?,
                    tool: r.get(1)?,
                    reason: r.get(2)?,
                    n: r.get(3)?,
                })
            })
        })
    }
}
