//! Messages between agents: the closed list of occasions, the fixed format,
//! the budgets, routing to a session, and delivery at checkpoints.
//!
//! This is the "Keeping the chat quiet" part of the design. The cheapest thing
//! for an agent to do is to say nothing: there is no way to post a greeting, an
//! acknowledgement or a progress report, a message is built from fields, and the
//! service refuses what is over a budget. Nothing here wakes a session; a
//! session reads its inbox at a checkpoint.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::fmt;

use serde::Deserialize;

use crate::chat::Message;
use crate::message::{GENERAL, Kind, OWNER, clean_topic_name, format_hm, looks_like_secret};
use crate::policy::{DUPLICATE_WINDOW, MAX_TEXT_CHARS, Policy};
use crate::registry::{Filter, Session, SessionError, State, owned_in};
use crate::storage::{
    AnsweredAsk, ApprovalCounts, AskRecord, BudgetFacts, BudgetQuery, MessageStore, NewOffer,
    NewRecord, Rejection, SentCounts, StewardFacts, StewardNotice, Tx,
};
use crate::store::{Agent, Store, StoreError};
use crate::wakes::{WakeOutcome, decide_wake_in, expire_wakes_in};

mod dm;
pub use dm::*;

mod threads;
pub use threads::*;

mod followups;
pub use followups::*;

mod introduce;
pub use introduce::*;

mod approvals;
pub use approvals::*;

mod inbox;
pub use inbox::*;

mod route;
use route::*;

mod compose;
use compose::*;

mod steward;
pub(crate) use steward::canonical_pull;
pub use steward::offer::{
    CLAIM_SILENT_SECS, DEADLINE_SECS, Fallback, FallbackReason, MAX_DEVS, TakeError, TakeRequest,
    Taken, decide_fallback,
};
pub use steward::{MAX_STEWARD_PER_HOUR, REASONS};

const HOUR: i64 = 3600;
const DAY: i64 = 86_400;
/// A message nobody read for this long is no longer delivered (the default of
/// `messaging.queue_ttl`).
#[cfg(test)]
pub(crate) const QUEUE_TTL: i64 = DAY;
/// How long a message handed to a waiter's hook waits for its acknowledgement.
pub(crate) const HAND_LEASE: i64 = 2 * 60;
const MIN_BY: i64 = 60;
const MAX_BY: i64 = DAY;

/// What an agent sends. The service builds the text from the fields.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outgoing {
    /// The sending session.
    pub handle: String,
    pub kind: String,
    /// `@role` (in the sender's project), a session handle, `project:<name>`, or
    /// (a notice only) `branch:<project>/<branch>`.
    pub to: Option<String>,
    /// The topic; `general` when not given.
    pub topic: Option<String>,
    pub what: Option<String>,
    pub why: Option<String>,
    pub expect: Option<String>,
    /// How long the sender will wait for an answer: `30m`, `2h`.
    pub by: Option<String>,
    pub link: Option<String>,
    /// The message the answer is for.
    pub ask: Option<i64>,
    pub result: Option<String>,
    /// `ask` only: the sender waits for the answer.
    #[serde(default)]
    pub wait: bool,
    /// Keep it for later when the receiver is closed, instead of being refused.
    #[serde(default)]
    pub queue: bool,
    /// A steward's notice: the pull request (`owner/repo#7`), its head commit and
    /// the reason (one of [`REASONS`]). The steward's budget is one notice per key.
    pub pull: Option<String>,
    pub head: Option<String>,
    pub reason: Option<String>,
    /// `approve` only: what the owner is asked to allow (one of [`APPROVE_ACTIONS`]) and its
    /// target (a pull request `owner/repo#7`, a branch, a name). `head` is the commit it is bound to.
    pub action: Option<String>,
    pub target: Option<String>,
    /// Check everything and say who would get it, but send nothing.
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug)]
pub enum SendError {
    /// The request is wrong; the text says how.
    Invalid(String),
    /// A rule or a budget turned the message away.
    Refused(String),
    /// Nothing to send to, or the moment has passed.
    Unavailable(String),
    Session(SessionError),
    Store(StoreError),
}

