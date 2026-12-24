//! What the pages show, decided by fixed rules from known facts. Pure: the facts come in, the
//! views go out. Nothing here is written by a model, and the pages show no message text but the
//! first line of the live view and of a question to the owner.

use std::collections::{BTreeMap, BTreeSet};

use super::settings::TestProjects;
use crate::hosts::health::{DaemonStatus, HostRow};
use crate::messaging::{Approval, percentile};
use crate::policy::{self, Policy};
use crate::registry::Session;
use crate::stats::WakeCount;
use crate::storage::{
    BusLease, DashMessage, DashPull, LeaseWait, OwnerQuestion, Quiet, QuietMember,
};

const HOUR: i64 = 3600;
const DAY: i64 = 86_400;
const OWNER: &str = crate::message::OWNER;

/// The `dashboard.*` settings in force.
#[derive(Clone, Debug)]
pub struct Thresholds {
    pub live_messages: usize,
    pub pulse_hours: i64,
    pub line_chars: usize,
    pub refresh: i64,
    pub quiet_after: i64,
    pub stuck_after: i64,
    pub host_silent: i64,
    pub lease_long: i64,
    pub limit_stale: i64,
    pub attention_window: i64,
    pub stats_window: i64,
    pub delivery_target: i64,
    pub delivery_goal: i64,
    pub answer_goal: i64,
    pub wake_goal: i64,
}

impl Thresholds {
    pub fn of(p: &Policy) -> Thresholds {
        let get = |name| p.global(name);
        Thresholds {
            live_messages: get(policy::DASH_LIVE_MESSAGES) as usize,
            pulse_hours: get(policy::DASH_PULSE_HOURS),
            line_chars: get(policy::DASH_LINE_CHARS) as usize,
            refresh: get(policy::DASH_REFRESH),
            quiet_after: get(policy::DASH_QUIET_AFTER),
            stuck_after: get(policy::DASH_STUCK_AFTER),
            host_silent: get(policy::DASH_HOST_SILENT),
            lease_long: get(policy::DASH_LEASE_LONG),
            limit_stale: get(policy::DASH_LIMIT_STALE),
            attention_window: get(policy::DASH_ATTENTION_WINDOW),
            stats_window: get(policy::DASH_STATS_WINDOW),
            delivery_target: get(policy::DASH_DELIVERY_TARGET),
            delivery_goal: get(policy::DASH_DELIVERY_GOAL),
            answer_goal: get(policy::DASH_ANSWER_GOAL),
            wake_goal: get(policy::DASH_WAKE_GOAL),
        }
    }
}

/// A quiet request in progress with its members.
#[derive(Clone, Debug)]
pub struct QuietFacts {
    pub quiet: Quiet,
    pub members: Vec<QuietMember>,
}

/// Everything the views are made of.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub now: i64,
    pub projects: Vec<String>,
    pub sessions: Vec<Session>,
    pub messages: Vec<DashMessage>,
    pub questions: Vec<OwnerQuestion>,
    pub approvals: Vec<Approval>,
    pub hosts: Vec<HostRow>,
    pub leases: Vec<BusLease>,
    pub waits: Vec<LeaseWait>,
    pub quiets: Vec<QuietFacts>,
    pub pulls: Vec<DashPull>,
    pub queued: Vec<(String, i64)>,
    pub wakes: Vec<WakeCount>,
}

impl Facts {
    /// Without what belongs to test projects.
    pub fn without_tests(mut self, tests: &TestProjects) -> Facts {
        let real = |p: &str| !tests.is_test(p);
        self.projects.retain(|p| real(p));
        self.sessions.retain(|s| real(&s.project));
        self.messages.retain(|m| real(&m.project));
        self.questions.retain(|q| real(&q.project));
        self.approvals.retain(|a| real(&a.project));
        self.leases.retain(|l| l.scope.is_empty() || real(&l.scope));
        self.waits.retain(|w| w.scope.is_empty() || real(&w.scope));
        self.pulls.retain(|p| real(repo_name(&p.repo)));
        self
    }

    /// The name of a session: what it calls itself, else its handle.
    pub fn name_of(&self, handle: &str) -> String {
        self.sessions
            .iter()
            .find(|s| s.handle == handle)
            .and_then(|s| s.name.clone())
            .unwrap_or_else(|| handle.to_string())
    }

    fn sender_of(&self, m: &DashMessage) -> String {
        m.sender_name
            .clone()
            .unwrap_or_else(|| self.name_of(&m.sender))
    }

