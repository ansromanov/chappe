use super::*;
use std::collections::HashMap;

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("install-hooks-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn env_of(home: &Path) -> Env {
    Env {
        vars: HashMap::from([("HOME".to_string(), home.display().to_string())]),
        cwd: None,
    }
}

#[test]
fn merging_into_nothing_gives_the_hooks_of_the_adapter() {
    let text = merge_hooks("").unwrap().unwrap();
    assert_eq!(hook_commands_in(&text).len(), 5);
    let json: Value = serde_json::from_str(&text).unwrap();
    assert!(
        json.get("env").is_none(),
        "the placeholder env is not copied"
    );
}

#[test]
fn merging_keeps_other_settings_and_hooks() {
    let existing = r#"{"model": "x", "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "other-tool stop"}]}]}}"#;
    let text = merge_hooks(existing).unwrap().unwrap();
    let json: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json["model"], "x");
    let stop = json["hooks"]["Stop"].as_array().unwrap();
    assert_eq!(stop.len(), 2);
    assert_eq!(stop[0]["hooks"][0]["command"], "other-tool stop");
    assert!(json["hooks"]["SessionStart"].is_array());
}

#[test]
fn merging_leaves_a_file_with_the_hooks_alone() {
    let once = merge_hooks("{}").unwrap().unwrap();
    assert_eq!(merge_hooks(&once), Ok(None));
}

#[test]
fn merging_refuses_what_it_cannot_read_instead_of_overwriting() {
    assert!(merge_hooks("{not json").is_err());
    assert!(merge_hooks("[]").is_err());
    assert!(merge_hooks(r#"{"hooks": []}"#).is_err());
    assert!(merge_hooks(r#"{"hooks": {"Stop": {}}}"#).is_err());
}

#[test]
fn installing_covers_each_found_directory_with_a_backup() {
    let home = temp_dir("each");
    let write = |dir: &str, text: &str| {
        std::fs::create_dir_all(home.join(dir)).unwrap();
        std::fs::write(home.join(dir).join("settings.json"), text).unwrap();
    };
    write(".claude", "{}");
    write(".claude-work", r#"{"model": "x"}"#);
    std::fs::create_dir_all(home.join(".claude-notes")).unwrap();

    let mut out = Vec::new();
    assert_eq!(run(None, &env_of(&home), &mut out), 0);

    for dir in [".claude", ".claude-work"] {
        let text = std::fs::read_to_string(home.join(dir).join("settings.json")).unwrap();
        assert!(!hook_commands_in(&text).is_empty(), "{dir}");
    }
    assert_eq!(
        std::fs::read_to_string(home.join(".claude-work/settings.json.bak")).unwrap(),
        r#"{"model": "x"}"#
    );
    assert!(!home.join(".claude-notes/settings.json").exists());

    // A second run changes nothing and makes no second backup.
    let mut again = Vec::new();
    assert_eq!(run(None, &env_of(&home), &mut again), 0);
    assert!(String::from_utf8(again).unwrap().contains("already has"));
    assert!(!home.join(".claude-work/settings.json.bak.1").exists());
}

#[test]
fn installing_with_a_directory_touches_only_that_one() {
    let home = temp_dir("one");
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    let target = home.join("profile");
    let mut out = Vec::new();
    assert_eq!(run(target.to_str(), &env_of(&home), &mut out), 0);
    assert!(target.join("settings.json").exists());
    assert!(!home.join(".claude/settings.json").exists());
}

#[test]
fn an_older_backup_is_kept() {
    let home = temp_dir("bak");
    let dir = home.join("profile");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("settings.json"), "{}").unwrap();
    std::fs::write(dir.join("settings.json.bak"), "old").unwrap();
    let mut out = Vec::new();
    assert_eq!(run(dir.to_str(), &env_of(&home), &mut out), 0);
    assert_eq!(
        std::fs::read_to_string(dir.join("settings.json.bak")).unwrap(),
        "old"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("settings.json.bak.1")).unwrap(),
        "{}"
    );
}

#[test]
fn an_unreadable_file_fails_and_is_left_as_it_was() {
    let home = temp_dir("bad");
    let dir = home.join("profile");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("settings.json"), "{not json").unwrap();
    let mut out = Vec::new();
    assert_eq!(run(dir.to_str(), &env_of(&home), &mut out), 1);
    assert_eq!(
        std::fs::read_to_string(dir.join("settings.json")).unwrap(),
        "{not json"
    );
}

#[test]
fn merging_adds_an_event_an_older_install_does_not_have() {
    let older = r#"{"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "chappe hook claude Wait"}]}]}}"#;
    let text = merge_hooks(older).unwrap().unwrap();
    let json: Value = serde_json::from_str(&text).unwrap();
    assert!(json["hooks"]["SubagentStop"].is_array(), "{text}");
    assert_eq!(json["hooks"]["Stop"].as_array().unwrap().len(), 1);
}
