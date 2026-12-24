//! Waking idle sessions.
//!
//! Only an `ask` wakes a session (an `answer` too, if the ask said `--wait`),
//! and a session is woken at most twice an hour (answers excepted): more asks wait in its queue and
//! the sender is told. The service never reaches a machine: a daemon on the
//! machine (`chappe-host`) asks for wakes over HTTP, does the waking with
//! the tool's own command, and reports the outcome. A wake that is not done in
//! two hours expires and the sender hears that it was not delivered.
//!
//! A session whose own waiter asks for messages (`waiter`, an `asyncRewake` hook
//! of Claude Code) is woken through it instead, by the same rules.

use std::collections::HashSet;

#[cfg(test)]
use rusqlite::params;
use serde::Deserialize;

use crate::coord::notify_in;
use crate::dormant::{claim_waits, ended_at_of};
use crate::message::{Kind, OWNER};
use crate::messaging::InboxItem;
use crate::policy::{Policy, WAKES_PER_HOUR, globals};
use crate::registry::{Session, SessionError, State, owned_in};
use crate::storage::{Tx, WakeState, WakeUpdate};
use crate::store::{Agent, Store};

mod decide;
use decide::*;
pub(crate) use decide::{host_down, inbox_items, rendered};

/// The window the wake budget counts in.
const WAKES_WINDOW: i64 = 3600;
/// A wake nobody carried out for this long expires.
const WAKE_EXPIRY: i64 = 2 * 3600;
/// A host that has not asked for work for this long is taken to be down.
const HOST_ALIVE: i64 = 120;
/// A host that has not asked for work for this long is shown as down in `who`.
const HOST_DOWN_AFTER: i64 = 10 * 60;
/// A host that claimed a wake has this long to report.
const LEASE: i64 = 10 * 60;
/// Failed attempts before the wake is given up.
const MAX_FAILURES: i64 = 3;
/// Wakes handed to a host in one poll.
const CLAIM_AT_ONCE: usize = 8;
/// The text of the woken session: its messages, one block each.
const SEPARATOR: &str = "\n\n---\n\n";

/// What became of the wish to wake the receiver of an ask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WakeOutcome {
    /// The session is working: it reads the message at its next checkpoint.
    NotNeeded,
    /// The machine's host was asked to wake it.
    Requested,
    /// A wake is already waiting; it will carry this message too.
    Pending,
    /// Woken twice in the last hour: the message waits in its queue.
    Limit,
    /// No host daemon is running on its machine: the message waits in its queue.
    NoHost,
    /// The session is idle and its waiter asks for messages: it gets this within seconds.
    Waiter,
    /// A wake of it failed for good: it reads the message at its next checkpoint.
    CannotWake,
}

impl WakeOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            WakeOutcome::NotNeeded => "not_needed",
            WakeOutcome::Requested => "requested",
            WakeOutcome::Pending => "pending",
            WakeOutcome::Limit => "limit",
            WakeOutcome::NoHost => "no_host",
            WakeOutcome::Waiter => "waiter",
            WakeOutcome::CannotWake => "cannot_wake",
        }
    }
}

/// Decides, and unless it is a dry run asks for, the wake of an idle receiver: read,
/// decide ([`wake_decision`]), apply.
pub(crate) fn decide_wake_in(
    tx: &dyn Tx,
    receiver: &Session,
    now: i64,
    dry_run: bool,
    answer: bool,
    policy: &Policy,
) -> crate::store::Result<WakeOutcome> {
    let handle = receiver.handle.as_str();
    let facts = WakeFacts {
        waiter: live_waiter_idle(tx.waiter(handle)?, now),
        active: receiver.state(now) == State::Active,
        host_last_poll: tx.host_last_poll(&receiver.machine)?,
        open_wake: tx.open_wake(handle)?.is_some(),
        wakes_lately: tx.wakes_since(handle, now - WAKES_WINDOW)?,
        max_wakes: policy.get(&receiver.project, WAKES_PER_HOUR),
        blocked: tx.wake_blocked(handle)?.is_some(),
        // An idle Codex that never told its session id has no door: nothing can wake it.
        unreachable: receiver.tool == "codex" && receiver.session_id.is_none(),
        answer_waiting: answer,
        // A session that ended is woken only as a dormant claim, once since it ended.
        claim_woken: receiver.ended(now) && tx.wakes_since(handle, ended_at_of(receiver))? > 0,
    };
    let outcome = wake_decision(&facts, now);
    if outcome == WakeOutcome::Requested && !dry_run {
        tx.add_wake(handle, WakeState::Pending, None, now)?;
    }
    Ok(outcome)
}

