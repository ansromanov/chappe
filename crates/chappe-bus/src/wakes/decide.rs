//! The decisions of the wake area, as plain functions over what `WakeStore` returns:
//! whether a waiter is alive, what is worth a wake, whether and how to wake a session,
//! whom to tell, what a host's report changes.

use std::collections::HashSet;

use super::waiter::WAITER_ALIVE;
use super::{Finish, HOST_ALIVE, HOST_DOWN_AFTER, MAX_FAILURES, WakeOutcome};
use crate::message::{Kind, OWNER};
use crate::messaging::{InboxItem, render};
use crate::storage::{ProcessRecord, QueuedMessage, StoredWake, WaiterSeen, WakeState};

/// Only a message younger than this wakes.
pub(super) const WORTHY_WITHIN: i64 = 86_400;

/// For a session whose waiter is alive: whether the session is idle. `None` when it
/// has no live waiter (or has left).
pub(crate) fn live_waiter_idle(seen: Option<WaiterSeen>, now: i64) -> Option<bool> {
    match seen {
        Some(WaiterSeen {
            waiter_seen: Some(seen),
            idle_since,
            last_seen,
        }) if now - seen < WAITER_ALIVE => Some(idle_since.is_some_and(|i| i >= last_seen)),
        _ => None,
    }
}

/// Whether the message wakes its receiver: a recent ask the sender still waits for, an
/// answer to an ask, or a steward's notice still offered to the developers.
pub(crate) fn is_wake_worthy(m: &QueuedMessage, now: i64) -> bool {
    m.created_at > now - WORTHY_WITHIN
        && match m.kind {
            Kind::Ask => m.reply_by.is_none_or(|b| b > now),
            Kind::Answer => true,
            Kind::Notice => m.open_offer || m.wakes,
            _ => false,
        }
}

/// Whether something that wakes is waiting in the queue.
pub(crate) fn wake_worthy(queue: &[QueuedMessage], now: i64) -> bool {
    queue.iter().any(|m| is_wake_worthy(m, now))
}

/// When the newest message that wakes was sent.
pub(crate) fn newest_worthy(queue: &[QueuedMessage], now: i64) -> Option<i64> {
    queue
        .iter()
        .filter(|m| is_wake_worthy(m, now))
        .map(|m| m.created_at)
        .max()
}

/// Whether an answer waits in the queue. An answer ends an exchange the asker started, so
/// it is not held back by the wake budget.
pub(crate) fn answer_waiting(queue: &[QueuedMessage], now: i64) -> bool {
    queue
        .iter()
        .any(|m| (m.kind == Kind::Answer || m.wakes) && is_wake_worthy(m, now))
}

/// What [`wake_decision`] decides on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WakeFacts {
    /// See [`live_waiter_idle`].
    pub waiter: Option<bool>,
    /// The receiver is active (a signal within ten minutes).
    pub active: bool,
    /// When the host daemon of its machine last asked for work.
    pub host_last_poll: Option<i64>,
    /// A wake is pending or claimed.
    pub open_wake: bool,
    /// Its wakes in the last hour, done or on their way.
    pub wakes_lately: i64,
    /// Wakes allowed in an hour (`CHAPPE_WAKES_PER_HOUR`).
    pub max_wakes: i64,
    /// The message is, or the queue holds, an answer: the budget does not apply.
    pub answer_waiting: bool,
    /// The receiver ended and its dormant claim was woken already: a claim is resumed once.
    pub claim_woken: bool,
    /// A wake of it failed for good.
    pub blocked: bool,
    /// Nothing can ever reach it while it is idle.
    pub unreachable: bool,
}

/// What becomes of the wish to wake a receiver. `Requested` means a pending wake is to be
/// added.
pub(crate) fn wake_decision(f: &WakeFacts, now: i64) -> WakeOutcome {
    let limit = f.wakes_lately >= f.max_wakes && !f.answer_waiting;
    match f.waiter {
        // Working: it reads the message at its next checkpoint. One that has been quiet
        // for long is handed to the host daemon as before.
        Some(false) if f.active => WakeOutcome::NotNeeded,
        Some(true) if !f.open_wake && limit => WakeOutcome::Limit,
        Some(true) => WakeOutcome::Waiter,
        _ if f.active => WakeOutcome::NotNeeded,
        _ if f.blocked => WakeOutcome::CannotWake,
        _ if !f.host_last_poll.is_some_and(|t| now - t < HOST_ALIVE) => WakeOutcome::NoHost,
        _ if f.unreachable => WakeOutcome::CannotWake,
        _ if f.open_wake => WakeOutcome::Pending,
        _ if limit || f.claim_woken => WakeOutcome::Limit,
        _ => WakeOutcome::Requested,
    }
}

/// Whether the host daemon of a machine, last seen polling at `last_poll`, is reported as
/// down in `who`. A machine that never polled has no daemon to miss.
pub(crate) fn host_down(last_poll: Option<i64>, now: i64) -> bool {
    last_poll.is_some_and(|t| now - t >= HOST_DOWN_AFTER)
}

/// The senders of the agents' asks waiting in a queue, each once in order, and the asks.
pub(crate) fn senders_to_tell(queue: &[QueuedMessage]) -> (Vec<&str>, Vec<i64>) {
    let mut senders: Vec<&str> = Vec::new();
    let mut asks = Vec::new();
    for m in queue
        .iter()
        .filter(|m| m.kind == Kind::Ask && m.sender != OWNER)
    {
        if !senders.contains(&m.sender.as_str()) {
            senders.push(&m.sender);
        }
        asks.push(m.id);
    }
    (senders, asks)
}

