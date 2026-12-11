//! SQLite storage: the connection, the schema and its migrations, access tokens.
//! Projects, topics and messages are in `chat.rs`, sessions in `registry.rs`.
//!
//! One connection behind a mutex. The queries are tiny and the service has
//! one replica, so a blocking call inside a handler costs microseconds.

use std::fmt;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};

use crate::message::Invalid;

/// Each entry moves the schema one version up; `PRAGMA user_version` records
/// how many have been applied. Never edit an entry that has shipped: add one.
const MIGRATIONS: &[&str] = &[
    "
    CREATE TABLE rooms (name TEXT PRIMARY KEY) STRICT;

    CREATE TABLE messages (
        id INTEGER PRIMARY KEY,
        room TEXT NOT NULL REFERENCES rooms(name),
        topic TEXT NOT NULL,
        sender TEXT NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('announce', 'ask', 'answer', 'notice', 'owner')),
        text TEXT NOT NULL,
        created_at INTEGER NOT NULL
    ) STRICT;
    CREATE INDEX messages_by_room ON messages (room, id);

    CREATE TABLE tokens (
        name TEXT PRIMARY KEY,
        machine TEXT NOT NULL,
        tool TEXT NOT NULL,
        token_hash BLOB NOT NULL UNIQUE,
        created_at INTEGER NOT NULL,
        last_used_at INTEGER
    ) STRICT;
",
    "
    CREATE TABLE sessions (
        handle TEXT PRIMARY KEY,
        machine TEXT NOT NULL,
        tool TEXT NOT NULL,
        roles TEXT NOT NULL,
        project TEXT NOT NULL,
        issue TEXT,
        branch TEXT,
        worktree TEXT,
        session_id TEXT,
        transcript TEXT,
        registered_at INTEGER NOT NULL,
        last_seen INTEGER NOT NULL,
        left_at INTEGER
    ) STRICT;
    CREATE INDEX sessions_by_project ON sessions (project, last_seen);
",
    "
    -- Rooms become projects, and a message belongs to a topic of a project.
    ALTER TABLE rooms RENAME TO projects;
    ALTER TABLE messages RENAME COLUMN room TO project;
    DROP INDEX messages_by_room;
    CREATE INDEX messages_by_topic ON messages (project, topic, id);
    CREATE TABLE topics (
        project TEXT NOT NULL REFERENCES projects(name),
        name TEXT NOT NULL,
        about TEXT,
        created_by TEXT NOT NULL,
        created_at INTEGER NOT NULL,
        PRIMARY KEY (project, name)
    ) STRICT;
    -- Every project has a general topic that is always there.
    INSERT INTO topics (project, name, about, created_by, created_at)
        SELECT name, 'general', 'Project-wide topic, open to everyone', 'system', 0 FROM projects;
    -- Free-text topics of the first versions fold into general; the old topic
    -- stays readable as a prefix of the text.
    UPDATE messages SET text = '[' || topic || '] ' || text, topic = 'general';
",
    "
    -- Messages of agents: who they are for, the answer to an ask, the delivery
    -- to each receiving session, and what the rules turned away.
    ALTER TABLE messages ADD COLUMN target TEXT;
    ALTER TABLE messages ADD COLUMN to_handle TEXT;
    ALTER TABLE messages ADD COLUMN reply_by INTEGER;
    ALTER TABLE messages ADD COLUMN answers INTEGER REFERENCES messages(id);
    ALTER TABLE messages ADD COLUMN from_project TEXT;
    CREATE UNIQUE INDEX one_answer_per_ask ON messages (answers) WHERE answers IS NOT NULL;
    CREATE INDEX messages_by_sender ON messages (sender, created_at);
    CREATE TABLE deliveries (
        message_id INTEGER NOT NULL REFERENCES messages(id),
        handle TEXT NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('queued', 'delivered', 'expired')),
        delivered_at INTEGER,
        PRIMARY KEY (message_id, handle)
    ) STRICT;
    CREATE INDEX deliveries_by_handle ON deliveries (handle, state);
    CREATE TABLE rejections (
        id INTEGER PRIMARY KEY,
        at INTEGER NOT NULL,
        sender TEXT NOT NULL,
        project TEXT NOT NULL,
        kind TEXT NOT NULL,
        reason TEXT NOT NULL
    ) STRICT;
    CREATE INDEX rejections_by_time ON rejections (project, at);
