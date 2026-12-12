//! The decisions of the Hosts page, pure: from the facts of one machine (its tokens, the
//! last poll and report of its daemon, the signals, wakes and sessions of each tool) to the
//! row the page and `GET /hosts.json` show, with a health state and the reasons for it.
//! No I/O and no clock: `now` is an argument.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::report::{Check, HostReport};
use crate::registry::Session;
use crate::storage::{LastWake, WakeState};

/// How long without a poll makes a daemon stale (as for waking: two minutes).
pub const DAEMON_ALIVE_SECS: i64 = crate::store::Store::HOST_ALIVE_SECS;
/// How long without a signal from any session of a tool makes its health unknown.
pub const QUIET_TOOL_SECS: i64 = 24 * 3600;

/// The health of a machine or of a harness on it, from good to bad; the worst one counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Health {
    Ok,
    /// Nothing is known to be wrong, but nothing shows it works either.
    Unknown,
    /// It works in part: for example idle sessions are not woken.
    Degraded,
    /// It does not work: sessions cannot join, or a wake cannot start the tool.
    Broken,
}

/// The host daemon of a machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DaemonStatus {
    /// It asked for work within [`DAEMON_ALIVE_SECS`].
    Online,
    /// It asked for work, but not lately.
    Stale,
    /// It has a token but never asked for work.
    Never,
    /// The machine has no `<machine>.host` token: it has no daemon, which is allowed.
    None,
}

