//! Coordination policy: rate limits, budgets, windows and retention, as configuration.
//!
//! Built-in defaults, then the environment variables of the service, then the file
//! `CHAPPE_POLICY_FILE` (JSON, re-read when it changes), with per-project values under
//! `projects.<name>`. Technical safety limits (body and token size, field sizes of the
//! registry) stay in code.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use serde_json::Value;

use crate::repos::Repositories;

/// How a value is written: a plain count, or seconds (also `"10m"`, `"48h"`, `"14d"`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Count,
    Seconds,
}

/// One setting.
#[derive(Clone, Copy, Debug)]
pub struct Setting {
    /// `section.key`.
    pub name: &'static str,
    pub default: i64,
    pub min: i64,
    pub max: i64,
    pub unit: Unit,
    /// Whether `projects.<name>` may change it.
    pub per_project: bool,
}

const fn count(name: &'static str, default: i64, min: i64, max: i64) -> Setting {
    Setting {
        name,
        default,
        min,
        max,
        unit: Unit::Count,
        per_project: true,
    }
}

const fn global_count(name: &'static str, default: i64, min: i64, max: i64) -> Setting {
    let mut s = count(name, default, min, max);
    s.per_project = false;
    s
}

const fn secs(name: &'static str, default: i64, min: i64, per_project: bool) -> Setting {
    Setting {
        name,
        default,
        min,
        max: 3650 * 86_400,
        unit: Unit::Seconds,
        per_project,
    }
}

pub const MAX_PER_HOUR: &str = "messaging.max_per_hour";
pub const MAX_ASKS_PER_HOUR: &str = "messaging.max_asks_per_hour";
pub const MAX_ANNOUNCE_PER_TOPIC: &str = "messaging.max_announce_per_topic";
pub const MAX_TEXT_CHARS: &str = "messaging.max_text_chars";
pub const DUPLICATE_WINDOW: &str = "messaging.duplicate_window";
pub const INBOX_INTERVAL: &str = "messaging.inbox_interval";
pub const QUEUE_TTL: &str = "messaging.queue_ttl";
pub const WAKES_PER_HOUR: &str = "wakes.per_hour";
pub const TOPICS_PER_DAY: &str = "topics.per_day";
pub const TOPICS_PER_PROJECT: &str = "topics.per_project";
pub const GONE_AFTER: &str = "sessions.gone_after";
pub const PROCESS_GONE_AFTER: &str = "sessions.process_gone_after";
pub const EPHEMERAL_TTL: &str = "sessions.ephemeral_ttl";
pub const DORMANT: &str = "sessions.dormant";
pub const WATCH_STALE_AFTER: &str = "watch.stale_after";
pub const TELL_AGAIN: &str = "collisions.tell_again";
pub const RETENTION: &str = "retention.keep";

pub const LEASE_MAX_FOR: &str = "leases.max_for";
pub const LEASE_MAX_WAIT: &str = "leases.max_wait";
pub const QUIET_MAX_BY: &str = "quiet.max_by";
pub const QUIET_TELL_AFTER: &str = "quiet.tell_after";
pub const WEBHOOK_WINDOW: &str = "webhooks.window";
pub const WEBHOOK_UNUSED_AFTER: &str = "webhooks.unused_after";

/// How far a repository's file may loosen a limit of messages.
pub const REPO_MAX_PER_HOUR: &str = "repositories.max_messages_per_hour";

