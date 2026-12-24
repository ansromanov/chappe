//! The SQL of the usage area on PostgreSQL. The statements are in `storage/usage_sql.rs`;
//! their `?N` placeholders are written `$N` here.

use postgres::Row;
use postgres::types::ToSql;

use super::{OnClient, on_both};
use crate::storage::usage_sql as sql;
use crate::storage::{
    AccountRow, AskOutcome, BusRow, FailedWakes, FormatRow, LimitRow, UsageRow, UsageStore,
};
use crate::store::Result;

fn pg(text: &str) -> String {
    text.replace('?', "$")
}

macro_rules! all {
    ($self:ident, $text:expr, [$($arg:expr),*], $row:expr) => {{
        let text = pg($text);
        $self.on(move |c| {
            let args: &[&(dyn ToSql + Sync)] = &[$(&$arg),*];
            c.query(&text, args)?.iter().map($row).collect::<Result<Vec<_>>>()
        })
    }};
}

fn usage_row(r: &Row) -> Result<UsageRow> {
    Ok(UsageRow {
        machine: r.try_get(0)?,
        tool: r.try_get(1)?,
        session: r.try_get(2)?,
        subagent: r.try_get(3)?,
        model: r.try_get(4)?,
        at: r.try_get(5)?,
        account: r.try_get(6)?,
        project: r.try_get(7)?,
        handle: r.try_get(8)?,
        input: r.try_get(9)?,
        cache_read: r.try_get(10)?,
        cache_write: r.try_get(11)?,
        output: r.try_get(12)?,
        calls: r.try_get(13)?,
        direct: r.try_get(14)?,
        cache_write_1h: r.try_get(15)?,
        direct_sub: r.try_get(16)?,
    })
}

on_both! {
    impl UsageStore {
        fn put_usage(&self, rows: &[UsageRow]) -> Result<()> {
            let rows = rows.to_vec();
            let text = pg(&sql::put_usage("GREATEST"));
            self.on(move |c| {
                for r in &rows {
                    c.execute(&text, &[
                        &r.machine, &r.tool, &r.session, &r.subagent, &r.model, &r.at, &r.account,
                        &r.project, &r.handle, &r.input, &r.cache_read, &r.cache_write, &r.output,
                        &r.calls, &r.direct, &r.cache_write_1h, &r.direct_sub,
                    ])?;
                }
                Ok(())
            })
        }
        fn usage_since(&self, since: i64) -> Result<Vec<UsageRow>> {
            all!(self, sql::USAGE_SINCE, [since], usage_row)
        }
        fn bus_since(&self, since: i64) -> Result<Vec<BusRow>> {
            all!(self, sql::BUS_SINCE, [since], |r: &Row| Ok(BusRow {
                machine: r.try_get(0)?,
                tool: r.try_get(1)?,
                session: r.try_get(2)?,
                project: r.try_get(3)?,
                handle: r.try_get(4)?,
                at: r.try_get(5)?,
                n: r.try_get(6)?,
            }))
        }
        fn roll_up_usage(&self, before: i64) -> Result<()> {
            self.on(move |c| {
                for text in sql::ROLL_UP {
                    c.execute(&pg(text), &[&before])?;
                }
                Ok(())
            })
        }
        fn put_limits(&self, rows: &[LimitRow]) -> Result<()> {
            let rows = rows.to_vec();
            self.on(move |c| {
                for r in &rows {
                    c.execute(&pg(sql::PUT_LIMIT), &[
                        &r.account, &r.tool, &r.window, &r.at, &r.used_permille, &r.resets_at,
                        &r.observed_at,
                    ])?;
                }
                Ok(())
            })
        }
        fn limits_since(&self, since: i64) -> Result<Vec<LimitRow>> {
            all!(self, sql::LIMITS_SINCE, [since], |r: &Row| Ok(LimitRow {
                account: r.try_get(0)?,
                tool: r.try_get(1)?,
                window: r.try_get(2)?,
                at: r.try_get(3)?,
                used_permille: r.try_get(4)?,
                resets_at: r.try_get(5)?,
                observed_at: r.try_get(6)?,
            }))
        }
        fn prune_limits(&self, before: i64) -> Result<()> {
            self.on(move |c| {
                c.execute(&pg(sql::PRUNE_LIMITS), &[&before])?;
                Ok(())
            })
        }
        fn put_accounts(&self, rows: &[AccountRow]) -> Result<()> {
            let rows = rows.to_vec();
            self.on(move |c| {
                for r in &rows {
                    c.execute(&pg(sql::PUT_ACCOUNT), &[&r.account, &r.tool, &r.plan, &r.seen_at])?;
                }
                Ok(())
            })
        }
        fn accounts(&self) -> Result<Vec<AccountRow>> {
            all!(self, sql::ACCOUNTS, [], |r: &Row| Ok(AccountRow {
                account: r.try_get(0)?,
                tool: r.try_get(1)?,
                plan: r.try_get(2)?,
                seen_at: r.try_get(3)?,
            }))
        }
        fn put_formats(&self, rows: &[FormatRow]) -> Result<()> {
            let rows = rows.to_vec();
            self.on(move |c| {
                for r in &rows {
                    c.execute(&pg(sql::PUT_FORMAT), &[&r.machine, &r.tool, &r.version, &r.seen_at])?;
                }
                Ok(())
            })
        }
        fn formats_since(&self, since: i64) -> Result<Vec<FormatRow>> {
            all!(self, sql::FORMATS_SINCE, [since], |r: &Row| Ok(FormatRow {
                machine: r.try_get(0)?,
                tool: r.try_get(1)?,
                version: r.try_get(2)?,
                seen_at: r.try_get(3)?,
            }))
        }
        fn usage_salt(&self, candidate: &str) -> Result<String> {
            let candidate = candidate.to_owned();
            self.on(move |c| {
                c.execute(&pg(sql::PUT_SALT), &[&candidate])?;
                Ok(c.query_one(sql::SALT, &[])?.try_get(0)?)
            })
        }
        fn ask_outcomes(&self, since: i64, now: i64) -> Result<Vec<AskOutcome>> {
            all!(self, sql::ASK_OUTCOMES, [since, now], |r: &Row| Ok(AskOutcome {
                project: r.try_get(0)?,
                asks: r.try_get(1)?,
                answered: r.try_get(2)?,
                expired: r.try_get(3)?,
                late: r.try_get(4)?,
            }))
        }
        fn refusals_since(&self, since: i64) -> Result<Vec<(String, String, i64)>> {
            all!(self, sql::REFUSALS_SINCE, [since], |r: &Row| Ok((
                r.try_get(0)?,
                r.try_get(1)?,
                r.try_get(2)?
            )))
        }
        fn failed_wakes_since(&self, since: i64) -> Result<Vec<FailedWakes>> {
            all!(self, sql::FAILED_WAKES_SINCE, [since], |r: &Row| Ok(FailedWakes {
                machine: r.try_get(0)?,
                tool: r.try_get(1)?,
                reason: r.try_get(2)?,
                n: r.try_get(3)?,
            }))
        }
    }
}
