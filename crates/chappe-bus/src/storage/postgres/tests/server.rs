//! Tests against a PostgreSQL server: `CHAPPE_TEST_POSTGRES_URL` names one (a user that may
//! create databases). Each test gets a database of its own and drops it at the end. Without
//! the variable the tests are skipped on a developer's machine, but fail in CI on Linux,
//! where the workflow provides a server (ADR 0004: PostgreSQL is not skipped in CI).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use postgres::{Client, Config, NoTls};

use super::super::connect;
use super::super::{Postgres, StoreError};
use crate::config::Database;
use crate::storage::Sqlite;
use crate::storage::schema::MIGRATIONS;
use crate::store::Store;

/// Whether a missing server is a failure: in CI (`CI` set, as GitHub Actions does) on Linux,
/// the one platform whose jobs have a PostgreSQL service container.
pub(super) fn server_required(linux: bool, ci: Option<&str>) -> bool {
    linux && ci.is_some_and(|v| !v.is_empty() && v != "false")
}

#[test]
fn a_missing_server_fails_only_in_ci_on_linux() {
    assert!(server_required(true, Some("true")));
    assert!(!server_required(true, None));
    assert!(!server_required(true, Some("false")));
    assert!(
        !server_required(false, Some("true")),
        "macOS and Windows run SQLite only"
    );
}

/// The server's URL, or `None` (and a note) when the tests are skipped.
fn server() -> Option<String> {
    match std::env::var("CHAPPE_TEST_POSTGRES_URL") {
        Ok(url) if !url.trim().is_empty() => Some(url),
        _ => {
            let ci = std::env::var("CI").ok();
            assert!(
                !server_required(cfg!(target_os = "linux"), ci.as_deref()),
                "CHAPPE_TEST_POSTGRES_URL is not set: in CI the PostgreSQL tests must run, \
                 not be skipped (see the service container in .github/workflows)"
            );
            eprintln!("skipped: set CHAPPE_TEST_POSTGRES_URL to run the PostgreSQL tests");
            None
        }
    }
}

/// A database of its own for one test, dropped at the end. The contract suite runs on it
/// too.
pub(crate) struct TestDb {
    base: String,
    name: String,
}

static NEXT: AtomicUsize = AtomicUsize::new(0);