pub const REVIEW_CACHE_FACTOR: &str = "review.cache_factor";
pub const REVIEW_CACHE_MIN_CALLS: &str = "review.cache_min_calls";
pub const REVIEW_ANSWER_PERCENT: &str = "review.answer_percent";
pub const REVIEW_MIN_ASKS: &str = "review.min_asks";
pub const REVIEW_WAKE_FAILURES: &str = "review.wake_failures";
pub const REVIEW_DAY_SHARE: &str = "review.day_share_percent";
pub const REVIEW_WEEK_FULL: &str = "review.week_full_percent";
pub const REVIEW_WEEK_HALF: &str = "review.week_half_percent";
pub const REVIEW_WEEK_LOW: &str = "review.week_low_percent";
pub const REVIEW_DEAR_FACTOR: &str = "review.dear_factor";
pub const REVIEW_WAIT_AFTER: &str = "review.wait_after";
pub const DASH_LIVE_MESSAGES: &str = "dashboard.live_messages";
pub const DASH_PULSE_HOURS: &str = "dashboard.pulse_hours";
pub const DASH_LINE_CHARS: &str = "dashboard.line_chars";
pub const DASH_REFRESH: &str = "dashboard.refresh";
pub const DASH_QUIET_AFTER: &str = "dashboard.quiet_after";
pub const DASH_STUCK_AFTER: &str = "dashboard.stuck_after";
pub const DASH_HOST_SILENT: &str = "dashboard.host_silent_after";
pub const DASH_LEASE_LONG: &str = "dashboard.lease_long_after";
pub const DASH_LIMIT_STALE: &str = "dashboard.limit_stale_after";
pub const DASH_ATTENTION_WINDOW: &str = "dashboard.attention_window";
pub const DASH_STATS_WINDOW: &str = "dashboard.stats_window";
pub const DASH_DELIVERY_TARGET: &str = "dashboard.delivery_target";
pub const DASH_DELIVERY_GOAL: &str = "dashboard.delivery_goal_percent";
pub const DASH_ANSWER_GOAL: &str = "dashboard.answer_goal_percent";
pub const DASH_WAKE_GOAL: &str = "dashboard.wake_goal_percent";
pub const DASH_FAR_FROM_GOAL: &str = "dashboard.far_from_goal_percent";
pub const DASH_ACTIVE_WITHIN: &str = "dashboard.active_within";
pub const DASH_LIVE_MAX_AGE: &str = "dashboard.live_max_age";
pub const DASH_TABLE_ROWS: &str = "dashboard.table_rows";
pub const DASH_SUBAGENT_LIVE: &str = "dashboard.subagent_live_after";
pub const DASH_PERIOD_SHORT: &str = "dashboard.period_short";
pub const DASH_PERIOD_LONG: &str = "dashboard.period_long";
/// Every setting there is.
pub const SETTINGS: &[Setting] = &[
    count(MAX_PER_HOUR, 60, 1, 10_000),
    count(MAX_ASKS_PER_HOUR, 20, 1, 10_000),
    global_count(REPO_MAX_PER_HOUR, 60, 1, 10_000),
    count(MAX_ANNOUNCE_PER_TOPIC, 2, 1, 10_000),
    count(MAX_TEXT_CHARS, 2000, 200, 8000),
    secs(DUPLICATE_WINDOW, 30 * 60, 0, true),
    secs(INBOX_INTERVAL, 5 * 60, 0, true),
    secs(QUEUE_TTL, 86_400, 60, false),
    count(WAKES_PER_HOUR, 2, 1, 1000),
    count(TOPICS_PER_DAY, 3, 1, 1000),
    count(TOPICS_PER_PROJECT, 50, 1, 10_000),
    secs(GONE_AFTER, 86_400, 3600, false),
    secs(PROCESS_GONE_AFTER, 30, 0, false),
    secs(EPHEMERAL_TTL, 30 * 60, 60, false),
    secs(DORMANT, 86_400, 0, false),
    secs(WATCH_STALE_AFTER, 7 * 86_400, 3600, false),
    secs(TELL_AGAIN, 3600, 60, false),
    secs(RETENTION, 14 * 86_400, 0, false),
    secs(LEASE_MAX_FOR, 86_400, 60, false),
    secs(LEASE_MAX_WAIT, 86_400, 60, false),
    secs(QUIET_MAX_BY, 4 * 3600, 60, false),
    secs(QUIET_TELL_AFTER, 3600, 0, false),
    secs(WEBHOOK_WINDOW, 7 * 86_400, 3600, false),
    Setting {
        per_project: false,
        ..count(WEBHOOK_UNUSED_AFTER, 20, 1, 100_000)
    },
    global_count(REVIEW_CACHE_FACTOR, 3, 1, 1000),
    global_count(REVIEW_CACHE_MIN_CALLS, 20, 1, 100000),
    global_count(REVIEW_ANSWER_PERCENT, 70, 1, 100),
    global_count(REVIEW_MIN_ASKS, 3, 1, 10000),
    global_count(REVIEW_WAKE_FAILURES, 3, 0, 10000),
    global_count(REVIEW_DAY_SHARE, 40, 1, 100),
    global_count(REVIEW_WEEK_FULL, 95, 1, 100),
    global_count(REVIEW_WEEK_HALF, 50, 1, 100),
    global_count(REVIEW_WEEK_LOW, 20, 1, 100),
    global_count(REVIEW_DEAR_FACTOR, 2, 1, 1000),
    secs(REVIEW_WAIT_AFTER, 30 * 60, 60, false),
    global_count(DASH_LIVE_MESSAGES, 5, 1, 50),
    global_count(DASH_PULSE_HOURS, 24, 6, 168),
    global_count(DASH_LINE_CHARS, 120, 20, 500),
    secs(DASH_REFRESH, 5, 1, false),
    secs(DASH_QUIET_AFTER, 21600, 60, false),
    secs(DASH_STUCK_AFTER, 600, 0, false),
    secs(DASH_HOST_SILENT, 600, 60, false),
    secs(DASH_LEASE_LONG, 14400, 60, false),
    secs(DASH_LIMIT_STALE, 3600, 60, false),
    secs(DASH_ATTENTION_WINDOW, 86400, 3600, false),
    secs(DASH_STATS_WINDOW, 604800, 86400, false),
    secs(DASH_DELIVERY_TARGET, 60, 1, false),
    global_count(DASH_DELIVERY_GOAL, 90, 1, 100),
    global_count(DASH_ANSWER_GOAL, 85, 1, 100),
    global_count(DASH_WAKE_GOAL, 90, 1, 100),
    global_count(DASH_FAR_FROM_GOAL, 20, 0, 100),
    secs(DASH_ACTIVE_WITHIN, 86400, 3600, false),
    secs(DASH_LIVE_MAX_AGE, 600, 60, false),
    global_count(DASH_TABLE_ROWS, 10, 1, 1000),
    secs(DASH_SUBAGENT_LIVE, 600, 60, false),
    secs(DASH_PERIOD_SHORT, 86400, 3600, false),
    secs(DASH_PERIOD_LONG, 2592000, 86400, false),
];

