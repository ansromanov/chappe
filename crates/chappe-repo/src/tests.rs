use super::*;

#[test]
fn an_empty_file_is_the_defaults() {
    for text in ["", "  \n", "# only a comment\n", "version: 1\n", "---\n"] {
        assert_eq!(parse(text), Ok(RepoFile::default()), "{text:?}");
    }
    let d = RepoFile::default();
    assert_eq!(d.project, None);
    assert_eq!(d.events, None);
    assert!(Event::ALL.iter().all(|e| d.wants(*e)));
    assert!(d.notify.merged() && d.notify.red() && d.notify.conflict());
}

#[test]
fn every_key_is_read() {
    let f = parse(
        "version: 1\nproject: web\nevents: [pull_request, workflow_run]\n\
         resources: [staging-db]\nlimits: {messages_per_hour: 60}\n\
         notify: {merged: none, red: author, conflict: none}\n",
    )
    .unwrap();
    assert_eq!(f.project.as_deref(), Some("web"));
    assert!(f.wants(Event::PullRequest) && f.wants(Event::WorkflowRun));
    assert!(!f.wants(Event::Issues) && !f.wants(Event::Release));
    assert_eq!(f.resources, ["staging-db"]);
    assert_eq!(f.limits.messages_per_hour, Some(60));
    assert!(!f.notify.merged() && f.notify.red() && !f.notify.conflict());
    assert!(!parse("events: []").unwrap().wants(Event::PullRequest));
}

#[test]
fn an_unknown_key_or_a_wrong_value_names_the_line_and_the_reason() {
    let cases = [
        ("project: web\ncolour: red\n", 2, "colour"),
        ("version: 1\nevents: [push]\n", 2, "push"),
        ("\n\nversion: 2\n", 3, "version"),
        ("project: Web Shop\n", 1, "project"),
        ("project: all\n", 1, "project"),
        ("events:\n  - issues\n  - stars\n", 3, "stars"),
        ("resources: [ok, 'no spaces']\n", 1, "resources"),
        ("limits:\n  messages_per_hour: 0\n", 2, "messages_per_hour"),
        ("limits: {tokens: 1}\n", 1, "tokens"),
        ("notify: {merged: everyone}\n", 1, "everyone"),
        ("notify: {closed: author}\n", 1, "closed"),
        ("limits:\n  - 1\n", 2, ""),
        ("- a list\n", 1, ""),
    ];
    for (text, line, word) in cases {
        let e = parse(text).unwrap_err();
        assert_eq!(e.line, line, "{text:?}: {}", e.reason);
        assert!(e.reason.contains(word), "{text:?}: {}", e.reason);
    }
}

#[test]
fn a_file_over_the_limit_is_refused() {
    let big = format!("# {}\n", "x".repeat(MAX_BYTES));
    assert!(parse(&big).unwrap_err().reason.contains("bytes"));
}

#[test]
fn one_of_the_two_names_counts_and_both_are_an_error() {
    assert_eq!(pick(None, None), Ok(None));
    assert_eq!(
        pick(Some("a".into()), None),
        Ok(Some((".chappe.yaml", "a".into())))
    );
    assert_eq!(
        pick(None, Some("b".into())),
        Ok(Some(("chappe.yaml", "b".into())))
    );
    let e = pick(Some("a".into()), Some("b".into())).unwrap_err();
    assert!(e.contains(".chappe.yaml") && e.contains("both"), "{e}");
}

#[test]
fn the_published_schema_names_the_same_keys_and_values() {
    let schema: serde_json::Value =
        serde_json::from_str(include_str!("../../../docs/chappe.schema.json")).unwrap();
    let keys = |v: &serde_json::Value| -> Vec<String> {
        let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
        k.sort();
        k
    };
    assert_eq!(
        keys(&schema["properties"]),
        [
            "events",
            "limits",
            "notify",
            "project",
            "resources",
            "version"
        ]
    );
    assert_eq!(
        keys(&schema["properties"]["limits"]["properties"]),
        ["messages_per_hour"]
    );
    assert_eq!(
        keys(&schema["properties"]["notify"]["properties"]),
        ["conflict", "merged", "red"]
    );
    let events: Vec<&str> = schema["properties"]["events"]["items"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();
    assert_eq!(events, Event::ALL.map(Event::name));
    assert_eq!(schema["additionalProperties"], false);
}

#[test]
fn every_refused_value_names_its_field_once() {
    for (text, field) in [
        ("version: 2", "version"),
        ("project: [a]", "project"),
        ("events: [push]", "events"),
        ("resources: ['a b']", "resources"),
        ("limits: {messages_per_hour: soon}", "messages_per_hour"),
        ("limits: {messages_per_hour: 0}", "messages_per_hour"),
        ("notify: {red: all}", "notify.red"),
    ] {
        let reason = parse(text).unwrap_err().reason;
        assert_eq!(reason.matches(field).count(), 1, "{text}: {reason}");
    }
}