impl fmt::Display for SendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SendError::Invalid(s) | SendError::Refused(s) | SendError::Unavailable(s) => {
                f.write_str(s)
            }
            SendError::Session(e) => write!(f, "{e}"),
            SendError::Store(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for SendError {}

impl From<SessionError> for SendError {
    fn from(e: SessionError) -> Self {
        SendError::Session(e)
    }
}

impl From<StoreError> for SendError {
    fn from(e: StoreError) -> Self {
        SendError::Store(e)
    }
}

pub type Result<T> = std::result::Result<T, SendError>;

fn invalid<T>(why: impl Into<String>) -> Result<T> {
    Err(SendError::Invalid(why.into()))
}

/// Where a message to `branch:<project>/<branch>` went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BranchRoute {
    /// To the sessions registered on the branch.
    Session,
    /// Nobody works on the branch now (none, or the session is gone): to the owner.
    Owner,
    /// Nobody works on the branch, and a steward's notice was offered to the project's
    /// developers instead (see `steward/offer.rs`).
    Developers,
    /// Nobody works on the branch, but a session of the project works on the same issue.
    Issue,
    /// Nobody works on the branch, its issue or as a developer: a live coordinator, of the
    /// project or else of any project.
    Coordinator,
    /// No coordinator is live either: queued for the role `coordinator`, delivered to the next
    /// one that registers within [`QUEUE_TTL`]. Never the owner.
    /// Also a message to a `@role` nobody holds, or to an ended session: queued for the next
    /// session that registers with that role in the sender's project.
    Queued,
    /// The branch's session ended less than a day ago (a dormant claim, see `dormant.rs`): the
    /// message waits in its queue and the host of its machine is asked to resume it.
    Dormant,
    /// Sent with `--queue`: kept in the queue of its receiver even when it is closed.
    Kept,
}

impl BranchRoute {
    pub fn as_str(self) -> &'static str {
        match self {
            BranchRoute::Session => "session",
            BranchRoute::Owner => "owner",
            BranchRoute::Developers => "developers",
            BranchRoute::Issue => "issue",
            BranchRoute::Coordinator => "coordinator",
            BranchRoute::Queued => "queued",
            BranchRoute::Dormant => "dormant",
            BranchRoute::Kept => "kept",
        }
    }

    /// The route stored with a message ([`BranchRoute::as_str`]); `None` for anything else.
    pub fn parse(s: &str) -> Option<BranchRoute> {
        [
            BranchRoute::Session,
            BranchRoute::Owner,
            BranchRoute::Developers,
            BranchRoute::Issue,
            BranchRoute::Coordinator,
            BranchRoute::Queued,
            BranchRoute::Dormant,
            BranchRoute::Kept,
        ]
        .into_iter()
        .find(|r| r.as_str() == s)
    }
}

/// A session that gets the message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receiver {
    pub handle: String,
    pub agent: String,
    pub roles: Vec<String>,
    pub issue: Option<String>,
    pub active: bool,
    /// Whether this idle developer was asked to be woken (a steward's offer to the
    /// developers only; an ask reports it in [`Sent::wake`]).
    pub wake: Option<WakeOutcome>,
}

#[derive(Clone, Debug)]
pub struct Sent {
    /// `None` for a dry run.
    pub id: Option<i64>,
    pub project: String,
    pub topic: String,
    pub kind: Kind,
    pub text: String,
    pub receivers: Vec<Receiver>,
    /// Whether an idle receiver was asked to be woken (`ask` only).
    pub wake: Option<WakeOutcome>,
    pub dry_run: bool,
    /// For an ask that only looks: earlier asks about the same, with their answers.
    pub similar: Vec<Similar>,
    /// For a message to a branch: whether it reached a session or the owner.
    pub route: Option<BranchRoute>,
    /// Topics that got a message of the service on the way (an offer that fell back to the
    /// owner), as `msg:<project>/<topic>`: the owner's page refreshes them.
    pub swept: Vec<String>,
}

