use super::*;

fn store() -> Store {
    Store::open_in_memory().unwrap()
}

fn entry(name: &str, byte: u8) -> TokenEntry {
    let (machine, tool) = name.split_once('.').unwrap();
    TokenEntry {
        name: name.into(),
        machine: machine.into(),
        tool: tool.into(),
        hash: [byte; 32],
    }
}

#[test]
fn new_database_is_at_the_latest_schema() {
    assert_eq!(store().schema_version().unwrap(), MIGRATIONS.len());
}

#[test]
fn the_names_of_gitea_become_the_names_of_the_forge() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bus.db");
    {
        let conn = old_database(&path, 10);
        conn.execute("INSERT INTO projects (name) VALUES ('demo')", [])
            .unwrap();
        conn.execute(
            "INSERT INTO topics (project, name, about, created_by, created_at)
             VALUES ('demo', 'events', 'Gitea events: leases, red main, releases, daily summary', 'system', 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages (project, topic, sender, kind, text, created_at)
             VALUES ('demo', 'events', 'gitea', 'notice', 'Lease taken', 1)",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO gitea_deliveries (id, at) VALUES ('d1', 1)", [])
            .unwrap();
    }
    let s = Store::open(&path).unwrap();
    let conn = s.conn();
    let delivery: String = conn
        .query_row("SELECT id FROM forge_deliveries", [], |r| r.get(0))
        .unwrap();
    assert_eq!(delivery, "d1");
    let sender: String = conn
        .query_row("SELECT sender FROM messages", [], |r| r.get(0))
        .unwrap();
    assert_eq!(sender, "forge");
    let about: String = conn
        .query_row("SELECT about FROM topics WHERE name = 'events'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(about.starts_with("Forge events"));
}

#[test]
fn migrations_are_applied_once_and_survive_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bus.db");
    {
        let s = Store::open(&path).unwrap();
        s.ensure_project("all").unwrap();
        s.post_for_test("all", "hello");
    }
    let s = Store::open(&path).unwrap();
    assert_eq!(s.schema_version().unwrap(), MIGRATIONS.len());
    assert_eq!(s.recent_messages("all", "general", 10).unwrap().len(), 1);
}

/// A database as an older version left it: the first `version` migrations applied.
fn old_database(path: &Path, version: usize) -> Connection {
    let conn = Connection::open(path).unwrap();
    conn.pragma_update(None, "foreign_keys", "ON").unwrap();
    for step in &MIGRATIONS[..version] {
        conn.execute_batch(step.sqlite).unwrap();
    }
    conn.pragma_update(None, "user_version", version as i64)
        .unwrap();
    conn
}

#[test]
fn a_v1_database_is_upgraded_and_keeps_its_data() {
    // What was deployed first: schema v1 (rooms, messages, tokens), with a message.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bus.db");
    {
        let conn = old_database(&path, 1);
        conn.execute("INSERT INTO rooms (name) VALUES ('all')", [])
            .unwrap();
        conn.execute(
            "INSERT INTO messages (room, topic, sender, kind, text, created_at)
             VALUES ('all', 'laptop', 'owner', 'announce', 'kept', 1)",
            [],
        )
        .unwrap();
    }
    let s = Store::open(&path).unwrap();
    assert_eq!(s.schema_version().unwrap(), MIGRATIONS.len());
    let sessions: i64 = s
        .conn()
        .query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(sessions, 0);
    let messages = s.recent_messages("all", "general", 10).unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(
        messages[0].text, "[laptop] kept",
        "the old topic is kept as a prefix"
    );
}

#[test]
fn a_v2_database_gets_general_in_every_project() {
    // What is deployed now: schema v2, rooms all and demo, no messages.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bus.db");
    {
        let conn = old_database(&path, 2);
        conn.execute("INSERT INTO rooms (name) VALUES ('all'), ('demo')", [])
            .unwrap();
        conn.execute(
            "INSERT INTO sessions (handle, machine, tool, roles, project, registered_at, last_seen)
             VALUES ('audio-1', 'mac', 'codex', 'audio', 'demo', 5, 5)",
            [],
        )
        .unwrap();
    }
    let s = Store::open(&path).unwrap();
    assert_eq!(s.schema_version().unwrap(), MIGRATIONS.len());
    let nav = s.nav().unwrap();
    let names: Vec<_> = nav.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["all", "demo"]);
    for project in &nav {
        let topics: Vec<_> = project.topics.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(topics, ["general", "events"], "{}", project.name);
    }
    let sessions: i64 = s
        .conn()
        .query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(sessions, 1, "sessions survive");
}