fn setting(name: &str) -> Option<&'static Setting> {
    SETTINGS.iter().find(|s| s.name == name)
}

/// Where a value came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Default,
    Env(&'static str),
    File,
    Project(String),
    /// The `.chappe.yaml` of the repository.
    Repo(String),
}

impl Source {
    pub fn label(&self) -> String {
        match self {
            Source::Default => "default".into(),
            Source::Env(name) => format!("env {name}"),
            Source::File => "policy file".into(),
            Source::Project(p) => format!("policy file, projects.{p}"),
            Source::Repo(r) => format!(".chappe.yaml of {r}"),
        }
    }
}

/// The policy in force.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Policy {
    env: BTreeMap<&'static str, (i64, &'static str)>,
    file: BTreeMap<&'static str, i64>,
    projects: BTreeMap<String, BTreeMap<&'static str, i64>>,
    /// Per project, the names of its shared resources (`resources` in the file).
    resources: BTreeMap<String, Vec<String>>,
    /// The files of the repositories ([`Policy::with_repositories`]).
    repositories: Arc<Repositories>,
}

impl Policy {
    /// A policy with values the environment set (`(setting, value, variable)`).
    pub fn with_env(values: &[(&'static str, i64, &'static str)]) -> Policy {
        Policy {
            env: values.iter().map(|(n, v, e)| (*n, (*v, *e))).collect(),
            ..Policy::default()
        }
    }