/// An earlier ask and the answer it got.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Similar {
    pub id: i64,
    pub question: String,
    pub answer: String,
}

/// The words of a text that carry its subject, cut to a stem: five characters
/// are enough to match "token" with "tokens".
fn stems(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in text.split(|c: char| !c.is_alphanumeric() && c != '_') {
        if word.chars().count() < 4 {
            continue;
        }
        let stem: String = word.to_lowercase().chars().take(5).collect();
        if !out.contains(&stem) {
            out.push(stem);
        }
    }
    out
}

/// Earlier asks that share enough words with `what` and were answered with
/// something other than a refusal: the answer may be there already.
pub(crate) fn similar_asks(
    m: &(impl MessageStore + ?Sized),
    what: &str,
    now: i64,
) -> crate::store::Result<Vec<Similar>> {
    if stems(what).is_empty() {
        return Ok(vec![]);
    }
    Ok(similar_among(what, m.answered_asks(now - 180 * DAY)?))
}

/// Of the `answered` asks (newest first), the three that share the most words with `what`.
fn similar_among(what: &str, answered: Vec<AnsweredAsk>) -> Vec<Similar> {
    let query = stems(what);
    let need = if query.len() < 4 {
        2.min(query.len())
    } else {
        query.len().div_ceil(3).max(2)
    };
    if need == 0 {
        return vec![];
    }
    let mut scored: Vec<(usize, Similar)> = Vec::new();
    for AnsweredAsk {
        id,
        question,
        answer,
    } in answered
    {
        let said = answer.trim_start_matches("Answer:").trim();
        if said.to_lowercase().starts_with("can't") {
            continue;
        }
        // Only what was asked, not why or by when.
        let asked = question.lines().next().unwrap_or("");
        let theirs = stems(asked);
        let shared = query.iter().filter(|s| theirs.contains(s)).count();
        if shared >= need {
            let cut = |s: &str, n: usize| -> String {
                let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
                if flat.chars().count() > n {
                    format!("{}…", flat.chars().take(n).collect::<String>())
                } else {
                    flat
                }
            };
            scored.push((
                shared,
                Similar {
                    id,
                    question: cut(asked.trim_start_matches("Need:").trim(), 160),
                    answer: cut(said, 400),
                },
            ));
        }
    }
    scored.sort_by_key(|(shared, s)| (Reverse(*shared), Reverse(s.id)));
    scored.into_iter().take(3).map(|(_, s)| s).collect()
}

/// Whether a message of `kind` wakes its receiver: an ask and an answer do, a notice only when
/// it is a steward's offer to the developers (`route`).
fn wakes_receiver(kind: Kind, route: Option<BranchRoute>) -> bool {
    match kind {
        Kind::Ask => true,
        Kind::Answer => true,
        Kind::Notice => matches!(route, Some(BranchRoute::Developers | BranchRoute::Dormant)),
        _ => false,
    }
}

/// The noise numbers per project from what was sent, what was refused and the forge's
/// activity (merged, wakes) by project.
fn counters_of(
    sent: Vec<SentCounts>,
    rejected: Vec<(String, i64)>,
    forge: HashMap<String, (i64, i64)>,
) -> HashMap<String, Counters> {
    let mut out: HashMap<String, Counters> = HashMap::new();
    for s in sent {
        let c = out.entry(s.project).or_default();
        (c.sent, c.asks, c.answered) = (s.sent, s.asks, s.answered);
    }
    for (project, rejected) in rejected {
        out.entry(project).or_default().rejected = rejected;
    }
    for (project, (merged, wakes)) in forge {
        let c = out.entry(project).or_default();
        (c.merged, c.wakes) = (merged, wakes);
    }
    out
}