#[test]
fn a_v3_database_gets_the_message_tables_and_keeps_its_messages() {
    // What is deployed now: schema v3, a message of the owner in a topic.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bus.db");
    {
        let conn = old_database(&path, 3);
        conn.execute("INSERT INTO projects (name) VALUES ('demo')", [])
            .unwrap();
        conn.execute(
            "INSERT INTO topics (project, name, created_by, created_at) VALUES ('demo', 'general', 'system', 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages (project, topic, sender, kind, text, created_at)
             VALUES ('demo', 'general', 'owner', 'announce', 'kept', 1)",
            [],
        )
        .unwrap();
    }
    let s = Store::open(&path).unwrap();
    assert_eq!(s.schema_version().unwrap(), MIGRATIONS.len());
    let kept = s.recent_messages("demo", "general", 10).unwrap();
    assert_eq!(
        (kept[0].text.as_str(), kept[0].target.as_deref()),
        ("kept", None)
    );
    for table in ["deliveries", "rejections"] {
        let n: i64 = s
            .conn()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0, "{table}");
    }
    assert!(
        s.counters(10).unwrap().is_empty(),
        "old messages have no sender project"
    );
}

#[test]
fn newer_schema_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bus.db");
    Store::open(&path).unwrap();
    let conn = Connection::open(&path).unwrap();
    conn.pragma_update(None, "user_version", (MIGRATIONS.len() + 1) as i64)
        .unwrap();
    drop(conn);
    assert!(matches!(
        Store::open(&path),
        Err(StoreError::NewerSchema { .. })
    ));
}

#[test]
fn tokens_authenticate_by_hash() {
    let s = store();
    let sync = s
        .sync_tokens(&[entry("host-a.claude", 1), entry("mac.codex", 2)])
        .unwrap();
    assert_eq!(
        sync,
        TokenSync {
            added: 2,
            rotated: 0,
            removed: 0
        }
    );
    let agent = s.authenticate(&[1; 32]).unwrap().unwrap();
    assert_eq!(
        agent,
        Agent {
            machine: "host-a".into(),
            tool: "claude".into()
        }
    );
    assert_eq!(s.authenticate(&[9; 32]).unwrap(), None);
}

#[test]
fn sync_rotates_and_removes() {
    let s = store();
    s.sync_tokens(&[entry("a.claude", 1), entry("b.codex", 2)])
        .unwrap();
    let sync = s.sync_tokens(&[entry("a.claude", 3)]).unwrap();
    assert_eq!(
        sync,
        TokenSync {
            added: 0,
            rotated: 1,
            removed: 1
        }
    );
    assert_eq!(
        s.authenticate(&[1; 32]).unwrap(),
        None,
        "old token no longer works"
    );
    assert!(s.authenticate(&[3; 32]).unwrap().is_some());
    assert_eq!(
        s.authenticate(&[2; 32]).unwrap(),
        None,
        "removed name no longer works"
    );
}

#[test]
fn sync_unchanged_is_a_no_op() {
    let s = store();
    let entries = [entry("a.claude", 1)];
    s.sync_tokens(&entries).unwrap();
    assert_eq!(s.sync_tokens(&entries).unwrap(), TokenSync::default());
}