",
    "
    -- Waking idle sessions: only an ask wakes (an answer when the ask said --wait).
    ALTER TABLE messages ADD COLUMN wait INTEGER NOT NULL DEFAULT 0;
    CREATE TABLE wakes (
        id INTEGER PRIMARY KEY,
        handle TEXT NOT NULL,
        created_at INTEGER NOT NULL,
        not_before INTEGER NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('pending', 'claimed', 'done', 'expired')),
        attempts INTEGER NOT NULL DEFAULT 0,
        note TEXT
    ) STRICT;
    CREATE INDEX wakes_by_handle ON wakes (handle, created_at);
    -- What the service tells a session itself, for example that an ask was not delivered.
    CREATE TABLE notes (
        id INTEGER PRIMARY KEY,
        handle TEXT NOT NULL,
        text TEXT NOT NULL,
        created_at INTEGER NOT NULL,
        delivered_at INTEGER
    ) STRICT;
    CREATE INDEX notes_by_handle ON notes (handle, delivered_at);
    -- When the host daemon of a machine last asked for work: without one, nothing wakes.
    CREATE TABLE hosts (machine TEXT PRIMARY KEY, last_poll INTEGER NOT NULL) STRICT;
",
    "
    -- The name the tool shows for a session (\"Graphics and sound\"), next to the handle.
    -- A message keeps the name its sender had when it was sent.
    ALTER TABLE sessions ADD COLUMN name TEXT;
    ALTER TABLE messages ADD COLUMN sender_name TEXT;
",
    "
    -- Events from Gitea (webhooks): leases on shared resources, merged pull
    -- requests and claimed issues (counted, not posted), the state of main.
    CREATE TABLE gitea_deliveries (id TEXT PRIMARY KEY, at INTEGER NOT NULL) STRICT;
    CREATE TABLE leases (
        repo TEXT NOT NULL,
        issue INTEGER NOT NULL,
        comment_id INTEGER NOT NULL,
        title TEXT NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('using', 'exclusive', 'released')),
        agent TEXT NOT NULL,
        action TEXT,
        result TEXT,
        starts INTEGER,
        until INTEGER NOT NULL,
        created_at INTEGER NOT NULL,
        PRIMARY KEY (repo, comment_id)
    ) STRICT;
    CREATE INDEX leases_by_issue ON leases (repo, issue, agent, comment_id);
    CREATE TABLE activity (
        kind TEXT NOT NULL CHECK (kind IN ('merged', 'claimed')),
        repo TEXT NOT NULL,
        ref TEXT NOT NULL,
        project TEXT NOT NULL,
        at INTEGER NOT NULL,
        PRIMARY KEY (kind, repo, ref)
    ) STRICT;
    CREATE INDEX activity_by_time ON activity (project, at);
    CREATE TABLE main_state (
        repo TEXT NOT NULL,
        workflow TEXT NOT NULL,
        red INTEGER NOT NULL,
        since INTEGER NOT NULL,
        PRIMARY KEY (repo, workflow)
    ) STRICT;
    CREATE TABLE digests (project TEXT NOT NULL, day INTEGER NOT NULL, PRIMARY KEY (project, day)) STRICT;
    -- Every project has a topic where the lines from Gitea are written.
    INSERT OR IGNORE INTO topics (project, name, about, created_by, created_at)
        SELECT name, 'events', 'Gitea events: leases, red main, releases, daily summary', 'system', 0 FROM projects;
",
    "
    -- An ask whose time ran out without an answer is closed once, and its sender told once.
    CREATE TABLE ask_closed (message_id INTEGER PRIMARY KEY, at INTEGER NOT NULL) STRICT;
",
    "
    -- Issue claims from Gitea (`agent-lock` comments): which issue a branch or a
    -- worktree works on, so that the board can say it without the agent repeating it.
    CREATE TABLE claims (
        repo TEXT NOT NULL,
        issue INTEGER NOT NULL,
        comment_id INTEGER NOT NULL,
        title TEXT NOT NULL,
        agent TEXT,
        worktree TEXT,
        branch TEXT,
        state TEXT NOT NULL CHECK (state IN ('claimed', 'released', 'merged')),
        at INTEGER NOT NULL,
        PRIMARY KEY (repo, comment_id)
    ) STRICT;
    CREATE INDEX claims_by_branch ON claims (branch);