/// Everything the service knows about one machine.
#[derive(Clone, Debug, Default)]
pub struct MachineFacts {
    pub machine: String,
    /// The tools of the machine's tokens, `host` included when the daemon has one.
    pub tokens: BTreeSet<String>,
    pub last_poll: Option<i64>,
    /// The last report of the daemon and when it came.
    pub report: Option<(i64, HostReport)>,
    /// Per tool, the newest signal of one of its sessions.
    pub signals: BTreeMap<String, i64>,
    /// Per tool, the newest wake.
    pub wakes: BTreeMap<String, LastWake>,
    /// The live sessions of the machine.
    pub sessions: Vec<Session>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HostRow {
    pub machine: String,
    /// The worst of the machine's own findings and of its harnesses.
    pub health: Health,
    /// The machine's own findings (the daemon and the checks); a harness has its own.
    pub reasons: Vec<String>,
    pub daemon: DaemonRow,
    /// The setup as the daemon reported it.
    pub checks: Vec<Check>,
    pub harnesses: Vec<HarnessRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DaemonRow {
    pub status: DaemonStatus,
    pub last_poll: Option<i64>,
    pub reported_at: Option<i64>,
    pub version: Option<String>,
    pub os: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HarnessRow {
    pub tool: String,
    pub health: Health,
    pub reasons: Vec<String>,
    pub token: bool,
    /// Whether the daemon serves the tool; `None` without a report.
    pub served: Option<bool>,
    pub binary_found: Option<bool>,
    pub last_signal: Option<i64>,
    pub last_wake: Option<WakeRow>,
    pub sessions: Vec<SessionRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WakeRow {
    pub at: i64,
    /// `woken`, `failed` (to be tried again), `expired` (given up), `pending`, `claimed`.
    pub result: &'static str,
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SessionRow {
    pub handle: String,
    pub name: Option<String>,
    pub project: String,
    pub branch: Option<String>,
    /// `active`, `idle`, `no_process` (the daemon did not find its process) or `gone`.
    pub state: &'static str,
    pub last_signal: i64,
}

/// `45 s`, `12 min`, `5 h`, `3 d`.
pub fn duration(secs: i64) -> String {
    match secs.max(0) {
        s @ 0..=119 => format!("{s} s"),
        s @ 120..=7199 => format!("{} min", s / 60),
        s @ 7200..=172_799 => format!("{} h", s / 3600),
        s => format!("{} d", s / 86_400),
    }
}

pub fn daemon_status(has_token: bool, last_poll: Option<i64>, now: i64) -> DaemonStatus {
    match last_poll {
        Some(t) if now - t < DAEMON_ALIVE_SECS => DaemonStatus::Online,
        Some(_) => DaemonStatus::Stale,
        None if has_token => DaemonStatus::Never,
        None => DaemonStatus::None,
    }
}

/// What a wake came to, and whether that is a finding.
fn wake_row(w: &LastWake) -> (WakeRow, Option<String>) {
    let (result, finding) = match w.state {
        WakeState::Done => ("woken", None),
        WakeState::Expired => ("expired", Some("the last wake was given up")),
        WakeState::Pending if w.attempts > 0 => ("failed", Some("the last wake failed")),
        WakeState::Pending => ("pending", None),
        WakeState::Claimed => ("claimed", None),
    };
    let note = w.note.clone().filter(|n| !n.is_empty());
    let finding = finding.map(|f| match &note {
        Some(n) => format!("{f}: {n}"),
        None => f.to_string(),
    });
    let row = WakeRow {
        at: w.at,
        result,
        note,
    };
    (row, finding)
}

fn session_row(s: &Session, now: i64) -> SessionRow {
    SessionRow {
        handle: s.handle.clone(),
        name: s.name.clone(),
        project: s.project.clone(),
        branch: s.branch.clone(),
        state: if s.process_gone_at.is_some() {
            "no_process"
        } else {
            s.state(now).as_str()
        },
        last_signal: s.last_seen,
    }
}

/// The row of one harness: the tool's token, whether the daemon serves it and finds its
/// command, the newest signal of a session, the newest wake.
fn harness(f: &MachineFacts, tool: &str, daemon: DaemonStatus, now: i64) -> HarnessRow {
    let mut findings: Vec<(Health, String)> = Vec::new();
    let token = f.tokens.contains(tool);
    if !token {
        findings.push((
            Health::Broken,
            format!("no token for {tool} on this machine: its sessions cannot join"),
        ));
    }
    let report = f.report.as_ref().map(|(_, r)| r);
    let served = report.map(|r| r.served_tools.iter().any(|t| t == tool));
    let binary_found = report
        .and_then(|r| r.tools.get(tool))
        .and_then(|t| t.binary_found);
    if daemon != DaemonStatus::None {
        if served == Some(false) {
            findings.push((
                Health::Degraded,
                "not served by the host daemon: idle sessions are not woken".into(),
            ));
        }
        if served == Some(true) && binary_found == Some(false) {
            findings.push((
                Health::Broken,
                format!("the host daemon does not find the {tool} command: a wake cannot start it"),
            ));
        }
    }
    let last_wake = f.wakes.get(tool).map(wake_row).map(|(row, finding)| {
        if let Some(text) = finding {
            findings.push((Health::Degraded, text));
        }
        row
    });
    let last_signal = f.signals.get(tool).copied();
    match last_signal {
        None => findings.push((
            Health::Unknown,
            format!("no session of {tool} has signalled yet"),
        )),
        Some(t) if now - t >= QUIET_TOOL_SECS => findings.push((
            Health::Unknown,
            format!("no signal from a session for {}", duration(now - t)),
        )),
        Some(_) => {}
    }
    let mut sessions: Vec<SessionRow> = f
        .sessions
        .iter()
        .filter(|s| s.tool == tool)
        .map(|s| session_row(s, now))
        .collect();
    sessions.sort_by(|a, b| a.handle.cmp(&b.handle));
    HarnessRow {
        tool: tool.to_string(),
        health: worst(&findings),
        reasons: findings.into_iter().map(|(_, r)| r).collect(),
        token,
        served,
        binary_found,
        last_signal,
        last_wake,
        sessions,
    }
}

fn worst(findings: &[(Health, String)]) -> Health {
    findings.iter().map(|(h, _)| *h).max().unwrap_or(Health::Ok)
}

/// The row of a machine at `now`.
pub fn host_health(f: &MachineFacts, now: i64) -> HostRow {
    let status = daemon_status(f.tokens.contains("host"), f.last_poll, now);
    let mut findings: Vec<(Health, String)> = Vec::new();
    match (status, f.last_poll) {
        (DaemonStatus::Stale, Some(t)) => findings.push((
            Health::Degraded,
            format!(
                "the host daemon has not asked for work for {}: idle sessions are not woken",
                duration(now - t)
            ),
        )),
        (DaemonStatus::Never, _) => findings.push((
            Health::Degraded,
            "the host daemon has a token but never asked for work".into(),
        )),
        _ => {}
    }
    let checks = f
        .report
        .as_ref()
        .map(|(_, r)| r.checks.clone())
        .unwrap_or_default();
    for c in checks.iter().filter(|c| c.ok == Some(false)) {
        findings.push((Health::Degraded, format!("{}: {}", c.name, c.detail)));
    }
    // A harness is a tool with a token or with sessions; the daemon's own token is not one.
    let tools: BTreeSet<&str> = f
        .tokens
        .iter()
        .map(String::as_str)
        .chain(f.signals.keys().map(String::as_str))
        .chain(f.sessions.iter().map(|s| s.tool.as_str()))
        .filter(|t| *t != "host")
        .collect();
    let harnesses: Vec<HarnessRow> = tools
        .into_iter()
        .map(|t| harness(f, t, status, now))
        .collect();
    let health = harnesses
        .iter()
        .map(|h| h.health)
        .chain([worst(&findings)])
        .max()
        .unwrap_or(Health::Ok);
    HostRow {
        machine: f.machine.clone(),
        health,
        reasons: findings.into_iter().map(|(_, r)| r).collect(),
        daemon: DaemonRow {
            status,
            last_poll: f.last_poll,
            reported_at: f.report.as_ref().map(|(at, _)| *at),
            version: f.report.as_ref().map(|(_, r)| r.version.clone()),
            os: f.report.as_ref().map(|(_, r)| r.os.clone()),
        },
        checks,
        harnesses,
    }
}

#[cfg(test)]
mod tests;
