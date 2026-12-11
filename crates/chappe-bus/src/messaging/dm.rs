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

impl Store {
    /// Stores a message of the owner for one session and queues it for that session only. An
    /// idle session is woken like the receiver of an ask.
    pub fn owner_dm(&self, handle: &str, text: &str, now: i64) -> Result<Dm> {
        let project = {
            let conn = self.conn();
            load(&conn, handle)?.map(|s| s.project)
        };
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
        let conn = self.conn();
        let session = load(&conn, handle)?
            .filter(|s| !s.steward && !s.ended(now))
            .ok_or_else(|| {
                SendError::Unavailable(format!("{handle} is not a session that works now"))
            })?;
        conn.execute(
            "INSERT INTO messages (project, topic, sender, kind, text, created_at, target, to_handle, reply_to)
             VALUES (?1, ?2, ?3, 'announce', ?4, ?5, ?6, ?6, ?7)",
            params![project, topic, OWNER, text, now, handle, reply_to],
        )?;
        let id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO deliveries (message_id, handle, state) VALUES (?1, ?2, 'queued')",
            params![id, handle],
        )?;
        let wake = decide_wake(&conn, &session, now, false)?;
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
        self.messages_where(
            "(sender = ?1 AND target = 'owner') OR (sender = 'owner' AND to_handle = ?1)",
            &[&handle],
            limit,
        )
        .map_err(SendError::Store)
    }
}

#[cfg(test)]
mod tests;
