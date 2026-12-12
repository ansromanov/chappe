//! The error of the store and its `Result`. Defined here, with the backend's error inside,
//! so that only `storage` names the database crate.

use std::fmt;

use crate::message::Invalid;

#[derive(Debug)]
pub enum StoreError {
    Sqlite(rusqlite::Error),
    /// An error of a statement on PostgreSQL.
    Postgres(postgres::Error),
    /// PostgreSQL could not be reached or set up, the connection was lost under an open
    /// transaction, or a job on the connection panicked. The text never holds the URL or the
    /// password.
    PostgresConnect(String),
    /// Another chappe-bus holds the PostgreSQL database (its advisory lock).
    PostgresLocked,
    /// A storage method the PostgreSQL backend does not have yet (#126).
    NotImplemented {
        area: &'static str,
        method: &'static str,
    },
    /// A backend operation that this backend does not offer, with what to do instead.
    Unsupported(&'static str),
    Invalid(Invalid),
    NoSuchProject,
    NoSuchTopic,
    TopicExists,
    /// Too many topics created lately, or in the project.
    TopicLimit(&'static str),
    /// The file was written by a newer version of the service.
    NewerSchema {
        found: usize,
        known: usize,
    },
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Sqlite(e) => write!(f, "database error: {e}"),
            StoreError::Postgres(e) => write!(f, "database error: {e}"),
            StoreError::PostgresConnect(why) => write!(f, "PostgreSQL: {why}"),
            StoreError::PostgresLocked => f.write_str(
                "PostgreSQL: another chappe-bus is using this database (it holds the advisory \
                 lock); run one instance only",
            ),
            StoreError::NotImplemented { area, method } => write!(
                f,
                "PostgreSQL storage is in progress (#126): `{method}` of the {area} area is not \
                 implemented yet; use a SQLite path in CHAPPE_DB"
            ),
            StoreError::Unsupported(why) => f.write_str(why),
            StoreError::Invalid(e) => write!(f, "{e}"),
            StoreError::NoSuchProject => f.write_str("no such project"),
            StoreError::NoSuchTopic => f.write_str("no such topic"),
            StoreError::TopicExists => f.write_str("such a topic already exists"),
            StoreError::TopicLimit(why) => f.write_str(why),
            StoreError::NewerSchema { found, known } => {
                write!(
                    f,
                    "database schema v{found} is newer than this build (v{known})"
                )
            }
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        StoreError::Sqlite(e)
    }
}

impl From<postgres::Error> for StoreError {
    fn from(e: postgres::Error) -> Self {
        StoreError::Postgres(e)
    }
}

impl From<Invalid> for StoreError {
    fn from(e: Invalid) -> Self {
        StoreError::Invalid(e)
    }
}

pub type Result<T> = std::result::Result<T, StoreError>;
