//! Tests of `migrate-db`: what it refuses (a plain function, no database), that its table list
//! is the schema's, and, against a PostgreSQL server (`CHAPPE_TEST_POSTGRES_URL`), the copy of
//! a database with rows in every table.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use postgres::Client;
use postgres::types::Type;
use rusqlite::Connection;
use rusqlite::types::ValueRef;
use sha2::{Digest, Sha256};

use super::{Facts, MigrateError, TABLES, migrate_db, refusal};
use crate::config::Database;
use crate::storage::postgres::tests::server::TestDb;
use crate::storage::schema::MIGRATIONS;
use crate::store::{Store, StoreError};

const KNOWN: usize = 30;

fn facts(source: usize, target: Option<usize>, rows: &[(&str, i64)]) -> Facts {
    Facts {
        source_version: source,
        target_version: target,
        target_rows: rows.iter().map(|(t, n)| (t.to_string(), *n)).collect(),
    }
}

#[test]
fn a_current_source_into_an_empty_target_is_allowed() {
    assert!(refusal(&facts(KNOWN, None, &[]), KNOWN).is_none());
    assert!(refusal(&facts(KNOWN, Some(0), &[]), KNOWN).is_none());
    let empty = [("messages", 0), ("sessions", 0)];
    assert!(refusal(&facts(KNOWN, Some(KNOWN), &empty), KNOWN).is_none());
}

#[test]
fn a_source_of_another_version_is_refused() {
    let e = refusal(&facts(KNOWN + 1, None, &[]), KNOWN).unwrap();
    assert!(
        matches!(
            e,
            MigrateError::SourceNewer {
                found: 31,
                known: 30
            }
        ),
        "{e:?}"
    );
    assert!(e.to_string().contains("newer than this build"), "{e}");
    let e = refusal(&facts(KNOWN - 1, None, &[]), KNOWN).unwrap();
    assert!(
        matches!(
            e,
            MigrateError::SourceOlder {
                found: 29,
                known: 30
            }
        ),
        "{e:?}"
    );
    assert!(
        e.to_string()
            .contains("start this build's chappe-bus on it once"),
        "{e}"
    );
}

#[test]
fn a_target_at_another_version_is_refused() {
    for v in [1, KNOWN - 1, KNOWN + 1] {
        let e = refusal(&facts(KNOWN, Some(v), &[]), KNOWN).unwrap();
        assert!(
            matches!(e, MigrateError::TargetVersion { found, .. } if found == v),
            "{e:?}"
        );
        assert!(e.to_string().contains("needs an empty database"), "{e}");
    }
}

#[test]
fn a_target_with_rows_is_refused_and_named() {
    let rows = [("projects", 2), ("messages", 0), ("tokens", 1)];
    let e = refusal(&facts(KNOWN, Some(KNOWN), &rows), KNOWN).unwrap();
    let MigrateError::TargetNotEmpty(tables) = &e else {
        panic!("{e:?}")
    };
    assert_eq!(
        tables,
        &[("projects".to_string(), 2), ("tokens".to_string(), 1)]
    );
    let text = e.to_string();
    assert!(
        text.contains("not empty: projects (2), tokens (1)"),
        "{text}"
    );
    assert!(text.contains("nothing was changed"), "{text}");
}

/// The tables of a new SQLite database and their columns, in schema order.
fn sqlite_tables(conn: &Connection) -> Vec<(String, Vec<String>)> {
    let mut stmt = conn
        .prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
             ORDER BY name",
        )
        .unwrap();
    let names: Vec<String> = stmt
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    names
        .into_iter()
        .map(|t| {
            let mut stmt = conn
                .prepare("SELECT name FROM pragma_table_info(?1) ORDER BY cid")
                .unwrap();
            let cols = stmt
                .query_map([&t], |r| r.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            (t, cols)
        })
        .collect()
}

/// A table added to the schema, or a column added to a table, fails here until `migrate-db`
/// copies it.
#[test]
fn every_table_and_column_of_the_schema_is_copied() {
    let db = crate::storage::Sqlite::open_in_memory().unwrap();
    let schema = sqlite_tables(&db.conn());
    let mut listed: Vec<(String, Vec<String>)> = TABLES
        .iter()
        .map(|t| {
            let cols = t.columns.iter().map(|c| c.to_string()).collect();
            (t.name.to_string(), cols)
        })
        .collect();
    listed.sort();
    assert_eq!(listed, schema);
}

