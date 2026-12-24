//! `chappe review`: findings by fixed rules. A finding names sessions, projects, machines and
//! account labels, never a text. The limits are settings of the policy (`review.*`).

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::prices::Prices;
use super::report::{Data, finding_name, session_of};
use crate::policy::{self, Policy};
use crate::storage::{AskOutcome, FailedWakes, FormatRow, LeaseWait, UsageRow};

const DAY: i64 = 86_400;

/// The sessions of an account's day: by machine and session id, the name and the usage.
type OfDay<'a> = BTreeMap<(&'a str, &'a str), (String, f64)>;
/// The models a kind of work ran on: answers and output price.
type Models<'a> = BTreeMap<&'a str, (i64, f64)>;

#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub data: Data,
    pub prices: Prices,
    pub since: i64,
    pub now: i64,
    pub asks: Vec<AskOutcome>,
    /// Project, reason, how many.
    pub refusals: Vec<(String, String, i64)>,
    pub failed_wakes: Vec<FailedWakes>,
    /// Machine and what is wrong with its daemon.
    pub hosts: Vec<(String, String)>,
    pub formats: Vec<FormatRow>,
    /// Sessions waiting for a resource another holds (`chappe lease`).
    pub waits: Vec<LeaseWait>,
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub cache_factor: i64,
    pub cache_min_calls: i64,
    pub answer_percent: i64,
    pub min_asks: i64,
    pub wake_failures: i64,
    pub day_share_percent: i64,
    pub week_full_percent: i64,
    pub week_half_percent: i64,
    pub week_low_percent: i64,
    pub dear_factor: i64,
    /// Seconds.
    pub wait_after: i64,
}

impl Limits {
    pub fn of(policy: &Policy) -> Limits {
        let get = |name| policy.global(name);
        Limits {
            cache_factor: get(policy::REVIEW_CACHE_FACTOR),
            cache_min_calls: get(policy::REVIEW_CACHE_MIN_CALLS),
            answer_percent: get(policy::REVIEW_ANSWER_PERCENT),
            min_asks: get(policy::REVIEW_MIN_ASKS),
            wake_failures: get(policy::REVIEW_WAKE_FAILURES),
            day_share_percent: get(policy::REVIEW_DAY_SHARE),
            week_full_percent: get(policy::REVIEW_WEEK_FULL),
            week_half_percent: get(policy::REVIEW_WEEK_HALF),
            week_low_percent: get(policy::REVIEW_WEEK_LOW),
            dear_factor: get(policy::REVIEW_DEAR_FACTOR),
            wait_after: get(policy::REVIEW_WAIT_AFTER),
        }
    }
}