",
    "
    -- When the host daemon of the session's machine last found no process for it. A
    -- session silent for two hours with this set is gone (it never receives a question
    -- addressed to a role or a project); any signal from the session clears it.
    ALTER TABLE sessions ADD COLUMN process_gone_at INTEGER;
",
    "
    -- The webhooks come from Gitea, GitHub or GitLab: the names say so.
    ALTER TABLE gitea_deliveries RENAME TO forge_deliveries;
    UPDATE messages SET sender = 'forge' WHERE sender = 'gitea';
    UPDATE topics SET about = 'Forge events: leases, red main, releases, daily summary'
        WHERE name = 'events' AND about = 'Gitea events: leases, red main, releases, daily summary';
",
    "
    -- Stewards: bots that follow pull requests (a tool listed in CHAPPE_STEWARD_TOOLS).
    -- The flag is set only at registration, by the service; an older session that
    -- merely has a role named steward stays an ordinary one.
    ALTER TABLE sessions ADD COLUMN steward INTEGER NOT NULL DEFAULT 0;
    -- A steward's budget: one notice per pull request, head commit and reason, per bot.
    CREATE TABLE steward_notices (
        agent TEXT NOT NULL,
        pull TEXT NOT NULL,
        head TEXT NOT NULL,
        reason TEXT NOT NULL,
        message_id INTEGER NOT NULL REFERENCES messages(id),
        at INTEGER NOT NULL,
        PRIMARY KEY (agent, pull, head, reason)
    ) STRICT;
",
    "
    -- The hourly ceiling of a steward counts its notices of the last hour.
    CREATE INDEX steward_notices_by_time ON steward_notices (agent, at);
    -- Keys name a pull request in lowercase now, as the forges compare them.
    UPDATE OR IGNORE steward_notices SET pull = lower(pull);
",
    "
    -- The waiter of a session (an asyncRewake hook of Claude Code): when it started,
    -- that is when the session's turn ended, and when it last asked. The session is
    -- idle while no checkpoint has moved last_seen past idle_since.
    ALTER TABLE sessions ADD COLUMN idle_since INTEGER;
    ALTER TABLE sessions ADD COLUMN waiter_seen INTEGER;
",
    "
    -- Two-step delivery of the waiter: a message handed to the hook is `handed` until
    -- the hook has printed it and says so; after a lease it returns to `queued`.
    CREATE TABLE deliveries_new (
        message_id INTEGER NOT NULL REFERENCES messages(id),
        handle TEXT NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('queued', 'handed', 'delivered', 'expired')),
        delivered_at INTEGER,
        handed_at INTEGER,
        PRIMARY KEY (message_id, handle)
    ) STRICT;
    INSERT INTO deliveries_new (message_id, handle, state, delivered_at)
        SELECT message_id, handle, state, delivered_at FROM deliveries;
    DROP TABLE deliveries;
    ALTER TABLE deliveries_new RENAME TO deliveries;
    CREATE INDEX deliveries_by_handle ON deliveries (handle, state);
",
    "
    -- What a live session is doing now (see activity.rs): the latest record only.
    ALTER TABLE sessions ADD COLUMN activity_tool TEXT;
    ALTER TABLE sessions ADD COLUMN activity_command TEXT;
    ALTER TABLE sessions ADD COLUMN activity_files TEXT;
    ALTER TABLE sessions ADD COLUMN activity_at INTEGER;
",
    "
    -- Two sessions editing one path of one repository (see collision.rs): the repository of a
    -- session's paths, and when a pair was last told about a path.
    ALTER TABLE sessions ADD COLUMN activity_repo TEXT;
    ALTER TABLE sessions ADD COLUMN activity_root TEXT;
    CREATE TABLE collisions (
        repo TEXT NOT NULL,
        path TEXT NOT NULL,
        a TEXT NOT NULL,
        b TEXT NOT NULL,
        at INTEGER NOT NULL,
        PRIMARY KEY (repo, path, a, b)
    ) STRICT;
",
    "
    -- A name given by hand is not replaced by the title the tool shows for the session.
    ALTER TABLE sessions ADD COLUMN name_by_hand INTEGER NOT NULL DEFAULT 0;
",
    "
    -- How far the owner has read each topic (one owner, so one mark per topic).
    CREATE TABLE owner_reads (
        project TEXT NOT NULL,
        topic TEXT NOT NULL,
        last_id INTEGER NOT NULL,
        PRIMARY KEY (project, topic)
    ) STRICT;