/// Each table comes after the tables it refers to, and the identity columns are the integer
/// primary keys named `id` that are not a reference to another table (SQLite rowids).
#[test]
fn tables_are_copied_after_the_tables_they_refer_to() {
    let db = crate::storage::Sqlite::open_in_memory().unwrap();
    let conn = db.conn();
    let mut seen = BTreeSet::new();
    for t in TABLES {
        let mut stmt = conn
            .prepare("SELECT \"table\", \"from\" FROM pragma_foreign_key_list(?1)")
            .unwrap();
        let keys: Vec<(String, String)> = stmt
            .query_map([t.name], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let parents: Vec<String> = keys.iter().map(|(p, _)| p.clone()).collect();
        for p in &parents {
            assert!(p == t.name || seen.contains(p), "{} before {p}", t.name);
        }
        seen.insert(t.name.to_string());
        let pk: Vec<(String, String)> = conn
            .prepare("SELECT name, type FROM pragma_table_info(?1) WHERE pk > 0")
            .unwrap()
            .query_map([t.name], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let rowid_id = pk == [("id".to_string(), "INTEGER".to_string())]
            && !keys.iter().any(|(_, from)| from == "id");
        assert_eq!(t.identity.is_some(), rowid_id, "{}", t.name);
    }
}

#[test]
fn a_newer_sqlite_file_is_refused_before_any_connection() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bus.db");
    drop(Store::open(&path).unwrap());
    Connection::open(&path)
        .unwrap()
        .pragma_update(None, "user_version", MIGRATIONS.len() as i64 + 1)
        .unwrap();
    // No server is needed: the source is refused first.
    let e = migrate_db(&path, "postgres://db.invalid/bus").unwrap_err();
    assert!(matches!(e, MigrateError::SourceNewer { .. }), "{e:?}");
}

#[test]
fn a_missing_sqlite_file_is_an_error_and_is_not_created() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("none.db");
    let e = migrate_db(&path, "postgres://db.invalid/bus").unwrap_err();
    assert!(
        matches!(e, MigrateError::Store(StoreError::Sqlite(_))),
        "{e:?}"
    );
    assert!(!path.exists());
}

fn file_hash(path: &Path) -> Vec<u8> {
    Sha256::digest(std::fs::read(path).unwrap()).to_vec()
}

const TOKEN: &str = "a-token-that-is-long-enough-0123456789";

/// A SQLite file with rows in every table: the golden fixture of `/metrics` and `/stats`,
/// and rows written directly for what it leaves empty. Closed, so the file is all there is.
pub(crate) fn populated(dir: &Path) -> PathBuf {
    let path = dir.join("bus.db");
    let store = crate::metrics::golden_tests::fixture(Store::open(&path).unwrap());
    let entry = crate::store::TokenEntry {
        name: "host-a.claude".into(),
        machine: "host-a".into(),
        tool: "claude".into(),
        hash: crate::auth::hash_token(TOKEN),
    };
    store.sync_tokens(&[entry]).unwrap();
    fill_the_rest(&store.conn());
    drop(store);
    let conn = Connection::open(&path).unwrap();
    for t in TABLES {
        let n: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM {}", t.name), [], |r| {
                r.get(0)
            })
            .unwrap();
        assert!(n > 0, "the fixture leaves {} empty", t.name);
    }
    drop(conn);
    path
}

