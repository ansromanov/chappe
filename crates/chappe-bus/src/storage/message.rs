//! The messaging area: projects and their topics, the messages in them, their deliveries
//! to sessions (the queue), and the notes of the service. The decisions (who gets a
//! message, what a topic may be called, what an inbox hands over) stay in `chat.rs` and
//! `messaging/`; this is only what they read and write.

use crate::chat::{Message, TopicInfo};
use crate::message::Kind;
use crate::messaging::ThreadState;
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
    /// A steward's notice offered to the developers that nobody took and that did not fall
    /// back to the owner yet.
    pub open_offer: bool,
    /// A notice of the service the receiver asked for (a granted lease, a watched pull request,
    /// a quiet request): it wakes, outside the budget.
    pub wakes: bool,
    /// Sent with `--queue`: kept for later even if the receiver is closed.
    pub kept: bool,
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
    /// For a message to a branch: where it went (`BranchRoute::as_str`), decided at send time.
    pub route: Option<&'a str>,
    /// For a message to a branch: the address it was meant for (`branch:<project>/<branch>`).
    pub meant_for: Option<&'a str>,
    /// See [`QueuedMessage::wakes`].
    pub wakes: bool,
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
            route: None,
            meant_for: None,
            wakes: false,
        }
    }
}

/// An ask, as an answer to it needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskRecord {
    pub kind: Kind,
    pub sender: String,
    pub to_handle: Option<String>,
    pub project: String,
    pub topic: String,
    pub reply_by: Option<i64>,
    /// The ask was sent with `--wait`.
    pub wait: bool,
    /// Some message answers it already.
    pub answered: bool,
}

/// What the budgets of a new message count (see `messaging::budget_refusal`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BudgetQuery<'a> {
    pub sender: &'a str,
    pub target: &'a str,
    pub text: &'a str,
    /// Where the message goes.
    pub project: &'a str,
    pub topic: &'a str,
    /// The same text to the same target after this is a duplicate.
    pub duplicate_since: i64,
    /// The start of the hour and of the day the budgets count in.
    pub hour_since: i64,
    pub day_since: i64,
}

/// What the budgets of a new message found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BudgetFacts {
    /// The sender sent the same text to the same target lately.
    pub duplicate: bool,
    /// Messages of the sender in the hour other than answers, and when the oldest of them was
    /// sent.
    pub sent_in_hour: i64,
    pub oldest_in_hour: Option<i64>,
    /// Asks of the sender in the hour.
    pub asks_in_hour: i64,
    /// Announcements of the sender in the topic in the day.
    pub announced_in_day: i64,
}

/// A refused message, for the noise numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rejection<'a> {
    pub at: i64,
    pub sender: &'a str,
    /// The sender's project.
    pub project: &'a str,
    pub kind: Kind,
    /// The short code of the budget or rule.
    pub reason: &'a str,
}

/// The key of a steward's notice: the bot, the pull request, its head and the reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StewardNotice<'a> {
    pub agent: &'a str,
    pub pull: &'a str,
    pub head: &'a str,
    pub reason: &'a str,
}

/// What the budget of a steward found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StewardFacts {
    /// When a notice with this key was sent, if ever.
    pub told_at: Option<i64>,
    /// Notices of the bot since the start of the hour.
    pub in_hour: i64,
}

/// An earlier ask and the text of its answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnsweredAsk {
    pub id: i64,
    pub question: String,
    pub answer: String,
}