impl Default for Limits {
    fn default() -> Limits {
        Limits::of(&Policy::default())
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Finding {
    pub rule: &'static str,
    /// The session, project, machine or account it is about.
    pub subject: String,
    /// The number that was measured.
    pub value: String,
    /// The limit it passed.
    pub limit: String,
    pub advice: &'static str,
}

fn finding(
    rule: &'static str,
    subject: impl Into<String>,
    value: String,
    limit: String,
    advice: &'static str,
) -> Finding {
    Finding {
        rule,
        subject: subject.into(),
        value,
        limit,
        advice,
    }
}

/// `part` of `whole` in percent, rounded down.
fn percent(part: i64, whole: i64) -> i64 {
    part * 100 / whole.max(1)
}

fn long_context(f: &Facts, l: &Limits, out: &mut Vec<Finding>) {
    // By session: its name in a finding, the name it shares with others, cache read, answers.
    let mut sessions: BTreeMap<(&str, &str), (String, String, i64, i64)> = BTreeMap::new();
    for r in f.data.usage.iter().filter(|r| r.at >= f.since) {
        let s = sessions
            .entry((&r.machine, &r.session))
            .or_insert_with(|| (finding_name(r), session_of(r), 0, 0));
        s.2 += r.cache_read;
        s.3 += r.calls;
    }
    let mut per_call: Vec<(i64, &str, &str)> = sessions
        .values()
        .filter(|s| s.3 >= l.cache_min_calls)
        .map(|s| (s.2 / s.3.max(1), s.0.as_str(), s.1.as_str()))
        .collect();
    per_call.sort_unstable();
    if per_call.len() < 3 {
        return;
    }
    let median = per_call[(per_call.len() - 1) / 2].0;
    // Sessions that show under one name are one finding, the largest first.
    let mut found: Vec<(&str, &str, i64, usize)> = Vec::new();
    for (value, name, shared) in per_call.iter().rev() {
        if *value <= median.saturating_mul(l.cache_factor) || median <= 0 {
            continue;
        }
        match found.iter_mut().find(|g| g.0 == *shared) {
            Some(group) => group.3 += 1,
            None => found.push((shared, name, *value, 1)),
        }
    }
    for (shared, name, value, n) in found {
        let (subject, value) = match n {
            1 => (name, format!("{value} cached tokens read per answer")),
            _ => (
                shared,
                format!("up to {value} cached tokens read per answer, {n} sessions"),
            ),
        };
        out.push(finding(
            "long-context",
            subject,
            value,
            format!("{} times the median of {median}", l.cache_factor),
            "its context has grown too long: finish the block and start a new session",
        ));
    }
}

fn asks(f: &Facts, l: &Limits, out: &mut Vec<Finding>) {
    let limit = format!("{} % of at least {} asks", l.answer_percent, l.min_asks);
    for a in f.asks.iter().filter(|a| a.asks >= l.min_asks) {
        let answered = percent(a.answered, a.asks);
        if answered < l.answer_percent {
            out.push(finding(
                "asks-unanswered",
                &a.project,
                format!("{} of {} asks answered ({answered} %)", a.answered, a.asks),
                format!("at least {limit} answered"),
                "see who should answer there; ask a role that has a live session",
            ));
        } else if percent(a.answered - a.late, a.answered) < l.answer_percent {
            out.push(finding(
                "asks-late",
                &a.project,
                format!("{} of {} answers after the deadline", a.late, a.answered),
                format!("at least {} % of the answers in time", l.answer_percent),
                "give longer deadlines or a receiver that can be woken",
            ));
        }
    }
}

fn wakes(f: &Facts, l: &Limits, out: &mut Vec<Finding>) {
    for w in f.failed_wakes.iter().filter(|w| w.n > l.wake_failures) {
        out.push(finding(
            "wakes-failing",
            format!("{}/{}", w.machine, w.tool),
            format!("{} wakes failed for the same reason", w.n),
            format!("at most {}", l.wake_failures),
            "run `chappe doctor` on that machine and see the Hosts page",
        ));
    }
}

fn hosts(f: &Facts, out: &mut Vec<Finding>) {
    for (machine, problem) in &f.hosts {
        out.push(finding(
            "host",
            machine,
            problem.clone(),
            "a host daemon that polls and is current".into(),
            "start or update chappe-host there",
        ));
    }
    for u in &f.formats {
        out.push(finding(
            "format-not-known",
            format!("{}/{}", u.machine, u.tool),
            format!("format not known, version {}", u.version),
            "a log format the daemon reads".into(),
            "its usage is missing from the numbers; update chappe-host",
        ));
    }
}

fn waits(f: &Facts, l: &Limits, out: &mut Vec<Finding>) {
    for w in &f.waits {
        let waited = f.now - w.since;
        if waited > l.wait_after && w.give_up > f.now {
            let subject = match w.scope.as_str() {
                "" => w.resource.clone(),
                scope => format!("{scope} {}", w.resource),
            };
            out.push(finding(
                "resource-wait",
                subject,
                format!("{} has waited {} minutes", w.holder, waited / 60),
                format!("{} minutes", l.wait_after / 60),
                "see `chappe leases`: ask the holder to release it, or hold it shorter",
            ));
        }
    }
}

fn refusals(f: &Facts, out: &mut Vec<Finding>) {
    for (project, reason, n) in &f.refusals {
        if reason != "secret" {
            out.push(finding(
                "refused-by-limit",
                project,
                format!("{n} messages refused: {reason}"),
                "no message refused by a limit".into(),
                "see `chappe policy`: write less, or raise the limit for the project",
            ));
        }
    }
}

/// The last weekly reading of each account that has not reset: (tool, account, percent).
fn this_week(f: &Facts) -> Vec<(String, String, i64)> {
    let mut last: BTreeMap<(&str, &str), (i64, i64, i64)> = BTreeMap::new();
    let readings = f.data.limits.iter();
    for l in readings.filter(|l| l.window == "seven_day" && l.observed_at >= f.since) {
        let e = last.entry((&l.tool, &l.account)).or_default();
        if l.observed_at >= e.0 {
            *e = (l.observed_at, l.used_permille / 10, l.resets_at);
        }
    }
    last.into_iter()
        .filter(|(_, v)| v.2 > f.now)
        .map(|((tool, account), v)| (tool.into(), account.into(), v.1))
        .collect()
}

fn label(f: &Facts, account: &str) -> String {
    f.prices.label(account).unwrap_or(account).to_string()
}

fn accounts(f: &Facts, l: &Limits, out: &mut Vec<Finding>) {
    let now = this_week(f);
    for (tool, account, used) in &now {
        let free = now
            .iter()
            .find(|o| o.0 == *tool && o.1 != *account && o.2 < l.week_half_percent);
        if let Some(free) = free.filter(|_| *used >= l.week_full_percent) {
            out.push(finding(
                "account-full",
                label(f, account),
                format!(
                    "{used} % of the weekly limit, {} at {} %",
                    label(f, &free.1),
                    free.2
                ),
                format!(
                    "{} % while another is under {} %",
                    l.week_full_percent, l.week_half_percent
                ),
                "move work to the other account",
            ));
        }
    }
    // The highest reading of each weekly window that is over.
    let mut weeks: BTreeMap<&str, BTreeMap<i64, i64>> = BTreeMap::new();
    for r in &f.data.limits {
        if r.window == "seven_day" && r.resets_at <= f.now {
            let week = weeks.entry(&r.account).or_default();
            let used = week.entry(r.resets_at / 3600).or_default();
            *used = (*used).max(r.used_permille / 10);
        }
    }
    for (account, weeks) in weeks {
        // The last of the three weeks ended inside the window asked for.
        let recent = weeks
            .keys()
            .next_back()
            .is_some_and(|hour| (hour + 1) * 3600 > f.since);
        let last: Vec<i64> = weeks.values().rev().take(3).copied().collect();
        if recent && last.len() == 3 && last.iter().all(|u| *u < l.week_low_percent) {
            out.push(finding(
                "account-idle",
                label(f, account),
                format!(
                    "{}, {} and {} % of the last three weeks",
                    last[2], last[1], last[0]
                ),
                format!("{} % a week", l.week_low_percent),
                "a smaller plan would do, or give it more work",
            ));
        }
    }
}

fn weighted(f: &Facts, r: &UsageRow) -> f64 {
    f.prices.weights(&r.model, r.at.div_euclid(DAY)).0.of(r)
}

fn takes_the_day(f: &Facts, l: &Limits, out: &mut Vec<Finding>) {
    let mut days: BTreeMap<(&str, i64), OfDay> = BTreeMap::new();
    for r in &f.data.usage {
        if r.at >= f.since && !r.account.is_empty() {
            let day = days.entry((&r.account, r.at.div_euclid(DAY))).or_default();
            let s = day
                .entry((&r.machine, &r.session))
                .or_insert_with(|| (finding_name(r), 0.0));
            s.1 += weighted(f, r);
        }
    }
    let mut named = BTreeSet::new();
    for ((account, _), sessions) in days.iter().rev() {
        let all: f64 = sessions.values().map(|s| s.1).sum();
        for (name, used) in sessions.values() {
            let share = (used * 100.0 / all.max(f64::MIN_POSITIVE)) as i64;
            if sessions.len() > 1 && share > l.day_share_percent && named.insert(name.clone()) {
                out.push(finding(
                    "session-takes-the-day",
                    name,
                    format!("{share} % of a day of account {}", label(f, account)),
                    format!("{} %", l.day_share_percent),
                    "split its work, or move the mechanical part to a cheaper model",
                ));
            }
        }
    }
}

fn dear_model(f: &Facts, l: &Limits, out: &mut Vec<Finding>) {
    // "The same work" is the same subagent type in the same project.
    let mut work: BTreeMap<(&str, &str), Models> = BTreeMap::new();
    for r in &f.data.usage {
        if r.at < f.since || r.subagent.is_empty() {
            continue;
        }
        let Some(price) = f.prices.list(&r.model, r.at.div_euclid(DAY)) else {
            continue;
        };
        let models = work.entry((&r.project, &r.subagent)).or_default();
        let m = models.entry(&r.model).or_insert((0, price.output));
        m.0 += r.calls;
    }
    for ((project, subagent), models) in work {
        let Some((cheap, usual)) = models.iter().max_by_key(|m| m.1.0) else {
            continue;
        };
        for (model, (calls, price)) in &models {
            if *price >= usual.1 * l.dear_factor as f64 && *calls < usual.0 {
                out.push(finding(
                    "dear-model",
                    format!("{project} {subagent}"),
                    format!("{calls} answers of {model}, {} of {cheap}", usual.0),
                    format!("a model {} times as dear as the usual one", l.dear_factor),
                    "give this work to the cheaper model",
                ));
            }
        }
    }
}

pub fn findings(facts: &Facts, limits: &Limits) -> Vec<Finding> {
    let mut out = Vec::new();
    long_context(facts, limits, &mut out);
    asks(facts, limits, &mut out);
    wakes(facts, limits, &mut out);
    hosts(facts, &mut out);
    waits(facts, limits, &mut out);
    refusals(facts, &mut out);
    accounts(facts, limits, &mut out);
    takes_the_day(facts, limits, &mut out);
    dear_model(facts, limits, &mut out);
    out
}
