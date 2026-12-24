//! The PostgreSQL backend (#126): the connection (TLS in `tls`, reconnecting in `session`),
//! the single-instance lock, the schema and its migrations, and every area trait. Nothing
//! falls back to SQLite; `storage::migrate_db` moves a SQLite database over.
//!
//! The synchronous `postgres` client runs its own Tokio runtime and panics when it is called
//! from inside another one, which is where the service's handlers run. So the client lives
//! on a thread of its own, and the store sends it jobs and waits for the answer: still one
//! connection behind one mutex, as with SQLite (ADR 0004, decisions 4 and 11). A job that
//! panics fails its own call; the thread and the connection live on.

use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, MutexGuard};
use std::thread::{self, JoinHandle};

use postgres::{Client, GenericClient};

use super::Tx;
use super::schema::MIGRATIONS;
use crate::store::{Result, StoreError};

mod connect;
pub(crate) use connect::describe;
mod session;
mod tls;

mod activity;
mod approval;
mod coord;
mod dash;
mod forge;
mod host;
mod message;
mod message_expiry;
mod notification;
/// Its two transitions are raced on two connections by the contract suite.
pub(in crate::storage) mod pull;
mod registry;
mod retention;
mod stats;
mod task;
mod usage;
mod wake;

/// The key of the session-level advisory lock that keeps a second bus off the database
/// ("chappe" in ASCII, then 1).
const LOCK_KEY: i64 = 0x6368_6170_7065_0001;

/// The one-row table that records how many steps of [`MIGRATIONS`] have been applied.
const SCHEMA_VERSION_TABLE: &str = "
    CREATE TABLE IF NOT EXISTS schema_version (
        one BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (one),
        version BIGINT NOT NULL
    );
    INSERT INTO schema_version (version) VALUES (0) ON CONFLICT DO NOTHING;
";

/// Work for the connection thread: given the connection and its generation (or why there is
/// none), it answers its caller and says whether it found the connection lost.
type Job = Box<dyn FnOnce(Result<(&mut Client, u64)>) -> bool + Send>;

/// The way to the connection thread: each job with the generation of the connection it must
/// run on (that of its transaction), if any.
struct Conn {
    jobs: Sender<(Option<u64>, Job)>,
}

impl Conn {
    /// Runs `f` on the connection and waits for its result.
    fn call<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Client) -> Result<R> + Send + 'static,
    ) -> Result<R> {
        self.run(None, f).map(|(out, _)| out)
    }

    /// Runs `f` on the connection of generation `pin` (any, a new one if need be, for
    /// `None`), and says which generation it ran on.
    fn run<R: Send + 'static>(
        &self,
        pin: Option<u64>,
        f: impl FnOnce(&mut Client) -> Result<R> + Send + 'static,
    ) -> Result<(R, u64)> {
        let (tx, rx) = mpsc::sync_channel(1);
        let job: Job = Box::new(move |client| {
            let out = client.and_then(|(c, generation)| guarded(|| f(c)).map(|r| (r, generation)));
            let lost = matches!(&out, Err(e) if session::is_lost(e));
            let _ = tx.send(out);
            lost
        });
        self.jobs.send((pin, job)).map_err(|_| gone())?;
        rx.recv().map_err(|_| gone())?
    }
}

/// `f`, with a panic turned into the error of this call. The panic's message goes to the
/// log through the panic hook, not into the error, which may be shown.
fn guarded<R>(f: impl FnOnce() -> Result<R>) -> Result<R> {
    panic::catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| {
        Err(StoreError::PostgresConnect(
            "a database job panicked (a bug; the log has the message); this call failed".into(),
        ))
    })
}

fn gone() -> StoreError {
    StoreError::PostgresConnect("the connection is gone; restart chappe-bus".into())
}

pub struct Postgres {
    conn: Mutex<Conn>,
    worker: Option<JoinHandle<()>>,
}

/// The transaction handle: an open transaction on the connection, rolled back when it is
/// dropped without a commit (an error or a panic in the closure).
pub struct PostgresTx<'a> {
    conn: &'a Conn,
    /// The connection the transaction began on: its jobs run there or fail.
    generation: u64,
    open: bool,
}

impl Tx for PostgresTx<'_> {}

/// Outside `atomic`, each method is its own transaction.
impl Tx for Postgres {}

