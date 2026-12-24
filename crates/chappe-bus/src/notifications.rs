//! What the owner has to look at: a short, closed list of critical conditions, derived from what
//! the service already stores. Ordinary messages, activity and collisions are not here, so the
//! list stays quiet (see docs/adr/0001).
//!
//! 1. an agent asked the owner something (`chappe owner`) and the owner has not written in that
//!    topic since;
//! 2. an ask was closed unanswered in the last day;
//! 3. the host daemon of a machine with live sessions stopped asking for work;
//! 4. an agent asks the owner to approve an action and nobody has decided yet.
//!
//! An item is "seen" once the owner opened the page while it was listed; the same condition coming
//! back has a new key, so it is new again.

use std::collections::HashSet;

#[cfg(test)]
use rusqlite::params;

use crate::dash::TestProjects;
use crate::i18n::{ru, t};
use crate::messaging::Approval;
use crate::storage::{ClosedAsk, OwnerQuestion, SilentHost, Tx};
use crate::store::{Result, Store};

/// A host that has not asked for work for this long, with sessions on its machine, is a problem.
const HOST_SILENT_SECS: i64 = 10 * 60;
const DAY: i64 = 86_400;
const SESSION_LIVE_SECS: i64 = 2 * 3600;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    /// Names the condition and its occasion; the same key is the same item.
    pub key: String,
    pub text: String,
    /// Where the page leads for it.
    pub link: String,
    pub at: i64,
    pub seen: bool,
}

/// What the conditions are derived from, as the store reads it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Facts {
    pub questions: Vec<OwnerQuestion>,
    pub closed: Vec<ClosedAsk>,
    pub silent_hosts: Vec<SilentHost>,
    /// The approval requests that wait for a decision.
    pub pending: Vec<Approval>,
}

/// Reads what the conditions at `now` are derived from.
fn facts(tx: &dyn Tx, now: i64, tests: &TestProjects) -> Result<Facts> {
    let mut facts = Facts {
        questions: tx.open_owner_questions(now - 7 * DAY)?,
        closed: tx.closed_asks(now - DAY)?,
        silent_hosts: tx.silent_hosts(now - HOST_SILENT_SECS, now - SESSION_LIVE_SECS)?,
        pending: tx.pending_approvals()?,
    };
    facts.questions.retain(|q| !tests.is_test(&q.project));
    facts.pending.retain(|a| !tests.is_test(&a.project));
    let mut real = Vec::new();
    for c in facts.closed {
        let project = tx.message_place(c.id)?.map(|p| p.0);
        if !project.is_some_and(|p| tests.is_test(&p)) {
            real.push(c);
        }
    }
    facts.closed = real;
    Ok(facts)
}

/// The critical conditions at `now`, newest first, each marked seen when its key is in `seen`.
pub(crate) fn notifications_of(
    facts: Facts,
    seen: &HashSet<String>,
    now: i64,
) -> Vec<Notification> {
    let mut out: Vec<Notification> = Vec::new();
    let mut item = |key: String, text: String, link: String, at: i64| {
        let seen = seen.contains(&key);
        out.push(Notification {
            key,
            text,
            link,
            at,
            seen,
        });
    };

    // 1. A question to the owner that is still open.
    for q in facts.questions {
        let first = q
            .text
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(120)
            .collect::<String>();
        item(
            format!("owner:{}", q.id),
            format!(
                "{} {} {}/{}: {first}",
                q.who,
                t("asks you in", "спрашивает тебя в"),
                q.project,
                q.topic
            ),
            format!("/m/{}", q.id),
            q.at,
        );
    }

    // 2. Asks closed unanswered.
    for c in facts.closed {
        item(
            format!("closed:{}", c.id),
            if ru() {
                format!(
                    "Вопрос #{} от {} к {} закрыт без ответа",
                    c.id, c.from, c.to
                )
            } else {
                format!(
                    "Request #{} of {} to {} was closed without an answer",
                    c.id, c.from, c.to
                )
            },
            format!("/m/{}", c.id),
            c.at,
        );
    }

    // 3. A host that went quiet while its machine has sessions.
    for h in facts.silent_hosts {
        item(
            format!("host:{}:{}", h.machine, h.last_poll),
            if ru() {
                format!(
                    "Служба на {} не отвечает с {} UTC: сессии там нельзя разбудить",
                    h.machine,
                    crate::message::format_hm(h.last_poll)
                )
            } else {
                format!(
                    "The host daemon of {} has not answered since {} UTC: sessions there cannot be woken",
                    h.machine,
                    crate::message::format_hm(h.last_poll)
                )
            },
            "/".to_string(),
            h.last_poll,
        );
    }

    // 4. Approval requests that wait for a decision.
    for a in facts.pending.into_iter().filter(|a| a.expires_at > now) {
        item(
            format!("approve:{}", a.id),
            format!(
                "{} {}: {} {}",
                a.handle,
                t("asks you to approve", "просит разрешить"),
                a.action,
                a.target
            ),
            format!("/t/{}", a.id),
            a.created_at,
        );
    }
    out.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.key.cmp(&b.key)));
    out
}

impl Store {
    /// The critical conditions now, newest first, each marked seen or new.
    pub fn notifications(&self, now: i64) -> Result<Vec<Notification>> {
        self.atomic(|tx| {
            crate::messaging::expire_approvals(tx, now)?;
            let facts = facts(tx, now, self.test_projects())?;
            Ok(notifications_of(facts, &tx.seen_keys()?, now))
        })
    }

    /// How many of them the owner has not seen.
    pub fn unseen_notifications(&self, now: i64) -> Result<i64> {
        Ok(self.notifications(now)?.iter().filter(|n| !n.seen).count() as i64)
    }

    /// The owner looked at these items: they are seen. Only what was shown is marked, so an item
    /// that appeared meanwhile stays new.
    pub fn mark_notifications_seen(&self, shown: &[Notification], now: i64) -> Result<()> {
        let keys: Vec<&str> = shown.iter().map(|n| n.key.as_str()).collect();
        self.atomic(|tx| {
            tx.mark_seen(&keys, now)?;
            // What was seen long ago and is not listed any more does not need a row.
            tx.forget_seen(now - 14 * DAY)
        })
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "tests seed and read rows directly (ADR 0004)"
)]
mod tests;