    /// The value of `name` for `project`, and where it came from. A repository's file makes
    /// a limit tighter freely, and looser only up to the maximum of the service.
    pub fn lookup(&self, project: Option<&str>, name: &str) -> (i64, Source) {
        let service = self.service_lookup(project, name);
        if name == MAX_PER_HOUR
            && let Some(p) = project
            && let Some((wanted, repo)) = self.repositories.per_hour(p)
        {
            let ceiling = self.service_lookup(None, REPO_MAX_PER_HOUR).0;
            return (wanted.min(ceiling.max(service.0)), Source::Repo(repo));
        }
        service
    }

    fn service_lookup(&self, project: Option<&str>, name: &str) -> (i64, Source) {
        if let Some(p) = project
            && let Some(v) = self.projects.get(p).and_then(|m| m.get(name))
        {
            return (*v, Source::Project(p.to_string()));
        }
        if let Some(v) = self.file.get(name) {
            return (*v, Source::File);
        }
        if let Some((v, e)) = self.env.get(name) {
            return (*v, Source::Env(e));
        }
        (setting(name).map_or(0, |s| s.default), Source::Default)
    }

    /// The value of `name` for `project`.
    pub fn get(&self, project: &str, name: &str) -> i64 {
        self.lookup(Some(project), name).0
    }

    /// The value of a setting that has no per-project values.
    pub fn global(&self, name: &str) -> i64 {
        self.lookup(None, name).0
    }

    /// This policy's environment values with `text` as the file. An unknown key or a value
    /// out of range rejects the whole file.
    pub fn with_file(&self, text: &str) -> Result<Policy, String> {
        let root: Value = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
        let Value::Object(mut root) = root else {
            return Err("expected a JSON object".into());
        };
        let mut next = Policy {
            env: self.env.clone(),
            ..Policy::default()
        };
        if let Some(projects) = root.remove("projects") {
            let Value::Object(projects) = projects else {
                return Err("projects: expected an object".into());
            };
            for (project, sections) in projects {
                let values = read(&format!("projects.{project}"), sections)?;
                if let Some((name, _)) = values
                    .iter()
                    .find(|(n, _)| setting(n).is_some_and(|s| !s.per_project))
                {
                    return Err(format!(
                        "projects.{project}.{name}: not a per-project setting"
                    ));
                }
                next.projects.insert(project, values);
            }
        }
        if let Some(resources) = root.remove("resources") {
            next.resources = serde_json::from_value(resources)
                .map_err(|_| "resources: expected {\"project\": [\"name\"]}".to_string())?;
            if let Some(name) = next
                .resources
                .values()
                .flatten()
                .find(|n| !resource_name(n))
            {
                return Err(format!(
                    "resources: {name:?}: letters, digits, '.', '_' and '-', up to 40 characters"
                ));
            }
        }
        next.file = read("", Value::Object(root))?;
        Ok(next)
    }

    /// The shared resources of `project`: those of the service, and those its repositories'
    /// files add.
    pub fn resources(&self, project: &str) -> Vec<String> {
        let mut out = self.resources.get(project).cloned().unwrap_or_default();
        for name in self.repositories.resources(project) {
            if !out.contains(&name) {
                out.push(name);
            }
        }
        out
    }

    pub fn repositories(&self) -> &Arc<Repositories> {
        &self.repositories
    }

    /// The project of a repository (`owner/name`).
    pub fn project_of(&self, repo: &str) -> Option<String> {
        self.repositories.project_of(repo)
    }

    /// Whether this kind of event of the repository is taken.
    pub fn accepts(&self, repo: &str, event: chappe_repo::Event) -> bool {
        self.repositories.accepts(repo, event)
    }

    /// Who is told of the repository's pull requests.
    pub fn notify(&self, repo: &str) -> chappe_repo::Notify {
        self.repositories.notify(repo)
    }

    /// This policy with these files of repositories.
    pub fn with_repositories(mut self, repositories: Arc<Repositories>) -> Policy {
        self.repositories = repositories;
        self
    }