/// Where the SQL of an area runs: the store's connection, or the open transaction of
/// `atomic`. Either way the work goes to the connection thread, so what `f` takes along must
/// be owned. [`on_both!`] implements an area trait once over it, for both.
pub(crate) trait OnClient {
    /// Runs one statement (or several that need no transaction of their own).
    fn on<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Client) -> Result<R> + Send + 'static,
    ) -> Result<R>;
    /// Runs several statements as one transaction (inside `atomic`, the open one).
    fn in_tx<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Client) -> Result<R> + Send + 'static,
    ) -> Result<R>;
}

impl OnClient for Postgres {
    fn on<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Client) -> Result<R> + Send + 'static,
    ) -> Result<R> {
        self.conn().call(f)
    }
    fn in_tx<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Client) -> Result<R> + Send + 'static,
    ) -> Result<R> {
        self.conn().call(move |c| {
            c.batch_execute("BEGIN")?;
            match guarded(|| f(c)) {
                Ok(out) => {
                    c.batch_execute("COMMIT")?;
                    Ok(out)
                }
                Err(e) => {
                    // The error that matters is `e`; a connection that cannot roll back is
                    // gone, and the transaction with it.
                    let _ = c.batch_execute("ROLLBACK");
                    Err(e)
                }
            }
        })
    }
}

impl OnClient for PostgresTx<'_> {
    fn on<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Client) -> Result<R> + Send + 'static,
    ) -> Result<R> {
        self.conn.run(Some(self.generation), f).map(|(out, _)| out)
    }
    fn in_tx<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Client) -> Result<R> + Send + 'static,
    ) -> Result<R> {
        self.on(f)
    }
}

/// Implements an area trait for both `Postgres` and `PostgresTx` from one body written over
/// [`OnClient`]. A blanket `impl<T: OnClient>` would overlap the SQLite one over `OnConn`.
macro_rules! on_both {
    (impl $area:ident { $($body:tt)* }) => {
        impl $area for $crate::storage::postgres::Postgres { $($body)* }
        impl $area for $crate::storage::postgres::PostgresTx<'_> { $($body)* }
    };
}
use on_both;

/// The error of an area method that has no PostgreSQL implementation yet. Every method has
/// one now; a method added to an area trait later starts with this, never with SQLite.
#[allow(dead_code, reason = "no method is missing on PostgreSQL now")]
pub(crate) fn not_yet<R>(area: &'static str, method: &'static str) -> Result<R> {
    Err(StoreError::NotImplemented { area, method })
}

impl Postgres {
    /// Connects to the database of `url` (completed by the `PG*` variables), takes the
    /// single-instance lock and brings the schema up to date.
    pub fn open(url: &str) -> Result<Postgres> {
        let env = |k: &str| std::env::var(k).ok();
        let secrets = connect::secrets(url, &env);
        let config = connect::settings(url, env).map_err(StoreError::PostgresConnect)?;
        let tls = connect::tls(url, env).map_err(StoreError::PostgresConnect)?;
        Postgres::open_with(config, tls, secrets)
    }

    /// Like [`Postgres::open`], from settings already made; `secrets` are the values to keep
    /// out of the error text.
    pub(crate) fn open_with(
        config: postgres::Config,
        tls: connect::Tls,
        secrets: Vec<String>,
    ) -> Result<Postgres> {
        let connector = tls::connector(&tls).map_err(StoreError::PostgresConnect)?;
        let target = session::Target {
            config,
            connector,
            secrets,
        };
        let (jobs, queue) = mpsc::channel::<(Option<u64>, Job)>();
        let (ready, connected) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("chappe-postgres".into())
            .spawn(move || {
                let mut session = match session::Session::open(target) {
                    Ok(session) => session,
                    Err(e) => {
                        let _ = ready.send(Err(e));
                        return;
                    }
                };
                let _ = ready.send(Ok(()));
                for (pin, job) in queue {
                    let client = session.client(pin);
                    // A job answers even when its work panics (`guarded`); one that panics
                    // anyway leaves the connection in doubt, so it is dropped.
                    let lost =
                        panic::catch_unwind(AssertUnwindSafe(|| job(client))).unwrap_or(true);
                    session.after(lost);
                }
            })
            .map_err(|e| StoreError::PostgresConnect(format!("no connection thread: {e}")))?;
        let pg = Postgres {
            conn: Mutex::new(Conn { jobs }),
            worker: Some(worker),
        };
        match connected.recv() {
            Ok(Ok(())) => Ok(pg),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(gone()),
        }
    }

