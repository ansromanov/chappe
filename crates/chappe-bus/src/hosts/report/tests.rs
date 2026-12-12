use super::*;

fn check(name: &str, ok: Option<bool>, detail: &str) -> Check {
    Check {
        name: name.into(),
        ok,
        detail: detail.into(),
    }
}

/// A token-shaped value, built at run time so no secret-looking literal is in the source.
fn token_like() -> String {
    "0a1b".repeat(16)
}

#[test]
fn the_scrubber_keeps_plain_text_and_removes_secrets_paths_and_control_characters() {
    let cases: Vec<(String, String)> = vec![
        (
            "chappe found on the PATH".into(),
            "chappe found on the PATH".into(),
        ),
        (
            format!("token {}", token_like()),
            "(withheld: it looked like a secret)".into(),
        ),
        (
            "-----BEGIN OPENSSH PRIVATE KEY-----".into(),
            "(withheld: it looked like a secret)".into(),
        ),
        (
            "read /home/u/.config/chappe/host-token".into(),
            "read <path>".into(),
        ),
        ("in ~/.claude/settings.json".into(), "in <path>".into()),
        (r"at C:\Users\u\token".into(), "at <path>".into()),
        ("two\nlines\u{7}".into(), "two lines".into()),
    ];
    for (input, want) in cases {
        assert_eq!(scrub(&input, MAX_DETAIL_BYTES), want, "{input:?}");
    }
}

#[test]
fn the_scrubber_cuts_at_a_character() {
    let long = "é".repeat(150);
    let cut = scrub(&long, MAX_DETAIL_BYTES);
    assert_eq!(cut.len(), 200);
    assert!(cut.chars().all(|c| c == 'é'));
}

#[test]
fn a_report_is_bounded_to_known_checks_and_valid_tools() {
    let mut tools = BTreeMap::new();
    tools.insert(
        "claude".to_string(),
        ToolReport {
            binary_found: Some(true),
        },
    );
    tools.insert("Bad Tool".to_string(), ToolReport { binary_found: None });
    tools.insert("host".to_string(), ToolReport { binary_found: None });
    let mut checks = vec![
        check("hooks_on_path", Some(false), "chappe not found on the PATH"),
        check("hooks_on_path", Some(true), "a second one of the same name"),
        check("favourite_colour", Some(true), "blue"),
        check(
            "token_files",
            Some(true),
            &format!("value {}", token_like()),
        ),
    ];
    checks.extend((0..40).map(|_| check("wait_hook", None, "x")));
    let report = HostReport {
        version: "1.2.3".into(),
        os: "linux".into(),
        served_tools: vec![
            "claude".into(),
            "claude".into(),
            "../x".into(),
            "codex".into(),
        ],
        tools,
        checks,
    }
    .bounded();
    assert_eq!(report.served_tools, vec!["claude", "codex"]);
    assert_eq!(report.tools.keys().collect::<Vec<_>>(), vec!["claude"]);
    assert_eq!(
        report.checks,
        vec![
            check("hooks_on_path", Some(false), "chappe not found on the PATH"),
            check(
                "token_files",
                Some(true),
                "(withheld: it looked like a secret)"
            ),
            check("wait_hook", None, "x"),
        ]
    );
    assert!(report.checks.len() <= MAX_CHECKS);
}

#[test]
fn unknown_keys_are_refused_and_missing_ones_are_empty() {
    let report: HostReport = serde_json::from_str(r#"{"version":"1"}"#).unwrap();
    assert_eq!(report.version, "1");
    assert!(report.checks.is_empty());
    for bad in [
        r#"{"version":"1","token":"x"}"#,
        r#"{"tools":{"claude":{"binary_found":true,"path":"/x"}}}"#,
        r#"{"checks":[{"name":"wait_hook","ok":true,"value":"x"}]}"#,
    ] {
        assert!(serde_json::from_str::<HostReport>(bad).is_err(), "{bad}");
    }
}
