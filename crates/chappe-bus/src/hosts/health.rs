//! The decisions of the Hosts page, pure: from the facts of one machine (its tokens, the
//! last poll and report of its daemon, the signals, wakes and sessions of each tool) to the
//! row the page and `GET /hosts.json` show, with a health state and the reasons for it.
//! No I/O and no clock: `now` is an argument.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::i18n::{ru, t};

use super::actions::{
    Action, DAEMON, HarnessState, check_action, check_hint, check_problem, harness_state,
};
use super::report::{Check, HostReport};
use super::version;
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
    /// The version of `chappe` that last registered a session on the machine.
    pub client_version: Option<String>,
    /// Session log formats the daemon did not know: tool and version.
    pub formats: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HostRow {
    pub machine: String,
    /// The worst of the machine's own findings and of its harnesses.
    pub health: Health,
    /// The machine's own findings (the daemon and the checks); a harness has its own.
    pub reasons: Vec<String>,
    /// What to fix on the machine, its daemon and its harnesses; empty when nothing.
    pub actions: Vec<Action>,
    pub daemon: DaemonRow,
    /// The setup as the daemon reported it.
    pub checks: Vec<Check>,
    pub harnesses: Vec<HarnessRow>,
    /// The machine is expected (`CHAPPE_EXPECTED_MACHINES`) but has no token and no signal.
    pub never_joined: bool,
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
    /// Whether it works: `ok`, `not_used` (no fault, but never used here) or `broken`.
    pub state: HarnessState,
    pub health: Health,
    pub reasons: Vec<String>,
    /// Expected limits and why it counts as not used: quiet, never a fault.
    pub notes: Vec<String>,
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
        s @ 0..=119 => format!("{s} {}", t("s", "с")),
        s @ 120..=7199 => format!("{} {}", s / 60, t("min", "мин")),
        s @ 7200..=172_799 => format!("{} {}", s / 3600, t("h", "ч")),
        s => format!("{} {}", s / 86_400, t("d", "д")),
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
        WakeState::Expired => (
            "expired",
            Some(t(
                "the last wake was given up",
                "последнее пробуждение отменено",
            )),
        ),
        WakeState::Pending if w.attempts > 0 => (
            "failed",
            Some(t(
                "the last wake failed",
                "последнее пробуждение не удалось",
            )),
        ),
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

/// The row of one harness and its actions: the tool's token, whether the daemon serves it and
/// finds its command, the failed checks that are its own, the newest signal of a session, the
/// newest wake. A harness never used here has no fault for a missing command or a never
/// signalling session: it is `not_used`, with a note.
fn harness(
    f: &MachineFacts,
    tool: &str,
    daemon: DaemonStatus,
    checks: &[Check],
    taken: &mut BTreeSet<String>,
    now: i64,
) -> (HarnessRow, Vec<Action>) {
    let mut findings: Vec<(Health, String)> = Vec::new();
    let mut actions: Vec<Action> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let last_signal = f.signals.get(tool).copied();
    let used = last_signal.is_some() || f.sessions.iter().any(|s| s.tool == tool);
    let token = f.tokens.contains(tool);
    if !token {
        findings.push((
            Health::Broken,
            if ru() {
                format!("на этой машине нет токена {tool}: его сессии не могут подключиться")
            } else {
                format!("no token for {tool} on this machine: its sessions cannot join")
            },
        ));
        actions.push(Action::new(
            tool,
            if ru() {
        format!("{tool}: сессии есть, а токена {tool} нет: выдать токен {tool} этой машине")
    } else {
        format!("{tool}: sessions signal but this machine has no {tool} token: issue a {tool} token for this machine")
    },
        ));
    }
    let report = f.report.as_ref().map(|(_, r)| r);
    let served = report.map(|r| r.served_tools.iter().any(|t| t == tool));
    let binary_found = report
        .and_then(|r| r.tools.get(tool))
        .and_then(|t| t.binary_found);
    let command_missing =
        daemon != DaemonStatus::None && served == Some(true) && binary_found == Some(false);
    if daemon != DaemonStatus::None {
        if served == Some(false) {
            notes.push(if ru() {
                format!("свободные сессии не будятся: у службы нет адаптера для {tool}")
            } else {
                format!("idle sessions are not woken: the host daemon has no adapter for {tool}")
            });
        }
        if command_missing {
            if used {
                findings.push((
                    Health::Broken,
                    if ru() {
        format!("служба не находит команду {tool}: разбудить не получится")
    } else {
        format!("the host daemon does not find the {tool} command: a wake cannot start it")
    },
                ));
                actions.push(Action::new(tool, if ru() {
        format!("{tool}: сессии есть, но служба не находит команду {tool}: установить её или добавить в PATH chappe-host")
    } else {
        format!("{tool}: sessions run but the host daemon does not find the {tool} command: install it or put it on the PATH of chappe-host")
    }));
            } else {
                notes.push(if ru() {
        format!("здесь не используется: служба не находит команду {tool}, и сессий не было")
    } else {
        format!("not used here: the host daemon does not find the {tool} command and no session has signalled")
    });
            }
        }
    }
    if binary_found == Some(true) || used {
        for c in checks.iter().filter(|c| c.ok == Some(false)) {
            if let Some(problem) = check_problem(&c.name, tool) {
                taken.insert(c.name.clone());
                findings.push((Health::Degraded, format!("{}: {problem}", c.name)));
                let hint = check_hint(&c.name)
                    .unwrap_or(t("run `chappe doctor`", "запустить `chappe doctor`"));
                actions.push(Action::new(
                    tool,
                    if ru() {
                        format!("{tool}: установлен, но {problem}: {hint}")
                    } else {
                        format!("{tool}: installed but {problem}: {hint}")
                    },
                ));
            }
        }
    }
    let last_wake = f.wakes.get(tool).map(wake_row).map(|(row, finding)| {
        if let Some(text) = finding {
            actions.push(Action::new(
                tool,
                if ru() {
                    format!("{tool}: {text}: см. журнал chappe-host")
                } else {
                    format!("{tool}: {text}: see the log of chappe-host")
                },
            ));
            findings.push((Health::Degraded, text));
        }
        row
    });
    let state = harness_state(actions.len(), used);
    match last_signal {
        None if state == HarnessState::NotUsed => {
            if !command_missing {
                notes.push(t("not used here: has a token but no session has ever signalled; remove the token if unwanted", "здесь не используется: токен есть, но сессий не было; лишний токен удалить").into());
            }
        }
        None => findings.push((
            Health::Unknown,
            if ru() {
                format!("ни одна сессия {tool} ещё не подавала сигнал")
            } else {
                format!("no session of {tool} has signalled yet")
            },
        )),
        Some(t) if now - t >= QUIET_TOOL_SECS => findings.push((
            Health::Unknown,
            if ru() {
                format!("сигналов от сессий нет {}", duration(now - t))
            } else {
                format!("no signal from a session for {}", duration(now - t))
            },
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
    let row = HarnessRow {
        tool: tool.to_string(),
        state,
        health: worst(&findings),
        reasons: findings.into_iter().map(|(_, r)| r).collect(),
        notes,
        token,
        served,
        binary_found,
        last_signal,
        last_wake,
        sessions,
    };
    (row, actions)
}

fn worst(findings: &[(Health, String)]) -> Health {
    findings.iter().map(|(h, _)| *h).max().unwrap_or(Health::Ok)
}

/// The row of a machine at `now`.
pub fn host_health(f: &MachineFacts, now: i64) -> HostRow {
    let status = daemon_status(f.tokens.contains("host"), f.last_poll, now);
    let mut findings: Vec<(Health, String)> = Vec::new();
    let mut actions: Vec<Action> = Vec::new();
    let report = f.report.as_ref().map(|(_, r)| r);
    let os = report.map(|r| r.os.as_str());
    let daemon = report.and_then(|r| version::stale("chappe-host", &r.version, os));
    let client = f
        .client_version
        .as_deref()
        .and_then(|v| version::stale("chappe", v, os));
    for (tool, version) in &f.formats {
        let text = if ru() {
            format!("{tool}: неизвестный формат, версия {version}")
        } else {
            format!("{tool}: format not known, version {version}")
        };
        findings.push((Health::Degraded, text));
        actions.push(Action::new(
            DAEMON,
            if ru() {
                format!("{tool}: расход его сессий не считается: обновить chappe-host")
            } else {
                format!("{tool}: the usage of its sessions is not counted: update chappe-host")
            },
        ));
    }
    for text in daemon.into_iter().chain(client) {
        findings.push((Health::Degraded, text.clone()));
        actions.push(Action::new(DAEMON, text));
    }
    match (status, f.last_poll) {
        (DaemonStatus::Stale, Some(t)) => {
            findings.push((
                Health::Degraded,
                if ru() {
                    format!("служба не спрашивала работу {}: свободные сессии не будятся", duration(now - t))
                } else {
                    format!(
                        "the host daemon has not asked for work for {}: idle sessions are not woken",
                        duration(now - t)
                    )
                },
            ));
            actions.push(Action::new(
                DAEMON,
                if ru() {
                    format!("служба не спрашивала работу {}: проверить, что chappe-host запущен", duration(now - t))
                } else {
                    format!(
                        "host daemon has not asked for work for {}: check that chappe-host is running",
                        duration(now - t)
                    )
                },
            ));
        }
        (DaemonStatus::Never, _) => {
            findings.push((
                Health::Degraded,
                t(
                    "the host daemon has a token but never asked for work",
                    "у службы есть токен, но она ни разу не спрашивала работу",
                )
                .into(),
            ));
            actions.push(Action::new(DAEMON, t("host daemon has a token but never asked for work: start chappe-host, or remove the host token if this machine has no daemon", "у службы есть токен, но она ни разу не спрашивала работу: запустить chappe-host или удалить токен, если службы на этой машине нет").into()));
        }
        _ => {}
    }
    // A daemon that asks for work but never reported is older than the report (0.8.0); its
    // version is not guessed from anything else.
    if matches!(status, DaemonStatus::Online | DaemonStatus::Stale) && f.report.is_none() {
        findings.push((
            Health::Degraded,
            t(
                "no report: the daemon is older than 0.8.0 — update chappe-host",
                "нет отчёта: служба старше 0.8.0 — обновить chappe-host",
            )
            .into(),
        ));
        actions.push(Action::new(
            DAEMON,
            t(
                "host daemon is older than 0.8.0 and sends no report: update chappe-host",
                "служба старше 0.8.0 и не присылает отчёт: обновить chappe-host",
            )
            .into(),
        ));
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
    // The failed checks a harness took as its own fault; the rest are actions of their own.
    let mut taken: BTreeSet<String> = BTreeSet::new();
    let mut harness_actions: Vec<Action> = Vec::new();
    let harnesses: Vec<HarnessRow> = tools
        .into_iter()
        .map(|t| {
            let (row, acts) = harness(f, t, status, &checks, &mut taken, now);
            harness_actions.extend(acts);
            row
        })
        .collect();
    for c in checks.iter().filter(|c| c.ok == Some(false)) {
        if !taken.contains(&c.name) {
            actions.push(check_action(&c.name, &c.detail));
        }
    }
    actions.extend(harness_actions);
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
        actions,
        daemon: DaemonRow {
            status,
            last_poll: f.last_poll,
            reported_at: f.report.as_ref().map(|(at, _)| *at),
            version: f.report.as_ref().map(|(_, r)| r.version.clone()),
            os: f.report.as_ref().map(|(_, r)| r.os.clone()),
        },
        checks,
        harnesses,
        never_joined: false,
    }
}

#[cfg(test)]
mod tests;