/// Whether a session needs waking was decided once, when the ask reached it. A
/// session that was working then (its last signal under ten minutes old) and has
/// since gone quiet, for example because it waits for its user, would never be
/// woken: its ask would wait in the queue until the time ran out. The host of
/// the machine asks every few seconds, so the question is put again here for the
/// sessions of its machine that have an ask waiting (or an answer to an ask sent
/// with `--wait`); the rules of [`decide_wake_in`] (idle only, the wake budget, one
/// wake at a time) are the same.
fn request_missed_wakes(
    tx: &dyn Tx,
    machine: &str,
    now: i64,
    policy: &Policy,
) -> crate::store::Result<()> {
    let queued = tx.queued_on(machine)?;
    for handle in missed_wakes(&queued, now) {
        if let Some(session) = tx.session(handle)?.filter(|s| s.left_at.is_none()) {
            let mut queue = tx.queued(handle)?;
            if session.ended(now) {
                queue.retain(|m| !m.kept);
                if !wake_worthy(&queue, now) {
                    continue;
                }
            }
            // A message gets one missed wake: what was given up stays in the queue, and asking
            // again at every poll of the host would add and expire wakes for ever.
            if tx
                .last_wake_at(handle)?
                .is_some_and(|woken| newest_worthy(&queue, now).is_some_and(|sent| woken >= sent))
            {
                continue;
            }
            let answer = answer_waiting(&queue, now);
            decide_wake_in(tx, &session, now, false, answer, policy)?;
        }
    }
    Ok(())
}

/// A note for every session that sent an ask still waiting in `handle`'s queue.
fn tell_senders(tx: &dyn Tx, handle: &str, text: &str, now: i64) -> crate::store::Result<()> {
    let queue = tx.queued(handle)?;
    let (senders, asks) = senders_to_tell(&queue);
    for sender in senders {
        tx.leave_note(sender, text, now)?;
    }
    // The sender has heard about these asks: their time running out need not say it again.
    for id in asks {
        tx.mark_ask_told(id, now)?;
    }
    Ok(())
}

/// An ask that waits for a session that closed is not going to be read: it leaves the queue,
/// and its sender hears it at once (woken for it when idle). What was sent with `--queue`, and
/// what came after the close (to a dormant claim), stays.
fn refuse_closed_in(
    tx: &dyn Tx,
    machine: &str,
    now: i64,
    policy: &Policy,
) -> crate::store::Result<()> {
    let queued = tx.queued_on(machine)?;
    let mut handles: Vec<&str> = queued.iter().map(|(h, _)| h.as_str()).collect();
    handles.dedup();
    for handle in handles {
        let Some(session) = tx.session(handle)? else {
            continue;
        };
        // A session that left and came right back (`/clear`) is not closed.
        if !session.ended(now)
            || session
                .left_at
                .is_some_and(|left| now - left < globals::process_gone_after())
        {
            continue;
        }
        let closed_at = ended_at_of(&session);
        let asks: Vec<_> = queued
            .iter()
            .filter(|(h, _)| h == handle)
            .map(|(_, m)| m)
            .filter(|m| {
                m.kind == Kind::Ask && m.sender != OWNER && !m.kept && m.created_at < closed_at
            })
            .collect();
        if asks.is_empty() {
            continue;
        }
        // An ask somebody else holds too is not undelivered: this copy just leaves the queue.
        let mut alone = Vec::new();
        for ask in &asks {
            if tx.delivery_handles(ask.id)?.iter().all(|h| h == handle) {
                alone.push(*ask);
            }
        }
        let ids: Vec<i64> = asks.iter().map(|m| m.id).collect();
        tx.drop_queued(handle, &ids)?;
        for ask in alone {
            tx.mark_ask_told(ask.id, now)?;
            notify_in(
                tx,
                &ask.sender,
                &format!(
                    "Not delivered: #{} to {handle}, the session is closed. Write to a live session or to @role; --queue keeps an ask for later.",
                    ask.id
                ),
                now,
                policy,
            )?;
        }
    }
    Ok(())
}

/// A change of a wake to `state` with `note`.
fn to_state(state: WakeState, note: &str) -> WakeUpdate<'_> {
    WakeUpdate {
        state,
        note: Some(note),
        attempts: None,
        not_before: None,
    }
}

