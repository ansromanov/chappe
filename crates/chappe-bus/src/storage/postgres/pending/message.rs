//! The message area on PostgreSQL: not implemented yet (#126). Every method fails loudly.

use crate::chat::{Message, TopicInfo};
use crate::messaging::ThreadState;
use crate::storage::message::*;
use crate::storage::postgres::{Postgres, PostgresTx, not_yet};
use crate::store::Result;

macro_rules! pending {
    ($backend:ty) => {
        impl MessageStore for $backend {
            fn ensure_project(&self, _project: &str) -> Result<()> {
                not_yet("message", "ensure_project")
            }

            fn topics(&self) -> Result<Vec<(String, TopicInfo)>> {
                not_yet("message", "topics")
            }

            fn topic(&self, _project: &str, _name: &str) -> Result<Option<TopicInfo>> {
                not_yet("message", "topic")
            }

            fn topic_facts(
                &self,
                _project: &str,
                _name: &str,
                _created_by: &str,
                _since: i64,
            ) -> Result<TopicFacts> {
                not_yet("message", "topic_facts")
            }

            fn add_topic(
                &self,
                _project: &str,
                _name: &str,
                _about: Option<&str>,
                _created_by: &str,
                _now: i64,
            ) -> Result<()> {
                not_yet("message", "add_topic")
            }

            fn mark_read(&self, _project: &str, _topic: &str) -> Result<()> {
                not_yet("message", "mark_read")
            }

            fn add_message(&self, _new: &NewRecord<'_>) -> Result<i64> {
                not_yet("message", "add_message")
            }

            fn message_place(&self, _id: i64) -> Result<Option<(String, String)>> {
                not_yet("message", "message_place")
            }

            fn recent_messages(
                &self,
                _project: &str,
                _topic: &str,
                _limit: usize,
            ) -> Result<Vec<Message>> {
                not_yet("message", "recent_messages")
            }

            fn queue_message(&self, _id: i64, _handles: &[String]) -> Result<()> {
                not_yet("message", "queue_message")
            }

            fn queued(&self, _handle: &str) -> Result<Vec<QueuedMessage>> {
                not_yet("message", "queued")
            }

            fn queued_on(&self, _machine: &str) -> Result<Vec<(String, QueuedMessage)>> {
                not_yet("message", "queued_on")
            }

            fn last_delivered(&self, _handle: &str) -> Result<Option<i64>> {
                not_yet("message", "last_delivered")
            }

            fn expire_queue(&self, _handle: &str, _now: i64) -> Result<()> {
                not_yet("message", "expire_queue")
            }

            fn sweep_queue(&self, _now: i64) -> Result<usize> {
                not_yet("message", "sweep_queue")
            }

            fn take_notes(&self, _handle: &str, _now: i64) -> Result<Vec<String>> {
                not_yet("message", "take_notes")
            }

            fn leave_note(&self, _handle: &str, _text: &str, _now: i64) -> Result<()> {
                not_yet("message", "leave_note")
            }

            fn mark_ask_told(&self, _message_id: i64, _now: i64) -> Result<()> {
                not_yet("message", "mark_ask_told")
            }

            fn mark_delivered(&self, _handle: &str, _ids: &[i64], _now: i64) -> Result<()> {
                not_yet("message", "mark_delivered")
            }

            fn hand_over(&self, _handle: &str, _ids: &[i64], _now: i64) -> Result<()> {
                not_yet("message", "hand_over")
            }

            fn settle_handed(&self, _handle: &str, _ids: &[i64], _now: i64) -> Result<usize> {
                not_yet("message", "settle_handed")
            }

            fn topic_exists(&self, _project: &str, _topic: &str) -> Result<bool> {
                not_yet("message", "topic_exists")
            }

            fn project_exists(&self, _project: &str) -> Result<bool> {
                not_yet("message", "project_exists")
            }

            fn ask_record(&self, _id: i64) -> Result<Option<AskRecord>> {
                not_yet("message", "ask_record")
            }

            fn budget_facts(&self, _q: &BudgetQuery<'_>) -> Result<BudgetFacts> {
                not_yet("message", "budget_facts")
            }

            fn agent_run(&self, _project: &str, _topic: &str) -> Result<i64> {
                not_yet("message", "agent_run")
            }

            fn add_rejection(&self, _r: &Rejection<'_>) -> Result<()> {
                not_yet("message", "add_rejection")
            }

            fn steward_facts(
                &self,
                _notice: &StewardNotice<'_>,
                _since: i64,
            ) -> Result<StewardFacts> {
                not_yet("message", "steward_facts")
            }

            fn record_steward_notice(
                &self,
                _notice: &StewardNotice<'_>,
                _message_id: i64,
                _now: i64,
            ) -> Result<()> {
                not_yet("message", "record_steward_notice")
            }

            fn answered_asks(&self, _since: i64) -> Result<Vec<AnsweredAsk>> {
                not_yet("message", "answered_asks")
            }

            fn answer_times(&self, _since: i64) -> Result<Vec<Option<i64>>> {
                not_yet("message", "answer_times")
            }

            fn sent_counts(&self, _since: i64) -> Result<Vec<SentCounts>> {
                not_yet("message", "sent_counts")
            }

            fn rejection_counts(&self, _since: i64) -> Result<Vec<(String, i64)>> {
                not_yet("message", "rejection_counts")
            }

            fn dm_messages(&self, _handle: &str, _limit: usize) -> Result<Vec<Message>> {
                not_yet("message", "dm_messages")
            }

            fn thread_root(&self, _id: i64) -> Result<Option<i64>> {
                not_yet("message", "thread_root")
            }

            fn thread_state(&self, _root: i64) -> Result<ThreadState> {
                not_yet("message", "thread_state")
            }

            fn thread_messages(&self, _root: i64, _limit: usize) -> Result<Vec<Message>> {
                not_yet("message", "thread_messages")
            }

            fn set_thread_state(&self, _root: i64, _state: ThreadState, _now: i64) -> Result<()> {
                not_yet("message", "set_thread_state")
            }
        }
    };
}

pending!(Postgres);
pending!(PostgresTx<'_>);
