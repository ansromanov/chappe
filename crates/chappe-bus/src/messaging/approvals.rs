//! Approval requests: an agent asks the owner to allow one sensitive action. The card is a
//! message of kind `approve`; the owner decides on its thread page. The answer reaches the agent
//! as a message of the owner in the thread of the card. An approval is a signal, not a credential:
//! chappe executes nothing. It names one action, one target and one commit, and is used once.

use super::compose::Fields;
use super::*;
use crate::storage::{ApprovalCounts, NewApproval, NewRecord, Tx};

/// The closed list of actions an agent can ask about.
pub const APPROVE_ACTIONS: [&str; 8] = [
    "merge",
    "release",
    "deploy",
    "delete",
    "settings",
    "spend",
    "force-push",
    "other",
];
/// How long a request lives when `--by` is not given.
pub const APPROVE_DEFAULT_SECS: i64 = 3600;
/// Pending requests of one session at a time, and requests in an hour.
pub const MAX_PENDING_APPROVALS: i64 = 2;
pub const MAX_APPROVALS_PER_HOUR: i64 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalState {
    Pending,
    Approved,
    Denied,
    Expired,
}

impl ApprovalState {
    pub fn as_str(self) -> &'static str {
        match self {
            ApprovalState::Pending => "pending",
            ApprovalState::Approved => "approved",
            ApprovalState::Denied => "denied",
            ApprovalState::Expired => "expired",
        }
    }

    pub(crate) fn parse(s: &str) -> ApprovalState {
        match s {
            "approved" => ApprovalState::Approved,
            "denied" => ApprovalState::Denied,
            "expired" => ApprovalState::Expired,
            _ => ApprovalState::Pending,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Approval {
    /// The id of the card (a message).
    pub id: i64,
    pub handle: String,
    pub project: String,
    pub action: String,
    pub target: String,
    /// The commit the approval is bound to, when the agent gave one.
    pub head: Option<String>,
    pub state: ApprovalState,
    pub created_at: i64,
    pub expires_at: i64,
}

impl Approval {
    /// What the approval is for, on one line.
    pub fn summary(&self) -> String {
        match &self.head {
            Some(h) => format!("{} {} at {h}", self.action, self.target),
            None => format!("{} {}", self.action, self.target),
        }
    }
}

/// The budget of a session: two pending requests, six in an hour.
pub(super) fn approvals_refusal(counts: ApprovalCounts) -> Option<(&'static str, String)> {
    if counts.pending >= MAX_PENDING_APPROVALS {
        return Some((
            "approvals-pending",
            format!(
                "budget: {MAX_PENDING_APPROVALS} approval requests may wait at once; wait for a decision"
            ),
        ));
    }
    if counts.lately >= MAX_APPROVALS_PER_HOUR {
        return Some((
            "approvals-hour",
            format!("budget: {MAX_APPROVALS_PER_HOUR} approval requests per hour per session"),
        ));
    }
    None
}

/// The request of the card `id`, as it is stored.
pub(super) fn new_approval<'a>(
    me: &'a Session,
    f: &'a Fields,
    id: i64,
    expires_at: i64,
    now: i64,
) -> NewApproval<'a> {
    NewApproval {
        id,
        handle: &me.handle,
        project: &me.project,
        action: f.action.as_deref().unwrap_or_default(),
        target: f.target.as_deref().unwrap_or_default(),
        head: f.head.as_deref(),
        created_at: now,
        expires_at,
    }
}

/// The message of the owner that tells the agent how its request ended.
fn answer_text(a: &Approval, state: ApprovalState) -> String {
    let verdict = match state {
        ApprovalState::Approved => "APPROVED",
        ApprovalState::Denied => "DENIED",
        _ => "EXPIRED, which counts as denied",
    };
    let mut text = format!(
        "Your approval request #{}: {verdict}. It was for {}.",
        a.id,
        a.summary()
    );
    if state == ApprovalState::Approved {
        text.push_str(
            " This holds for that action, target and commit only, once; if the commit changed, ask again.",
        );
    }
    text
}

/// Writes the answer into the thread of the card and queues it for the agent. Returns the id,
/// or none when the card is gone.
fn tell_agent(
    tx: &dyn Tx,
    a: &Approval,
    state: ApprovalState,
    now: i64,
) -> crate::store::Result<Option<i64>> {
    let Some((_, topic)) = tx.message_place(a.id)? else {
        return Ok(None);
    };
    let text = answer_text(a, state);
    let id = tx.add_message(&NewRecord {
        target: Some(&a.handle),
        to_handle: Some(&a.handle),
        reply_to: Some(a.id),
        ..NewRecord::plain(&a.project, &topic, OWNER, Kind::Announce, &text, now)
    })?;
    tx.queue_message(id, std::slice::from_ref(&a.handle))?;
    Ok(Some(id))
}

/// Requests whose time has passed are denied, and the agents are told.
pub(crate) fn expire_approvals(tx: &dyn Tx, now: i64) -> crate::store::Result<()> {
    for a in tx.due_approvals(now)? {
        tx.set_approval_state(a.id, ApprovalState::Expired, now)?;
        tell_agent(tx, &a, ApprovalState::Expired, now)?;
    }
    Ok(())
}

/// The state the owner's decision gives a request, or none when it was decided or has expired
/// already: a decision is final.
fn decision(a: &Approval, approve: bool) -> Option<ApprovalState> {
    (a.state == ApprovalState::Pending).then_some(if approve {
        ApprovalState::Approved
    } else {
        ApprovalState::Denied
    })
}

impl Store {
    pub fn approval(&self, id: i64, now: i64) -> Result<Option<Approval>> {
        Ok(self.atomic(|tx| {
            expire_approvals(tx, now)?;
            tx.approval(id)
        })?)
    }

    /// The requests that wait for the owner, oldest first.
    pub fn pending_approvals(&self, now: i64) -> Result<Vec<Approval>> {
        Ok(self.atomic(|tx| {
            expire_approvals(tx, now)?;
            tx.pending_approvals()
        })?)
    }

    /// The owner decides. A decision is final: on a request that was decided or has expired this
    /// changes nothing and returns it as it is. The agent gets the answer in the thread of the
    /// card, and an idle one is woken like the receiver of an ask.
    pub fn decide_approval(&self, id: i64, approve: bool, now: i64) -> Result<Option<Approval>> {
        let decided = self.atomic(|tx| {
            expire_approvals(tx, now)?;
            let Some(mut a) = tx.approval(id)? else {
                return Ok(None);
            };
            let Some(state) = decision(&a, approve) else {
                return Ok(Some((a, None)));
            };
            tx.set_approval_state(id, state, now)?;
            a.state = state;
            let topic = tx.message_place(id)?.map(|(_, topic)| topic);
            Ok(Some((a, topic)))
        })?;
        let Some((decided, topic)) = decided else {
            return Ok(None);
        };
        // After the commit, with the same writer as for a reply: stored, queued, and an idle
        // session is woken. An agent that has left does not stop the decision from standing.
        if let Some(topic) = topic {
            let text = answer_text(&decided, decided.state);
            match self.owner_message(
                std::slice::from_ref(&decided.handle),
                &decided.project,
                &topic,
                &text,
                Some(id),
                now,
            ) {
                Ok(_) | Err(SendError::Unavailable(_)) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(Some(decided))
    }
}

#[cfg(test)]
mod tests;
