//! The waiter: a hook of the session itself (Claude Code's `asyncRewake`) that
//! starts when a turn ends and asks the service, again and again, whether
//! something should wake the session. It needs no second process and works for a
//! session open in a terminal, where the host daemon must not resume it.
//!
//! The same rules as for the host daemon apply: only an ask (or the answer to an
//! ask sent with `--wait`) wakes, at most the wake budget an hour (an answer is exempt),
//! and only a session that is idle. The first call of a waiter marks the session
//! idle (its turn has just ended); a checkpoint of the session (the inbox read by
//! its hooks) moves `last_seen` past that, and the session is working again.

use super::*;

/// A waiter that asked within this long is alive (it asks at least every 25 s);
/// after that an ask is handed to the host daemon.
pub const WAITER_ALIVE: i64 = 45;

/// Which call of a waiter this is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitCall {
    /// The first call of a waiter: the session's turn has just ended.
    Start,
    /// A later request of the same waiter: it is still alive.
    Poll,
    /// Another look within the same request: nothing is written about the waiter.
    Again,
}

/// What the waiter of an idle session hands to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Woken {
    /// The waiting messages, each under its fixed header.
    pub text: String,
    pub message_ids: Vec<i64>,
    /// `msg:<project>/<topic>` of the delivered messages, for the open pages.
    pub topics: Vec<String>,
}

impl Store {
    /// The hook has printed what the waiter handed over: now it is delivered.
    /// Returns how many messages that settled; an unknown or repeated id counts none.
    pub fn ack_handed(
        &self,
        agent: &Agent,
        handle: &str,
        message_ids: &[i64],
        now: i64,
    ) -> Result<usize, SessionError> {
        self.atomically(|tx| {
            let me = match owned_in(tx, agent, handle)? {
                Ok(me) => me,
                Err(e) => return Ok(Err(e)),
            };
            if me.closed(now) {
                return Ok(Err(SessionError::Gone));
            }
            Ok(Ok(tx.settle_handed(handle, message_ids, now)?))
        })
    }

    /// One question of the waiter of `handle`: is there something to wake the
    /// session with? See [`WaitCall`]. The messages are handed over (delivered once
    /// the hook acknowledges them, see [`Store::ack_handed`]) and the wake is counted.
    pub fn wait_for_wake(
        &self,
        agent: &Agent,
        handle: &str,
        call: WaitCall,
        now: i64,
    ) -> Result<Option<Woken>, SessionError> {
        let woken: Option<Woken> = self.atomically(|tx| {
            let me = match owned_in(tx, agent, handle)? {
                Ok(me) => me,
                Err(e) => return Ok(Err(e)),
            };
            if me.closed(now) {
                return Ok(Err(SessionError::Gone));
            }
            match call {
                WaitCall::Start => tx.waiter_started(handle, now)?,
                WaitCall::Poll => tx.waiter_polled(handle, now)?,
                WaitCall::Again => {}
            }
            if live_waiter_idle(tx.waiter(handle)?, now) != Some(true) {
                return Ok(Ok(None));
            }
            expire_wakes_in(tx, now)?;
            tx.expire_queue(handle, now)?;
            let queue = tx.queued(handle)?;
            if !wake_worthy(&queue, now) {
                return Ok(Ok(None));
            }
            // A wake the host is carrying out right now is left to it; one it was
            // asked for and has not taken yet, the waiter does.
            let open = tx.open_wake(handle)?;
            let step = waiter_step(
                open.as_ref(),
                tx.wakes_since(handle, now - WAKES_WINDOW)?,
                self.policy()
                    .get(&me.project, crate::policy::WAKES_PER_HOUR),
                answer_waiting(&queue, now),
            );
            match step {
                WaiterStep::LeaveToHost | WaiterStep::Limit => return Ok(Ok(None)),
                WaiterStep::TakeOver(id) => {
                    tx.update_wake(id, to_state(WakeState::Done, "by its waiter"))?;
                }
                WaiterStep::Record => {
                    tx.add_wake(handle, WakeState::Done, Some("by its waiter"), now)?;
                }
            }
            let notes = tx.take_notes(handle, now)?;
            let waiting = rendered(&tx.queued(handle)?);
            let message_ids: Vec<i64> = waiting.iter().map(|i| i.id).collect();
            tx.hand_over(handle, &message_ids, now)?;
            tx.end_idle(handle)?;
            Ok(Ok(Some(Woken {
                text: notes
                    .iter()
                    .map(String::as_str)
                    .chain(waiting.iter().map(|i| i.rendered.as_str()))
                    .collect::<Vec<_>>()
                    .join(SEPARATOR),
                topics: topics_of(&waiting),
                message_ids,
            })))
        })?;
        // Best effort, after the commit, like the host daemon's reports.
        if woken.is_some()
            && let Err(e) = self.wakes().log_wake(&agent.machine, "listener", now)
        {
            eprintln!("chappe-bus: wake log: {e}");
        }
        Ok(woken)
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "tests seed and read rows directly (ADR 0004)"
)]
mod tests;