    /// Whom a message is for: the session, else the address, else its project.
    pub fn receiver_of(&self, m: &DashMessage) -> String {
        match (&m.to_handle, &m.target) {
            (Some(h), _) if h != OWNER => self.name_of(h),
            (_, Some(t)) => t.clone(),
            (Some(h), _) => h.clone(),
            (None, None) if m.kind == "owner" => OWNER.to_string(),
            (None, None) => m.project.clone(),
        }
    }

    /// The host of `machine` when its daemon stopped asking for work and has sessions.
    fn silent(&self, machine: &str, th: &Thresholds) -> Option<i64> {
        let host = self.hosts.iter().find(|h| h.machine == machine)?;
        let last = host.daemon.last_poll?;
        let stale = host.daemon.status != DaemonStatus::None && self.now - last >= th.host_silent;
        stale.then_some(last)
    }
}

/// The last part of `owner/name`: the project a repository is of.
pub fn repo_name(repo: &str) -> &str {
    repo.rsplit('/').next().unwrap_or(repo)
}

/// The first line of a text, cut short.
pub fn first_line(text: &str, max: usize) -> String {
    let line = text.lines().next().unwrap_or_default().trim();
    let mut out: String = line.chars().take(max).collect();
    if line.chars().count() > max {
        out.push('…');
    }
    out
}

/// A session was asked and nobody read it: it expired, or it waits longer than `after`.
fn undelivered(m: &DashMessage, now: i64, after: i64) -> bool {
    m.deliveries > 0 && m.delivered == 0 && (m.expired > 0 || now - m.created_at >= after.max(60))
}

/// An ask whose time passed with no answer.
fn overdue(m: &DashMessage, now: i64) -> bool {
    m.kind == "ask" && m.answered_at.is_none() && m.reply_by.is_some_and(|by| by < now)
}

/// One thing that needs the owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Need {
    Question {
        id: i64,
        who: String,
        project: String,
        text: String,
        at: i64,
    },
    Approval {
        id: i64,
        who: String,
        project: String,
        what: String,
        at: i64,
    },
    Overdue {
        id: i64,
        from: String,
        to: String,
        project: String,
        by: i64,
    },
    Undelivered {
        id: i64,
        from: String,
        to: String,
        project: String,
        at: i64,
    },
    SilentHost {
        machine: String,
        since: i64,
        version: Option<String>,
        action: Option<String>,
    },
    LongLease {
        scope: String,
        resource: String,
        holder: String,
        handle: String,
        since: i64,
    },
    Quiet {
        host: String,
        ready: usize,
        total: usize,
        by_at: i64,
    },
}

impl Need {
    /// When it started; the oldest one is named in the heading.
    pub fn since(&self) -> i64 {
        match self {
            Need::Question { at, .. }
            | Need::Approval { at, .. }
            | Need::Undelivered { at, .. } => *at,
            Need::Overdue { by, .. } => *by,
            Need::SilentHost { since, .. } | Need::LongLease { since, .. } => *since,
            Need::Quiet { by_at, .. } => *by_at,
        }
    }
}