/// How the asks were answered, from the seconds each took to its answer (none: unanswered).
fn answer_stats_of(times: Vec<Option<i64>>) -> AnswerStats {
    let asks = times.len() as i64;
    let mut taken: Vec<i64> = times.into_iter().flatten().map(|s| s.max(0)).collect();
    taken.sort_unstable();
    AnswerStats {
        asks,
        answered: taken.len() as i64,
        median_secs: percentile(&taken, 50),
        p90_secs: percentile(&taken, 90),
    }
}

/// Sends a message in `tx`: read, decide, apply. See [`Store::send`].
fn send_in(
    tx: &dyn Tx,
    agent: &Agent,
    kind: Kind,
    o: &Outgoing,
    now: i64,
    policy: &Policy,
) -> Result<Sent> {
    let me = owned_in(tx, agent, &o.handle)??;
    if me.closed(now) {
        return Err(SessionError::Gone.into());
    }
    let limit = |name| policy.get(&me.project, name);
    let max_text = limit(MAX_TEXT_CHARS) as usize;
    let too_long = |length: usize, with: &str| {
        invalid(format!(
            "the message is {length} characters{with}, the limit is {MAX_TEXT_CHARS}={max_text}: shorten it or give a link"
        ))
    };
    let mut fields = Fields::clean(kind, o, max_text)?;
    if let Some(key) = fields.pull.as_mut() {
        steward::digest::stamp(key, now);
    }
    steward::check_sender(kind, &me, fields.pull.as_ref(), fields.to.as_deref())?;
    let (text, reply_by) = compose(kind, &fields, now);
    let length = text.chars().count();
    if length > max_text {
        return too_long(length, "");
    }
    let refuse = |code: &str, reason: String| -> Result<Sent> {
        // A steward that polls repeats itself by design: its refusals are not noise to count.
        if !o.dry_run && !code.starts_with("steward-") {
            tx.add_rejection(&Rejection {
                at: now,
                sender: &me.handle,
                project: &me.project,
                kind,
                reason: code,
            })?;
        }
        Err(SendError::Refused(reason))
    };
    if looks_like_secret(&text) {
        return refuse(
            "secret",
            "the message looks like it holds a token or a private key and is not sent".into(),
        );
    }
    expire_wakes_in(tx, now)?;
    approvals::expire_approvals(tx, now)?;
    // A dry run sends nothing, not even the owner's copy of an overdue offer.
    let swept = match o.dry_run {
        true => vec![],
        false => steward::offer::sweep_offers_in(tx, now)?,
    };
    let facts = route_facts(tx, kind, &me, &fields, now)?;
    let mut route = decide_route(kind, &me, &fields, &facts, now)?;
    // A claim nobody can be woken for (no host on its machine, resumed once already) would
    // only collect the message in a queue nobody reads: the owner gets it, as without a claim.
    if let (Some(BranchRoute::Dormant), [claim]) = (route.branch_route, route.receivers.as_slice())
        && !matches!(
            decide_wake_in(tx, claim, now, true, false, policy)?,
            WakeOutcome::Requested | WakeOutcome::Pending
        )
    {
        // An ask to a handle goes to that session or to nobody.
        if !route.target.starts_with("branch:") {
            return Err(SendError::Unavailable(format!(
                "{}: the session is closed and cannot be woken; nothing was posted. Write to @role; --queue keeps it for later.",
                claim.handle
            )));
        }
        route = to_owner_instead(route);
    }
    // What the owner gets of an offer nobody takes: the text without the developers' lines.
    let owner_text = format!("{text}\n{}", nobody_works_on(&route.target));
    let with_note = route.note.as_ref().map_or(0, |n| n.chars().count() + 1);
    if route.branch_route == Some(BranchRoute::Developers)
        && text.chars().count() + with_note > max_text
    {
        // The developers' lines do not fit: the owner gets it, as before offers existed.
        route = to_owner_instead(route);
    }
    let text = match &route.note {
        Some(note) => format!("{text}\n{note}"),
        None => text,
    };
    let length = text.chars().count();
    if length > max_text {
        return too_long(length, " with the address");
    }
    let bot = me.agent();
    let verdict = match &fields.pull {
        Some(key) if key.reason == steward::digest::DIGEST => {
            steward::digest::budget_refusal(tx, key, &bot, now)?
        }
        Some(key) => steward::budget_refusal(key, tx.steward_facts(&key.notice(&bot), now - HOUR)?),
        None => {
            let q = budget_query(&me.handle, &route, &text, now, limit(DUPLICATE_WINDOW));
            let approvals = match kind {
                Kind::Approve => Some(tx.approval_counts(&me.handle, now - HOUR)?),
                _ => None,
            };
            let budget = Budget::of(policy, &me.project);
            budget_refusal(kind, &q, &tx.budget_facts(&q)?, approvals, &budget)
        }
    };
    if let Some((code, reason)) = verdict {
        return refuse(code, reason);
    }
    let wakes = wakes_receiver(kind, route.branch_route);
    let mut receivers: Vec<Receiver> = route
        .receivers
        .iter()
        .map(|s| receiver_of(s, now))
        .collect();
    let wake = match (wakes, route.branch_route, route.receivers.as_slice()) {
        // An offer to the developers: each idle one is woken by the usual rules.
        (true, Some(BranchRoute::Developers), sessions) => {
            for (r, s) in receivers.iter_mut().zip(sessions) {
                r.wake = Some(decide_wake_in(
                    tx,
                    s,
                    now,
                    o.dry_run,
                    kind == Kind::Answer,
                    policy,
                )?);
            }
            None
        }
        (true, _, [one]) => Some(decide_wake_in(
            tx,
            one,
            now,
            o.dry_run,
            kind == Kind::Answer,
            policy,
        )?),
        _ => None,
    };
    if o.dry_run {
        let similar = match (kind, o.what.as_deref()) {
            (Kind::Ask, Some(what)) => similar_asks(tx, what, now)?,
            _ => vec![],
        };
        return Ok(Sent {
            id: None,
            project: route.project,
            topic: route.topic,
            kind,
            text,
            receivers,
            wake,
            dry_run: true,
            similar,
            route: route.branch_route,
            swept,
        });
    }
    let id = tx.add_message(&NewRecord {
        sender_name: me.name.as_deref(),
        target: Some(&route.target),
        to_handle: route.to_handle.as_deref(),
        reply_by,
        answers: route.answers,
        from_project: Some(&me.project),
        wait: o.wait,
        route: route.branch_route.map(BranchRoute::as_str),
        meant_for: route.meant_for.as_deref(),
        ..NewRecord::plain(&route.project, &route.topic, &me.handle, kind, &text, now)
    })?;
    if let Some(key) = &fields.pull {
        tx.record_steward_notice(&key.notice(&bot), id, now)?;
        if route.branch_route == Some(BranchRoute::Developers) {
            tx.add_offer(&NewOffer {
                message_id: id,
                notice: key.notice(&bot),
                project: &route.project,
                topic: &route.topic,
                sender: &me.handle,
                text: &owner_text,
                at: now,
            })?;
        }
    }
    if kind == Kind::Approve {
        let expires_at = reply_by.unwrap_or(now);
        tx.add_approval(&approvals::new_approval(&me, &fields, id, expires_at, now))?;
    }
    let mut handles: Vec<String> = route.receivers.iter().map(|s| s.handle.clone()).collect();
    if handles.is_empty() && route.branch_route == Some(BranchRoute::Kept) {
        handles.extend(route.to_handle.clone());
    }
    tx.queue_message(id, &handles)?;
    // Sending is a sign of life.
    tx.touch(&me.handle, now)?;
    Ok(Sent {
        id: Some(id),
        project: route.project,
        topic: route.topic,
        kind,
        text,
        receivers,
        wake,
        dry_run: false,
        similar: vec![],
        route: route.branch_route,
        swept,
    })
}

