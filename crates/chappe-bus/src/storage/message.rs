//! The messaging area: projects and their topics, the messages in them, their deliveries
//! to sessions (the queue), and the notes of the service. The decisions (who gets a
//! message, what a topic may be called, what an inbox hands over) stay in `chat.rs` and
//! `messaging/`; this is only what they read and write.

use crate::chat::{Message, TopicInfo};
use crate::message::Kind;
use crate::store::Result;

/// A message waiting in a session's queue, with what a wake decides on and hands over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueuedMessage {
    pub id: i64,
    pub kind: Kind,
    pub sender: String,
    /// The sender's session name when the message was sent.
    pub sender_name: Option<String>,
    /// `claude@host-a`, when the sender's record is still there.
    pub agent: Option<String>,
    pub project: String,
    pub topic: String,
    pub text: String,
    pub created_at: i64,
    pub reply_by: Option<i64>,
    /// An answer to an ask that was sent with `--wait`.
    pub answers_waiting_ask: bool,
}

/// What deciding on a new topic needs to know (see `chat::topic_refusal`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TopicFacts {
    pub project_exists: bool,
    /// A topic of that name is already in the project.
    pub exists: bool,
    /// Topics the creator made after the `since` it was asked about.
    pub created_lately: i64,
    /// Topics in the project.
    pub in_project: i64,
}

/// A new message as it is stored. Columns a kind of message does not use are `None`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NewRecord<'a> {
    pub project: &'a str,
    pub topic: &'a str,
    pub sender: &'a str,
    pub sender_name: Option<&'a str>,
    pub kind: Kind,
    pub text: &'a str,
    pub created_at: i64,
    pub target: Option<&'a str>,
    pub to_handle: Option<&'a str>,
    pub reply_by: Option<i64>,
    pub answers: Option<i64>,
    pub from_project: Option<&'a str>,
    pub wait: bool,
    pub reply_to: Option<i64>,
}

impl<'a> NewRecord<'a> {
    /// A message with only its place, sender, kind, text and time; the rest is empty.
    pub fn plain(
        project: &'a str,
        topic: &'a str,
        sender: &'a str,
        kind: Kind,
        text: &'a str,
        created_at: i64,
    ) -> NewRecord<'a> {
        NewRecord {
            project,
            topic,
            sender,
            sender_name: None,
            kind,
            text,
            created_at,
            target: None,
            to_handle: None,
            reply_by: None,
            answers: None,
            from_project: None,
            wait: false,
            reply_to: None,
        }
    }
}

/// Projects, topics, messages, deliveries and notes. A method called outside
/// [`crate::store::Store::atomic`] is its own transaction.
pub trait MessageStore {
    /// Makes sure the project exists, with its `general` and `events` topics.
    fn ensure_project(&self, project: &str) -> Result<()>;
    /// Every topic with its project, for the sidebar: the project `all` first, then by
    /// name; in a project `general` first, then by name. `unread` counts the messages of
    /// agents after the owner last read the topic.
    fn topics(&self) -> Result<Vec<(String, TopicInfo)>>;
    /// One topic, with how many messages it has (`unread` is 0).
    fn topic(&self, project: &str, name: &str) -> Result<Option<TopicInfo>>;
    /// What deciding on topic `name` in `project`, made by `created_by`, needs to know;
    /// `created_lately` counts that creator's topics made after `since`.
    fn topic_facts(
        &self,
        project: &str,
        name: &str,
        created_by: &str,
        since: i64,
    ) -> Result<TopicFacts>;
    /// Adds a topic.
    fn add_topic(
        &self,
        project: &str,
        name: &str,
        about: Option<&str>,
        created_by: &str,
        now: i64,
    ) -> Result<()>;
    /// The owner has read the topic up to its last message.
    fn mark_read(&self, project: &str, topic: &str) -> Result<()>;
    /// Stores a message; returns its id.
    fn add_message(&self, new: &NewRecord<'_>) -> Result<i64>;
    /// The project and topic of a message.
    fn message_place(&self, id: i64) -> Result<Option<(String, String)>>;
    /// The last `limit` messages of a topic, oldest first, leaving out archived threads.
    fn recent_messages(&self, project: &str, topic: &str, limit: usize) -> Result<Vec<Message>>;
    /// Queues message `id` for each of `handles`; a session that has it already keeps it.
    fn queue_message(&self, id: i64, handles: &[String]) -> Result<()>;
    /// The messages queued for the session, oldest first.
    fn queued(&self, handle: &str) -> Result<Vec<QueuedMessage>>;
    /// The messages queued for the sessions of `machine` that have not left, by handle,
    /// each handle's oldest first.
    fn queued_on(&self, machine: &str) -> Result<Vec<(String, QueuedMessage)>>;
    /// When the session was last delivered a message, if ever.
    fn last_delivered(&self, handle: &str) -> Result<Option<i64>>;
    /// Drops from the session's queue what nobody read in time, and returns to it a
    /// handover that was never acknowledged.
    fn expire_queue(&self, handle: &str, now: i64) -> Result<()>;
    /// [`MessageStore::expire_queue`] for every session at once; says how many
    /// deliveries changed.
    fn sweep_queue(&self, now: i64) -> Result<usize>;
    /// Closes the asks of the session whose time ran out unanswered, noting each, and
    /// takes the notes left for it, oldest first.
    fn take_notes(&self, handle: &str, now: i64) -> Result<Vec<String>>;
    /// Leaves a note of the service for the session.
    fn leave_note(&self, handle: &str, text: &str, now: i64) -> Result<()>;
    /// The sender of the ask has heard about it: its time running out says nothing more.
    fn mark_ask_told(&self, message_id: i64, now: i64) -> Result<()>;
    /// The queued messages `ids` of the session are delivered.
    fn mark_delivered(&self, handle: &str, ids: &[i64], now: i64) -> Result<()>;
    /// The messages `ids` of the session are handed to its waiter.
    fn hand_over(&self, handle: &str, ids: &[i64], now: i64) -> Result<()>;
    /// The handed messages `ids` of the session are delivered; says how many were.
    fn settle_handed(&self, handle: &str, ids: &[i64], now: i64) -> Result<usize>;
}

/// The methods of [`MessageStore`]; the contract suite checks each has a test.
#[cfg(test)]
pub(crate) const METHODS: &[&str] = &[
    "ensure_project",
    "topics",
    "topic",
    "topic_facts",
    "add_topic",
    "mark_read",
    "add_message",
    "message_place",
    "recent_messages",
    "queue_message",
    "queued",
    "queued_on",
    "last_delivered",
    "expire_queue",
    "sweep_queue",
    "take_notes",
    "leave_note",
    "mark_ask_told",
    "mark_delivered",
    "hand_over",
    "settle_handed",
];