/// The messages of agents of one project (by the sender's project) since a time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SentCounts {
    pub project: String,
    pub sent: i64,
    pub asks: i64,
    /// Of the asks, those that have an answer.
    pub answered: i64,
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
    /// Queues for `handle`, who now holds `role`, the messages addressed to `@role` that no
    /// session was given and that are younger than the queue's lifetime, from other senders. With
    /// `project`, only those of that project; a role that serves every project passes none.
    fn queue_role_messages(
        &self,
        handle: &str,
        project: Option<&str>,
        role: &str,
        now: i64,
    ) -> Result<()>;
    /// The handles message `id` was queued for, delivered or not, by handle.
    fn delivery_handles(&self, id: i64) -> Result<Vec<String>>;
    /// The messages queued for the session, oldest first.
    fn queued(&self, handle: &str) -> Result<Vec<QueuedMessage>>;
    /// The messages queued for the sessions of `machine`, left ones included, by handle,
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
    /// Takes these messages out of the session's queue: it will not get them.
    fn drop_queued(&self, handle: &str, message_ids: &[i64]) -> Result<()>;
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
    /// Whether the topic is in the project.
    fn topic_exists(&self, project: &str, topic: &str) -> Result<bool>;
    /// Whether the project exists.
    fn project_exists(&self, project: &str) -> Result<bool>;
    /// The message `id`, as an answer to it needs it.
    fn ask_record(&self, id: i64) -> Result<Option<AskRecord>>;
    /// What the budgets of a new message count.
    fn budget_facts(&self, q: &BudgetQuery<'_>) -> Result<BudgetFacts>;
    /// Notes a refused message.
    fn add_rejection(&self, r: &Rejection<'_>) -> Result<()>;
    /// What the budget of a steward needs to know about `notice`; `in_hour` counts the
    /// bot's notices after `since`.
    fn steward_facts(&self, notice: &StewardNotice<'_>, since: i64) -> Result<StewardFacts>;
    /// The steward's notices about `pull` (`owner/repo#7`, lowercase): the message and the head
    /// commit of each, oldest first.
    fn steward_notices_of(&self, pull: &str) -> Result<Vec<(i64, String)>>;
    /// Uses up the key of a steward's notice, sent as message `message_id`.
    fn record_steward_notice(
        &self,
        notice: &StewardNotice<'_>,
        message_id: i64,
        now: i64,
    ) -> Result<()>;
    /// Asks sent after `since` that have an answer, newest first, at most 300.
    fn answered_asks(&self, since: i64) -> Result<Vec<AnsweredAsk>>;
    /// For each ask of an agent sent after `since`: seconds to its first answer, or none.
    fn answer_times(&self, since: i64) -> Result<Vec<Option<i64>>>;
    /// The messages of agents after `since`, by the sender's project.
    fn sent_counts(&self, since: i64) -> Result<Vec<SentCounts>>;
    /// The refused messages after `since`, by the sender's project.
    fn rejection_counts(&self, since: i64) -> Result<Vec<(String, i64)>>;
    /// The last `limit` messages between the owner and the session, oldest first.
    fn dm_messages(&self, handle: &str, limit: usize) -> Result<Vec<Message>>;
    /// The last `limit` messages the session wrote, anywhere, and the owner's to it, oldest
    /// first.
    fn session_messages(&self, handle: &str, limit: usize) -> Result<Vec<Message>>;
    /// Ask `id` sent by `handle`, if it is still stored.
    fn sent_ask(&self, handle: &str, id: i64) -> Result<Option<Message>>;
    /// The first message of the thread that holds message `id`.
    fn thread_root(&self, id: i64) -> Result<Option<i64>>;
    /// The state of the thread that starts with `root`.
    fn thread_state(&self, root: i64) -> Result<ThreadState>;
    /// The last `limit` messages of the thread that starts with `root` (the root and the
    /// replies to it), oldest first.
    fn thread_messages(&self, root: i64, limit: usize) -> Result<Vec<Message>>;
    /// Sets the state of the thread that starts with `root`.
    fn set_thread_state(&self, root: i64, state: ThreadState, now: i64) -> Result<()>;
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
    "queue_role_messages",
    "delivery_handles",
    "queued",
    "queued_on",
    "last_delivered",
    "expire_queue",
    "sweep_queue",
    "drop_queued",
    "take_notes",
    "leave_note",
    "mark_ask_told",
    "mark_delivered",
    "hand_over",
    "settle_handed",
    "topic_exists",
    "project_exists",
    "ask_record",
    "budget_facts",
    "add_rejection",
    "steward_facts",
    "steward_notices_of",
    "record_steward_notice",
    "answered_asks",
    "answer_times",
    "sent_counts",
    "rejection_counts",
    "dm_messages",
    "session_messages",
    "sent_ask",
    "thread_root",
    "thread_state",
    "thread_messages",
    "set_thread_state",
];
