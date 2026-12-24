//! Persistence. This module owns the connection, the schema, the migrations and
//! (as areas move in, see ADR 0004) all the SQL. The rest of the crate talks to it
//! through the area traits, which are all supertraits of [`Tx`].
//!
//! Layout: `sqlite` is the default backend; `postgres` the second one (#126), and
//! `migrate_db` copies a SQLite database into it; `fake` is the in-memory fake for tests of the
//! decision logic; `contract` holds the one test suite that every backend (the fake
//! included) must pass.

pub mod activity;
pub mod approval;
pub mod coord;
pub mod dash;
mod engine;
mod error;
pub mod fake;
pub mod forge;
pub mod host;
pub mod message;
#[allow(
    clippy::disallowed_types,
    reason = "migrate-db reads SQLite and writes PostgreSQL directly (ADR 0004)"
)]
pub mod migrate_db;
pub mod notification;
#[allow(clippy::disallowed_types, reason = "the PostgreSQL backend (ADR 0004)")]
mod postgres;
pub mod pull;
pub mod registry;
pub mod retention;
mod schema;
#[allow(
    clippy::disallowed_types,
    clippy::disallowed_methods,
    clippy::disallowed_macros,
    reason = "the SQLite backend (ADR 0004)"
)]
mod sqlite;
pub mod stats;
pub mod task;
pub mod usage;
mod usage_sql;
pub mod wake;

#[cfg(test)]
#[allow(
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "tests seed and read rows directly (ADR 0004)"
)]
mod contract;

pub use activity::{ActivityStore, CollisionKey, ReportedEdits, ToldCollision};
pub use approval::{ApprovalCounts, ApprovalStore, NewApproval};
pub use coord::{
    BusLease, CoordStore, LeaseWait, Mode, PullSeen, Quiet, QuietMember, RepoFileRow, WebhookUse,
};
pub use dash::{DashMessage, DashPull, DashStore};
pub use engine::Engine;
pub use error::{Result, StoreError};
pub use forge::{
    DueDigest, ForgeActivity, ForgeHorizon, ForgeStore, LeaseFacts, NewClaim, NewLease,
};
pub use host::{HostPoll, HostStore, LastWake, StoredHostReport, ToolSignal};
pub use message::{
    AnsweredAsk, AskRecord, BudgetFacts, BudgetQuery, MessageStore, NewRecord, QueuedMessage,
    Rejection, SentCounts, StewardFacts, StewardNotice, TopicFacts,
};
pub use notification::{ClosedAsk, NotificationStore, OwnerQuestion, SilentHost};
pub(crate) use postgres::describe as describe_postgres;
/// A database of its own on the test server, for PostgreSQL tests outside this module.
#[cfg(test)]
pub(crate) use postgres::tests::server::TestDb as PostgresTestDb;
pub use postgres::{Postgres, PostgresTx};
pub use pull::{NewOffer, Offer, PullStore, PullTake};
pub use registry::{RegistryStore, StoredToken};
pub use retention::RetentionStore;
#[cfg(test)]
pub(crate) use schema::MIGRATIONS;
/// One session read on a raw connection, for the existing tests that read one so.
#[cfg(test)]
pub(crate) use sqlite::registry::session as session_on_conn;
pub use sqlite::{Sqlite, SqliteTx};
pub use stats::{
    Counted, DatabaseFacts, MetricCounts, MetricTimes, PeriodFacts, StatsStore, TimeBuckets,
    TrafficFacts,
};
pub use task::{StoredTask, TaskStore};
pub use usage::{
    AccountRow, AskOutcome, BusRow, FailedWakes, FormatRow, LimitRow, UsageRow, UsageStore,
};
pub use wake::{ProcessRecord, StoredWake, WaiterSeen, WakeState, WakeStore, WakeUpdate};

/// Everything a transaction can do: a supertrait of the area traits. It grows with
/// each area that moves behind a trait. [`crate::store::Store::atomic`] hands it to the
/// closure it runs.
pub trait Tx:
    RegistryStore
    + WakeStore
    + MessageStore
    + ApprovalStore
    + NotificationStore
    + ActivityStore
    + ForgeStore
    + StatsStore
    + HostStore
    + TaskStore
    + PullStore
    + RetentionStore
    + CoordStore
    + UsageStore
    + DashStore
{
}