pub(crate) fn expire_wakes_in(tx: &dyn Tx, now: i64) -> crate::store::Result<()> {
    for wake in tx.stale_wakes(now - WAKE_EXPIRY)? {
        let handle = &wake.handle;
        tell_senders(
            tx,
            handle,
            &format!(
                "[chappe] Not delivered: session {handle} was not woken within 2 hours (the machine is asleep, the service on it is not responding or cannot wake this session). The request stays in its queue; if it is urgent, write to another addressee."
            ),
            now,
        )?;
        tx.update_wake(
            wake.id,
            to_state(WakeState::Expired, "not woken in 2 hours"),
        )?;
    }
    Ok(())
}

/// A session to wake, with what the host needs to do it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WakeJob {
    pub id: i64,
    pub handle: String,
    pub tool: String,
    pub session_id: Option<String>,
    pub worktree: Option<String>,
    pub transcript: Option<String>,
    /// The waiting messages, each under its fixed header.
    pub text: String,
    pub message_ids: Vec<i64>,
}

/// How the host reports a wake.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Finish {
    /// The session was woken and has the messages.
    Delivered { message_ids: Vec<i64> },
    /// Not now: the session is busy, waits for the owner, or may be open elsewhere.
    Deferred { reason: String },
    /// This machine cannot wake sessions of this tool.
    Unsupported { reason: String },
    /// The attempt failed.
    Failed { reason: String },
}

impl Store {
    /// Notes that the host daemon of `machine` is up (tests; a poll does it too).
    #[cfg(test)]
    pub(crate) fn host_is_up(&self, machine: &str, now: i64) {
        self.wakes().host_seen(machine, now).unwrap();
    }

    /// What the host daemon of a machine says about processes: per tool, the ids of
    /// the sessions that have a live process there. A session of that machine and
    /// tool that is not on the list is marked as having no process (the first time
    /// only); one on the list is cleared. A tool the host did not list is left
    /// alone, and so is a session that never told its session id. Together with two
    /// hours without a signal this makes a session `gone`.
    pub fn note_processes(
        &self,
        host: &Agent,
        running: &std::collections::HashMap<String, Vec<String>>,
        now: i64,
    ) -> crate::store::Result<()> {
        self.atomic(|tx| {
            for (tool, ids) in running {
                let alive: HashSet<&str> = ids.iter().map(String::as_str).collect();
                // Silent ones too: a live process brings a session back however long it was quiet.
                let records = tx.process_records(&host.machine, tool, 0)?;
                for (handle, at) in process_changes(&records, &alive, now) {
                    tx.set_process_gone(&handle, at)?;
                }
                let running = records
                    .iter()
                    .filter(|r| alive.contains(r.session_id.as_str()));
                for record in running {
                    tx.set_alive(&record.handle, now)?;
                }
            }
            Ok(())
        })
    }

    /// When the host daemon of `machine` last asked for work, if it ever did.
    pub fn host_last_poll(&self, machine: &str) -> crate::store::Result<Option<i64>> {
        self.wakes().host_last_poll(machine)
    }

    /// Seconds without a poll after which a host is taken to be down.
    pub const HOST_ALIVE_SECS: i64 = HOST_ALIVE;

    /// The wakes the host of a machine should carry out now. A claimed wake is
    /// leased for ten minutes; the host reports with [`Store::finish_wake`].
    pub fn claim_wakes(&self, host: &Agent, now: i64) -> crate::store::Result<Vec<WakeJob>> {
        let policy = self.policy();
        self.atomic(|tx| {
            tx.host_seen(&host.machine, now)?;
            expire_wakes_in(tx, now)?;
            refuse_closed_in(tx, &host.machine, now, &policy)?;
            request_missed_wakes(tx, &host.machine, now, &policy)?;
            let mut jobs = Vec::new();
            for wake in tx.due_wakes(&host.machine, now, CLAIM_AT_ONCE)? {
                let (id, handle) = (wake.id, wake.handle.as_str());
                tx.expire_queue(handle, now)?;
                let queue = tx.queued(handle)?;
                // A session that ended is resumed only for a message that came to its dormant
                // claim, not for one that was waiting when it left.
                let session = tx.session(handle)?.filter(|s| {
                    !s.ended(now)
                        || claim_waits(
                            s,
                            queue.iter().filter(|m| !m.kept).map(|m| m.created_at),
                            now,
                        )
                });
                let Some(session) = session else {
                    tell_senders(
                        tx,
                        handle,
                        &format!("[chappe] Not delivered: session {handle} has already ended."),
                        now,
                    )?;
                    tx.update_wake(id, to_state(WakeState::Expired, "the session ended"))?;
                    continue;
                };
                let waiting = rendered(&queue);
                if waiting.is_empty() {
                    tx.update_wake(id, to_state(WakeState::Done, "nothing left to deliver"))?;
                    continue;
                }
                tx.update_wake(
                    id,
                    WakeUpdate {
                        state: WakeState::Claimed,
                        note: None,
                        attempts: None,
                        not_before: Some(now + LEASE),
                    },
                )?;
                jobs.push(job(id, &session, &waiting));
            }
            Ok(jobs)
        })
    }

