//! Follow-ups under a steward's notice: lines the service writes into the notice's thread
//! when something happens to its pull request (a session takes it, the owner gets it after
//! all, a new head is pushed, it is merged or closed). They are stored only: nobody is queued
//! and nobody is woken; the thread page and the channel show them under the notice.
//!
//! Only the latest open notice of a pull request gets them, and each line once.

use super::*;
use crate::message::CHAPPE;

/// What happened to a pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PullEvent {
    /// A session took the offered notice `notice`; `by` is its label.
    Taken {
        notice: i64,
        by: String,
    },
    /// The offered notice `notice` went to the owner after all.
    Returned {
        notice: i64,
        why: FallbackReason,
    },
    /// A new head was pushed to the branch of the pull request.
    Pushed {
        head: String,
        by: String,
    },
    Merged,
    Closed,
}

/// A notice of a pull request whose thread is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenNotice {
    pub id: i64,
    /// The head commit the notice was about, lowercase hex.
    pub head: String,
}

/// A line to write under the notice `notice`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FollowUp {
    pub notice: i64,
    pub text: String,
}

/// The line `event` earns under the latest of `notices` (oldest first), or none.
pub fn decide(event: &PullEvent, notices: &[OpenNotice]) -> Option<FollowUp> {
    let latest = notices.last()?;
    let text = match event {
        PullEvent::Taken { notice, by } if *notice == latest.id => format!("{by} takes it"),
        PullEvent::Returned { notice, why } if *notice == latest.id => match why {
            FallbackReason::NobodyTook => "nobody took it; given to the owner".to_string(),
            FallbackReason::TakerSilent => {
                "the session that took it went silent; given to the owner".to_string()
            }
        },
        PullEvent::Pushed { head, by } if !head.eq_ignore_ascii_case(&latest.head) => {
            let short: String = head.chars().take(7).collect();
            format!("new head {} by {by}", short.to_ascii_lowercase())
        }
        PullEvent::Merged => "merged".to_string(),
        PullEvent::Closed => "closed".to_string(),
        _ => return None,
    };
    Some(FollowUp {
        notice: latest.id,
        text,
    })
}

/// How long ago a session was seen to count as the one working on a pushed branch.
const BRANCH_SEEN_SECS: i64 = DAY;

/// Name and handle of a session, or its handle alone.
pub(super) fn session_label(s: &Session) -> String {
    match &s.name {
        Some(name) => format!("{name} ({})", s.handle),
        None => s.handle.clone(),
    }
}

/// Who pushed to `branch` of the project: the session working on it (the most recently seen),
/// else the `author` the forge names.
pub(crate) fn pushed_by(
    tx: &dyn Tx,
    project: &str,
    branch: Option<&str>,
    author: &str,
    now: i64,
) -> crate::store::Result<String> {
    let Some(branch) = branch else {
        return Ok(author.to_string());
    };
    let mut sessions = tx.branch_sessions(project, branch, now - BRANCH_SEEN_SECS)?;
    sessions.sort_by_key(|s| Reverse(s.last_seen));
    Ok(sessions.first().map_or(author.to_string(), session_label))
}

/// Writes what `event` earns under the latest open notice of `pull` (`owner/repo#7`), once:
/// stored under the notice, queued for nobody. Returns the topic that got a line, as
/// `msg:<project>/<topic>`.
pub(crate) fn follow_up_in(
    tx: &dyn Tx,
    pull: &str,
    event: &PullEvent,
    now: i64,
) -> crate::store::Result<Option<String>> {
    let mut open = Vec::new();
    for (id, head) in tx.steward_notices_of(pull)? {
        if tx.thread_state(id)? == ThreadState::Open {
            open.push(OpenNotice { id, head });
        }
    }
    let Some(FollowUp { notice, text }) = decide(event, &open) else {
        return Ok(None);
    };
    let said = tx
        .thread_messages(notice, 500)?
        .iter()
        .any(|m| m.sender == CHAPPE && m.text == text);
    let Some((project, topic)) = tx.message_place(notice)?.filter(|_| !said) else {
        return Ok(None);
    };
    tx.add_message(&NewRecord {
        reply_to: Some(notice),
        ..NewRecord::plain(&project, &topic, CHAPPE, Kind::Notice, &text, now)
    })?;
    Ok(Some(format!("msg:{project}/{topic}")))
}

/// [`follow_up_in`] for pull request `number` of `repo` (`owner/name`) as a forge names it.
pub(crate) fn pull_follow_up_in(
    tx: &dyn Tx,
    repo: &str,
    number: i64,
    event: &PullEvent,
    now: i64,
) -> crate::store::Result<Option<String>> {
    match super::steward::canonical_pull(&format!("{repo}#{number}")) {
        Some(pull) => follow_up_in(tx, &pull, event, now),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests;
