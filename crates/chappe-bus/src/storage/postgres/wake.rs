//! The SQL of the wake area on PostgreSQL: wakes, hosts, the waiter columns of sessions and
//! their processes. Each function runs on the connection, in a transaction of its own or the
//! open one of `atomic`; [`on_both!`] exposes them as [`WakeStore`] for `Postgres` and
//! `PostgresTx`.

use std::error::Error;

use postgres::types::{FromSql, Type};
use postgres::{Client, Row};

use super::{OnClient, on_both};
use crate::storage::{ProcessRecord, StoredWake, WaiterSeen, WakeState, WakeStore, WakeUpdate};
use crate::store::Result;

/// Wake log entries are kept this long.
const KEEP_LOGS_SECS: i64 = crate::stats::KEEP_LOGS_SECS;

fn host_seen(c: &mut Client, machine: &str, now: i64) -> Result<()> {
    c.execute(
        "INSERT INTO hosts (machine, last_poll) VALUES ($1, $2)
         ON CONFLICT (machine) DO UPDATE SET last_poll = excluded.last_poll",
        &[&machine, &now],
    )?;
    Ok(())
}

fn host_last_poll(c: &mut Client, machine: &str) -> Result<Option<i64>> {
    c.query_opt(
        "SELECT last_poll FROM hosts WHERE machine = $1",
        &[&machine],
    )?
    .map(|r| r.try_get(0))
    .transpose()
    .map_err(Into::into)
}

fn waiter(c: &mut Client, handle: &str) -> Result<Option<WaiterSeen>> {
    let Some(r) = c.query_opt(
        "SELECT waiter_seen, idle_since, last_seen FROM sessions
         WHERE handle = $1 AND left_at IS NULL",
        &[&handle],
    )?
    else {
        return Ok(None);
    };
    Ok(Some(WaiterSeen {
        waiter_seen: r.try_get(0)?,
        idle_since: r.try_get(1)?,
        last_seen: r.try_get(2)?,
    }))
}

fn waiter_started(c: &mut Client, handle: &str, now: i64) -> Result<()> {
    c.execute(
        "UPDATE sessions SET last_seen = $2, idle_since = $2, waiter_seen = $2, process_gone_at = NULL, ephemeral = 0
         WHERE handle = $1",
        &[&handle, &now],
    )?;
    Ok(())
}

fn waiter_polled(c: &mut Client, handle: &str, now: i64) -> Result<()> {
    c.execute(
        "UPDATE sessions SET waiter_seen = $2 WHERE handle = $1",
        &[&handle, &now],
    )?;
    Ok(())
}

fn end_idle(c: &mut Client, handle: &str) -> Result<()> {
    c.execute(
        "UPDATE sessions SET idle_since = NULL WHERE handle = $1",
        &[&handle],
    )?;
    Ok(())
}

fn process_records(
    c: &mut Client,
    machine: &str,
    tool: &str,
    seen_after: i64,
) -> Result<Vec<ProcessRecord>> {
    c.query(
        "SELECT handle, session_id, process_gone_at FROM sessions
         WHERE machine = $1 AND tool = $2 AND left_at IS NULL AND session_id IS NOT NULL
           AND (last_seen > $3 OR alive_at > $3) AND steward = 0
         ORDER BY handle COLLATE \"C\"",
        &[&machine, &tool, &seen_after],
    )?
    .iter()
    .map(|r| {
        Ok(ProcessRecord {
            handle: r.try_get(0)?,
            session_id: r.try_get(1)?,
            process_gone_at: r.try_get(2)?,
        })
    })
    .collect()
}

fn set_alive(c: &mut Client, handle: &str, now: i64) -> Result<()> {
    c.execute(
        "UPDATE sessions SET alive_at = $2 WHERE handle = $1",
        &[&handle, &now],
    )?;
    Ok(())
}

fn set_process_gone(c: &mut Client, handle: &str, at: Option<i64>) -> Result<()> {
    c.execute(
        "UPDATE sessions SET process_gone_at = $2 WHERE handle = $1",
        &[&handle, &at],
    )?;
    Ok(())
}

fn wake_blocked(c: &mut Client, handle: &str) -> Result<Option<String>> {
    let row = c.query_opt(
        "SELECT wake_blocked FROM sessions WHERE handle = $1",
        &[&handle],
    )?;
    Ok(row.and_then(|r| r.get(0)))
}

fn set_wake_blocked(c: &mut Client, handle: &str, reason: Option<&str>) -> Result<()> {
    c.execute(
        "UPDATE sessions SET wake_blocked = $2 WHERE handle = $1",
        &[&handle, &reason],
    )?;
    Ok(())
}

