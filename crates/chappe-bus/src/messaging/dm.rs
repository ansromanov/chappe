//! The owner and one session: free text from the owner's page to a session, and the
//! conversation between them as the page shows it.
//!
//! The text is stored in the `general` topic of the session's project, addressed to its handle,
//! so it also shows in the topic's feed with its address; only that session gets it.

use super::*;

/// What the owner's message to a session came to.
#[derive(Debug)]
pub struct Dm {
    pub message: Message,
    /// Whether the session was woken to read it.
    pub wake: WakeOutcome,
}

/// The session a message of the owner goes to: one that works now and is not a steward.
fn dm_receiver(handle: &str, session: Option<Session>, now: i64) -> Result<Session> {
    session
        .filter(|s| !s.steward && !s.ended(now))
        .ok_or_else(|| SendError::Unavailable(format!("{handle} is not a session that works now")))
}

impl Store {
    /// Stores a message of the owner for one session and queues it for that session only. An
    /// idle session is woken like the receiver of an ask.
    pub fn owner_dm(&self, handle: &str, text: &str, now: i64) -> Result<Dm> {
        let project = self.registry().session(handle)?.map(|s| s.project);
        let project =
            project.ok_or_else(|| SendError::Unavailable(format!("no session {handle}")))?;
        self.owner_message(&[handle.to_string()], &project, GENERAL, text, None, now)
    }

    /// The message of the owner itself: stored in `topic` of `project`, addressed to the first
    /// of `handles` (a reply when `reply_to` is set), queued for each of them. The wake reported
    /// is the one of the first;
    /// every idle receiver is asked to be woken in the same transaction.
    pub(super) fn owner_message(
        &self,
        handles: &[String],
        project: &str,
        topic: &str,
        text: &str,
        reply_to: Option<i64>,
        now: i64,
    ) -> Result<Dm> {
        let text =
            crate::message::clean_text(text).map_err(|e| SendError::Invalid(e.to_string()))?;
        let handle = handles
            .first()
            .ok_or_else(|| SendError::Unavailable("nobody to send to".into()))?;
        let policy = self.policy();
        let (id, wake) = self.sending(|tx| {
            let mut sessions = Vec::new();
            for h in handles {
                sessions.push(dm_receiver(h, tx.session(h)?, now)?);
            }
            let id = tx.add_message(&NewRecord {
                target: Some(handle),
                to_handle: Some(handle),
                reply_to,
                ..NewRecord::plain(project, topic, OWNER, Kind::Announce, &text, now)
            })?;
            tx.queue_message(id, handles)?;
            let mut first = None;
            for session in &sessions {
                let wake = decide_wake_in(tx, session, now, false, false, &policy)?;
                first.get_or_insert(wake);
            }
            Ok((id, first.expect("at least one receiver")))
        })?;
        Ok(Dm {
            message: Message {
                id,
                project: project.to_string(),
                topic: topic.to_string(),
                sender: OWNER.to_string(),
                sender_name: None,
                kind: Kind::Announce,
                text,
                created_at: now,
                target: Some(handle.clone()),
                ask: None,
                answers: None,
                reply_to,
                to_handle: Some(handle.clone()),
                route: None,
                meant_for: None,
            },
            wake,
        })
    }

    /// Queues message `id` again for the sessions that have not read it and wakes the idle
    /// ones; says for how many.
    pub fn owner_redeliver(&self, id: i64, now: i64) -> Result<usize> {
        let policy = self.policy();
        self.sending(|tx| {
            let handles = tx.requeue(id, now)?;
            for handle in &handles {
                if let Some(session) = tx.session(handle)?.filter(|s| !s.ended(now)) {
                    decide_wake_in(tx, &session, now, false, false, &policy)?;
                }
            }
            Ok(handles.len())
        })
    }

    /// The last `limit` messages between the owner and the session, oldest first: what the owner
    /// wrote to it and what it wrote to the owner.
    pub fn dm_messages(&self, handle: &str, limit: usize) -> Result<Vec<Message>> {
        Ok(self.messages().dm_messages(handle, limit)?)
    }

    /// The last `limit` messages the session wrote, in any topic, and the owner's to it,
    /// oldest first: the feed of the session's page.
    pub fn session_messages(&self, handle: &str, limit: usize) -> Result<Vec<Message>> {
        Ok(self.messages().session_messages(handle, limit)?)
    }
}

#[cfg(test)]
mod tests;
