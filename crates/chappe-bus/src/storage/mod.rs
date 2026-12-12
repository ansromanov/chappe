//! Persistence. This module owns the connection, the schema, the migrations and
//! (as areas move in, see ADR 0004) all the SQL. The rest of the crate talks to it
//! through the area traits, which are all supertraits of [`Tx`].
//!
//! Layout: `sqlite` is the backend; `fake` is the in-memory fake for tests of the
//! decision logic; `contract` holds the one test suite that every backend (the fake
//! included) must pass.

pub mod activity;
pub mod approval;
pub mod fake;
pub mod message;
pub mod notification;
pub mod registry;
mod sqlite;
pub mod wake;

#[cfg(test)]
mod contract;

pub use activity::{ActivityStore, CollisionKey, ReportedEdits};
pub use approval::{ApprovalCounts, ApprovalStore, NewApproval};
pub use message::{
    AnsweredAsk, AskRecord, BudgetFacts, BudgetQuery, MessageStore, NewRecord, QueuedMessage,
    Rejection, SentCounts, StewardFacts, StewardNotice, TopicFacts,
};
pub use notification::{ClosedAsk, NotificationStore, OwnerQuestion, SilentHost, TopicMark};
pub use registry::{RegistryStore, StoredToken};
#[cfg(test)]
pub(crate) use sqlite::MIGRATIONS;
/// The SQL of the messaging area, for the modules that still query a connection.
/// Transitional, like `sqlite_registry`.
pub(crate) use sqlite::message as sqlite_message;
/// The SQL of the registry area, for the modules that still query a connection.
/// Transitional: removed when the last such caller moves behind its trait.
pub(crate) use sqlite::registry as sqlite_registry;
pub use sqlite::{Sqlite, SqliteTx};
pub use wake::{ProcessRecord, StoredWake, WaiterSeen, WakeState, WakeStore, WakeUpdate};

/// Everything a transaction can do: a supertrait of the area traits. It grows with
/// each area that moves behind a trait. [`crate::store::Store::atomic`] hands it to the
/// closure it runs.
pub trait Tx:
    RegistryStore + WakeStore + MessageStore + ApprovalStore + NotificationStore + ActivityStore
{
}