fn last_wake_at(c: &mut Client, handle: &str) -> Result<Option<i64>> {
    let row = c.query_one(
        "SELECT MAX(created_at) FROM wakes WHERE handle = $1",
        &[&handle],
    )?;
    Ok(row.get(0))
}

fn purge_wakes(c: &mut Client, before: i64) -> Result<usize> {
    let n = c.execute(
        "DELETE FROM wakes WHERE created_at < $1 AND state IN ('done', 'expired')",
        &[&before],
    )?;
    Ok(n as usize)
}

const WAKE_COLUMNS: &str = "w.id, w.handle, w.state, w.attempts";

/// A wake state read from its text; a text that is not a state is an error of the row, not
/// a panic on the connection thread.
struct StateColumn(WakeState);

impl<'a> FromSql<'a> for StateColumn {
    fn from_sql(
        ty: &Type,
        raw: &'a [u8],
    ) -> std::result::Result<Self, Box<dyn Error + Sync + Send>> {
        let text = <&str>::from_sql(ty, raw)?;
        WakeState::parse(text)
            .map(StateColumn)
            .ok_or_else(|| format!("not a wake state: {text:?}").into())
    }

    fn accepts(ty: &Type) -> bool {
        <&str as FromSql>::accepts(ty)
    }
}

fn row_to_wake(r: &Row) -> Result<StoredWake> {
    Ok(StoredWake {
        id: r.try_get(0)?,
        handle: r.try_get(1)?,
        state: r.try_get::<_, StateColumn>(2)?.0,
        attempts: r.try_get(3)?,
    })
}

fn wakes(rows: Vec<Row>) -> Result<Vec<StoredWake>> {
    rows.iter().map(row_to_wake).collect()
}

fn open_wake(c: &mut Client, handle: &str) -> Result<Option<StoredWake>> {
    c.query_opt(
        &format!(
            "SELECT {WAKE_COLUMNS} FROM wakes w
             WHERE w.handle = $1 AND w.state IN ('pending', 'claimed') ORDER BY w.id LIMIT 1"
        ),
        &[&handle],
    )?
    .as_ref()
    .map(row_to_wake)
    .transpose()
}

fn wakes_since(c: &mut Client, handle: &str, since: i64) -> Result<i64> {
    Ok(c.query_one(
        "SELECT COUNT(*) FROM wakes
         WHERE handle = $1 AND created_at > $2 AND state IN ('pending', 'claimed', 'done')",
        &[&handle, &since],
    )?
    .try_get(0)?)
}

fn add_wake(
    c: &mut Client,
    handle: &str,
    state: WakeState,
    note: Option<&str>,
    now: i64,
) -> Result<()> {
    c.execute(
        "INSERT INTO wakes (handle, created_at, not_before, state, note) VALUES ($1, $2, $2, $3, $4)",
        &[&handle, &now, &state.as_str(), &note],
    )?;
    Ok(())
}

fn stale_wakes(c: &mut Client, created_by: i64) -> Result<Vec<StoredWake>> {
    wakes(c.query(
        &format!(
            "SELECT {WAKE_COLUMNS} FROM wakes w
             WHERE w.state IN ('pending', 'claimed') AND w.created_at <= $1 ORDER BY w.id"
        ),
        &[&created_by],
    )?)
}

fn due_wakes(c: &mut Client, machine: &str, now: i64, limit: usize) -> Result<Vec<StoredWake>> {
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    wakes(c.query(
        &format!(
            "SELECT {WAKE_COLUMNS} FROM wakes w JOIN sessions s ON s.handle = w.handle
             WHERE w.state IN ('pending', 'claimed') AND w.not_before <= $1 AND s.machine = $2
             ORDER BY w.id LIMIT $3"
        ),
        &[&now, &machine, &limit],
    )?)
}

fn wake(c: &mut Client, id: i64) -> Result<Option<StoredWake>> {
    c.query_opt(
        &format!("SELECT {WAKE_COLUMNS} FROM wakes w WHERE w.id = $1"),
        &[&id],
    )?
    .as_ref()
    .map(row_to_wake)
    .transpose()
}

/// The owned form of a [`WakeUpdate`], to take to the connection thread.
struct OwnedUpdate {
    state: WakeState,
    note: Option<String>,
    attempts: Option<i64>,
    not_before: Option<i64>,
}

fn update_wake(c: &mut Client, id: i64, u: &OwnedUpdate) -> Result<()> {
    c.execute(
        "UPDATE wakes SET state = $2, note = COALESCE($3, note), attempts = COALESCE($4, attempts),
             not_before = COALESCE($5, not_before)
         WHERE id = $1",
        &[&id, &u.state.as_str(), &u.note, &u.attempts, &u.not_before],
    )?;
    Ok(())
}

