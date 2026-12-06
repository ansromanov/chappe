use super::*;

fn levels(files: &[(&str, &str)], wake: Option<&str>) -> Vec<(Level, String)> {
    let files: Vec<(String, String)> = files
        .iter()
        .map(|(n, t)| ((*n).to_string(), (*t).to_string()))
        .collect();
    findings(&files, wake)
        .into_iter()
        .map(|(level, _, detail)| (level, detail))
        .collect()
}

const GOOD: &str = r#"{"hooks": {
    "Stop": [{"hooks": [{"type": "command", "command": "chappe hook claude Wait", "asyncRewake": true, "timeout": 86400}]}],
    "SessionStart": [{"hooks": [
        {"type": "command", "command": "chappe hook claude SessionStart"},
        {"type": "command", "command": "chappe hook claude Wait", "asyncRewake": true, "timeout": 86400}]}]
}}"#;

#[test]
fn a_waiter_on_stop_with_async_rewake_and_a_long_timeout_is_in_order() {
    let found = levels(&[("~/.claude/settings.json", GOOD)], None);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].0 == Level::Ok, "{found:?}");
    assert!(found[0].1.contains("SessionStart, Stop"), "{found:?}");
}

#[test]
fn no_waiter_is_a_warning_that_idle_sessions_are_not_woken() {
    let found = levels(&[("s", r#"{"hooks": {}}"#)], None);
    assert!(found[0].0 == Level::Warn);
    assert!(found[0].1.contains("only when its user types"), "{found:?}");
}

#[test]
fn a_waiter_in_the_foreground_fails_and_a_short_timeout_warns() {
    let fg = r#"{"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "chappe hook claude Wait"}]}]}}"#;
    let found = levels(&[("s", fg)], None);
    assert!(
        found
            .iter()
            .any(|(l, d)| *l == Level::Fail && d.contains("asyncRewake")),
        "{found:?}"
    );
    let short = r#"{"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "chappe hook claude Wait", "asyncRewake": true, "timeout": 600}]}]}}"#;
    let found = levels(&[("s", short)], None);
    assert!(
        found
            .iter()
            .any(|(l, d)| *l == Level::Warn && d.contains("600")),
        "{found:?}"
    );
}

#[test]
fn a_waiter_only_at_session_start_warns_that_it_is_not_rearmed() {
    let start_only = r#"{"hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": "chappe hook claude Wait", "asyncRewake": true, "timeout": 86400}]}]}}"#;
    let found = levels(&[("s", start_only)], None);
    assert!(
        found
            .iter()
            .any(|(l, d)| *l == Level::Warn && d.contains("Stop")),
        "{found:?}"
    );
}

#[test]
fn the_owners_switch_is_shown() {
    let found = levels(&[("s", GOOD)], Some("off"));
    assert!(
        found
            .iter()
            .any(|(l, d)| *l == Level::Warn && d.contains("CHAPPE_WAKE=off")),
        "{found:?}"
    );
}

#[test]
fn the_adapter_of_the_repository_has_a_waiter_in_order() {
    let adapter = include_str!("../../../../../adapters/claude/settings.json");
    let found = levels(&[("adapters/claude/settings.json", adapter)], None);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].0 == Level::Ok, "{found:?}");
}
