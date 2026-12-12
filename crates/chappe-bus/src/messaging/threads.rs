//! Threads: a message and the replies of the owner to it. The owner writes free text to the
//! author of the message; only that session gets it. A thread is open, closed (takes no more
//! replies) or archived (left out of the feed); the state belongs to the first message, the root.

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

/// The thread of `root` from its messages (the root first, then the replies), or none
/// when the root is not among them.
fn thread_of(root: i64, mut all: Vec<Message>, state: ThreadState) -> Option<Thread> {
    if all.first().is_none_or(|m| m.id != root) {
        return None;
    }
    let root = all.remove(0);
    Some(Thread {
        root,
        replies: all,
        state,
    })
}

/// Who the owner's reply in `thread` goes to: the author of its first message, in the topic
/// of it. Only an open thread takes replies.
fn reply_target(thread: &Thread) -> Result<(&str, &str, &str, i64)> {
    if thread.state != ThreadState::Open {
        return Err(SendError::Unavailable(format!(
            "the thread of #{} is {}: open it to reply",
            thread.root.id,
            thread.state.as_str()
        )));
    }
    let root = &thread.root;
    Ok((&root.sender, &root.project, &root.topic, root.id))
}

impl Store {
    /// The thread that holds the message `id`, or none when there is no such message.
    pub fn thread(&self, id: i64) -> Result<Option<Thread>> {
        Ok(self.atomic(|tx| {
            let Some(root) = tx.thread_root(id)? else {
                return Ok(None);
            };
            let state = tx.thread_state(root)?;
            Ok(thread_of(root, tx.thread_messages(root, 500)?, state))
        })?)
    }

    /// Free text of the owner to the author of a message, in the thread of that message. Like a
    /// direct message it reaches that session only, and wakes it if it is idle.
    pub fn owner_reply(&self, id: i64, text: &str, now: i64) -> Result<Dm> {
        let thread = self
            .thread(id)?
            .ok_or_else(|| SendError::Unavailable(format!("no message #{id}")))?;
        let (author, project, topic, root) = reply_target(&thread)?;
        self.owner_message(author, project, topic, text, Some(root), now)
    }

    /// Opens, closes or archives the thread that holds the message `id`.
    pub fn set_thread_state(&self, id: i64, state: ThreadState, now: i64) -> Result<()> {
        self.sending(|tx| {
            let root = tx
                .thread_root(id)?
                .ok_or_else(|| SendError::Unavailable(format!("no message #{id}")))?;
            Ok(tx.set_thread_state(root, state, now)?)
        })
    }
}

#[cfg(test)]
mod tests;