fn log_wake(c: &mut Client, machine: &str, outcome: &str, now: i64) -> Result<()> {
    c.execute(
        "DELETE FROM wake_log WHERE at < $1",
        &[&(now - KEEP_LOGS_SECS)],
    )?;
    c.execute(
        "INSERT INTO wake_log (at, machine, outcome) VALUES ($1, $2, $3)",
        &[&now, &machine, &outcome],
    )?;
    Ok(())
}

on_both! {
    impl WakeStore {
        fn host_seen(&self, machine: &str, now: i64) -> Result<()> {
            let machine = machine.to_owned();
            self.on(move |c| host_seen(c, &machine, now))
        }
        fn host_last_poll(&self, machine: &str) -> Result<Option<i64>> {
            let machine = machine.to_owned();
            self.on(move |c| host_last_poll(c, &machine))
        }
        fn waiter(&self, handle: &str) -> Result<Option<WaiterSeen>> {
            let handle = handle.to_owned();
            self.on(move |c| waiter(c, &handle))
        }
        fn waiter_started(&self, handle: &str, now: i64) -> Result<()> {
            let handle = handle.to_owned();
            self.on(move |c| waiter_started(c, &handle, now))
        }
        fn waiter_polled(&self, handle: &str, now: i64) -> Result<()> {
            let handle = handle.to_owned();
            self.on(move |c| waiter_polled(c, &handle, now))
        }
        fn end_idle(&self, handle: &str) -> Result<()> {
            let handle = handle.to_owned();
            self.on(move |c| end_idle(c, &handle))
        }
        fn process_records(&self, machine: &str, tool: &str, after: i64) -> Result<Vec<ProcessRecord>> {
            let (machine, tool) = (machine.to_owned(), tool.to_owned());
            self.on(move |c| process_records(c, &machine, &tool, after))
        }
        fn set_alive(&self, handle: &str, now: i64) -> Result<()> {
            let handle = handle.to_string();
            self.on(move |c| set_alive(c, &handle, now))
        }

        fn set_process_gone(&self, handle: &str, at: Option<i64>) -> Result<()> {
            let handle = handle.to_owned();
            self.on(move |c| set_process_gone(c, &handle, at))
        }
        fn wake_blocked(&self, handle: &str) -> Result<Option<String>> {
            let handle = handle.to_owned();
            self.on(move |c| wake_blocked(c, &handle))
        }
        fn set_wake_blocked(&self, handle: &str, reason: Option<&str>) -> Result<()> {
            let (handle, reason) = (handle.to_owned(), reason.map(str::to_owned));
            self.on(move |c| set_wake_blocked(c, &handle, reason.as_deref()))
        }
        fn last_wake_at(&self, handle: &str) -> Result<Option<i64>> {
            let handle = handle.to_owned();
            self.on(move |c| last_wake_at(c, &handle))
        }
        fn purge_wakes(&self, before: i64) -> Result<usize> {
            self.on(move |c| purge_wakes(c, before))
        }
        fn open_wake(&self, handle: &str) -> Result<Option<StoredWake>> {
            let handle = handle.to_owned();
            self.on(move |c| open_wake(c, &handle))
        }
        fn wakes_since(&self, handle: &str, since: i64) -> Result<i64> {
            let handle = handle.to_owned();
            self.on(move |c| wakes_since(c, &handle, since))
        }
        fn add_wake(&self, handle: &str, state: WakeState, note: Option<&str>, now: i64) -> Result<()> {
            let (handle, note) = (handle.to_owned(), note.map(str::to_owned));
            self.on(move |c| add_wake(c, &handle, state, note.as_deref(), now))
        }
        fn stale_wakes(&self, created_by: i64) -> Result<Vec<StoredWake>> {
            self.on(move |c| stale_wakes(c, created_by))
        }
        fn due_wakes(&self, machine: &str, now: i64, limit: usize) -> Result<Vec<StoredWake>> {
            let machine = machine.to_owned();
            self.on(move |c| due_wakes(c, &machine, now, limit))
        }
        fn wake(&self, id: i64) -> Result<Option<StoredWake>> {
            self.on(move |c| wake(c, id))
        }
        fn update_wake(&self, id: i64, update: WakeUpdate<'_>) -> Result<()> {
            let update = OwnedUpdate {
                state: update.state,
                note: update.note.map(str::to_owned),
                attempts: update.attempts,
                not_before: update.not_before,
            };
            self.on(move |c| update_wake(c, id, &update))
        }
        fn log_wake(&self, machine: &str, outcome: &str, now: i64) -> Result<()> {
            let (machine, outcome) = (machine.to_owned(), outcome.to_owned());
            self.in_tx(move |c| log_wake(c, &machine, &outcome, now))
        }
    }
}
