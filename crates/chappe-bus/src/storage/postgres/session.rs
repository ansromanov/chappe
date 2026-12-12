//! The connection thread's connection, and a new one when it is lost (#126). A lost
//! connection fails the job that finds it lost; the next job connects again, takes the
//! lock again and checks the schema again, or fails if it cannot, trying again later with a
//! growing wait. A job of an open transaction never gets a new connection: the transaction
//! went with the old one, so it fails instead of going on half done.

use std::error::Error as _;
use std::time::{Duration, Instant};

use postgres::Client;
use postgres::error::Severity;

use super::connect::scrub;
use super::tls::Connector;
use super::{lock, migrate};
use crate::store::{Result, StoreError};

/// What it takes to connect.
pub(super) struct Target {
    pub(super) config: postgres::Config,
    pub(super) connector: Connector,
    /// What to keep out of error text.
    pub(super) secrets: Vec<String>,
}

pub(super) struct Session {
    target: Target,
    client: Option<Client>,
    /// Counts the connections made, so that a transaction knows its own.
    generation: u64,
    /// Failed attempts to connect again in a row, and when the next one may be made.
    failures: u32,
    retry_at: Option<Instant>,
}

/// The wait after `failures` failed attempts in a row: none after the first, then from half a
/// second, doubling, up to five seconds.
pub(super) fn backoff(failures: u32) -> Duration {
    if failures <= 1 {
        return Duration::ZERO;
    }
    let ms = 500u64 << (failures - 2).min(4);
    Duration::from_millis(ms.min(5_000))
}

/// Whether `e` says the connection is gone: closed, broken, or ended by the server.
pub(super) fn is_lost(e: &StoreError) -> bool {
    let StoreError::Postgres(e) = e else {
        return false;
    };
    e.is_closed()
        || e.as_db_error()
            .and_then(|db| db.parsed_severity())
            .is_some_and(|s| matches!(s, Severity::Fatal | Severity::Panic))
        || e.source().is_some_and(|s| s.is::<std::io::Error>())
}

fn lost_in_transaction() -> StoreError {
    StoreError::PostgresConnect(
        "the connection was lost during the transaction; none of it was committed".into(),
    )
}

impl Session {
    /// The first connection; an error is the caller's at once, nothing is retried.
    pub(super) fn open(target: Target) -> Result<Session> {
        let client = establish(&target)?;
        Ok(Session {
            target,
            client: Some(client),
            generation: 1,
            failures: 0,
            retry_at: None,
        })
    }

    /// The connection for the next job and its generation; a new connection if the last one
    /// was lost, except for a job of the transaction begun on generation `pin`.
    pub(super) fn client(&mut self, pin: Option<u64>) -> Result<(&mut Client, u64)> {
        if self.client.as_ref().is_some_and(Client::is_closed) {
            self.client = None;
        }
        if pin.is_some_and(|g| g != self.generation) {
            return Err(lost_in_transaction());
        }
        if self.client.is_none() {
            if pin.is_some() {
                return Err(lost_in_transaction());
            }
            self.reconnect()?;
        }
        match self.client.as_mut() {
            Some(client) => Ok((client, self.generation)),
            None => Err(lost_in_transaction()),
        }
    }

    /// After a job: a connection it found lost is dropped, for the next job to replace.
    pub(super) fn after(&mut self, lost: bool) {
        if lost {
            self.client = None;
        }
    }

    fn reconnect(&mut self) -> Result<()> {
        let now = Instant::now();
        if let Some(at) = self.retry_at
            && now < at
        {
            return Err(StoreError::PostgresConnect(format!(
                "the connection was lost; the next attempt to connect again is in {} ms",
                (at - now).as_millis()
            )));
        }
        match establish(&self.target) {
            Ok(client) => {
                self.client = Some(client);
                self.generation += 1;
                self.failures = 0;
                self.retry_at = None;
                Ok(())
            }
            Err(e) => {
                self.failures = self.failures.saturating_add(1);
                self.retry_at = Some(Instant::now() + backoff(self.failures));
                Err(e)
            }
        }
    }
}

/// `e` and what caused it, which the client library leaves out of its text (why a TLS
/// handshake failed, for one).
fn with_causes(e: &postgres::Error) -> String {
    let mut text = e.to_string();
    let mut cause = e.source();
    while let Some(c) = cause {
        let more = c.to_string();
        if !text.ends_with(&more) {
            text = format!("{text}: {more}");
        }
        cause = c.source();
    }
    text
}

/// A connection that holds the single-instance lock and has the schema of this build. A
/// connection that does not get the lock is closed at once: nothing runs unlocked.
fn establish(target: &Target) -> Result<Client> {
    let mut client = connect_locked(target)?;
    migrate(&mut client)?;
    Ok(client)
}

/// A connection that holds the single-instance lock, the schema not looked at.
pub(super) fn connect_locked(target: &Target) -> Result<Client> {
    let mut client = target.connector.connect(&target.config).map_err(|e| {
        StoreError::PostgresConnect(format!(
            "cannot connect: {}",
            scrub(&with_causes(&e), &target.secrets)
        ))
    })?;
    lock(&mut client)?;
    Ok(client)
}