impl Store {
    /// The same housekeeping as `expire_queue`, for every session at once: a
    /// handover nobody acknowledged returns to the queue, and what no session
    /// will read in time expires, even if its receiver never comes back.
    /// Returns how many deliveries changed.
    pub fn sweep_queue(&self, now: i64) -> crate::store::Result<usize> {
        self.messages().sweep_queue(now)
    }

    /// Runs `f` as one transaction. A database error rolls it back; a refusal commits
    /// what was written before it (housekeeping, the record of a rejection), as each of
    /// those statements committed on its own before sending was one transaction.
    pub(crate) fn sending<R>(&self, f: impl FnOnce(&dyn Tx) -> Result<R>) -> Result<R> {
        self.atomic(|tx| match f(tx) {
            Err(SendError::Store(e) | SendError::Session(SessionError::Store(e))) => Err(e),
            other => Ok(other),
        })?
    }

    /// Sends a message, or says why not. A dry run checks everything and names
    /// the receivers but stores nothing.
    pub fn send(&self, agent: &Agent, o: Outgoing, now: i64) -> Result<Sent> {
        let kind = Kind::parse(&o.kind)
            .ok_or_else(|| SendError::Invalid(format!("unknown kind {:?}", o.kind)))?;
        let policy = self.policy();
        self.sending(|tx| send_in(tx, agent, kind, &o, now, &policy))
    }