/// What needs attention: questions, approvals, asks past their deadline, messages nobody got,
/// silent hosts, leases held long, quiet requests.
pub fn needs(f: &Facts, th: &Thresholds) -> Vec<Need> {
    let mut out = Vec::new();
    for q in &f.questions {
        out.push(Need::Question {
            id: q.id,
            who: q.who.clone(),
            project: q.project.clone(),
            text: first_line(&q.text, th.line_chars),
            at: q.at,
        });
    }
    for a in f.approvals.iter().filter(|a| a.expires_at > f.now) {
        out.push(Need::Approval {
            id: a.id,
            who: f.name_of(&a.handle),
            project: a.project.clone(),
            what: format!("{} {}", a.action, a.target),
            at: a.created_at,
        });
    }
    let recent = f.now - th.attention_window;
    for m in f
        .messages
        .iter()
        .filter(|m| m.created_at > recent && m.sender != OWNER)
    {
        let (from, to, project) = (f.sender_of(m), f.receiver_of(m), m.project.clone());
        if undelivered(m, f.now, th.stuck_after) {
            out.push(Need::Undelivered {
                id: m.id,
                from,
                to,
                project,
                at: m.created_at,
            });
        } else if overdue(m, f.now) {
            let by = m.reply_by.unwrap_or(m.created_at);
            out.push(Need::Overdue {
                id: m.id,
                from,
                to,
                project,
                by,
            });
        }
    }
    let machines: BTreeSet<&str> = f.sessions.iter().map(|s| s.machine.as_str()).collect();
    for h in &f.hosts {
        if let Some(since) = f
            .silent(&h.machine, th)
            .filter(|_| machines.contains(h.machine.as_str()))
        {
            out.push(Need::SilentHost {
                machine: h.machine.clone(),
                since,
                version: h.daemon.version.clone(),
                action: h.actions.first().map(|a| a.text.clone()),
            });
        }
    }
    for l in f
        .leases
        .iter()
        .filter(|l| l.until > f.now && f.now - l.since >= th.lease_long)
    {
        out.push(Need::LongLease {
            scope: l.scope.clone(),
            resource: l.resource.clone(),
            holder: f.name_of(&l.holder),
            handle: l.holder.clone(),
            since: l.since,
        });
    }
    for q in f
        .quiets
        .iter()
        .filter(|q| q.quiet.by_at > f.now && q.quiet.reported_at.is_none())
    {
        out.push(Need::Quiet {
            host: q.quiet.host.clone(),
            ready: q.members.iter().filter(|m| m.ready).count(),
            total: q.members.len(),
            by_at: q.quiet.by_at,
        });
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PulseState {
    Stuck,
    Failing,
    Working,
    Quiet,
}

/// The one line of a project: the most pressing known fact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Headline {
    Waiting {
        who: String,
        since: i64,
    },
    HostSilent {
        machine: String,
        since: i64,
    },
    Undelivered(usize),
    Overdue(usize),
    RedPull(i64),
    OpenPull(i64),
    Message {
        from: String,
        to: String,
        kind: String,
        at: i64,
    },
    Signal(i64),
    Nothing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pulse {
    pub project: String,
    pub state: PulseState,
    pub headline: Headline,
    /// Messages in each hour, oldest first, and whether one went unanswered or undelivered.
    pub hours: Vec<(usize, bool)>,
    pub messages: usize,
    pub asks: usize,
    pub answered: usize,
    pub last: Option<i64>,
    pub open_pulls: usize,
    pub red_pulls: usize,
    pub merged_pulls: usize,
    /// Who talks most with whom, and how often.
    pub pair: Option<(String, String, usize)>,
    pub questions: usize,
    pub undelivered: usize,
}

/// The pair that talked most: names in order, so both directions count together.
fn top_pair(f: &Facts, messages: &[&DashMessage]) -> Option<(String, String, usize)> {
    pairs(f, messages)
        .into_iter()
        .next()
        .map(|p| (p.a, p.b, p.messages))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairCount {
    pub a: String,
    pub b: String,
    pub messages: usize,
    pub asks: usize,
    pub answered: usize,
}

/// Who talks with whom, the busiest first: messages from a session to a session.
fn pairs(f: &Facts, messages: &[&DashMessage]) -> Vec<PairCount> {
    let mut map: BTreeMap<(String, String), PairCount> = BTreeMap::new();
    for m in messages {
        let Some(to) = m.to_handle.as_deref().filter(|h| *h != OWNER) else {
            continue;
        };
        if m.sender == OWNER || m.sender == to {
            continue;
        }
        let mut ends = [f.sender_of(m), f.name_of(to)];
        ends.sort();
        let [a, b] = ends;
        let p = map.entry((a.clone(), b.clone())).or_insert(PairCount {
            a,
            b,
            messages: 0,
            asks: 0,
            answered: 0,
        });
        p.messages += 1;
        if m.kind == "ask" {
            p.asks += 1;
            p.answered += usize::from(m.answered_at.is_some());
        }
    }
    let mut out: Vec<PairCount> = map.into_values().collect();
    out.sort_by(|x, y| (y.messages, &x.a, &x.b).cmp(&(x.messages, &y.a, &y.b)));
    out
}

fn project_pulse(f: &Facts, th: &Thresholds, project: &str) -> Pulse {
    let start = f.now - th.pulse_hours * HOUR;
    let messages: Vec<&DashMessage> = f
        .messages
        .iter()
        .filter(|m| m.project == project && m.created_at > start && m.created_at <= f.now)
        // The notes of the service and of the forge are not the project talking.
        .filter(|m| !crate::message::is_service(&m.sender))
        .collect();
    let mut hours = vec![(0, false); th.pulse_hours as usize];
    for m in &messages {
        let slot = ((m.created_at - start - 1) / HOUR).clamp(0, th.pulse_hours - 1) as usize;
        hours[slot].0 += 1;
        hours[slot].1 |= undelivered(m, f.now, th.stuck_after) || overdue(m, f.now);
    }
    let sessions: Vec<&Session> = f.sessions.iter().filter(|s| s.project == project).collect();
    let pulls: Vec<&DashPull> = f
        .pulls
        .iter()
        .filter(|p| repo_name(&p.repo) == project)
        .collect();
    let count = |state: &str| pulls.iter().filter(|p| p.state == state).count();
    let question = f
        .questions
        .iter()
        .filter(|q| q.project == project)
        .map(|q| (q.at, q.who.clone()))
        .chain(
            f.approvals
                .iter()
                .filter(|a| a.project == project && a.expires_at > f.now)
                .map(|a| (a.created_at, f.name_of(&a.handle))),
        )
        .min();
    let silent = sessions
        .iter()
        .filter_map(|s| Some((f.silent(&s.machine, th)?, s.machine.clone())))
        .min();
    let lost = messages
        .iter()
        .filter(|m| m.sender != OWNER && undelivered(m, f.now, th.stuck_after))
        .count();
    let late = messages.iter().filter(|m| overdue(m, f.now)).count();
    let red = pulls.iter().find(|p| p.state == "red").map(|p| p.number);
    let last_message = messages.iter().max_by_key(|m| (m.created_at, m.id));
    let signal = sessions.iter().map(|s| s.last_seen).max();
    let last = last_message.map(|m| m.created_at).max(signal);
    let recent = last.is_some_and(|at| f.now - at < th.quiet_after);
    let stuck = question
        .as_ref()
        .is_some_and(|(at, _)| f.now - at >= th.stuck_after);
    let failing = silent.is_some() || lost > 0 || late > 0 || red.is_some();
    let state = match (stuck, failing, recent) {
        (true, ..) => PulseState::Stuck,
        (_, true, _) => PulseState::Failing,
        (_, _, true) => PulseState::Working,
        _ => PulseState::Quiet,
    };
    let headline = if let Some((since, who)) = question {
        Headline::Waiting { who, since }
    } else if let Some((since, machine)) = silent {
        Headline::HostSilent { machine, since }
    } else if lost > 0 {
        Headline::Undelivered(lost)
    } else if late > 0 {
        Headline::Overdue(late)
    } else if let Some(n) = red {
        Headline::RedPull(n)
    } else if let Some(p) = pulls.iter().find(|p| p.state == "open") {
        Headline::OpenPull(p.number)
    } else if let Some(m) = last_message {
        Headline::Message {
            from: f.sender_of(m),
            to: f.receiver_of(m),
            kind: m.kind.clone(),
            at: m.created_at,
        }
    } else {
        signal.map_or(Headline::Nothing, Headline::Signal)
    };
    let asks = messages.iter().filter(|m| m.kind == "ask").count();
    let answered = messages
        .iter()
        .filter(|m| m.kind == "ask" && m.answered_at.is_some())
        .count();
    Pulse {
        project: project.to_string(),
        state,
        headline,
        hours,
        messages: messages.len(),
        asks,
        answered,
        last,
        open_pulls: count("open") + count("red"),
        red_pulls: count("red"),
        merged_pulls: count("merged"),
        pair: top_pair(f, &messages),
        questions: f.questions.iter().filter(|q| q.project == project).count(),
        undelivered: lost,
    }
}

/// The pulse of every project that has anything, the latest active first.
pub fn pulse(f: &Facts, th: &Thresholds) -> Vec<Pulse> {
    let mut names: BTreeSet<&str> = f.projects.iter().map(String::as_str).collect();
    names.extend(f.sessions.iter().map(|s| s.project.as_str()));
    names.extend(f.messages.iter().map(|m| m.project.as_str()));
    let mut out: Vec<Pulse> = names
        .into_iter()
        .map(|p| project_pulse(f, th, p))
        // `all` is the channel to everyone, not a project: it shows only when used.
        .filter(|p| p.project != "all" || p.messages > 0)
        .collect();
    out.sort_by(|a, b| b.last.cmp(&a.last).then_with(|| a.project.cmp(&b.project)));
    out
}

/// A station on the way of a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Queued,
    /// Seconds from the message to it.
    Delivered(i64),
    Read,
    Answered(i64),
    NotDelivered,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Live {
    pub id: i64,
    pub from: String,
    pub to: String,
    pub kind: String,
    pub project: String,
    pub line: String,
    pub at: i64,
    pub steps: Vec<Step>,
}

fn steps(m: &DashMessage, now: i64, th: &Thresholds) -> Vec<Step> {
    let mut out = vec![Step::Queued];
    let after = |at: i64| (at - m.created_at).max(0);
    match (m.handed_at.or(m.delivered_at), m.delivered_at) {
        (Some(handed), read) => {
            out.push(Step::Delivered(after(handed)));
            if read.is_some() {
                out.push(Step::Read);
            }
        }
        _ if undelivered(m, now, th.stuck_after) => out.push(Step::NotDelivered),
        _ => {}
    }
    if let Some(at) = m.answered_at {
        out.push(Step::Answered(after(at)));
    }
    out
}

/// The last messages, newest first.
pub fn live(f: &Facts, th: &Thresholds) -> Vec<Live> {
    f.messages
        .iter()
        .rev()
        .take(th.live_messages)
        .map(|m| Live {
            id: m.id,
            from: if m.sender == OWNER {
                OWNER.to_string()
            } else {
                f.sender_of(m)
            },
            to: f.receiver_of(m),
            kind: m.kind.clone(),
            project: m.project.clone(),
            line: first_line(&m.text, th.line_chars),
            at: m.created_at,
            steps: steps(m, f.now, th),
        })
        .collect()
}

/// Why messages did not arrive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reason {
    HostSilent,
    SessionEnded,
    Waiting,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Delivery {
    /// Of the messages queued for a session, the percentage read within the target.
    pub in_time: Option<i64>,
    pub asks: usize,
    pub answered: usize,
    pub median: Option<i64>,
    pub p90: Option<i64>,
    pub woken: i64,
    pub wake_tries: i64,
    /// UTC day number, percentage in time, messages through chappe.
    pub days: Vec<(i64, Option<i64>, usize)>,
    pub why: Vec<(Reason, usize)>,
    pub pairs: Vec<PairCount>,
}

/// The percentage, rounded to the nearest whole; `None` of nothing.
pub fn percent(part: i64, whole: i64) -> Option<i64> {
    (whole > 0).then(|| (part * 100 + whole / 2) / whole)
}

/// How delivery went in the statistics window.
pub fn delivery(f: &Facts, th: &Thresholds) -> Delivery {
    let start = f.now - th.stats_window;
    let messages: Vec<&DashMessage> = f.messages.iter().filter(|m| m.created_at > start).collect();
    // A message younger than the target cannot be late yet.
    let judged = |m: &&&DashMessage| m.deliveries > 0 && f.now - m.created_at >= th.delivery_target;
    let in_time = |m: &&&DashMessage| {
        m.delivered_at
            .is_some_and(|at| at - m.created_at <= th.delivery_target)
    };
    let share = |set: &[&DashMessage]| {
        let all = set.iter().filter(judged).count() as i64;
        percent(
            set.iter().filter(judged).filter(in_time).count() as i64,
            all,
        )
    };
    let mut by_day: BTreeMap<i64, Vec<&DashMessage>> = BTreeMap::new();
    for day in start.div_euclid(DAY) + 1..=f.now.div_euclid(DAY) {
        by_day.insert(day, Vec::new());
    }
    for m in &messages {
        by_day
            .entry(m.created_at.div_euclid(DAY))
            .or_default()
            .push(m);
    }
    let mut times: Vec<i64> = messages
        .iter()
        .filter(|m| m.kind == "ask")
        .filter_map(|m| Some((m.answered_at? - m.created_at).max(0)))
        .collect();
    times.sort_unstable();
    let mut why: BTreeMap<Reason, usize> = BTreeMap::new();
    for m in messages
        .iter()
        .filter(|m| undelivered(m, f.now, th.stuck_after))
    {
        let session = f
            .sessions
            .iter()
            .find(|s| Some(&s.handle) == m.to_handle.as_ref());
        let reason = match session {
            Some(s) if f.silent(&s.machine, th).is_some() => Reason::HostSilent,
            Some(s) if !s.ended(f.now) => Reason::Waiting,
            Some(_) => Reason::SessionEnded,
            // The list of sessions holds only those that have not ended.
            None if m.to_handle.is_some() => Reason::SessionEnded,
            None => Reason::Waiting,
        };
        *why.entry(reason).or_default() += 1;
    }
    let outcome = |o: &str| {
        f.wakes
            .iter()
            .filter(|w| w.outcome == o)
            .map(|w| w.count)
            .sum::<i64>()
    };
    let (woken, failed) = (outcome("woken"), outcome("failed"));
    Delivery {
        in_time: share(&messages),
        asks: messages.iter().filter(|m| m.kind == "ask").count(),
        answered: times.len(),
        median: percentile(&times, 50),
        p90: percentile(&times, 90),
        woken,
        wake_tries: woken + failed,
        days: by_day
            .into_iter()
            .map(|(d, set)| (d, share(&set), set.len()))
            .collect(),
        why: why.into_iter().collect(),
        pairs: pairs(f, &messages),
    }
}

#[cfg(test)]
mod tests;
