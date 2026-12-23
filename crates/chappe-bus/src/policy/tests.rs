use super::*;

#[test]
fn the_defaults_are_sixty_messages_twenty_asks_two_thousand_characters_and_two_weeks() {
    let p = Policy::default();
    assert_eq!(p.global(MAX_PER_HOUR), 60);
    assert_eq!(p.global(MAX_ASKS_PER_HOUR), 20);
    assert_eq!(p.global(MAX_TEXT_CHARS), 2000);
    assert_eq!(p.global(RETENTION), 14 * 86_400);
    assert_eq!(p.global(WAKES_PER_HOUR), 2);
    assert_eq!(p.global(PROCESS_GONE_AFTER), 600);
}

#[test]
fn a_project_value_wins_over_the_file_which_wins_over_the_environment() {
    let base = Policy::with_env(&[(WAKES_PER_HOUR, 5, "CHAPPE_WAKES_PER_HOUR")]);
    assert_eq!(
        base.lookup(None, WAKES_PER_HOUR),
        (5, Source::Env("CHAPPE_WAKES_PER_HOUR"))
    );
    let p = base
        .with_file(
            r#"{"wakes":{"per_hour":7},"retention":{"keep":"7d"},
                "projects":{"demo":{"messaging":{"max_per_hour":3}}}}"#,
        )
        .unwrap();
    assert_eq!(p.lookup(Some("demo"), WAKES_PER_HOUR), (7, Source::File));
    assert_eq!(
        p.lookup(Some("demo"), MAX_PER_HOUR),
        (3, Source::Project("demo".into()))
    );
    assert_eq!(p.get("other", MAX_PER_HOUR), 60);
    assert_eq!(p.global(RETENTION), 7 * 86_400);
}

#[test]
fn an_unknown_key_a_bad_value_or_a_global_setting_in_a_project_rejects_the_file() {
    for (file, why) in [
        (r#"{"messaging":{"max_per_day":1}}"#, "no such setting"),
        (
            r#"{"messaging":{"max_per_hour":0}}"#,
            "messaging.max_per_hour",
        ),
        (
            r#"{"messaging":{"max_per_hour":"9"}}"#,
            "messaging.max_per_hour",
        ),
        (
            r#"{"projects":{"demo":{"retention":{"keep":1}}}}"#,
            "not a per-project",
        ),
        ("nonsense", "not JSON"),
    ] {
        let err = Policy::default().with_file(file).unwrap_err();
        assert!(err.contains(why), "{file}: {err}");
    }
}

#[test]
fn the_file_is_taken_again_only_when_it_changes_and_a_bad_one_is_reported_once() {
    let mut file = PolicyFile::new(Policy::default());
    let good = r#"{"messaging":{"max_per_hour":9}}"#.to_string();
    let first = file.poll(Ok(good.clone())).unwrap().unwrap();
    assert_eq!(first.global(MAX_PER_HOUR), 9);
    assert!(file.poll(Ok(good.clone())).is_none());
    assert!(file.poll(Ok("{".into())).unwrap().is_err());
    assert!(file.poll(Ok("{".into())).is_none());
    assert!(file.poll(Err("gone".into())).unwrap().is_err());
    assert!(file.poll(Ok(good)).unwrap().is_ok());
}

/// At start there is no previous policy: a broken file must stop the service, or retention would
/// delete what the file meant to keep.
#[test]
fn a_file_that_cannot_be_taken_is_an_error_to_its_caller() {
    let dir = std::env::temp_dir().join(format!("policy-file-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("policy.json");
    std::fs::write(&path, "{").unwrap();
    let store = crate::store::Store::open_in_memory().unwrap();
    let mut file = PolicyFile::new(Policy::default());
    assert!(file.reload(&path, &store).is_err());
    std::fs::write(&path, r#"{"retention":{"keep":0}}"#).unwrap();
    assert!(file.reload(&path, &store).is_ok());
    assert_eq!(store.policy().global(RETENTION), 0);
    std::fs::remove_dir_all(dir).unwrap();
}