",
    "
    -- The conditions on the owner's notification list that the owner has seen.
    CREATE TABLE owner_seen (key TEXT PRIMARY KEY, at INTEGER NOT NULL) STRICT;
",
    "
    -- Threads: a reply points at the first message of its thread; a thread is open unless it has
    -- a row here saying it is closed or archived.
    ALTER TABLE messages ADD COLUMN reply_to INTEGER REFERENCES messages(id);
    CREATE INDEX messages_by_reply ON messages (reply_to) WHERE reply_to IS NOT NULL;
    CREATE TABLE threads (
        root_id INTEGER PRIMARY KEY REFERENCES messages(id),
        state TEXT NOT NULL CHECK (state IN ('closed', 'archived')),
        at INTEGER NOT NULL
    ) STRICT;
",
    "
    -- Approval requests of agents: the card is a message (id = message id); the decision is here.
    CREATE TABLE approvals (
        id INTEGER PRIMARY KEY REFERENCES messages(id),
        handle TEXT NOT NULL,
        project TEXT NOT NULL,
        action TEXT NOT NULL,
        target TEXT NOT NULL,
        ref TEXT,
        state TEXT NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'approved', 'denied', 'expired')),
        created_at INTEGER NOT NULL,
        expires_at INTEGER NOT NULL,
        decided_at INTEGER
    ) STRICT;
    CREATE INDEX approvals_by_handle ON approvals (handle, created_at);
",
    "
    -- What the /stats page shows and nothing else stored: how a webhook ended, and which machine
    -- reported a wake. Pruned after thirty days (see stats.rs).
    CREATE TABLE webhook_log (
        at INTEGER NOT NULL,
        forge TEXT NOT NULL,
        repo TEXT NOT NULL,
        event TEXT NOT NULL,
        outcome TEXT NOT NULL
    ) STRICT;
    CREATE INDEX webhook_log_by_time ON webhook_log (at);
    CREATE TABLE wake_log (
        at INTEGER NOT NULL,
        machine TEXT NOT NULL,
        outcome TEXT NOT NULL
    ) STRICT;
    CREATE INDEX wake_log_by_time ON wake_log (at);
",
];

/// `last_used_at` is refreshed at most this often, so polling does not write.
const LAST_USED_GRANULARITY_SECS: i64 = 60;

