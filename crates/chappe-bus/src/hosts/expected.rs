//! Machines the operator expects (`CHAPPE_EXPECTED_MACHINES`) that never joined, pure: a
//! listed machine with no row (no token, no signal) gets a row of its own, so that the Hosts
//! page and `GET /hosts.json` can say which machine is not connected. No I/O and no clock.

use super::actions::Action;
use super::health::{DaemonRow, DaemonStatus, Health, HostRow};
use crate::i18n::t;

/// The subject of the action of a machine that never joined.
const MACHINE: &str = "machine";

/// `rows` plus a `never joined` row for each name in `expected` that no row has. A machine
/// that is known is not duplicated, one that is known but not listed is not touched, and a
/// name listed twice (or in another case) counts once; machine names are lower case, as in the
/// token file names, so a new row is named in lower case. The rows come back sorted by machine.
pub fn with_expected(rows: Vec<HostRow>, expected: &[String]) -> Vec<HostRow> {
    let mut rows = rows;
    for name in expected {
        let name = name.to_ascii_lowercase();
        if !rows.iter().any(|r| r.machine.eq_ignore_ascii_case(&name)) {
            rows.push(never_joined(name));
        }
    }
    rows.sort_by(|a, b| a.machine.cmp(&b.machine));
    rows
}

fn never_joined(machine: String) -> HostRow {
    HostRow {
        machine,
        health: Health::Broken,
        reasons: vec![
            t(
                "never joined: no token and no signal from this machine",
                "не подключалась: ни токена, ни сигнала от этой машины",
            )
            .into(),
        ],
        actions: vec![Action::new(
            MACHINE,
            t(
                "never joined: install chappe-host and issue a token for this machine",
                "не подключалась: установить chappe-host и выдать токен этой машине",
            )
            .into(),
        )],
        daemon: DaemonRow {
            status: DaemonStatus::None,
            last_poll: None,
            reported_at: None,
            version: None,
            os: None,
        },
        checks: vec![],
        harnesses: vec![],
        never_joined: true,
    }
}

#[cfg(test)]
mod tests;