/// Rows for the tables the fixture does not write, as the service would write them.
fn fill_the_rest(c: &Connection) {
    c.execute_batch(
        "INSERT INTO bus_leases VALUES ('app', 'ci', 'dev-1', 'use', 1800000000, 1800000600);
         INSERT INTO lease_waits VALUES ('app', 'ci', 'dev-2', 'exclusive', 600, 1800000000, 1800000900);
         INSERT INTO quiets (id, host, asker, why, at, by_at, reported_at)
             VALUES (1, 'host-a', 'dev-1', 'restart', 1800000000, 1800000900, NULL);
         INSERT INTO quiet_members VALUES (1, 'dev-2', 0, 1800000500);
         INSERT INTO pull_seen VALUES ('acme/app', 7, 'feat/x', 'open', 1800000000);
         INSERT INTO watches VALUES ('acme/app', 7, 'dev-2', 1800000000);
         INSERT INTO told_once VALUES ('k', 1800000000);
        INSERT INTO usage_counts VALUES ('m', 'claude', 's', '', 'x', 1800000000, 'a', 'demo', '',
                                          1, 2, 3, 4, 5, 6, 2, 1);
         INSERT OR IGNORE INTO usage_bus VALUES ('m', 'claude', 's', 'demo', 'h', 1800000000, 1);
         INSERT INTO usage_limits VALUES ('a', 'codex', 'seven_day', 1800000000, 1, 2, 3);
         INSERT INTO usage_accounts VALUES ('a', 'claude', 'max', 1800000000);
         INSERT INTO usage_formats VALUES ('m', 'codex', '9', 1800000000);
         INSERT INTO repo_files VALUES ('github', 'acme/demo', '.chappe.yaml', '', NULL, 1800000000);
         INSERT INTO usage_salt VALUES (1, 'salt');
         INSERT INTO notes (handle, text, created_at, delivered_at)
             VALUES ('dev@host-a', 'a note', 1800000000, NULL);
         INSERT OR IGNORE INTO leases (repo, issue, comment_id, title, kind, agent, action,
                                       result, starts, until, created_at)
             VALUES ('acme/demo', 7, 70, 'the lease', 'exclusive', 'dev@host-a', 'deploy',
                     NULL, NULL, 1800090000, 1800000000);
         INSERT OR IGNORE INTO main_state (repo, workflow, red, since)
             VALUES ('acme/demo', 'ci', 1, 1800000000);
         INSERT OR IGNORE INTO claims (repo, issue, comment_id, title, agent, worktree, branch,
                                       state, at)
             VALUES ('acme/demo', 8, 80, 'the claim', 'dev@host-a', '/w', 'feat/y', 'claimed',
                     1800000000);
         INSERT OR IGNORE INTO steward_notices (agent, pull, head, reason, message_id, at)
             VALUES ('lineworker', 'acme/demo#3', 'abc', 'red', 1, 1800000000);
         INSERT OR IGNORE INTO collisions (repo, path, a, b, at)
             VALUES ('acme/demo', 'src/lib.rs', 'dev@host-a', 'web@host-a', 1800000000);
         INSERT OR IGNORE INTO introductions (a, b, head, at)
             VALUES ('dev@host-a', 'web@host-a', 'abc123', 1800000000);
         INSERT OR IGNORE INTO message_rollup (day, project, topic, kind, source, from_tool,
                                               to_tool, n, answered, expired, closed)
             VALUES (20833, 'demo', 'general', 'ask', 'agent', 'claude', 'codex', 3, 2, 1, 1);
         INSERT OR IGNORE INTO latency_rollup (day, kind, project, secs, n)
             VALUES (20833, 'answer', 'demo', 30, 2);
         INSERT OR IGNORE INTO owner_reads (project, topic, last_id) VALUES ('demo', 'general', 2);
         INSERT OR IGNORE INTO owner_seen (key, at) VALUES ('ask:1', 1800000000);
         INSERT OR IGNORE INTO digests (project, day) VALUES ('demo', 20833);
         INSERT OR IGNORE INTO activity (kind, repo, ref, project, at)
             VALUES ('claimed', 'acme/demo', '#8', 'demo', 1800000000);
         INSERT OR IGNORE INTO forge_deliveries (id, at) VALUES ('d-9', 1800000000);
         INSERT OR IGNORE INTO hosts (machine, last_poll) VALUES ('host-b', 1800000000);
         INSERT OR IGNORE INTO host_report (machine, reported_at, body)
             VALUES ('host-b', 1800000000, '{\"version\":\"0.0.0\",\"os\":\"linux\"}');
         INSERT OR IGNORE INTO tasks (forge, repo, number, kind, title, state, assignees, labels,
                                      closes, first_seen, updated_at)
             VALUES ('github', 'acme/demo', 12, 'pull', 'Fix', 'open', 'alice', 'bug\nui', '3,4',
                     1800000000, 1800000000);
         INSERT OR IGNORE INTO ask_closed (message_id, at) VALUES (2, 1800000000);
         INSERT OR IGNORE INTO pull_offers (message_id, agent, pull, head, reason, project, topic,
                                            sender, text, at, taken_by, taken_at, fell_back_at)
             VALUES (1, 'lineworker', 'acme/demo#4', 'abc', 'checks-red', 'demo', 'general',
                     'steward-1', 'a check is red', 1800000000, 'dev@host-a', 1800000060, NULL);",
    )
    .unwrap();
}