    /// Puts the settings without a project into the places that read them without a store.
    pub fn apply_globals(&self) {
        for (name, cell) in [
            (QUEUE_TTL, &globals::QUEUE_TTL),
            (GONE_AFTER, &globals::GONE_AFTER),
            (PROCESS_GONE_AFTER, &globals::PROCESS_GONE_AFTER),
            (EPHEMERAL_TTL, &globals::EPHEMERAL_TTL),
            (DORMANT, &globals::DORMANT),
            (WATCH_STALE_AFTER, &globals::WATCH_STALE_AFTER),
            (TELL_AGAIN, &globals::TELL_AGAIN),
        ] {
            cell.store(self.global(name), Ordering::Relaxed);
        }
    }
}

/// A name an agent types; `host:` is for machines and needs no declaring.
fn resource_name(name: &str) -> bool {
    (1..=40).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// `{"section": {"key": value}}` as settings.
fn read(at: &str, sections: Value) -> Result<BTreeMap<&'static str, i64>, String> {
    let dot = |a: &str, b: &str| match a {
        "" => b.to_string(),
        a => format!("{a}.{b}"),
    };
    let Value::Object(sections) = sections else {
        return Err(format!("{at}: expected an object"));
    };
    let mut out = BTreeMap::new();
    for (section, keys) in sections {
        let Value::Object(keys) = keys else {
            return Err(format!("{}: expected an object", dot(at, &section)));
        };
        for (key, value) in keys {
            let name = format!("{section}.{key}");
            let Some(s) = setting(&name) else {
                return Err(format!("{}: no such setting", dot(at, &name)));
            };
            let number = match (&value, s.unit) {
                (Value::Number(n), _) => n.as_i64(),
                (Value::String(text), Unit::Seconds) => duration(text),
                _ => None,
            };
            let Some(number) = number.filter(|n| (s.min..=s.max).contains(n)) else {
                return Err(format!(
                    "{}: {value} is not a value from {} to {}",
                    dot(at, &name),
                    s.min,
                    s.max
                ));
            };
            out.insert(s.name, number);
        }
    }
    Ok(out)
}

/// `30m`, `48h`, `14d` in seconds.
pub(crate) fn duration(text: &str) -> Option<i64> {
    let (number, unit) = text.split_at_checked(text.len().checked_sub(1)?)?;
    let unit = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86_400,
        _ => return None,
    };
    number.parse::<i64>().ok()?.checked_mul(unit)
}

/// The settings without a project, for code that has no store at hand. Defaults until
/// [`Policy::apply_globals`].
pub mod globals {
    use super::{AtomicI64, Ordering};

    pub(super) static QUEUE_TTL: AtomicI64 = AtomicI64::new(86_400);
    pub(super) static GONE_AFTER: AtomicI64 = AtomicI64::new(86_400);
    pub(super) static PROCESS_GONE_AFTER: AtomicI64 = AtomicI64::new(30);
    pub(super) static EPHEMERAL_TTL: AtomicI64 = AtomicI64::new(30 * 60);
    pub(super) static DORMANT: AtomicI64 = AtomicI64::new(86_400);
    pub(super) static WATCH_STALE_AFTER: AtomicI64 = AtomicI64::new(7 * 86_400);
    pub(super) static TELL_AGAIN: AtomicI64 = AtomicI64::new(3600);

    pub fn queue_ttl() -> i64 {
        QUEUE_TTL.load(Ordering::Relaxed)
    }
    pub fn gone_after() -> i64 {
        GONE_AFTER.load(Ordering::Relaxed)
    }
    pub fn process_gone_after() -> i64 {
        PROCESS_GONE_AFTER.load(Ordering::Relaxed)
    }
    pub fn ephemeral_ttl() -> i64 {
        EPHEMERAL_TTL.load(Ordering::Relaxed)
    }
    pub fn dormant() -> i64 {
        DORMANT.load(Ordering::Relaxed)
    }
    pub fn watch_stale_after() -> i64 {
        WATCH_STALE_AFTER.load(Ordering::Relaxed)
    }
    pub fn tell_again() -> i64 {
        TELL_AGAIN.load(Ordering::Relaxed)
    }
}

mod file;
pub use file::PolicyFile;

#[cfg(test)]
mod tests;