#[derive(Debug)]
pub enum StoreError {
    Sqlite(rusqlite::Error),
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

impl From<Invalid> for StoreError {
    fn from(e: Invalid) -> Self {
        StoreError::Invalid(e)
    }
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// A token as the service keeps it: the hash, never the token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenEntry {
    pub name: String,
    pub machine: String,
    pub tool: String,
    pub hash: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub machine: String,
    pub tool: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TokenSync {
    pub added: usize,
    pub rotated: usize,
    pub removed: usize,
}

pub struct Store {
    conn: Mutex<Connection>,
    /// Tools whose tokens may register a `steward` session (`CHAPPE_STEWARD_TOOLS`).
    steward_tools: Vec<String>,
    /// What is counted in the process (see `metrics.rs`).
    metrics: std::sync::Arc<crate::metrics::Metrics>,
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

impl Store {
    pub fn open(path: &Path) -> Result<Store> {
        Store::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Store> {
        Store::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Store> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        migrate(&mut conn)?;
        Ok(Store {
            conn: Mutex::new(conn),
            steward_tools: Vec::new(),
            metrics: std::sync::Arc::new(crate::metrics::Metrics::new()),
        })
    }

    pub fn metrics(&self) -> &std::sync::Arc<crate::metrics::Metrics> {
        &self.metrics
    }

    /// Sets the tools that may register a steward. Steward sessions of a tool that
    /// is no longer listed end now.
    pub fn set_steward_tools(&mut self, tools: &[String], now: i64) -> Result<()> {
        {
            let mut conn = self.conn();
            let tx = conn.transaction()?;
            let mut stmt = tx.prepare(
                "SELECT DISTINCT tool FROM sessions WHERE steward = 1 AND left_at IS NULL",
            )?;
            let present: Vec<String> = stmt
                .query_map([], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?;
            drop(stmt);
            for tool in present.iter().filter(|t| !tools.contains(t)) {
                tx.execute(
                    "UPDATE sessions SET left_at = ?2 WHERE steward = 1 AND left_at IS NULL AND tool = ?1",
                    params![tool, now],
                )?;
            }
            tx.commit()?;
        }
        self.steward_tools = tools.to_vec();
        Ok(())
    }

    /// Whether tokens of `tool` may register a steward session.
    pub fn is_steward_tool(&self, tool: &str) -> bool {
        self.steward_tools.iter().any(|t| t == tool)
    }

    pub(crate) fn conn(&self) -> MutexGuard<'_, Connection> {
        // A poisoned lock only means a handler panicked; the data is intact.
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn schema_version(&self) -> Result<usize> {
        Ok(schema_version(&self.conn())?)
    }

    /// Cheap liveness check for the health endpoint.
    pub fn ping(&self) -> Result<()> {
        self.conn().query_row("SELECT 1", [], |_| Ok(()))?;
        Ok(())
    }

    /// Writes a consistent copy of the database to `dest`, which must not exist.
    pub fn backup_to(&self, dest: &Path) -> Result<()> {
        let dest = dest.to_string_lossy().into_owned();
        self.conn().execute("VACUUM INTO ?1", [dest])?;
        Ok(())
    }

    /// Makes the table equal to `entries`: adds new names, replaces the hash of
    /// a name whose token changed, removes names that are gone.
    pub fn sync_tokens(&self, entries: &[TokenEntry]) -> Result<TokenSync> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let mut sync = TokenSync::default();
        let ts = now();
        {
            let mut existing = tx.prepare("SELECT token_hash FROM tokens WHERE name = ?1")?;
            let mut upsert = tx.prepare(
                "INSERT INTO tokens (name, machine, tool, token_hash, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (name) DO UPDATE SET
                     machine = excluded.machine, tool = excluded.tool,
                     token_hash = excluded.token_hash, created_at = excluded.created_at",
            )?;
            for e in entries {
                let old: Option<Vec<u8>> =
                    existing.query_row([&e.name], |r| r.get(0)).optional()?;
                match old {
                    Some(h) if h == e.hash => continue,
                    Some(_) => sync.rotated += 1,
                    None => sync.added += 1,
                }
                // A rotated token may collide with another name's old hash
                // until that name is processed, so free the hash first.
                tx.execute(
                    "DELETE FROM tokens WHERE token_hash = ?1 AND name <> ?2",
                    params![e.hash.as_slice(), e.name],
                )?;
                upsert.execute(params![e.name, e.machine, e.tool, e.hash.as_slice(), ts])?;
            }
        }
        let keep: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        let current: Vec<String> = {
            let mut stmt = tx.prepare("SELECT name FROM tokens")?;
            stmt.query_map([], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?
        };
        for name in current.iter().filter(|n| !keep.contains(&n.as_str())) {
            // A steward session lives as long as its token: it ends with it.
            tx.execute(
                "UPDATE sessions SET left_at = ?2 WHERE steward = 1 AND left_at IS NULL
                   AND (machine, tool) = (SELECT machine, tool FROM tokens WHERE name = ?1)",
                params![name, ts],
            )?;
            tx.execute("DELETE FROM tokens WHERE name = ?1", [name])?;
            sync.removed += 1;
        }
        tx.commit()?;
        Ok(sync)
    }

    /// Who owns this token hash, if anyone. Notes the use.
    pub fn authenticate(&self, hash: &[u8; 32]) -> Result<Option<Agent>> {
        let conn = self.conn();
        let found = conn
            .query_row(
                "SELECT name, machine, tool FROM tokens WHERE token_hash = ?1",
                [hash.as_slice()],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        Agent {
                            machine: r.get(1)?,
                            tool: r.get(2)?,
                        },
                    ))
                },
            )
            .optional()?;
        let Some((name, agent)) = found else {
            return Ok(None);
        };
        let ts = now();
        conn.execute(
            "UPDATE tokens SET last_used_at = ?2
             WHERE name = ?1 AND (last_used_at IS NULL OR last_used_at <= ?3)",
            params![name, ts, ts - LAST_USED_GRANULARITY_SECS],
        )?;
        Ok(Some(agent))
    }
}

fn schema_version(conn: &Connection) -> rusqlite::Result<usize> {
    conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
        .map(|v| v as usize)
}

fn migrate(conn: &mut Connection) -> Result<()> {
    let found = schema_version(conn)?;
    if found > MIGRATIONS.len() {
        return Err(StoreError::NewerSchema {
            found,
            known: MIGRATIONS.len(),
        });
    }
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(found) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", (i + 1) as i64)?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