/// A row as text: each value as text (`None` for NULL, blobs in hex).
type TextRow = Vec<Option<String>>;

/// Every row of `table`, sorted.
fn sqlite_rows(c: &Connection, table: &super::Table) -> Vec<TextRow> {
    let sql = format!("SELECT {} FROM {}", table.columns.join(", "), table.name);
    let mut stmt = c.prepare(&sql).unwrap();
    let mut rows: Vec<TextRow> = stmt
        .query_map([], |r| {
            Ok((0..table.columns.len())
                .map(|i| match r.get_ref(i).unwrap() {
                    ValueRef::Null => None,
                    ValueRef::Integer(n) => Some(n.to_string()),
                    ValueRef::Text(t) => Some(String::from_utf8(t.to_vec()).unwrap()),
                    ValueRef::Blob(b) => Some(hex(b)),
                    ValueRef::Real(_) => panic!("no REAL columns"),
                })
                .collect())
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    rows.sort();
    rows
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn postgres_rows(c: &mut Client, table: &super::Table) -> Vec<TextRow> {
    let sql = format!("SELECT {} FROM {}", table.columns.join(", "), table.name);
    let mut rows: Vec<TextRow> = c
        .query(&sql, &[])
        .unwrap()
        .iter()
        .map(|r| {
            (0..table.columns.len())
                .map(|i| match *r.columns()[i].type_() {
                    Type::INT8 => r
                        .try_get::<_, Option<i64>>(i)
                        .unwrap()
                        .map(|n| n.to_string()),
                    Type::TEXT => r.try_get::<_, Option<String>>(i).unwrap(),
                    Type::BYTEA => r.try_get::<_, Option<Vec<u8>>>(i).unwrap().map(|b| hex(&b)),
                    ref other => panic!("type {other}"),
                })
                .collect()
        })
        .collect();
    rows.sort();
    rows
}

/// `/metrics` (normalised as the golden test does) and the numbers of `/stats`.
fn pages(s: &Store) -> (String, String) {
    use crate::metrics::golden_tests::{NOW, normalise_metrics, render_stats_text};
    (
        normalise_metrics(&s.scrape(NOW).unwrap()),
        render_stats_text(&s.stats(NOW).unwrap()),
    )
}

/// What the service reads of messages, sessions, tokens and threads.
fn reads(s: &Store) -> Vec<String> {
    use crate::metrics::golden_tests::NOW;
    use crate::registry::Filter;
    let all = Filter {
        include_stewards: true,
        ..Filter::default()
    };
    let mut out = vec![
        format!("{:?}", s.sessions(all, NOW).unwrap()),
        format!("{:?}", s.nav_at(NOW).unwrap()),
        format!("{:?}", s.pending_approvals(NOW).unwrap()),
        format!("{:?}", s.notifications(NOW).unwrap()),
        format!(
            "{:?}",
            s.authenticate(&crate::auth::hash_token(TOKEN)).unwrap()
        ),
    ];
    for id in 1..=12 {
        out.push(format!("{id}: {:?}", s.thread(id).unwrap()));
    }
    out
}

#[test]
fn a_populated_database_is_copied_whole_and_the_bus_works_on_it() {
    use crate::metrics::golden_tests::NOW;
    let Some(db) = TestDb::new() else { return };
    let dir = tempfile::tempdir().unwrap();
    let path = populated(dir.path());
    let before = file_hash(&path);

    let summary = migrate_db(&path, &db.url()).unwrap();
    assert_eq!(file_hash(&path), before, "the SQLite file is not touched");
    assert_eq!(summary.tables.len(), TABLES.len());

    // Every row of every table, value for value.
    let source = Connection::open(&path).unwrap();
    let mut c = db.client();
    for t in TABLES {
        let rows = sqlite_rows(&source, t);
        assert_eq!(postgres_rows(&mut c, t), rows, "{}", t.name);
        let copied = (t.name, rows.len() as i64);
        assert!(summary.tables.contains(&copied), "{}", t.name);
    }
    drop((source, c));

    // The service reads the same on both, and the pages say the same.
    let sqlite = Store::open(&path).unwrap();
    let pg = Store::open_db(&Database::parse(&db.url()).unwrap()).unwrap();
    assert_eq!(pages(&pg), pages(&sqlite));
    assert_eq!(reads(&pg), reads(&sqlite));

    // The identity goes on after the copied ids.
    let last: i64 = sqlite
        .conn()
        .query_row("SELECT MAX(id) FROM messages", [], |r| r.get(0))
        .unwrap();
    drop(sqlite);
    let demo = crate::registry::Filter {
        project: Some("demo"),
        ..Default::default()
    };
    let dev = pg.sessions(demo, NOW).unwrap().remove(0).handle;
    let dm = pg.owner_dm(&dev, "after the move", NOW).unwrap();
    assert_eq!(dm.message.id, last + 1, "a fresh id, no collision");
}

#[test]
fn a_target_with_rows_is_refused_and_left_as_it_was() {
    let Some(db) = TestDb::new() else { return };
    let dir = tempfile::tempdir().unwrap();
    let path = populated(dir.path());
    let store = Store::open_db(&Database::parse(&db.url()).unwrap()).unwrap();
    store.ensure_projects(&["other".into()]).unwrap();
    drop(store);
    let e = migrate_db(&path, &db.url()).unwrap_err();
    assert!(
        matches!(&e, MigrateError::TargetNotEmpty(t) if t.contains(&("projects".into(), 1))),
        "{e:?}"
    );
    let n: i64 = db
        .client()
        .query_one("SELECT COUNT(*) FROM projects", &[])
        .unwrap()
        .try_get(0)
        .unwrap();
    assert_eq!(n, 1);
}

#[test]
fn a_target_at_another_version_is_refused_untouched() {
    let Some(db) = TestDb::new() else { return };
    let dir = tempfile::tempdir().unwrap();
    let path = populated(dir.path());
    drop(db.open().unwrap());
    let older = MIGRATIONS.len() as i64 - 1;
    let mut c = db.client();
    c.execute("UPDATE schema_version SET version = $1", &[&older])
        .unwrap();
    let e = migrate_db(&path, &db.url()).unwrap_err();
    assert!(matches!(e, MigrateError::TargetVersion { .. }), "{e:?}");
    let v: i64 = c
        .query_one("SELECT version FROM schema_version", &[])
        .unwrap()
        .try_get(0)
        .unwrap();
    assert_eq!(v, older, "not migrated");
}

#[test]
fn a_running_bus_on_the_target_blocks_it() {
    let Some(db) = TestDb::new() else { return };
    let dir = tempfile::tempdir().unwrap();
    let path = populated(dir.path());
    let bus = db.open().unwrap();
    let e = migrate_db(&path, &db.url()).unwrap_err();
    assert!(
        matches!(e, MigrateError::Store(StoreError::PostgresLocked)),
        "{e:?}"
    );
    assert!(e.to_string().contains("another chappe-bus"), "{e}");
    drop(bus);
}

/// A row PostgreSQL refuses half way through: nothing is committed, not even the schema.
#[test]
fn a_failed_copy_leaves_the_target_empty() {
    let Some(db) = TestDb::new() else { return };
    let dir = tempfile::tempdir().unwrap();
    let path = populated(dir.path());
    // A delivery of a message that does not exist: SQLite with its foreign keys off takes it.
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "PRAGMA foreign_keys = OFF;
             INSERT INTO deliveries (message_id, handle, state) VALUES (999999, 'x', 'queued');",
        )
        .unwrap();
    let e = migrate_db(&path, &db.url()).unwrap_err();
    assert!(
        matches!(e, MigrateError::Store(StoreError::Postgres(_))),
        "{e:?}"
    );
    let tables: i64 = db
        .client()
        .query_one(
            "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = current_schema()",
            &[],
        )
        .unwrap()
        .try_get(0)
        .unwrap();
    assert_eq!(tables, 0, "rolled back whole");
}
