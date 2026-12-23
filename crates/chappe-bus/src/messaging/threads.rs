//! Threads: a message and the replies to it. The owner writes free text to the sessions of the
//! thread; a session writes one line to the others. A thread is open, closed (takes no more
//! replies) or archived (left out of the feed); the state belongs to the first message, the root.
//!
//! The sessions of a thread are derived: the sender of the root, the handles the root was queued
//! for, and every session that replied. The owner is not one of them (it sees every thread on its
//! page); a steward or a session that left is skipped as a receiver.

use super::*;
use crate::message::is_service;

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
    /// The handles the root was queued for.
    pub queued: Vec<String>,
}

impl Thread {
    /// The handles that take part in the thread, the sender of the root first.
    pub fn participants(&self) -> Vec<String> {
        let repliers: Vec<String> = self.replies.iter().map(|m| m.sender.clone()).collect();
        participants(&self.root.sender, &self.queued, &repliers)
    }
}

/// The handles of a thread, each once, in the order they joined: the sender of the root, those
/// the root was queued for, then those who replied. The owner and the service itself are never one.
pub(super) fn participants(
    root_sender: &str,
    queued: &[String],
    repliers: &[String],
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let all = std::iter::once(root_sender).chain(queued.iter().chain(repliers).map(String::as_str));
    for handle in all {
        if handle != OWNER && !is_service(handle) && !out.iter().any(|h| h == handle) {
            out.push(handle.to_string());
        }
    }
    out
}

/// What a session's reply came to.
#[derive(Debug)]
pub struct Replied {
    pub id: i64,
    /// The first message of the thread.
    pub thread: i64,
    pub project: String,
    pub topic: String,
    /// The sessions that got it in their inbox.
    pub receivers: Vec<String>,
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
        queued: Vec::new(),
    })
}

/// Only an open thread takes replies.
fn ensure_open(thread: &Thread) -> Result<()> {
    if thread.state != ThreadState::Open {
        return Err(SendError::Unavailable(format!(
            "the thread of #{} is {}: open it to reply",
            thread.root.id,
            thread.state.as_str()
        )));
    }
    Ok(())
}

/// The thread that holds the message `id`, with who the root was queued for.
fn thread_in(tx: &dyn Tx, id: i64) -> crate::storage::Result<Option<Thread>> {
    let Some(root) = tx.thread_root(id)? else {
        return Ok(None);
    };
    let state = tx.thread_state(root)?;
    let Some(mut thread) = thread_of(root, tx.thread_messages(root, 500)?, state) else {
        return Ok(None);
    };
    thread.queued = tx.delivery_handles(root)?;
    Ok(Some(thread))
}

/// Of `handles`, the sessions that work now and are not stewards: the ones a reply can reach.
fn live_among(tx: &dyn Tx, handles: &[String], now: i64) -> crate::storage::Result<Vec<String>> {
    let mut out = Vec::new();
    for handle in handles {
        if tx
            .session(handle)?
            .is_some_and(|s| !s.steward && !s.ended(now))
        {
            out.push(handle.clone());
        }
    }
    Ok(out)
}

fn no_message(id: i64) -> SendError {
    SendError::Unavailable(format!("no message #{id}"))
}

impl Store {
    /// The thread that holds the message `id`, or none when there is no such message.
    pub fn thread(&self, id: i64) -> Result<Option<Thread>> {
        Ok(self.atomic(|tx| thread_in(&*tx, id))?)
    }

    /// Free text of the owner in the thread of a message. Like a direct message it reaches the
    /// sessions of the thread only (the author of the root first), and wakes the idle ones.
    pub fn owner_reply(&self, id: i64, text: &str, now: i64) -> Result<Dm> {
        let (thread, receivers) = self
            .atomic(|tx| {
                let Some(thread) = thread_in(&*tx, id)? else {
                    return Ok(None);
                };
                let live = live_among(&*tx, &thread.participants(), now)?;
                Ok(Some((thread, live)))
            })?
            .ok_or_else(|| no_message(id))?;
        ensure_open(&thread)?;
        if receivers.is_empty() {
            return Err(SendError::Unavailable(format!(
                "no session of the thread of #{} works now",
                thread.root.id
            )));
        }
        let root = &thread.root;
        self.owner_message(
            &receivers,
            &root.project,
            &root.topic,
            text,
            Some(root.id),
            now,
        )
    }

    /// One line of a session in the thread of message `id`, for the other sessions of it. It is
    /// stored and queued; nobody is woken, the others see it at their next inbox. Only a session
    /// of an open thread can write.
    pub fn thread_reply(
        &self,
        agent: &Agent,
        handle: &str,
        id: i64,
        text: &str,
        now: i64,
    ) -> Result<Replied> {
        let text =
            crate::message::clean_text(text).map_err(|e| SendError::Invalid(e.to_string()))?;
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        self.sending(|tx| {
            let me = owned_in(tx, agent, handle)??;
            if me.closed(now) {
                return Err(SessionError::Gone.into());
            }
            let thread = thread_in(tx, id)?.ok_or_else(|| no_message(id))?;
            ensure_open(&thread)?;
            let others: Vec<String> = thread
                .participants()
                .into_iter()
                .filter(|h| *h != me.handle)
                .collect();
            if me.steward || others.len() == thread.participants().len() {
                return Err(SendError::Unavailable(format!(
                    "{} is not in the thread of #{}: only its sessions reply",
                    me.handle, thread.root.id
                )));
            }
            if looks_like_secret(&text) {
                tx.add_rejection(&Rejection {
                    at: now,
                    sender: &me.handle,
                    project: &me.project,
                    kind: Kind::Announce,
                    reason: "secret",
                })?;
                return Err(SendError::Refused(
                    "the message looks like it holds a token or a private key and is not sent"
                        .into(),
                ));
            }
            let root = &thread.root;
            let receivers = live_among(tx, &others, now)?;
            let id = tx.add_message(&NewRecord {
                reply_to: Some(root.id),
                ..NewRecord::plain(
                    &root.project,
                    &root.topic,
                    &me.handle,
                    Kind::Announce,
                    &text,
                    now,
                )
            })?;
            tx.queue_message(id, &receivers)?;
            Ok(Replied {
                id,
                thread: root.id,
                project: root.project.clone(),
                topic: root.topic.clone(),
                receivers,
            })
        })
    }

    /// Opens, closes or archives the thread that holds the message `id`.
    pub fn set_thread_state(&self, id: i64, state: ThreadState, now: i64) -> Result<()> {
        self.sending(|tx| {
            let root = tx.thread_root(id)?.ok_or_else(|| no_message(id))?;
            Ok(tx.set_thread_state(root, state, now)?)
        })
    }
}

#[cfg(test)]
mod tests;
