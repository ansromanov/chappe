use super::*;
use http::FakeHttp;

fn config(pairs: &'static [(&str, &str)]) -> Result<Config, String> {
    Config::from_lookup(|k| {
        pairs
            .iter()
            .find(|(n, _)| *n == k)
            .map(|(_, v)| v.to_string())
    })
}

#[test]
fn settings_have_defaults_and_the_token_comes_from_its_file() {
    let dir = std::env::temp_dir().join(format!("host-config-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("chappe")).unwrap();
    std::fs::write(dir.join("chappe/host-token"), "tok-from-file\n").unwrap();
    let d: &'static str = Box::leak(dir.display().to_string().into_boxed_str());
    let c = config(Box::leak(Box::new([
        ("XDG_CONFIG_HOME", d),
        ("HOME", "/home/u"),
        ("CHAPPE_URL", "http://bus.invalid"),
    ])))
    .unwrap();
    assert_eq!(c.token, "tok-from-file");
    assert_eq!(c.url, "http://bus.invalid");
    assert_eq!(c.claude_program, "claude");
    assert_eq!(c.claude_sessions, PathBuf::from("/home/u/.claude/sessions"));
    assert_eq!(c.codex_program, "codex");
    assert_eq!(
        c.codex_locks,
        PathBuf::from("/home/u/.codex/thread-writer-locks")
    );
    assert_eq!(c.wake_timeout, Duration::from_secs(900));
    // On Windows there is no HOME: the home is USERPROFILE, and the token is
    // under %APPDATA%, as the agent's.
    let c = config(Box::leak(Box::new([
        ("APPDATA", d),
        ("USERPROFILE", "/profile/u"),
        ("CHAPPE_URL", "http://bus.invalid"),
    ])))
    .unwrap();
    assert_eq!(c.token, "tok-from-file");
    assert_eq!(
        c.claude_sessions,
        PathBuf::from("/profile/u/.claude/sessions")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn settings_can_be_overridden_and_bad_ones_are_refused() {
    let c = config(&[
        ("CHAPPE_HOST_TOKEN", " t "),
        ("CHAPPE_URL", "http://x:1"),
        ("CHAPPE_HOST_CLAUDE", "/opt/claude"),
        ("CHAPPE_HOST_CLAUDE_MODEL", "haiku"),
        ("CHAPPE_HOST_CLAUDE_SESSIONS", "/s"),
        ("CHAPPE_HOST_CODEX", "/opt/codex"),
        ("CHAPPE_HOST_CODEX_MODEL", "small"),
        ("CHAPPE_HOST_CODEX_LOCKS", "/l"),
        ("CHAPPE_HOST_WAKE_TIMEOUT_SECS", "60"),
    ])
    .unwrap();
    assert_eq!(
        (c.token.as_str(), c.url.as_str(), c.claude_model.as_deref()),
        ("t", "http://x:1", Some("haiku"))
    );
    assert_eq!(
        (c.claude_program.as_str(), c.wake_timeout),
        ("/opt/claude", Duration::from_secs(60))
    );
    assert_eq!(
        (c.codex_program.as_str(), c.codex_model.as_deref()),
        ("/opt/codex", Some("small"))
    );
    assert_eq!(c.codex_locks, PathBuf::from("/l"));
    assert!(
        config(&[("HOME", "/nonexistent")])
            .unwrap_err()
            .contains("cannot read the host token")
    );
    assert!(
        config(&[
            ("CHAPPE_HOST_TOKEN", "t"),
            ("HOME", "/h"),
            ("CHAPPE_HOST_WAKE_TIMEOUT_SECS", "soon")
        ])
        .is_err()
    );
}

struct Lister(&'static str, Option<Vec<String>>);

impl Adapter for Lister {
    fn tool(&self) -> &str {
        self.0
    }
    fn wake(&self, _: &Job) -> Outcome {
        Outcome::Failed("not here".into())
    }
    fn running(&self) -> Option<Vec<String>> {
        self.1.clone()
    }
}

#[test]
fn the_running_sessions_are_reported_once_a_minute_and_only_for_tools_that_know() {
    let host = Host::new(
        "http://127.0.0.1:1",
        "t".into(),
        vec![
            Box::new(Lister("claude", Some(vec!["s1".into()]))),
            Box::new(Lister("codex", None)),
            Box::new(Lister("opencode", Some(vec![]))),
        ],
    );
    let first = host.running().expect("the first time it is time to say");
    assert_eq!(first, json!({"claude": ["s1"], "opencode": []}));
    assert_eq!(host.running(), None, "not again within a minute");
    // A host whose tools cannot tell says nothing at all.
    let silent = Host::new(
        "http://127.0.0.1:1",
        "t".into(),
        vec![Box::new(Lister("codex", None))],
    );
    assert_eq!(silent.running(), None);
}

#[test]
fn how_often_the_sessions_are_reported_is_a_setting() {
    let host = Host::new(
        "http://127.0.0.1:1",
        "t".into(),
        vec![Box::new(Lister("claude", Some(vec![])))],
    )
    .with_report_every(Duration::ZERO);
    assert!(host.running().is_some() && host.running().is_some());
    let config = Config::from_lookup(|k| match k {
        "HOME" => Some("/h".into()),
        "CHAPPE_HOST_TOKEN" => Some("t".into()),
        "CHAPPE_URL" => Some("http://x".into()),
        "CHAPPE_HOST_REPORT_SECS" => Some("7".into()),
        "CHAPPE_HOST_CLIENT" => Some("/opt/chappe".into()),
        _ => None,
    })
    .unwrap();
    assert_eq!(config.report_every, Duration::from_secs(7));
    assert_eq!(config.client, PathBuf::from("/opt/chappe"));
}

fn faked(fake: &std::sync::Arc<FakeHttp>, adapters: Vec<Box<dyn Adapter>>) -> Host {
    Host::with_http(
        "http://bus.invalid/",
        "tok".into(),
        adapters,
        Box::new(fake.clone()),
    )
}

fn json_body(request: &http::Post) -> serde_json::Value {
    serde_json::from_str(&request.body).unwrap()
}

#[test]
fn a_round_claims_with_the_token_wakes_and_reports_each_job() {
    let job = json!([{
        "id": 7, "handle": "a-1", "tool": "opencode", "session_id": null,
        "worktree": null, "transcript": null, "text": "x", "message_ids": [3]
    }]);
    let fake = std::sync::Arc::new(
        FakeHttp::default()
            .answer(200, &job.to_string())
            .answer(200, "{}"),
    );
    let host = faked(&fake, vec![Box::new(Lister("opencode", Some(vec![])))]);
    assert_eq!(host.work_once(5).unwrap(), 1);
    let sent = fake.sent();
    assert_eq!(
        sent.iter().map(|r| r.url.as_str()).collect::<Vec<_>>(),
        vec![
            "http://bus.invalid/v1/host/claim",
            "http://bus.invalid/v1/host/wakes/7",
        ]
    );
    for r in &sent {
        assert!(
            r.headers
                .contains(&("Authorization".into(), "Bearer tok".into()))
        );
        assert!(
            r.headers
                .iter()
                .any(|(n, v)| n == "Content-Type" && v.starts_with("application/json"))
        );
    }
    assert_eq!(
        json_body(&sent[0]),
        json!({"wait_secs": 5, "running": {"opencode": []}})
    );
    assert_eq!(
        json_body(&sent[1]),
        json!({"outcome": "failed", "reason": "not here"})
    );
}

fn with_setup(fake: &std::sync::Arc<FakeHttp>) -> Host {
    faked(fake, vec![Box::new(Lister("claude", Some(vec![])))])
        .with_setup(Arc::new(|| json!({"version": "1", "os": "linux"})))
}

#[test]
fn the_setup_report_goes_with_the_running_report_once_a_minute() {
    let fake = std::sync::Arc::new(FakeHttp::default().answer(200, "[]").answer(200, "[]"));
    let host = with_setup(&fake);
    host.claim(0).unwrap();
    host.claim(0).unwrap();
    let sent = fake.sent();
    assert_eq!(
        json_body(&sent[0]),
        json!({"wait_secs": 0, "running": {"claude": []}, "host": {"version": "1", "os": "linux"}})
    );
    assert_eq!(
        json_body(&sent[1]),
        json!({"wait_secs": 0}),
        "not again within a minute"
    );
    // A daemon whose tools cannot tell what runs still reports its setup.
    let fake = std::sync::Arc::new(FakeHttp::default().answer(200, "[]"));
    faked(&fake, vec![Box::new(Lister("codex", None))])
        .with_setup(Arc::new(|| json!({"os": "linux"})))
        .claim(0)
        .unwrap();
    assert_eq!(
        json_body(&fake.sent()[0]),
        json!({"wait_secs": 0, "host": {"os": "linux"}})
    );
}

#[test]
fn a_service_older_than_the_setup_report_gets_the_claim_again_without_it() {
    let refused = "Failed to deserialize the JSON body into the target type: unknown field `host`, expected `wait_secs` or `running`";
    let fake = std::sync::Arc::new(
        FakeHttp::default()
            .answer(422, refused)
            .answer(200, "[]")
            .answer(200, "[]"),
    );
    let host = with_setup(&fake);
    assert_eq!(host.claim(0).unwrap(), vec![]);
    // The next report would be due: it is not sent again.
    *host.reported_at.lock().unwrap() = None;
    host.claim(0).unwrap();
    let bodies: Vec<_> = fake.sent().iter().map(json_body).collect();
    assert_eq!(
        bodies,
        vec![
            json!({"wait_secs": 0, "running": {"claude": []}, "host": {"version": "1", "os": "linux"}}),
            json!({"wait_secs": 0, "running": {"claude": []}}),
            json!({"wait_secs": 0, "running": {"claude": []}}),
        ]
    );
    // Any other refusal is an error, as before, and the report is kept.
    let fake = std::sync::Arc::new(FakeHttp::default().answer(422, "bad wait_secs"));
    let host = with_setup(&fake);
    assert_eq!(
        host.claim(0).unwrap_err(),
        "the service answered 422: bad wait_secs"
    );
    assert!(host.send_setup.load(Ordering::Relaxed));
}

#[test]
fn each_outcome_is_reported_in_its_shape() {
    let fake = std::sync::Arc::new(
        FakeHttp::default()
            .answer(200, "")
            .answer(200, "")
            .answer(200, "")
            .answer(200, ""),
    );
    let host = faked(&fake, vec![]);
    let job = Job {
        id: 2,
        handle: "a-1".into(),
        tool: "claude".into(),
        session_id: None,
        worktree: None,
        transcript: None,
        text: "x".into(),
        message_ids: vec![4, 5],
    };
    for outcome in [
        Outcome::Delivered("ok".into()),
        Outcome::Deferred("busy".into()),
        Outcome::Unsupported("no".into()),
        Outcome::Failed("bad".into()),
    ] {
        host.report(&job, &outcome).unwrap();
    }
    let bodies: Vec<_> = fake.sent().iter().map(json_body).collect();
    assert_eq!(
        bodies,
        vec![
            json!({"outcome": "delivered", "message_ids": [4, 5]}),
            json!({"outcome": "deferred", "reason": "busy"}),
            json!({"outcome": "unsupported", "reason": "no"}),
            json!({"outcome": "failed", "reason": "bad"}),
        ]
    );
}

#[test]
fn a_refused_token_a_failing_service_and_no_answer_are_errors() {
    let fake = std::sync::Arc::new(
        FakeHttp::default()
            .answer(401, "who")
            .answer(403, "no")
            .answer(500, "boom")
            .fail("connection refused")
            .answer(200, "not json"),
    );
    let host = faked(&fake, vec![]);
    assert_eq!(
        host.claim(0).unwrap_err(),
        "the service refused the host token (401): who"
    );
    assert_eq!(
        host.claim(0).unwrap_err(),
        "the service refused the host token (403): no"
    );
    assert_eq!(host.claim(0).unwrap_err(), "the service answered 500: boom");
    assert_eq!(host.claim(0).unwrap_err(), "connection refused");
    assert!(
        host.claim(0)
            .unwrap_err()
            .starts_with("an unexpected answer to the claim: ")
    );
    // A round whose claim fails reports nothing.
    assert_eq!(fake.sent().len(), 5);
}

#[test]
fn a_tool_without_an_adapter_is_unsupported() {
    let host = Host::new("http://127.0.0.1:1", "t".into(), vec![]);
    let job = Job {
        id: 1,
        handle: "a-1".into(),
        tool: "antigravity".into(),
        session_id: None,
        worktree: None,
        transcript: None,
        text: "x".into(),
        message_ids: vec![1],
    };
    assert_eq!(
        host.wake(&job),
        Outcome::Unsupported("no adapter for antigravity on this machine".into())
    );
}
