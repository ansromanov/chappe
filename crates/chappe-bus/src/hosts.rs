//! The Hosts view (ADR 0005): one row per machine known from the tokens (and per expected
//! machine that never joined), with its host
//! daemon, the health of each harness and the connected sessions. Read the facts, decide
//! with the pure [`health::host_health`] and [`actions::summary`], show: the page in
//! `html/hosts.rs`, the JSON at `GET /hosts.json`.

pub mod actions;
pub mod expected;
pub mod health;
pub mod report;
pub mod version;

use std::collections::BTreeMap;

use serde::Serialize;

use crate::registry::Filter;
use crate::store::{Result, Store};
use actions::{Summary, summary};
use expected::with_expected;
use health::{HostRow, MachineFacts, host_health};
use report::HostReport;

/// The JSON of `GET /hosts.json`: its shape is stable (a golden test holds it).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HostsView {
    /// When the view was made; every time in it is a Unix time in seconds.
    pub now: i64,
    /// How many machines need action, and what.
    pub summary: Summary,
    pub hosts: Vec<HostRow>,
    /// Webhooks that deliver only events the service does not use.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub webhooks: Vec<UnusedHook>,
    /// Files of repositories the service refuses; the last good version stays in force.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub repositories: Vec<crate::repos::RepoError>,
}

/// A webhook of which nothing was used in the window (`webhooks.window`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct UnusedHook {
    pub forge: String,
    pub repo: String,
    pub ignored: i64,
}

impl Store {
    /// Keeps the setup report of `machine`'s daemon, bounded and scrubbed.
    pub fn put_host_report(&self, machine: &str, report: HostReport, now: i64) -> Result<()> {
        // Plain strings, booleans and maps with string keys: serialising cannot fail.
        let body = serde_json::to_string(&report.bounded()).unwrap_or_default();
        self.host_area().put_host_report(machine, &body, now)
    }

    /// The version the daemon of `machine` reported, if it sent a report.
    pub fn daemon_version(&self, machine: &str) -> Result<Option<String>> {
        Ok(self
            .host_area()
            .host_reports()?
            .into_iter()
            .find(|r| r.machine == machine)
            .and_then(|r| serde_json::from_str::<HostReport>(&r.body).ok())
            .map(|r| r.version))
    }

    /// The facts of every machine known from the tokens, by machine.
    fn machine_facts(&self, now: i64) -> Result<Vec<MachineFacts>> {
        let mut machines: BTreeMap<String, MachineFacts> = BTreeMap::new();
        for t in self.registry().stored_tokens()? {
            let f = machines.entry(t.machine.clone()).or_default();
            f.machine = t.machine;
            f.tokens.insert(t.tool);
        }
        let area = self.host_area();
        for p in area.host_polls()? {
            if let Some(f) = machines.get_mut(&p.machine) {
                f.last_poll = Some(p.last_poll);
            }
        }
        for r in area.host_reports()? {
            // A body the service cannot read any more is no report.
            let parsed = serde_json::from_str::<HostReport>(&r.body).ok();
            if let (Some(f), Some(report)) = (machines.get_mut(&r.machine), parsed) {
                f.report = Some((r.reported_at, report));
            }
        }
        let since = now - crate::usage::facade::FORMAT_SECS;
        for u in self.atomic(|tx| tx.formats_since(since))? {
            if let Some(f) = machines.get_mut(&u.machine) {
                f.formats.push((u.tool, u.version));
            }
        }
        for (machine, version) in self.client_versions() {
            if let Some(f) = machines.get_mut(&machine) {
                f.client_version = Some(version);
            }
        }
        for s in area.tool_signals()? {
            if let Some(f) = machines.get_mut(&s.machine) {
                f.signals.insert(s.tool, s.last_seen);
            }
        }
        for w in area.last_wakes()? {
            if let Some(f) = machines.get_mut(&w.machine) {
                f.wakes.insert(w.tool.clone(), w);
            }
        }
        let all = Filter {
            include_stewards: true,
            ..Filter::default()
        };
        for s in self.registry().live_sessions(all, now)? {
            if let Some(f) = machines.get_mut(&s.machine) {
                f.sessions.push(s);
            }
        }
        Ok(machines.into_values().collect())
    }

    /// The Hosts view at `now`.
    pub fn hosts(&self, now: i64) -> Result<HostsView> {
        let known = self
            .machine_facts(now)?
            .iter()
            .map(|f| host_health(f, now))
            .collect();
        let hosts = with_expected(known, self.expected_machines());
        Ok(HostsView {
            now,
            summary: summary(&hosts),
            hosts,
            webhooks: self.unused_hooks(now)?,
            repositories: self.repository_errors()?,
        })
    }

    /// The webhooks that sent `webhooks.unused_after` deliveries or more and none that was
    /// used. A hook that also sends extra events is not one: something of it is used.
    fn unused_hooks(&self, now: i64) -> Result<Vec<UnusedHook>> {
        let policy = self.policy();
        let since = now - policy.global(crate::policy::WEBHOOK_WINDOW);
        let after = policy.global(crate::policy::WEBHOOK_UNUSED_AFTER);
        Ok(self
            .atomic(|tx| tx.webhook_uses(since))?
            .into_iter()
            // A repository that did not join ignores everything on purpose.
            // A delivery refused before its body was read names no repository.
            .filter(|u| u.repo != "?" && policy.repositories().joined(&u.repo))
            .filter(|u| u.used == 0 && u.ignored >= after)
            .map(|u| UnusedHook {
                forge: u.forge,
                repo: u.repo,
                ignored: u.ignored,
            })
            .collect())
    }
}

#[cfg(test)]
mod golden_tests;
