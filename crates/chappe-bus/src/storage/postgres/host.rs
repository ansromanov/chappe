//! The SQL of the host area on PostgreSQL: the reports of the host daemons and the facts of
//! the Hosts page. [`on_both!`] exposes it as [`HostStore`] for `Postgres` and `PostgresTx`.

use postgres::Client;

use super::{OnClient, on_both};
use crate::storage::{HostPoll, HostStore, LastWake, StoredHostReport, ToolSignal, WakeState};
use crate::store::Result;

fn put_host_report(c: &mut Client, machine: &str, body: &str, now: i64) -> Result<()> {
    c.execute(
        "INSERT INTO host_report (machine, reported_at, body) VALUES ($1, $2, $3)
         ON CONFLICT (machine) DO UPDATE SET reported_at = excluded.reported_at, body = excluded.body",
        &[&machine, &now, &body],
    )?;
    Ok(())
}

fn host_reports(c: &mut Client) -> Result<Vec<StoredHostReport>> {
    c.query(
        "SELECT machine, reported_at, body FROM host_report ORDER BY machine",
        &[],
    )?
    .iter()
    .map(|r| {
        Ok(StoredHostReport {
            machine: r.try_get(0)?,
            reported_at: r.try_get(1)?,
            body: r.try_get(2)?,
        })
    })
    .collect()
}

fn host_polls(c: &mut Client) -> Result<Vec<HostPoll>> {
    c.query("SELECT machine, last_poll FROM hosts ORDER BY machine", &[])?
        .iter()
        .map(|r| {
            Ok(HostPoll {
                machine: r.try_get(0)?,
                last_poll: r.try_get(1)?,
            })
        })
        .collect()
}

fn last_wakes(c: &mut Client) -> Result<Vec<LastWake>> {
    c.query(
        "SELECT machine, tool, created_at, state, attempts, note FROM (
             SELECT s.machine, s.tool, w.created_at, w.state, w.attempts, w.note,
                    ROW_NUMBER() OVER (PARTITION BY s.machine, s.tool
                                       ORDER BY w.created_at DESC, w.id DESC) AS n
             FROM wakes w JOIN sessions s ON s.handle = w.handle
         ) AS newest WHERE n = 1 ORDER BY machine, tool",
        &[],
    )?
    .iter()
    .map(|r| {
        Ok(LastWake {
            machine: r.try_get(0)?,
            tool: r.try_get(1)?,
            at: r.try_get(2)?,
            // The table's CHECK allows only the four states.
            state: WakeState::parse(r.try_get(3)?).unwrap_or(WakeState::Expired),
            attempts: r.try_get(4)?,
            note: r.try_get(5)?,
        })
    })
    .collect()
}

fn tool_signals(c: &mut Client) -> Result<Vec<ToolSignal>> {
    c.query(
        "SELECT machine, tool, MAX(last_seen) FROM sessions
         GROUP BY machine, tool ORDER BY machine, tool",
        &[],
    )?
    .iter()
    .map(|r| {
        Ok(ToolSignal {
            machine: r.try_get(0)?,
            tool: r.try_get(1)?,
            last_seen: r.try_get(2)?,
        })
    })
    .collect()
}

on_both! {
    impl HostStore {
        fn put_host_report(&self, machine: &str, body: &str, now: i64) -> Result<()> {
            let (machine, body) = (machine.to_owned(), body.to_owned());
            self.on(move |c| put_host_report(c, &machine, &body, now))
        }
        fn host_reports(&self) -> Result<Vec<StoredHostReport>> {
            self.on(host_reports)
        }
        fn host_polls(&self) -> Result<Vec<HostPoll>> {
            self.on(host_polls)
        }
        fn last_wakes(&self) -> Result<Vec<LastWake>> {
            self.on(last_wakes)
        }
        fn tool_signals(&self) -> Result<Vec<ToolSignal>> {
            self.on(tool_signals)
        }
    }
}
