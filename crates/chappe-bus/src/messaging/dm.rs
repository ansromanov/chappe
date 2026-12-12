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
        self.owner_message(handle, &project, GENERAL, text, None, now)
    }

    /// The message of the owner itself: stored in `topic` of `project`, addressed to `handle`
    /// (a reply when `reply_to` is set), queued for that session only.
    pub(super) fn owner_message(
        &self,
        handle: &str,
        project: &str,
        topic: &str,
        text: &str,
        reply_to: Option<i64>,
        now: i64,
    ) -> Result<Dm> {
        let text =
            crate::message::clean_text(text).map_err(|e| SendError::Invalid(e.to_string()))?;
        let (id, wake) = self.sending(|tx| {
            let session = dm_receiver(handle, tx.session(handle)?, now)?;
            let id = tx.add_message(&NewRecord {
                target: Some(handle),
                to_handle: Some(handle),
                reply_to,
                ..NewRecord::plain(project, topic, OWNER, Kind::Announce, &text, now)
            })?;
            tx.queue_message(id, &[handle.to_string()])?;
            Ok((id, decide_wake_in(tx, &session, now, false)?))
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
                target: Some(handle.to_string()),
                ask: None,
                answers: None,
                reply_to,
            },
            wake,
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
