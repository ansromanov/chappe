use super::*;
use crate::registry::NewSession;
use crate::store::Agent;

const T0: i64 = 1_800_000_000;

fn agent() -> Agent {
    Agent {
        machine: "laptop".into(),
        tool: "claude".into(),
    }
}

fn session(store: &Store) -> String {
    let new = NewSession {
        roles: vec!["dev".into()],
        project: "demo".into(),
        ..NewSession::default()
    };
    store.register(&agent(), new, T0).unwrap().handle
}

fn update(tool: &str, command: Option<&str>, files: &[&str]) -> ActivityUpdate {
    ActivityUpdate {
        tool: Some(tool.into()),
        command: command.map(String::from),
        files: files.iter().map(|f| f.to_string()).collect(),
        turn_start: false,
        repo: None,
        root: None,
    }
}

#[test]
fn a_long_command_is_cut_to_the_limit_with_an_ellipsis() {
    let long = "x".repeat(200);
    let cleaned = clean(update("Bash", Some(&long), &[])).unwrap();
    let command = cleaned.command.unwrap();
    assert_eq!(command.chars().count(), MAX_COMMAND);
    assert!(command.ends_with('…'));
}

#[test]
fn the_cut_does_not_split_a_multibyte_character() {
    let long = "я".repeat(200);
    let command = clean(update("Bash", Some(&long), &[]))
        .unwrap()
        .command
        .unwrap();
    assert_eq!(command.chars().count(), MAX_COMMAND);
}

#[test]
fn a_command_with_a_token_is_not_stored_at_all() {
    let secret = format!("curl -H 'X-T: {}'", "a1".repeat(32));
    let cleaned = clean(update("Bash", Some(&secret), &[])).unwrap();
    assert_eq!(cleaned.command, None);
    assert_eq!(cleaned.tool.as_deref(), Some("Bash"));
}

#[test]
fn a_command_with_control_characters_is_single_line() {
    let cleaned = clean(update("Bash", Some("ls\n-la\t/tmp"), &[])).unwrap();
    assert_eq!(cleaned.command.as_deref(), Some("ls -la /tmp"));
}

#[test]
fn the_tool_name_is_cut_and_must_be_a_name() {
    assert_eq!(
        clean(update("Edit", None, &[])).unwrap().tool.as_deref(),
        Some("Edit")
    );
    assert_eq!(
        clean(update("mcp__x__y", None, &[]))
            .unwrap()
            .tool
            .as_deref(),
        Some("mcp__x__y")
    );
    assert_eq!(clean(update("not a name", None, &[])).unwrap().tool, None);
    assert_eq!(
        clean(update(&"t".repeat(100), None, &[])).unwrap().tool,
        None
    );
}

#[test]
fn paths_are_cut_deduplicated_and_limited() {
    let long = format!("/{}", "d".repeat(300));
    let many: Vec<String> = (0..20).map(|i| format!("src/f{i}.rs")).collect();
    let mut files: Vec<&str> = many.iter().map(String::as_str).collect();
    files.push("src/f3.rs");
    files.push(&long);
    let cleaned = clean(update("Edit", None, &files)).unwrap();
    assert_eq!(cleaned.files.len(), MAX_FILES);
    assert!(cleaned.files.iter().all(|f| f.chars().count() <= MAX_PATH));
    let mut sorted = cleaned.files.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), cleaned.files.len());
}

#[test]
fn the_files_of_a_turn_accumulate_and_a_new_turn_starts_again() {
    let store = Store::open_in_memory().unwrap();
    let handle = session(&store);
    store
        .set_activity(&agent(), &handle, update("Edit", None, &["a.rs"]), T0 + 1)
        .unwrap();
    store
        .set_activity(
            &agent(),
            &handle,
            update("Edit", None, &["b.rs", "a.rs"]),
            T0 + 2,
        )
        .unwrap();
    let a = store.activity(&handle).unwrap().unwrap();
    assert_eq!(a.files, ["b.rs", "a.rs"]);
    let mut next = update("Read", None, &[]);
    next.turn_start = true;
    store.set_activity(&agent(), &handle, next, T0 + 3).unwrap();
    let a = store.activity(&handle).unwrap().unwrap();
    assert!(a.files.is_empty());
    assert_eq!(a.tool.as_deref(), Some("Read"));
    assert_eq!(a.at, T0 + 3);
}