    /// The outcome of a wake, from the host of the session's machine.
    pub fn finish_wake(
        &self,
        host: &Agent,
        id: i64,
        finish: Finish,
        now: i64,
    ) -> Result<(), SessionError> {
        let reported = self.atomically(|tx| {
            let Some(wake) = tx.wake(id)? else {
                return Ok(Err(SessionError::NotFound));
            };
            let Some(session) = tx.session(&wake.handle)? else {
                return Ok(Err(SessionError::NotFound));
            };
            if session.machine != host.machine {
                return Ok(Err(SessionError::Forbidden));
            }
            if wake.state != WakeState::Claimed {
                // Reported twice, or too late: nothing more to do.
                return Ok(Ok(None));
            }
            let handle = wake.handle.as_str();
            match finish_step(&finish, wake.attempts, now) {
                FinishStep::Delivered(message_ids) => {
                    tx.mark_delivered(handle, message_ids, now)?;
                    tx.update_wake(id, to_state(WakeState::Done, "woken"))?;
                }
                FinishStep::Retry {
                    attempts,
                    not_before,
                    note,
                } => tx.update_wake(
                    id,
                    WakeUpdate {
                        state: WakeState::Pending,
                        note: Some(note),
                        attempts: Some(attempts),
                        not_before: Some(not_before),
                    },
                )?,
                FinishStep::GiveUp { attempts, reason } => {
                    tell_senders(
                        tx,
                        handle,
                        &format!(
                            "[chappe] Not delivered: session {handle} could not be woken ({reason}). The request stays in its queue."
                        ),
                        now,
                    )?;
                    tx.update_wake(
                        id,
                        WakeUpdate {
                            attempts: Some(attempts),
                            ..to_state(WakeState::Expired, reason)
                        },
                    )?;
                }
                FinishStep::Unsupported { reason } if is_idle_unreachable(reason) => {
                    // Not blocked for good: it is only that the window is open and idle.
                    let mut queue = Vec::new();
                    // Only what was not reported yet: the rest stays queued from an earlier try.
                    for m in tx.queued(handle)? {
                        if tx.mark_told(&format!("unreachable {handle} {}", m.id), now)? {
                            queue.push(m);
                        }
                    }
                    let (senders, asks) = senders_to_tell(&queue);
                    let text = format!(
                        "Not woken: {handle} is {reason}. The request stays in its queue."
                    );
                    for sender in senders {
                        notify_in(tx, sender, &text, now, &self.policy())?;
                    }
                    for ask in asks {
                        tx.mark_ask_told(ask, now)?;
                    }
                    tx.update_wake(id, to_state(WakeState::Expired, reason))?;
                }
                FinishStep::Unsupported { reason } => {
                    tx.set_wake_blocked(handle, Some(reason))?;
                    tell_senders(
                        tx,
                        handle,
                        &format!(
                            "[chappe] Not woken: session {handle} cannot be woken ({reason}). The request will be read at its next checkpoint."
                        ),
                        now,
                    )?;
                    tx.update_wake(id, to_state(WakeState::Expired, reason))?;
                }
            }
            Ok(Ok(Some(session.machine)))
        })?;
        // Best effort, after the commit: nothing that may fail is swallowed inside the
        // transaction (on PostgreSQL a failed statement would abort it).
        if let Some(machine) = reported {
            let outcome = outcome_label(&finish);
            self.metrics()
                .inc("chappe_wake_outcomes_total", &[("outcome", outcome)]);
            if let Err(e) = self.wakes().log_wake(&machine, outcome, now) {
                eprintln!("chappe-bus: wake log: {e}");
            }
        }
        Ok(())
    }
}

fn job(id: i64, session: &Session, waiting: &[InboxItem]) -> WakeJob {
    WakeJob {
        id,
        handle: session.handle.clone(),
        tool: session.tool.clone(),
        session_id: session.session_id.clone(),
        worktree: session.worktree.clone(),
        transcript: session.transcript.clone(),
        text: waiting
            .iter()
            .map(|i| i.rendered.as_str())
            .collect::<Vec<_>>()
            .join(SEPARATOR),
        message_ids: waiting.iter().map(|i| i.id).collect(),
    }
}

mod waiter;
pub use waiter::{WaitCall, Woken};

#[cfg(test)]
mod tests;