#[test]
fn last_use_is_recorded_once_per_interval() {
    let s = store();
    s.sync_tokens(&[entry("a.claude", 1)]).unwrap();
    let last = |s: &Store| -> Option<i64> {
        s.conn()
            .query_row("SELECT last_used_at FROM tokens", [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(last(&s), None);
    s.authenticate(&[1; 32]).unwrap();
    let first = last(&s).unwrap();
    s.conn()
        .execute("UPDATE tokens SET last_used_at = ?1", [first + 1_000])
        .unwrap();
    s.authenticate(&[1; 32]).unwrap();
    assert_eq!(
        last(&s),
        Some(first + 1_000),
        "a recent value is not overwritten"
    );
}

#[test]
fn backup_is_a_readable_copy() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("bus.db");
    let copy = dir.path().join("copy.db");
    let s = Store::open(&src).unwrap();
    s.ensure_project("all").unwrap();
    s.post_for_test("all", "kept");
    s.backup_to(&copy).unwrap();
    let restored = Store::open(&copy).unwrap();
    assert_eq!(
        restored.recent_messages("all", "general", 10).unwrap()[0].text,
        "kept"
    );
    assert!(
        s.backup_to(&copy).is_err(),
        "never overwrites an existing file"
    );
}

#[test]
fn the_pull_requests_of_steward_keys_become_lowercase() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bus.db");
    {
        let conn = old_database(&path, 12);
        conn.execute("INSERT INTO projects (name) VALUES ('demo')", [])
            .unwrap();
        conn.execute(
            "INSERT INTO messages (project, topic, sender, kind, text, created_at) VALUES ('demo', 'general', 'steward-1', 'notice', 'x', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO steward_notices (agent, pull, head, reason, message_id, at) VALUES ('lineworker@ci', 'Acme/App#7', 'ab', 'checks-red', 1, 1)",
            [],
        )
        .unwrap();
    }
    let s = Store::open(&path).unwrap();
    let pull: String = s
        .conn()
        .query_row("SELECT pull FROM steward_notices", [], |r| r.get(0))
        .unwrap();
    assert_eq!(pull, "acme/app#7");
}

#[test]
fn the_steward_column_is_added_and_no_old_session_becomes_a_steward() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bus.db");
    {
        let conn = old_database(&path, 11);
        conn.execute(
            "INSERT INTO sessions (handle, machine, tool, roles, project, branch, registered_at, last_seen)
             VALUES ('steward-0a1b', 'ci', 'lineworker', 'steward', 'demo', 'feat/x', 1, 2)",
            [],
        )
        .unwrap();
    }
    let s = Store::open(&path).unwrap();
    assert_eq!(s.schema_version().unwrap(), MIGRATIONS.len());
    let conn = s.conn();
    let (roles, branch, steward): (String, String, i64) = conn
        .query_row(
            "SELECT roles, branch, steward FROM sessions WHERE handle = 'steward-0a1b'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!((roles.as_str(), branch.as_str()), ("steward", "feat/x"));
    assert_eq!(
        steward, 0,
        "a role named steward before the rules existed grants nothing"
    );
    let keys: i64 = conn
        .query_row("SELECT COUNT(*) FROM steward_notices", [], |r| r.get(0))
        .unwrap();
    assert_eq!(keys, 0);
    let index: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'steward_notices_by_time'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(index, 1, "the hourly ceiling has its index");
}

#[test]
fn the_waiter_columns_are_added_and_old_sessions_have_no_waiter() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bus.db");
    let before = MIGRATIONS.len() - 1;
    {
        let conn = old_database(&path, before);
        conn.execute(
            "INSERT INTO sessions (handle, machine, tool, roles, project, registered_at, last_seen)
             VALUES ('dev-0a1b', 'host-a', 'claude', 'dev', 'demo', 1, 2)",
            [],
        )
        .unwrap();
    }
    let s = Store::open(&path).unwrap();
    assert_eq!(s.schema_version().unwrap(), MIGRATIONS.len());
    let (last_seen, idle, waiter): (i64, Option<i64>, Option<i64>) = s
        .conn()
        .query_row(
            "SELECT last_seen, idle_since, waiter_seen FROM sessions WHERE handle = 'dev-0a1b'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!((last_seen, idle, waiter), (2, None, None));
}

fn stored(name: &str, byte: u8) -> crate::storage::StoredToken {
    let e = entry(name, byte);
    crate::storage::StoredToken {
        name: e.name,
        machine: e.machine,
        tool: e.tool,
        hash: e.hash.to_vec(),
        last_used_at: None,
    }
}

#[test]
fn plan_tokens_adds_rotates_and_removes() {
    let entries = [
        entry("a.claude", 1),
        entry("b.codex", 9),
        entry("c.claude", 3),
    ];
    let plan = plan_tokens(
        &[
            stored("a.claude", 1),
            stored("b.codex", 2),
            stored("d.claude", 4),
        ],
        &entries,
    );
    let replaced: Vec<_> = plan.replace.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(replaced, ["b.codex", "c.claude"]);
    assert_eq!(plan.remove, ["d.claude"]);
    assert_eq!(
        plan.sync,
        TokenSync {
            added: 1,
            rotated: 1,
            removed: 1
        }
    );
}

#[test]
fn plan_tokens_follows_a_hash_that_moves_to_another_name() {
    // b takes a's hash before a is processed: storing b drops a, so a is added again
    // and is not counted as removed.
    let entries = [entry("b.codex", 1), entry("a.claude", 5)];
    let plan = plan_tokens(&[stored("a.claude", 1), stored("b.codex", 2)], &entries);
    let replaced: Vec<_> = plan.replace.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(replaced, ["b.codex", "a.claude"]);
    assert!(plan.remove.is_empty());
    assert_eq!(
        plan.sync,
        TokenSync {
            added: 1,
            rotated: 1,
            removed: 0
        }
    );
}

#[test]
fn steward_tools_taken_off_the_list_are_ended() {
    let listed = ["bot".to_string()];
    assert_eq!(
        dropped_steward_tools(vec!["bot".into(), "old".into()], &listed),
        ["old"]
    );
}