    /// Queues a message of the owner's page for the sessions it concerns: the
    /// sessions of its project, or every session for the project `all`.
    pub fn deliver_owner_message(&self, message: &Message, now: i64) -> Result<usize> {
        let filter = Filter {
            project: (message.project != "all").then_some(message.project.as_str()),
            ..Filter::default()
        };
        Ok(self.atomic(|tx| {
            // Stewards are left out by the filter: a bot that does not read would only pile up.
            let handles: Vec<String> = tx
                .live_sessions(filter, now)?
                .into_iter()
                .map(|s| s.handle)
                .collect();
            tx.queue_message(message.id, &handles)?;
            Ok(handles.len())
        })?)
    }

    /// What is waiting for the session, all in one block, at most once in five
    /// minutes. Messages that were not read in time are dropped first. Notes of
    /// the service itself (an ask that could not be delivered) come at once.
    pub fn inbox(&self, agent: &Agent, handle: &str, now: i64) -> Result<Inbox> {
        // Approvals are an area of their own, still on the connection: they expire
        // just before the inbox is read, once the session is known to be the agent's.
        self.live_session(agent, handle, now)?;
        self.atomic(|tx| approvals::expire_approvals(tx, now))?;
        let swept = self.atomic(|tx| steward::offer::sweep_offers_in(tx, now))?;
        let policy = self.policy();
        let inbox = self.atomic(|tx| inbox_in(tx, agent, handle, now, &policy))?;
        Ok(Inbox { swept, ..inbox? })
    }

    /// How the asks of the last day were answered: how many, which share, and how
    /// long the answers took.
    pub fn answer_stats(&self, now: i64) -> Result<AnswerStats> {
        Ok(answer_stats_of(self.messages().answer_times(now - DAY)?))
    }

    /// The noise numbers per project over the last day, by the sender's project.
    pub fn counters(&self, now: i64) -> Result<HashMap<String, Counters>> {
        let since = now - DAY;
        let sent = self.messages().sent_counts(since)?;
        let rejected = self.messages().rejection_counts(since)?;
        let forge = self.forge().activity_counts(since)?;
        Ok(counters_of(sent, rejected, forge))
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "tests seed and read rows directly (ADR 0004)"
)]
mod tests;
