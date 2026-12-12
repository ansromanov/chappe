//! A golden test of `GET /hosts.json`: scripts and the page depend on its shape, so the whole
//! text is compared with `tests/golden/hosts.json`, on SQLite and on PostgreSQL. The fixture is
//! the one of `/metrics` and `/stats`, with tokens and daemon reports added.
//!
//! To regenerate after an intended change: `UPDATE_GOLDEN=1 cargo test -p chappe-bus golden`.

use super::report::{Check, HostReport, ToolReport};
use crate::metrics::golden_tests::{NOW, fixture, golden};
use crate::store::{Store, TokenEntry};

fn token(name: &str) -> TokenEntry {
    let (machine, tool) = crate::auth::parse_name(name).unwrap();
    TokenEntry {
        name: name.into(),
        machine: machine.into(),
        tool: tool.into(),
        // Made up, and different per name.
        hash: crate::auth::hash_token(&format!("made-up-{name}")),
    }
}

fn check(name: &str, ok: Option<bool>, detail: &str) -> Check {
    Check {
        name: name.into(),
        ok,
        detail: detail.into(),
    }
}

fn report(binaries: &[(&str, Option<bool>)], checks: Vec<Check>) -> HostReport {
    HostReport {
        version: "1.2.3".into(),
        os: "linux".into(),
        served_tools: vec!["claude".into(), "codex".into()],
        tools: binaries
            .iter()
            .map(|(t, b)| (t.to_string(), ToolReport { binary_found: *b }))
            .collect(),
        checks,
    }
}

/// Three machines: `host-a`, whose daemon went quiet and whose hooks are not on the PATH of a
/// service; `mac`, online, whose daemon does not find `codex`; `lab`, with a token and nothing
/// else. `host-b` is expected and has never joined.
pub(crate) fn hosts_fixture(s: Store) -> Store {
    let mut s = fixture(s);
    s.set_expected_machines(&["host-b".to_string(), "lab".to_string()]);
    let names = [
        "host-a.claude",
        "host-a.host",
        "mac.codex",
        "mac.claude",
        "mac.host",
        "lab.claude",
    ];
    s.sync_tokens(&names.map(token)).unwrap();
    s.put_host_report(
        "host-a",
        report(
            &[("claude", Some(true)), ("codex", Some(true))],
            vec![
                check("host_token_file", Some(true), "mode 0600"),
                check(
                    "hooks_on_path",
                    Some(false),
                    "chappe is not on the PATH of the daemon",
                ),
                check("wait_hook", Some(true), "configured"),
                check("token_files", Some(true), "shared token"),
            ],
        ),
        NOW - 2 * 3600,
    )
    .unwrap();
    s.wakes().host_seen("mac", NOW - 30).unwrap();
    s.put_host_report(
        "mac",
        report(
            &[("claude", Some(true)), ("codex", Some(false))],
            vec![check("wait_hook", None, "no Claude Code settings")],
        ),
        NOW - 30,
    )
    .unwrap();
    s
}

/// Handles end in a random id; it is replaced. Nothing else is.
fn check_golden(s: &Store) {
    let mut view = s.hosts(NOW).unwrap();
    for session in view
        .hosts
        .iter_mut()
        .flat_map(|h| h.harnesses.iter_mut())
        .flat_map(|h| h.sessions.iter_mut())
    {
        let role = session.handle.rsplit_once('-').unwrap().0;
        session.handle = format!("{role}-<id>");
    }
    golden(
        "hosts.json",
        &(serde_json::to_string_pretty(&view).unwrap() + "\n"),
    );
}

#[test]
fn hosts_json_matches_the_golden_file() {
    check_golden(&hosts_fixture(Store::open_in_memory().unwrap()));
}

/// The same file on PostgreSQL. Skipped (with a note) when no server is set, as the other
/// PostgreSQL tests are.
#[test]
fn hosts_json_matches_the_golden_file_on_postgres() {
    use crate::config::Database;
    use crate::storage::PostgresTestDb;

    let Some(db) = PostgresTestDb::new() else {
        return;
    };
    let store = Store::open_db(&Database::parse(&db.url()).unwrap()).unwrap();
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        // The file is written from SQLite only; here it is only compared.
        return;
    }
    check_golden(&hosts_fixture(store));
}