    /// The connection, under the mutex.
    fn conn(&self) -> MutexGuard<'_, Conn> {
        // A poisoned lock only means a handler panicked; the connection is intact.
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Runs `f` in one transaction; commits when it returns `Ok`, rolls back otherwise.
    /// The connection mutex is held meanwhile, so `f` must use only the `Tx` it is given.
    pub fn atomic<R>(&self, f: impl FnOnce(&mut dyn Tx) -> Result<R>) -> Result<R> {
        let conn = self.conn();
        let ((), generation) = conn.run(None, |c| Ok(c.batch_execute("BEGIN")?))?;
        let mut tx = PostgresTx {
            conn: &conn,
            generation,
            open: true,
        };
        let out = f(&mut tx)?;
        tx.open = false;
        // On another connection than the one of BEGIN, COMMIT fails: the work is gone.
        conn.run(Some(generation), |c| Ok(c.batch_execute("COMMIT")?))?;
        Ok(out)
    }

    pub fn schema_version(&self) -> Result<usize> {
        self.conn().call(schema_version)
    }

    /// Cheap liveness check for the health endpoint.
    pub fn ping(&self) -> Result<()> {
        self.conn().call(|c| {
            c.simple_query("SELECT 1")?;
            Ok(())
        })
    }

    /// The SQLite backup command does not apply: PostgreSQL has its own tools.
    pub fn backup_to(&self, _dest: &Path) -> Result<()> {
        Err(StoreError::Unsupported(
            "chappe-bus backup copies a SQLite database; back up PostgreSQL with pg_dump or \
             the server's own backups",
        ))
    }
}

impl Drop for PostgresTx<'_> {
    fn drop(&mut self) {
        if self.open {
            // Best effort: if the connection is gone, so is the transaction.
            let _ = self
                .conn
                .run(Some(self.generation), |c| Ok(c.batch_execute("ROLLBACK")?));
        }
    }
}

impl Drop for Postgres {
    fn drop(&mut self) {
        // Closing the queue ends the thread, which closes the connection and so frees the lock.
        let (closed, _) = mpsc::channel();
        drop(std::mem::replace(&mut self.conn().jobs, closed));
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// A connection of its own, made as the bus makes one (the `PG*` variables, TLS, the secrets
/// kept out of errors) and holding the single-instance lock, with the schema left as it is:
/// for `migrate-db`, which must look at the database before it migrates it. Call it outside
/// a Tokio runtime (see the module's notes).
pub(super) fn connect_locked(url: &str) -> Result<Client> {
    let env = |k: &str| std::env::var(k).ok();
    let secrets = connect::secrets(url, &env);
    let config = connect::settings(url, env).map_err(StoreError::PostgresConnect)?;
    let tls = connect::tls(url, env).map_err(StoreError::PostgresConnect)?;
    let connector = tls::connector(&tls).map_err(StoreError::PostgresConnect)?;
    session::connect_locked(&session::Target {
        config,
        connector,
        secrets,
    })
}

/// Takes the single-instance lock for the life of the connection.
fn lock(c: &mut Client) -> Result<()> {
    let row = c.query_one("SELECT pg_try_advisory_lock($1)", &[&LOCK_KEY])?;
    if row.get::<_, bool>(0) {
        Ok(())
    } else {
        Err(StoreError::PostgresLocked)
    }
}

fn schema_version(c: &mut impl GenericClient) -> Result<usize> {
    let row = c.query_one("SELECT version FROM schema_version", &[])?;
    Ok(row.get::<_, i64>(0) as usize)
}

/// Applies the steps not applied yet, each in its own transaction (a savepoint when `c` is a
/// transaction already, as in `migrate-db`). Runs under the lock, so no other bus migrates at
/// the same time.
pub(super) fn migrate(c: &mut impl GenericClient) -> Result<()> {
    c.batch_execute(SCHEMA_VERSION_TABLE)?;
    let found = schema_version(c)?;
    if found > MIGRATIONS.len() {
        return Err(StoreError::NewerSchema {
            found,
            known: MIGRATIONS.len(),
        });
    }
    for (i, step) in MIGRATIONS.iter().enumerate().skip(found) {
        let mut tx = GenericClient::transaction(c)?;
        if !step.postgres.trim().is_empty() {
            tx.batch_execute(step.postgres)?;
        }
        tx.execute(
            "UPDATE schema_version SET version = $1",
            &[&((i + 1) as i64)],
        )?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests;