#[test]
fn only_the_latest_is_kept_and_an_empty_update_keeps_the_tool_but_not_the_command() {
    let store = Store::open_in_memory().unwrap();
    let handle = session(&store);
    store
        .set_activity(
            &agent(),
            &handle,
            update("Bash", Some("cargo test"), &[]),
            T0 + 1,
        )
        .unwrap();
    store
        .set_activity(&agent(), &handle, update("Read", None, &[]), T0 + 2)
        .unwrap();
    let a = store.activity(&handle).unwrap().unwrap();
    assert_eq!(a.tool.as_deref(), Some("Read"));
    assert_eq!(a.command, None);
}

#[test]
fn the_activity_shows_in_the_listed_sessions() {
    let store = Store::open_in_memory().unwrap();
    let handle = session(&store);
    store
        .set_activity(
            &agent(),
            &handle,
            update("Bash", Some("cargo test"), &["a.rs"]),
            T0 + 1,
        )
        .unwrap();
    let listed = store.sessions(Default::default(), T0 + 2).unwrap();
    let activity = listed[0].activity.as_ref().unwrap();
    assert_eq!(activity.command.as_deref(), Some("cargo test"));
    assert_eq!(activity.files, ["a.rs"]);
}

#[test]
fn another_machine_cannot_write_the_activity_of_a_session() {
    let store = Store::open_in_memory().unwrap();
    let handle = session(&store);
    let other = Agent {
        machine: "server".into(),
        tool: "claude".into(),
    };
    assert!(
        store
            .set_activity(&other, &handle, update("Bash", None, &[]), T0 + 1)
            .is_err()
    );
}

#[test]
fn a_session_without_activity_has_none() {
    let store = Store::open_in_memory().unwrap();
    let handle = session(&store);
    assert!(store.activity(&handle).unwrap().is_none());
}

#[test]
fn the_same_record_again_is_not_a_change() {
    let store = Store::open_in_memory().unwrap();
    let handle = session(&store);
    let u = || update("Bash", Some("cargo test"), &["a.rs"]);
    assert!(store.set_activity(&agent(), &handle, u(), T0 + 1).unwrap());
    assert!(!store.set_activity(&agent(), &handle, u(), T0 + 2).unwrap());
    assert!(
        store
            .set_activity(&agent(), &handle, update("Read", None, &[]), T0 + 3)
            .unwrap()
    );
}

// The pure decision: what a report leaves.

fn cleaned(tool: &str, files: &[&str], repo: Option<&str>) -> Cleaned {
    Cleaned {
        tool: Some(tool.into()),
        command: None,
        files: files.iter().map(|f| f.to_string()).collect(),
        repo: repo.map(str::to_string),
        root: repo.map(|_| "/w/one".to_string()),
    }
}

#[test]
fn next_record_merges_the_paths_of_the_turn_and_keeps_the_repository() {
    let (first, changed) = next_record(None, cleaned("Edit", &["a.rs"], Some("r")), false, T0);
    assert!(changed, "a first record is a change");
    assert_eq!(
        (
            first.files.clone(),
            first.repo.as_deref(),
            first.root.as_deref(),
            first.at
        ),
        (vec!["a.rs".to_string()], Some("r"), Some("/w/one"), T0)
    );
    let (second, changed) = next_record(
        Some(&first),
        cleaned("Edit", &["b.rs", "a.rs"], None),
        false,
        T0 + 5,
    );
    assert!(changed);
    assert_eq!(second.files, ["b.rs", "a.rs"], "the latest last, once");
    assert_eq!(
        (second.repo.as_deref(), second.root.as_deref()),
        (Some("r"), Some("/w/one"))
    );
    let (same, changed) = next_record(Some(&second), cleaned("Edit", &[], None), false, T0 + 6);
    assert!(!changed, "the time alone is not a change");
    assert_eq!(same.at, T0 + 6);
}

#[test]
fn next_record_forgets_the_paths_when_a_turn_starts() {
    let (first, _) = next_record(None, cleaned("Edit", &["a.rs"], Some("r")), false, T0);
    let (next, changed) = next_record(Some(&first), cleaned("Edit", &[], None), true, T0 + 1);
    assert!(changed);
    assert!(next.files.is_empty());
    assert_eq!(next.repo.as_deref(), Some("r"));
    let many: Vec<String> = (0..MAX_FILES + 2).map(|i| format!("f{i}.rs")).collect();
    let refs: Vec<&str> = many.iter().map(String::as_str).collect();
    let (full, _) = next_record(Some(&next), cleaned("Edit", &refs, None), false, T0 + 2);
    assert_eq!(full.files, many[2..], "the latest MAX_FILES");
}