impl TestDb {
    pub(crate) fn new() -> Option<TestDb> {
        let base = server()?;
        let name = format!(
            "chappe_test_{}_{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let db = TestDb { base, name };
        let mut admin = db.admin();
        // One statement each: several in one string would run as one transaction, which
        // these refuse.
        admin
            .batch_execute(&format!("DROP DATABASE IF EXISTS {} WITH (FORCE)", db.name))
            .unwrap();
        admin
            .batch_execute(&format!("CREATE DATABASE {}", db.name))
            .unwrap();
        Some(db)
    }

    fn base_config(&self) -> Config {
        connect::settings(&self.base, |k| std::env::var(k).ok()).unwrap()
    }

    fn admin(&self) -> Client {
        self.base_config().connect(NoTls).unwrap()
    }

    fn config(&self) -> Config {
        let mut c = self.base_config();
        c.dbname(&self.name);
        c
    }

    /// The URL of the server with this test's database.
    pub(crate) fn url(&self) -> String {
        let sep = if self.base.contains('?') { '&' } else { '?' };
        format!("{}{sep}dbname={}", self.base, self.name)
    }

    /// The TLS settings of the server's URL.
    pub(in crate::storage) fn tls(&self) -> connect::Tls {
        connect::tls(&self.base, |k| std::env::var(k).ok()).unwrap()
    }

    pub(in crate::storage) fn open(&self) -> Result<Postgres, StoreError> {
        Postgres::open_with(self.config(), self.tls(), Vec::new())
    }

    /// A connection of the test's own, to look at what the backend did.
    pub(in crate::storage) fn client(&self) -> Client {
        self.config().connect(NoTls).unwrap()
    }
}

impl Drop for TestDb {
    fn drop(&mut self) {
        let _ = self.admin().batch_execute(&format!(
            "DROP DATABASE IF EXISTS {} WITH (FORCE)",
            self.name
        ));
    }
}

#[test]
fn it_connects_by_url_and_creates_the_schema() {
    let Some(db) = TestDb::new() else { return };
    let pg = Postgres::open(&db.url()).unwrap();
    pg.ping().unwrap();
    assert_eq!(pg.schema_version().unwrap(), MIGRATIONS.len());
}

#[test]
fn a_second_bus_is_refused_until_the_first_one_is_gone() {
    let Some(db) = TestDb::new() else { return };
    let first = db.open().unwrap();
    let err = db.open().err().unwrap();
    assert!(matches!(err, StoreError::PostgresLocked), "{err:?}");
    assert!(err.to_string().contains("another chappe-bus"), "{err}");
    drop(first);
    // The server frees the lock when it has seen the connection close.
    let start = Instant::now();
    loop {
        match db.open() {
            Ok(_) => break,
            Err(StoreError::PostgresLocked) if start.elapsed() < Duration::from_secs(5) => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => panic!("{e}"),
        }
    }
}

#[test]
fn migrations_run_once() {
    let Some(db) = TestDb::new() else { return };
    drop(db.open().unwrap());
    let mut c = db.client();
    c.batch_execute("INSERT INTO projects (name) VALUES ('demo')")
        .unwrap();
    drop(db.open().unwrap());
    let rows = c.query("SELECT version FROM schema_version", &[]).unwrap();
    assert_eq!(rows.len(), 1, "one row");
    assert_eq!(rows[0].get::<_, i64>(0), MIGRATIONS.len() as i64);
    let n: i64 = c
        .query_one("SELECT count(*) FROM projects", &[])
        .unwrap()
        .get(0);
    assert_eq!(n, 1, "a second start changes nothing");
}

#[test]
fn a_newer_schema_is_refused() {
    let Some(db) = TestDb::new() else { return };
    drop(db.open().unwrap());
    db.client()
        .execute(
            "UPDATE schema_version SET version = $1",
            &[&(MIGRATIONS.len() as i64 + 1)],
        )
        .unwrap();
    let err = db.open().err().unwrap();
    assert!(matches!(err, StoreError::NewerSchema { .. }), "{err:?}");
}

#[test]
fn a_server_error_does_not_show_the_password() {
    let Some(db) = TestDb::new() else { return };
    let secret = ["made", "up", "pw"].join("-");
    let mut c = db.config();
    c.password(secret.as_str())
        .dbname("chappe_no_such_database");
    let err = Postgres::open_with(c, db.tls(), vec![secret.clone()])
        .err()
        .unwrap();
    let text = format!("{err} {err:?}");
    assert!(text.contains("cannot connect"), "{text}");
    assert!(!text.contains(&secret), "{text}");
}

/// The service starts on PostgreSQL as `serve` starts it, and answers: the owner's page,
/// `/stats` and the scraper's `/metrics`, with every area of the store behind them.
/// The test's database is made and dropped outside the runtime, on a connection of the
/// test's own (the client of `TestDb` would panic inside it).
#[test]
fn the_service_starts_on_postgres_and_serves_metrics_and_stats() {
    let Some(db) = TestDb::new() else { return };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(serve_on_postgres(&db));
}

async fn serve_on_postgres(db: &TestDb) {
    use crate::auth;
    use crate::messaging::Outgoing;
    use crate::registry::NewSession;
    use crate::store::{Agent, TokenEntry};
    use crate::web::testutil::{call, get_req};
    use crate::web::{AppState, router};
    use axum::http::StatusCode;
    use tokio::sync::watch;

    let now = crate::store::now();
    let mut store = Store::open_db(&Database::parse(&db.url()).unwrap()).unwrap();
    store
        .set_steward_tools(&["lineworker".into()], now)
        .unwrap();
    store
        .ensure_projects(&["all".into(), "demo".into()])
        .unwrap();
    let entry = TokenEntry {
        name: "host-a.claude".into(),
        machine: "host-a".into(),
        tool: "claude".into(),
        hash: auth::hash_token("a-token-that-is-long-enough-0123456789"),
    };
    assert_eq!(store.sync_tokens(&[entry]).unwrap().added, 1);
    assert!(matches!(
        store.backup_to(std::path::Path::new("copy.db")),
        Err(StoreError::Unsupported(_))
    ));
    let agent = Agent {
        machine: "host-a".into(),
        tool: "claude".into(),
    };
    let new = NewSession {
        roles: vec!["dev".into()],
        project: "demo".into(),
        ..NewSession::default()
    };
    let dev = store.register(&agent, new, now).unwrap().handle;
    let note = Outgoing {
        handle: dev,
        kind: "announce".into(),
        what: Some("the build is green".into()),
        ..Outgoing::default()
    };
    store.send(&agent, note, now).unwrap();
    store
        .log_webhook("github", "acme/demo", "merged", "accepted", now)
        .unwrap();
    store.log_wake("host-a", "listener", now).unwrap();
    store.post_digests(now).unwrap();

    let state = AppState::new(store, watch::channel(false).1);
    let app = router(state.clone());
    let scraper = crate::metrics::router(state);
    let (status, _, body) = call(&app, get_req("/healthz")).await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, "ok\n"));
    let (status, _, body) = call(&app, get_req("/")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _, body) = call(&app, get_req("/stats")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for needle in ["Metrics", "acme/demo", "host-a"] {
        assert!(body.contains(needle), "{needle}: {body}");
    }
    let (status, _, body) = call(&scraper, get_req("/metrics")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for needle in [
        "chappe_messages_total{project=\"all\",kind=\"announce\",source=\"agent\"} 1\n",
        &format!("chappe_database_schema_version {}\n", MIGRATIONS.len()),
        "chappe_database_size_bytes ",
    ] {
        assert!(body.contains(needle), "{needle}: {body}");
    }
}

/// The registry and wake areas through the store, as the service uses them: tokens synced
/// and checked, a session and what its host reports about its process, a host's poll.
#[test]
fn the_store_keeps_tokens_sessions_and_hosts_on_postgres() {
    use crate::registry::NewSession;
    use crate::store::{Agent, TokenEntry};
    use std::collections::HashMap;

    let Some(db) = TestDb::new() else { return };
    let store = Store::open_db(&Database::parse(&db.url()).unwrap()).unwrap();
    let agent = Agent {
        machine: "host-a".into(),
        tool: "claude".into(),
    };
    let entry = TokenEntry {
        name: "a.claude".into(),
        machine: agent.machine.clone(),
        tool: agent.tool.clone(),
        hash: [7; 32],
    };
    let sync = store.sync_tokens(std::slice::from_ref(&entry)).unwrap();
    assert_eq!(sync.added, 1);
    assert_eq!(store.authenticate(&[7; 32]).unwrap(), Some(agent.clone()));
    assert_eq!(store.authenticate(&[8; 32]).unwrap(), None);

    let now = crate::store::now();
    let new = NewSession {
        roles: vec!["audio".into()],
        project: "p".into(),
        session_id: Some("sid-1".into()),
        ..NewSession::default()
    };
    store
        .atomic(|tx| tx.insert_session("audio-1", &agent, &new, false, now))
        .unwrap();
    let running = HashMap::from([("claude".to_string(), Vec::new())]);
    store.note_processes(&agent, &running, now + 1).unwrap();
    let session = store.session("audio-1").unwrap().unwrap();
    assert_eq!(
        session.process_gone_at,
        Some(now + 1),
        "no process reported"
    );

    store.host_is_up("host-a", now + 2);
    assert_eq!(store.host_last_poll("host-a").unwrap(), Some(now + 2));
    assert_eq!(store.sync_tokens(&[]).unwrap().removed, 1);
    assert_eq!(store.authenticate(&[7; 32]).unwrap(), None);
}

/// The messaging, approval and notification areas through the store, as the service uses
/// them: an ask sent and read, its answer, a request for approval decided by the owner, and
/// a question to the owner in the notifications.
#[test]
fn the_store_sends_reads_approves_and_notifies_on_postgres() {
    use crate::messaging::{ApprovalState, Outgoing};
    use crate::registry::NewSession;
    use crate::store::Agent;

    let Some(db) = TestDb::new() else { return };
    let store = Store::open_db(&Database::parse(&db.url()).unwrap()).unwrap();
    store
        .ensure_projects(&["all".into(), "demo".into()])
        .unwrap();
    let agent = |machine: &str| Agent {
        machine: machine.into(),
        tool: "claude".into(),
    };
    let register = |machine: &str, role: &str| {
        let new = NewSession {
            roles: vec![role.into()],
            project: "demo".into(),
            ..NewSession::default()
        };
        store.register(&agent(machine), new, 1_000).unwrap().handle
    };
    let dev = register("host-a", "dev");
    let audio = register("host-b", "audio");
    let out = |handle: &str, kind: &str| Outgoing {
        handle: handle.into(),
        kind: kind.into(),
        ..Outgoing::default()
    };

    let ask = Outgoing {
        to: Some("@audio".into()),
        what: Some("check the sound".into()),
        why: Some("it is broken".into()),
        expect: Some("works or not".into()),
        by: Some("30m".into()),
        ..out(&dev, "ask")
    };
    let id = store
        .send(&agent("host-a"), ask, 1_001)
        .unwrap()
        .id
        .unwrap();
    let inbox = store.inbox(&agent("host-b"), &audio, 1_002).unwrap();
    assert_eq!(inbox.messages.len(), 1);
    assert_eq!(inbox.messages[0].id, id);
    let answer = Outgoing {
        ask: Some(id),
        result: Some("sound works".into()),
        ..out(&audio, "answer")
    };
    store.send(&agent("host-b"), answer, 1_060).unwrap();
    let back = store.inbox(&agent("host-a"), &dev, 1_061).unwrap();
    assert!(back.messages[0].rendered.contains("sound works"));

    let request = Outgoing {
        action: Some("merge".into()),
        target: Some("acme/app#7".into()),
        head: Some("abc1234".into()),
        why: Some("CI is green".into()),
        ..out(&dev, "approve")
    };
    let card = store
        .send(&agent("host-a"), request, 1_100)
        .unwrap()
        .id
        .unwrap();
    assert_eq!(store.pending_approvals(1_101).unwrap().len(), 1);
    let decided = store.decide_approval(card, true, 1_102).unwrap().unwrap();
    assert_eq!(decided.state, ApprovalState::Approved);
    assert!(store.pending_approvals(1_103).unwrap().is_empty());

    let question = Outgoing {
        topic: Some("general".into()),
        what: Some("which driver?".into()),
        why: Some("two exist".into()),
        expect: Some("a name".into()),
        ..out(&dev, "owner")
    };
    store.send(&agent("host-a"), question, 1_200).unwrap();
    let listed = store.notifications(1_201).unwrap();
    assert!(
        listed
            .iter()
            .any(|n| n.text.contains("which driver?") && !n.seen),
        "{listed:?}"
    );
    store.mark_notifications_seen(&listed, 1_202).unwrap();
    assert_eq!(store.unseen_notifications(1_203).unwrap(), 0);
}

/// Where the PostgreSQL backend orders text, it orders by bytes, as SQLite compares text,
/// whatever the collation of the database (that of the test server is `en_US.utf8`, which
/// puts `a` before `B` and ignores `_`).
#[test]
fn text_is_ordered_by_bytes_whatever_the_collation() {
    use crate::activity::Activity;
    use crate::registry::{Filter, NewSession};
    use crate::storage::{ActivityStore, RegistryStore, WakeStore};
    use crate::store::{Agent, TokenEntry};

    let Some(db) = TestDb::new() else { return };
    let pg = db.open().unwrap();
    let names = ["b.x", "_.x", "B.x", "a.x"];
    for (i, name) in names.into_iter().enumerate() {
        let entry = TokenEntry {
            name: name.into(),
            machine: "host-a".into(),
            tool: "x".into(),
            hash: [i as u8 + 1; 32],
        };
        pg.replace_token(&entry, 1).unwrap();
    }
    let stored: Vec<_> = pg
        .stored_tokens()
        .unwrap()
        .into_iter()
        .map(|t| t.name)
        .collect();
    assert_eq!(stored, ["B.x", "_.x", "a.x", "b.x"]);

    let agent = |tool: &str| Agent {
        machine: "host-a".into(),
        tool: tool.into(),
    };
    let handles = ["b-1", "_-1", "B-1", "a-1"];
    for (i, h) in handles.into_iter().enumerate() {
        let new = NewSession {
            roles: vec!["dev".into()],
            project: "p".into(),
            session_id: Some(format!("sid-{i}")),
            ..NewSession::default()
        };
        pg.insert_session(h, &agent("claude"), &new, false, 1_000)
            .unwrap();
        let record = Activity {
            tool: Some("Edit".into()),
            command: None,
            files: vec!["src/lib.rs".into()],
            repo: Some("example.org/acme/app".into()),
            root: None,
            at: 1_000,
        };
        pg.set_activity(h, &record).unwrap();
    }
    let expected = ["B-1", "_-1", "a-1", "b-1"];
    let live: Vec<_> = pg
        .live_sessions(Filter::default(), 1_000)
        .unwrap()
        .into_iter()
        .map(|s| s.handle)
        .collect();
    assert_eq!(live, expected);
    let records: Vec<_> = pg
        .process_records("host-a", "claude", 0)
        .unwrap()
        .into_iter()
        .map(|p| p.handle)
        .collect();
    assert_eq!(records, expected);
    let edits: Vec<_> = pg
        .reported_edits("p", 0, 0)
        .unwrap()
        .into_iter()
        .map(|e| e.handle)
        .collect();
    assert_eq!(edits, expected);

    for (h, tool) in [
        ("steward-1", "bot"),
        ("steward-2", "_bot"),
        ("steward-3", "Bot"),
    ] {
        let new = NewSession {
            roles: vec!["steward".into()],
            project: "p".into(),
            ..NewSession::default()
        };
        pg.insert_session(h, &agent(tool), &new, true, 1_000)
            .unwrap();
    }
    assert_eq!(pg.live_steward_tools().unwrap(), ["Bot", "_bot", "bot"]);
}

/// The client runs its own runtime on a thread of its own, so the service's handlers, which
/// run inside Tokio, can use the store (the client alone would panic there).
#[test]
fn it_works_inside_the_service_runtime() {
    let Some(db) = TestDb::new() else { return };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(async {
        let pg = db.open().unwrap();
        pg.ping().unwrap();
        assert_eq!(pg.atomic(|_| Ok(1)).unwrap(), 1);
    });
}

/// `(table, column, type, not null)` of every table, in column order.
type Columns = Vec<(String, String, String, bool)>;

fn sqlite_columns() -> (Columns, Vec<String>) {
    let db = Sqlite::open_in_memory().unwrap();
    let conn = db.conn();
    let mut stmt = conn
        .prepare(
            "SELECT m.name, c.name, c.type, c.\"notnull\" OR c.pk > 0
             FROM sqlite_master m, pragma_table_info(m.name) c
             WHERE m.type = 'table' ORDER BY m.name, c.cid",
        )
        .unwrap();
    let columns = stmt
        .query_map([], |r| {
            let ty: String = r.get(2)?;
            let ty = match ty.as_str() {
                "INTEGER" => "bigint",
                "TEXT" => "text",
                "BLOB" => "bytea",
                other => panic!("type {other}"),
            };
            Ok((r.get(0)?, r.get(1)?, ty.to_string(), r.get(3)?))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let mut stmt = conn
        .prepare(
            "SELECT name FROM sqlite_master WHERE type = 'index' AND sql IS NOT NULL ORDER BY name",
        )
        .unwrap();
    let indexes = stmt
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    (columns, indexes)
}

/// The PostgreSQL schema has every table, column (in the same order, of the matching type and
/// nullability) and index of the SQLite one, and no other.
#[test]
fn the_postgres_schema_matches_the_sqlite_one() {
    let Some(db) = TestDb::new() else { return };
    drop(db.open().unwrap());
    let mut c = db.client();
    let columns: Columns = c
        .query(
            "SELECT table_name::text, column_name::text, data_type::text, is_nullable = 'NO'
             FROM information_schema.columns
             WHERE table_schema = current_schema() AND table_name <> 'schema_version'
             ORDER BY table_name, ordinal_position",
            &[],
        )
        .unwrap()
        .iter()
        .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3)))
        .collect();
    let indexes: Vec<String> = c
        .query(
            "SELECT indexname::text FROM pg_indexes
             WHERE schemaname = current_schema()
               AND indexname NOT IN (SELECT conname FROM pg_constraint)
             ORDER BY indexname",
            &[],
        )
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    let (sqlite_columns, sqlite_indexes) = sqlite_columns();
    // Sorted here, by table only (a stable sort keeps the column order): the two databases
    // collate names differently.
    let by_table = |mut c: Columns| {
        c.sort_by(|a, b| a.0.cmp(&b.0));
        c
    };
    let sorted = |mut i: Vec<String>| {
        i.sort();
        i
    };
    assert_eq!(by_table(columns), by_table(sqlite_columns));
    assert_eq!(sorted(indexes), sorted(sqlite_indexes));
}
