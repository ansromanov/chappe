//! Threads: a message and the replies of the owner to it. The owner writes free text to the
//! author of the message; only that session gets it. A thread is open, closed (takes no more
//! replies) or archived (left out of the feed); the state belongs to the first message, the root.

use rusqlite::{Connection, OptionalExtension, params};

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadState {
    Open,
    Closed,
    Archived,
}

impl ThreadState {
    pub fn as_str(self) -> &'static str {
        match self {
            ThreadState::Open => "open",
            ThreadState::Closed => "closed",
            ThreadState::Archived => "archived",
        }
    }

    pub fn parse(s: &str) -> Option<ThreadState> {
        match s {
            "open" => Some(ThreadState::Open),
            "closed" => Some(ThreadState::Closed),
            "archived" => Some(ThreadState::Archived),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub struct Thread {
    pub root: Message,
    /// The replies, oldest first.
    pub replies: Vec<Message>,
    pub state: ThreadState,
}

/// The first message of the thread that holds `id`.
fn root_of(conn: &Connection, id: i64) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT COALESCE(reply_to, id) FROM messages WHERE id = ?1",
        [id],
        |r| r.get(0),
    )
    .optional()
}

fn state_of(conn: &Connection, root: i64) -> rusqlite::Result<ThreadState> {
    let s: Option<String> = conn
        .query_row(
            "SELECT state FROM threads WHERE root_id = ?1",
            [root],
            |r| r.get(0),
        )
        .optional()?;
    Ok(s.as_deref()
        .and_then(ThreadState::parse)
        .unwrap_or(ThreadState::Open))
}

impl Store {
    /// The thread that holds the message `id`, or none when there is no such message.
    pub fn thread(&self, id: i64) -> Result<Option<Thread>> {
        let (root_id, state) = {
            let conn = self.conn();
            let Some(root_id) = root_of(&conn, id)? else {
                return Ok(None);
            };
            (root_id, state_of(&conn, root_id)?)
        };
        let mut all = self
            .messages_where("id = ?1 OR reply_to = ?1", &[&root_id], 500)
            .map_err(SendError::Store)?;
        if all.is_empty() || all[0].id != root_id {
            return Ok(None);
        }
        let root = all.remove(0);
        Ok(Some(Thread {
            root,
            replies: all,
            state,
        }))
    }

    /// Free text of the owner to the author of a message, in the thread of that message. Like a
    /// direct message it reaches that session only, and wakes it if it is idle.
    pub fn owner_reply(&self, id: i64, text: &str, now: i64) -> Result<Dm> {
        let thread = self
            .thread(id)?
            .ok_or_else(|| SendError::Unavailable(format!("no message #{id}")))?;
        if thread.state != ThreadState::Open {
            return Err(SendError::Unavailable(format!(
                "the thread of #{} is {}: open it to reply",
                thread.root.id,
                thread.state.as_str()
            )));
        }
        let author = thread.root.sender.clone();
        self.owner_message(
            &author,
            &thread.root.project,
            &thread.root.topic,
            text,
            Some(thread.root.id),
            now,
        )
    }

    /// Opens, closes or archives the thread that holds the message `id`.
    pub fn set_thread_state(&self, id: i64, state: ThreadState, now: i64) -> Result<()> {
        let conn = self.conn();
        let root = root_of(&conn, id)?
            .ok_or_else(|| SendError::Unavailable(format!("no message #{id}")))?;
        if state == ThreadState::Open {
            conn.execute("DELETE FROM threads WHERE root_id = ?1", [root])?;
        } else {
            conn.execute(
                "INSERT INTO threads (root_id, state, at) VALUES (?1, ?2, ?3)
                 ON CONFLICT (root_id) DO UPDATE SET state = excluded.state, at = excluded.at",
                params![root, state.as_str(), now],
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