/// The sessions, each once in order, with something wake-worthy in their queue.
pub(crate) fn missed_wakes(queued: &[(String, QueuedMessage)], now: i64) -> Vec<&str> {
    let mut handles: Vec<&str> = Vec::new();
    for (handle, m) in queued {
        if is_wake_worthy(m, now) && !handles.contains(&handle.as_str()) {
            handles.push(handle);
        }
    }
    handles
}

/// The label of a reported outcome, for the metrics and the wake log.
pub(crate) fn outcome_label(finish: &Finish) -> &'static str {
    match finish {
        Finish::Delivered { .. } => "woken",
        Finish::Deferred { .. } => "deferred",
        Finish::Failed { .. } => "failed",
        Finish::Unsupported { .. } => "unsupported",
    }
}

/// How the host daemon words a session nothing can reach while it is idle. A host older than
/// the wording gets the usual handling.
pub(crate) const IDLE_UNREACHABLE: &str = "not reachable while idle";

pub(crate) fn is_idle_unreachable(reason: &str) -> bool {
    reason.contains(IDLE_UNREACHABLE)
}

/// Failures that another attempt cannot fix, as the tools and the host daemon word them. Hosts
/// older than the service report them as plain failures.
pub(crate) fn is_permanent(reason: &str) -> bool {
    [
        "requires a valid session ID",
        "No conversation found with session ID",
        "no rollout found",
        "an odd session id",
        "the worktree of the session is gone",
    ]
    .iter()
    .any(|known| reason.contains(known))
}

/// How long a wake waits before its next attempt, after `attempts` of them.
pub(crate) fn retry_backoff(attempts: i64) -> i64 {
    (60 * attempts).min(300)
}

/// What a claimed wake becomes after its host reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FinishStep<'a> {
    /// The messages are delivered; the wake is done.
    Delivered(&'a [i64]),
    /// Pending again, after a pause.
    Retry {
        attempts: i64,
        not_before: i64,
        note: &'a str,
    },
    /// Failed too often: given up, the senders are told.
    GiveUp { attempts: i64, reason: &'a str },
    /// The machine cannot wake the tool: given up, the senders are told.
    Unsupported { reason: &'a str },
}

/// See [`FinishStep`]; `attempts` is how many were made before this report.
pub(crate) fn finish_step(finish: &Finish, attempts: i64, now: i64) -> FinishStep<'_> {
    let retry = |note| FinishStep::Retry {
        attempts: attempts + 1,
        not_before: now + retry_backoff(attempts + 1),
        note,
    };
    match finish {
        Finish::Delivered { message_ids } => FinishStep::Delivered(message_ids),
        Finish::Deferred { reason } => retry(reason),
        Finish::Failed { reason } if is_permanent(reason) => FinishStep::Unsupported { reason },
        Finish::Failed { reason } if attempts + 1 >= MAX_FAILURES => FinishStep::GiveUp {
            attempts: attempts + 1,
            reason,
        },
        Finish::Failed { reason } => retry(reason),
        Finish::Unsupported { reason } => FinishStep::Unsupported { reason },
    }
}

/// What a host's list of live session ids (`alive`) changes: a missing process is marked
/// (the first time only), one found again is cleared.
pub(crate) fn process_changes(
    records: &[ProcessRecord],
    alive: &HashSet<&str>,
    now: i64,
) -> Vec<(String, Option<i64>)> {
    records
        .iter()
        .filter_map(
            |r| match (alive.contains(r.session_id.as_str()), r.process_gone_at) {
                (true, Some(_)) => Some((r.handle.clone(), None)),
                (false, None) => Some((r.handle.clone(), Some(now))),
                _ => None,
            },
        )
        .collect()
}

/// What the waiter of an idle session does about wakes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WaiterStep {
    /// The host is carrying out a wake right now: it is left to it.
    LeaveToHost,
    /// A wake the host was asked for and has not taken: the waiter does it.
    TakeOver(i64),
    /// No wake is open: the waiter's is recorded.
    Record,
    /// Woken too often lately.
    Limit,
}

/// See [`WaiterStep`]; `max_wakes` is the budget an hour, which an answer is exempt from.
pub(crate) fn waiter_step(
    open: Option<&StoredWake>,
    wakes_lately: i64,
    max_wakes: i64,
    answer_waiting: bool,
) -> WaiterStep {
    match open {
        Some(w) if w.state == WakeState::Claimed => WaiterStep::LeaveToHost,
        Some(w) => WaiterStep::TakeOver(w.id),
        None if wakes_lately >= max_wakes && !answer_waiting => WaiterStep::Limit,
        None => WaiterStep::Record,
    }
}

/// The queued messages as they are handed over, each under its fixed header.
pub(crate) fn rendered(queue: &[QueuedMessage]) -> Vec<InboxItem> {
    let mut items = inbox_items(queue);
    for item in &mut items {
        item.rendered = render(item);
    }
    items
}

/// The queued messages as inbox items, not rendered yet.
pub(crate) fn inbox_items(queue: &[QueuedMessage]) -> Vec<InboxItem> {
    queue
        .iter()
        .map(|m| InboxItem {
            id: m.id,
            kind: m.kind,
            from: m.sender.clone(),
            from_name: m.sender_name.clone(),
            agent: m.agent.clone(),
            project: m.project.clone(),
            topic: m.topic.clone(),
            text: m.text.clone(),
            reply_by: m.reply_by,
            urgent: m.wakes,
            rendered: String::new(),
        })
        .collect()
}

/// `msg:<project>/<topic>` of the items, each once, for the open pages.
pub(crate) fn topics_of(items: &[InboxItem]) -> Vec<String> {
    let mut topics = Vec::new();
    for item in items {
        let topic = format!("msg:{}/{}", item.project, item.topic);
        if !topics.contains(&topic) {
            topics.push(topic);
        }
    }
    topics
}

#[cfg(test)]
mod tests;
