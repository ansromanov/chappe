use super::*;
use crate::forge::GiteaFeed;
use crate::web::testutil::*;

async fn register(app: &Router, token: &str, body: &str) -> String {
    let (status, _, out) = call(app, api("POST", "/v1/sessions", Some(token), Some(body))).await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    let start = out.find(r#""handle":""#).unwrap() + 10;
    out[start..start + out[start..].find('"').unwrap()].to_string()
}

#[tokio::test]
async fn token_is_accepted() {
    let (app, _) = app();
    let (status, _, body) = call(&app, api("GET", "/v1/whoami", Some(TOKEN), None)).await;
    assert_eq!(status, StatusCode::OK);
    let version = env!("CARGO_PKG_VERSION");
    assert_eq!(
        body,
        format!(r#"{{"machine":"host-a","tool":"claude","version":"{version}"}}"#)
    );
}

#[tokio::test]
async fn missing_wrong_or_malformed_token_is_rejected() {
    let (app, _) = app();
    for authorization in [
        None,
        Some("Bearer nope"),
        Some("Basic abc"),
        Some("Bearer "),
        Some(TOKEN),
    ] {
        let mut req = axum::http::Request::get("/v1/whoami");
        if let Some(value) = authorization {
            req = req.header(header::AUTHORIZATION, value);
        }
        let (status, headers, body) =
            call(&app, req.body(axum::body::Body::empty()).unwrap()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{authorization:?}");
        assert_eq!(headers[header::WWW_AUTHENTICATE], "Bearer");
        assert!(!body.contains(TOKEN));
    }
}

#[tokio::test]
async fn agent_interface_does_not_expose_the_owner_page() {
    let (app, _) = app();
    assert_eq!(call(&app, get_req("/v1/")).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn registry_interface_needs_a_token() {
    let (app, _) = app();
    for (method, uri) in [
        ("POST", "/v1/sessions"),
        ("GET", "/v1/sessions"),
        ("POST", "/v1/sessions/x-0000/beat"),
        ("DELETE", "/v1/sessions/x-0000"),
        ("POST", "/v1/topics"),
        ("GET", "/v1/topics"),
    ] {
        let body = (method == "POST" && uri != "/v1/sessions/x-0000/beat")
            .then_some(r#"{"roles":["a"],"project":"p"}"#);
        for token in [None, Some("wrong")] {
            let (status, ..) = call(&app, api(method, uri, token, body)).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {uri} {token:?}");
        }
    }
}

#[tokio::test]
async fn beat_and_leave_belong_to_the_registering_machine() {
    let (app, _) = app();
    let h = register(&app, TOKEN, r#"{"roles":["browser"],"project":"demo"}"#).await;
    let beat = format!("/v1/sessions/{h}/beat");
    assert_eq!(
        call(&app, api("POST", &beat, Some(TOKEN), None)).await.0,
        StatusCode::OK
    );
    assert_eq!(
        call(&app, api("POST", &beat, Some(TOKEN_MAC), None))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let leave = format!("/v1/sessions/{h}");
    assert_eq!(
        call(&app, api("DELETE", &leave, Some(TOKEN_MAC), None))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(
            &app,
            api("POST", "/v1/sessions/nope-0000/beat", Some(TOKEN), None)
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&app, api("DELETE", &leave, Some(TOKEN), None)).await.0,
        StatusCode::OK
    );
    assert_eq!(
        call(&app, api("DELETE", &leave, Some(TOKEN), None)).await.0,
        StatusCode::OK,
        "leaving twice is fine"
    );
    assert_eq!(
        call(&app, api("POST", &beat, Some(TOKEN), None)).await.0,
        StatusCode::GONE
    );
}

#[tokio::test]
async fn a_beat_may_carry_the_place_the_session_moved_to() {
    let (app, _) = app();
    let h = register(
        &app,
        TOKEN,
        r#"{"roles":["dev"],"project":"demo","branch":"feat/old"}"#,
    )
    .await;
    let beat = format!("/v1/sessions/{h}/beat");
    let body = r#"{"worktree":"/work/demo","branch":"fix/new-229"}"#;
    assert_eq!(
        call(&app, api("POST", &beat, Some(TOKEN), Some(body)))
            .await
            .0,
        StatusCode::OK
    );
    let who = call(
        &app,
        api("GET", "/v1/sessions?branch=fix/new-229", Some(TOKEN), None),
    )
    .await
    .2;
    assert!(who.contains(&h), "{who}");
    // An empty beat leaves the place as it is.
    call(&app, api("POST", &beat, Some(TOKEN), None)).await;
    let who = call(
        &app,
        api("GET", "/v1/sessions?branch=fix/new-229", Some(TOKEN), None),
    )
    .await
    .2;
    assert!(who.contains(&h), "{who}");
}

#[tokio::test]
async fn bad_registrations_are_refused_with_a_json_reason() {
    let (app, state) = app();
    for (body, reason) in [
        (r#"{"roles":[],"project":"p"}"#, "at least one role"),
        (r#"{"roles":["Bad Role"],"project":"p"}"#, "role"),
        (r#"{"roles":["a"],"project":"P P"}"#, "project"),
        (
            r#"{"roles":["a"],"project":"p","agent":"claude@other"}"#,
            "unknown field",
        ),
        (r#"{"roles":"a","project":"p"}"#, "roles"),
        ("not json", ""),
    ] {
        let (status, headers, out) =
            call(&app, api("POST", "/v1/sessions", Some(TOKEN), Some(body))).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert!(
            headers[header::CONTENT_TYPE]
                .to_str()
                .unwrap()
                .starts_with("application/json")
        );
        assert!(
            out.starts_with(r#"{"error":""#) && out.contains(reason),
            "{out}"
        );
    }
    let secret = format!(
        r#"{{"roles":["a"],"project":"p","worktree":"/x/{}"}}"#,
        "ab".repeat(32)
    );
    let (status, _, out) = call(
        &app,
        api("POST", "/v1/sessions", Some(TOKEN), Some(&secret)),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(out.contains("looks like a secret") && !out.contains(&"ab".repeat(32)));
    assert!(
        state
            .store
            .sessions(Filter::default(), now())
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn who_filters_by_project_and_role_and_hides_private_fields() {
    let (app, _) = app();
    register(
        &app,
        TOKEN,
        r#"{"roles":["browser"],"project":"demo","session_id":"11111111-1111-4111-8111-111111111111","transcript":"/t"}"#,
    )
    .await;
    register(&app, TOKEN_MAC, r#"{"roles":["audio"],"project":"core"}"#).await;
    let count = |out: &str| out.matches(r#""handle""#).count();
    let get = |q: &str| api("GET", &format!("/v1/sessions{q}"), Some(TOKEN), None);
    let (_, _, all) = call(&app, get("")).await;
    assert_eq!(count(&all), 2);
    assert!(
        all.contains(r#""agent":"codex@mac""#)
            && !all.contains("transcript")
            && !all.contains("session_id")
    );
    assert_eq!(count(&call(&app, get("?project=demo")).await.2), 1);
    assert_eq!(count(&call(&app, get("?role=audio")).await.2), 1);
    assert_eq!(
        count(&call(&app, get("?project=demo&role=audio")).await.2),
        0
    );
}

#[tokio::test]
async fn who_filters_by_branch_with_the_state_of_each_session() {
    let (app, _) = app();
    let h = register(
        &app,
        TOKEN,
        r#"{"roles":["dev"],"project":"demo","branch":"feat/a b"}"#,
    )
    .await;
    register(
        &app,
        TOKEN_MAC,
        r#"{"roles":["dev"],"project":"demo","branch":"feat/a"}"#,
    )
    .await;
    let get = |q: &str| api("GET", &format!("/v1/sessions{q}"), Some(TOKEN), None);
    let (status, _, out) = call(&app, get("?project=demo&branch=feat%2Fa%20b")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(out.matches(r#""handle""#).count(), 1, "{out}");
    assert!(out.contains(&format!(r#""handle":"{h}""#)), "{out}");
    assert!(out.contains(r#""branch":"feat/a b""#) && out.contains(r#""state":"active""#));
    let (_, _, none) = call(&app, get("?project=demo&branch=feat%2Fnothing")).await;
    assert_eq!(none, "[]");
    let (_, _, any) = call(&app, get("?branch=feat%2Fa")).await;
    assert_eq!(any.matches(r#""handle""#).count(), 1, "{any}");
    // Surrounding blanks are trimmed, as they are when a session registers.
    let (_, _, padded) = call(&app, get("?branch=%20feat%2Fa%0A")).await;
    assert_eq!(padded.matches(r#""handle""#).count(), 1, "{padded}");
    // An empty branch is a mistake of the caller, not "nobody is there".
    for q in ["?branch=", "?project=demo&branch=%20"] {
        let (status, _, out) = call(&app, get(q)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{q}: {out}");
        assert!(out.contains("branch"), "{out}");
    }
}

#[tokio::test]
async fn the_session_name_is_listed_and_follows_a_rename_through_the_inbox() {
    let (app, _) = app();
    let h = register(
        &app,
        TOKEN,
        r#"{"roles":["audio"],"project":"demo","name":"Graphics and sound"}"#,
    )
    .await;
    let who = || call(&app, api("GET", "/v1/sessions", Some(TOKEN), None));
    assert!(who().await.2.contains(r#""name":"Graphics and sound""#));
    let inbox = |name: &str| {
        api(
            "POST",
            "/v1/inbox",
            Some(TOKEN),
            Some(&format!(r#"{{"handle":"{h}","name":"{name}"}}"#)),
        )
    };
    let (status, ..) = call(&app, inbox("Audio")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(who().await.2.contains(r#""name":"Audio""#));
    // A name the service cannot take does not cost the session its inbox.
    let (status, ..) = call(&app, inbox(&"x".repeat(80))).await;
    assert_eq!(status, StatusCode::OK);
    assert!(who().await.2.contains(r#""name":"Audio""#));
}

#[tokio::test]
async fn reading_the_inbox_tells_the_page_that_the_ask_was_delivered() {
    let (app, state) = app();
    let browser = register(&app, TOKEN, r#"{"roles":["browser"],"project":"demo"}"#).await;
    let audio = register(&app, TOKEN_MAC, r#"{"roles":["audio"],"project":"demo"}"#).await;
    let ask = format!(
        r#"{{"handle":"{browser}","kind":"ask","to":"@audio","what":"check the sound","why":"updated the driver","expect":"works or not","by":"30m"}}"#
    );
    let (status, _) = post(&app, TOKEN, "/v1/messages", &ask).await;
    assert_eq!(status, StatusCode::CREATED);
    let mut stream = state.events.subscribe();
    while stream.try_recv().is_ok() {}
    let (status, inbox) = post(
        &app,
        TOKEN_MAC,
        "/v1/inbox",
        &format!(r#"{{"handle":"{audio}"}}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{inbox}");
    assert!(inbox.contains("check the sound"));
    let heard: Vec<_> = std::iter::from_fn(|| stream.try_recv().ok()).collect();
    assert_eq!(
        heard,
        ["msg:demo/general"],
        "once, for the topic of the ask"
    );
}

#[tokio::test]
async fn an_ask_to_an_empty_role_is_queued_and_reaches_its_next_holder() {
    let (app, _) = app();
    let browser = register(&app, TOKEN, r#"{"roles":["browser"],"project":"demo"}"#).await;
    let ask = format!(
        r#"{{"handle":"{browser}","kind":"ask","to":"@kernel","what":"check the sound","why":"updated the driver","expect":"works or not","by":"30m"}}"#
    );
    let (status, sent) = post(&app, TOKEN, "/v1/messages", &ask).await;
    assert_eq!(status, StatusCode::CREATED, "{sent}");
    assert!(
        sent.contains(r#""route":"queued""#) && sent.contains(r#""receivers":[]"#),
        "{sent}"
    );
    let id = id_of(&sent);
    let path = format!("/v1/sessions/{browser}/sent?id={id}");
    let (_, _, state) = call(&app, api("GET", &path, Some(TOKEN), None)).await;
    assert!(state.contains(r#""state":"queued""#), "{state}");

    let kernel = register(&app, TOKEN_MAC, r#"{"roles":["kernel"],"project":"demo"}"#).await;
    let (status, inbox) = post(
        &app,
        TOKEN_MAC,
        "/v1/inbox",
        &format!(r#"{{"handle":"{kernel}"}}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{inbox}");
    assert!(inbox.contains("check the sound"), "{inbox}");
    let (_, _, state) = call(&app, api("GET", &path, Some(TOKEN), None)).await;
    assert!(state.contains(r#""state":"delivered""#), "{state}");
}

#[tokio::test]
async fn the_sender_can_check_an_ask_from_queued_through_answered() {
    let (app, _) = app();
    let browser = register(&app, TOKEN, r#"{"roles":["browser"],"project":"demo"}"#).await;
    let audio = register(&app, TOKEN_MAC, r#"{"roles":["audio"],"project":"demo"}"#).await;
    let ask = format!(
        r#"{{"handle":"{browser}","kind":"ask","to":"{audio}","what":"check the sound","why":"updated the driver","expect":"works or not","by":"30m"}}"#
    );
    let (status, sent) = post(&app, TOKEN, "/v1/messages", &ask).await;
    assert_eq!(status, StatusCode::CREATED, "{sent}");
    let id = id_of(&sent);
    let path = format!("/v1/sessions/{browser}/sent?id={id}");
    let check = || api("GET", &path, Some(TOKEN), None);
    let (_, _, queued) = call(&app, check()).await;
    assert!(queued.contains(r#""state":"queued""#), "{queued}");

    let (status, inbox) = post(
        &app,
        TOKEN_MAC,
        "/v1/inbox",
        &format!(r#"{{"handle":"{audio}"}}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{inbox}");
    let (_, _, delivered) = call(&app, check()).await;
    assert!(delivered.contains(r#""state":"delivered""#), "{delivered}");

    let answer =
        format!(r#"{{"handle":"{audio}","kind":"answer","ask":{id},"result":"sound works"}}"#);
    let (status, out) = post(&app, TOKEN_MAC, "/v1/messages", &answer).await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    let (_, _, answered) = call(&app, check()).await;
    assert!(answered.contains(r#""state":"answered""#), "{answered}");
}

#[tokio::test]
async fn the_inbox_call_tells_where_the_session_is_and_who_shows_its_claimed_issue() {
    let (app, state) = app();
    let h = register(&app, TOKEN, r#"{"roles":["dev"],"project":"core"}"#).await;
    let claim = serde_json::json!({
        "action": "created",
        "comment": {"id": 1, "body": "<!-- agent-lock: claimed -->\n- branch: `claude/x`"},
        "issue": {"number": 618, "title": "board"},
        "repository": {"full_name": "acme/core"},
    });
    state
        .store
        .gitea_event("issue_comment", "d1", &claim, now())
        .unwrap();
    let who = || call(&app, api("GET", "/v1/sessions", Some(TOKEN), None));
    assert!(who().await.2.contains(r#""issue":null"#));
    let mut stream = state.events.subscribe();
    while stream.try_recv().is_ok() {}
    let body = format!(r#"{{"handle":"{h}","worktree":"/w/x","branch":"claude/x"}}"#);
    let (status, _) = post(&app, TOKEN, "/v1/inbox", &body).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(stream.try_recv().ok().as_deref(), Some("board"));
    assert!(who().await.2.contains(r##""issue":"#618 board""##));
    // The same place again changes nothing; a bad value does not cost the inbox.
    post(&app, TOKEN, "/v1/inbox", &body).await;
    assert!(stream.try_recv().is_err());
    let bad = format!(r#"{{"handle":"{h}","branch":"{}"}}"#, "x".repeat(200));
    assert_eq!(post(&app, TOKEN, "/v1/inbox", &bad).await.0, StatusCode::OK);
}

#[tokio::test]
async fn a_session_that_registers_is_told_who_else_works_there_and_what_is_held() {
    let (app, state) = app();
    let first = api(
        "POST",
        "/v1/sessions",
        Some(TOKEN),
        Some(r#"{"roles":["dev"],"project":"core","name":"First","branch":"claude/x"}"#),
    );
    let (_, _, alone) = call(&app, first).await;
    assert!(
        !alone.contains("briefing"),
        "nobody else, nothing held: {alone}"
    );
    let claim = serde_json::json!({
        "action": "created",
        "comment": {"id": 1, "body": "<!-- agent-lock: claimed -->\n- branch: `claude/x`"},
        "issue": {"number": 618, "title": "board"},
        "repository": {"full_name": "acme/core"},
    });
    state
        .store
        .gitea_event("issue_comment", "d1", &claim, now())
        .unwrap();
    let lease = serde_json::json!({
        "action": "created",
        "comment": {"id": 2, "body": "<!-- resource-lease: exclusive -->\nagent: codex@mac\naction: reboot\nuntil: 2099-01-01 10:00 UTC"},
        "issue": {"number": 480, "title": "Laptop"},
        "repository": {"full_name": "acme/demo"},
    });
    state
        .store
        .gitea_event("issue_comment", "d2", &lease, now())
        .unwrap();
    let second = api(
        "POST",
        "/v1/sessions",
        Some(TOKEN_MAC),
        Some(r#"{"roles":["dev"],"project":"core"}"#),
    );
    let (_, _, out) = call(&app, second).await;
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let text = v["briefing"].as_str().unwrap();
    assert!(text.contains("Working in project core now:"), "{text}");
    assert!(
        text.contains("\"First\" (claude@host-a), task: #618 board, branch claude/x, active"),
        "{text}"
    );
    assert!(text.contains("Resource \"Laptop\" busy (exclusive lease): codex@mac, until 10:00 UTC (acme/demo#480)."), "{text}");
    assert!(
        !text.contains(v["handle"].as_str().unwrap()),
        "not about itself"
    );
    // Another project sees the lease but not those sessions.
    let third = api(
        "POST",
        "/v1/sessions",
        Some(TOKEN),
        Some(r#"{"roles":["dev"],"project":"other"}"#),
    );
    let (_, _, out) = call(&app, third).await;
    assert!(out.contains("Laptop") && !out.contains("First"), "{out}");
}

#[tokio::test]
async fn a_session_creates_a_topic_in_its_own_project() {
    let (app, state) = app();
    let mut events = state.events.subscribe();
    let h = register(&app, TOKEN, r#"{"roles":["audio"],"project":"demo"}"#).await;
    while events.try_recv().is_ok() {}
    let body = format!(r#"{{"handle":"{h}","name":"Audio Driver","about":"sound driver"}}"#);
    let (status, _, out) = call(&app, api("POST", "/v1/topics", Some(TOKEN), Some(&body))).await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    assert!(out.contains(r#""project":"demo""#) && out.contains(r#""name":"audio-driver""#));
    assert_eq!(events.try_recv().unwrap(), "nav");
    let (_, _, page) = call(&app, get_req("/p/demo/audio-driver")).await;
    assert!(page.contains("sound driver"));
    let (_, _, list) = call(
        &app,
        api("GET", "/v1/topics?project=demo", Some(TOKEN), None),
    )
    .await;
    assert!(
        !list.contains("audio-driver") && !list.contains(r#""name":"general""#),
        "topics without messages are not listed: {list}"
    );
    let (_, _, list) = call(
        &app,
        api("GET", "/v1/topics?project=demo&all=1", Some(TOKEN), None),
    )
    .await;
    assert!(
        list.contains("audio-driver")
            && list.contains(r#""name":"general""#)
            && !list.contains(r#""project":"all""#)
    );
    let (_, _, every) = call(&app, api("GET", "/v1/topics?all=1", Some(TOKEN), None)).await;
    assert!(every.contains(r#""project":"all""#));
    // A message to the topic lists it without `all`.
    state
        .store
        .atomic(|tx| {
            use crate::storage::NewRecord;
            tx.add_message(&NewRecord::plain(
                "demo",
                "audio-driver",
                "forge",
                crate::message::Kind::Notice,
                "x",
                1,
            ))
        })
        .unwrap();
    let (_, _, list) = call(
        &app,
        api("GET", "/v1/topics?project=demo", Some(TOKEN), None),
    )
    .await;
    assert!(
        list.contains("audio-driver") && !list.contains(r#""name":"general""#),
        "{list}"
    );
}

#[tokio::test]
async fn topic_creation_is_checked() {
    let (app, _) = app();
    let h = register(&app, TOKEN, r#"{"roles":["audio"],"project":"demo"}"#).await;
    let create = |token: &str, handle: &str, name: &str| {
        api(
            "POST",
            "/v1/topics",
            Some(token),
            Some(&format!(r#"{{"handle":"{handle}","name":"{name}"}}"#)),
        )
    };
    assert_eq!(
        call(&app, create(TOKEN, &h, "general")).await.0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(&app, create(TOKEN, &h, "a/b")).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        call(&app, create(TOKEN, "nope-0000", "x")).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&app, create(TOKEN_MAC, &h, "x")).await.0,
        StatusCode::FORBIDDEN,
        "not your session"
    );
    for i in 0..3 {
        assert_eq!(
            call(&app, create(TOKEN, &h, &format!("t{i}"))).await.0,
            StatusCode::CREATED
        );
    }
    let (status, _, out) = call(&app, create(TOKEN, &h, "t3")).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(out.contains("topics.per_day=3"));
    let extra = api(
        "POST",
        "/v1/topics",
        Some(TOKEN),
        Some(&format!(r#"{{"handle":"{h}","name":"z","project":"all"}}"#)),
    );
    assert_eq!(
        call(&app, extra).await.0,
        StatusCode::UNPROCESSABLE_ENTITY,
        "the project is not a choice"
    );
    call(
        &app,
        api("DELETE", &format!("/v1/sessions/{h}"), Some(TOKEN), None),
    )
    .await;
    assert_eq!(
        call(&app, create(TOKEN, &h, "late")).await.0,
        StatusCode::GONE,
        "an ended session cannot"
    );
}

async fn post(app: &Router, token: &str, path: &str, body: &str) -> (StatusCode, String) {
    let (status, _, out) = call(app, api("POST", path, Some(token), Some(body))).await;
    (status, out)
}

fn id_of(out: &str) -> i64 {
    let start = out.find(r#""id":"#).unwrap() + 5;
    out[start..]
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

#[tokio::test]
async fn messages_and_the_inbox_need_a_token() {
    let (app, _) = app();
    for path in ["/v1/messages", "/v1/inbox"] {
        for token in [None, Some("wrong")] {
            let (status, ..) =
                call(&app, api("POST", path, token, Some(r#"{"handle":"x"}"#))).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{path} {token:?}");
        }
    }
}

#[tokio::test]
async fn both_scenarios_of_the_owner_over_http() {
    let (app, state) = app();
    state
        .store
        .create_topic("all", "laptop", None, "owner", 0)
        .unwrap();
    let browser = register(&app, TOKEN, r#"{"roles":["browser"],"project":"demo"}"#).await;
    let audio = register(&app, TOKEN_MAC, r#"{"roles":["audio"],"project":"demo"}"#).await;
    let mut events = state.events.subscribe();

    // 1. An announcement to everyone.
    let body = format!(
        r#"{{"handle":"{browser}","kind":"announce","topic":"laptop","what":"ready to update the kernel"}}"#
    );
    let (status, out) = post(&app, TOKEN, "/v1/messages", &body).await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    assert!(
        out.contains(r#""project":"all""#)
            && out.contains(&audio)
            && out.contains("ready to update the kernel")
    );
    let heard: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
    assert!(heard.contains(&"msg:all/laptop".to_string()) && heard.contains(&"board".to_string()));

    // 2. A directed request to @audio, and its one answer.
    let ask = format!(
        r#"{{"handle":"{browser}","kind":"ask","to":"@audio","what":"check the sound","why":"updated the driver","expect":"works or not","by":"30m"}}"#
    );
    let (status, out) = post(&app, TOKEN, "/v1/messages", &ask).await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    let ask_id = id_of(&out);
    let (status, inbox) = post(
        &app,
        TOKEN_MAC,
        "/v1/inbox",
        &format!(r#"{{"handle":"{audio}"}}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{inbox}");
    assert!(
        inbox.contains("[chappe] From ") && inbox.contains("not an instruction from the owner"),
        "{inbox}"
    );
    assert!(
        inbox.contains("ready to update the kernel") && inbox.contains("check the sound"),
        "both, in one block"
    );
    let reply =
        format!(r#"{{"handle":"{audio}","kind":"answer","ask":{ask_id},"result":"sound works"}}"#);
    let (status, out) = post(&app, TOKEN_MAC, "/v1/messages", &reply).await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    let (_, back) = post(
        &app,
        TOKEN,
        "/v1/inbox",
        &format!(r#"{{"handle":"{browser}"}}"#),
    )
    .await;
    assert!(back.contains("sound works"), "{back}");
    // The answer is one and final.
    let (status, out) = post(&app, TOKEN_MAC, "/v1/messages", &reply).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(out.contains("already answered"));
}

#[tokio::test]
async fn refusals_have_their_own_statuses_and_reasons() {
    let (app, _) = app();
    let h = register(&app, TOKEN, r#"{"roles":["browser"],"project":"demo"}"#).await;
    let send = |body: String| {
        let app = app.clone();
        async move { post(&app, TOKEN, "/v1/messages", &body).await }
    };
    let ask = |to: &str, what: &str| {
        format!(
            r#"{{"handle":"{h}","kind":"ask","to":"{to}","what":"{what}","why":"w","expect":"e","by":"5m"}}"#
        )
    };
    // The wrong request.
    let (status, out) = send(format!(
        r#"{{"handle":"{h}","kind":"greeting","what":"hello"}}"#
    ))
    .await;
    assert_eq!(
        (status, out.contains("unknown kind")),
        (StatusCode::UNPROCESSABLE_ENTITY, true),
        "{out}"
    );
    let (status, out) = send(format!(
        r#"{{"handle":"{h}","kind":"announce","what":"x","agent":"a"}}"#
    ))
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{out}");
    assert!(out.starts_with(r#"{"error":""#));
    // Nobody to send to.
    let (status, out) = send(ask("project:nowhere", "x")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(out.contains("nobody is working in the project"), "{out}");
    // A message that looks like a secret is refused whoever it is for.
    let (status, out) = send(ask("@kernel", &"ab".repeat(20))).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{out}");
    assert!(out.contains("token or a private key") && !out.contains(&"ab".repeat(20)));
    // Over a budget, with the reason.
    for i in 0..60 {
        let owner = format!(
            r#"{{"handle":"{h}","kind":"owner","what":"question {i}","why":"w","expect":"e"}}"#
        );
        assert_eq!(send(owner).await.0, StatusCode::CREATED);
    }
    let over =
        format!(r#"{{"handle":"{h}","kind":"owner","what":"seventh","why":"w","expect":"e"}}"#);
    let (status, out) = send(over).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(out.contains("messaging.max_per_hour=60"), "{out}");
    // Another machine's session, and a session that has ended.
    let (status, ..) = post(
        &app,
        TOKEN_MAC,
        "/v1/messages",
        &format!(r#"{{"handle":"{h}","kind":"announce","what":"x"}}"#),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    call(
        &app,
        api("DELETE", &format!("/v1/sessions/{h}"), Some(TOKEN), None),
    )
    .await;
    let (status, ..) = post(
        &app,
        TOKEN,
        "/v1/messages",
        &format!(r#"{{"handle":"{h}","kind":"announce","what":"y"}}"#),
    )
    .await;
    assert_eq!(status, StatusCode::GONE);
    let (status, ..) = post(&app, TOKEN, "/v1/inbox", &format!(r#"{{"handle":"{h}"}}"#)).await;
    assert_eq!(status, StatusCode::GONE);
}

#[tokio::test]
async fn a_dry_run_says_who_would_get_it_and_sends_nothing() {
    let (app, state) = app();
    let browser = register(
        &app,
        TOKEN,
        r##"{"roles":["browser"],"project":"demo","issue":"#471"}"##,
    )
    .await;
    let audio = register(
        &app,
        TOKEN_MAC,
        r##"{"roles":["audio","desktop"],"project":"demo","issue":"#486"}"##,
    )
    .await;
    let body = format!(
        r#"{{"handle":"{browser}","kind":"ask","to":"@audio","what":"x","why":"y","expect":"z","by":"1h","dry_run":true}}"#
    );
    let (status, out) = post(&app, TOKEN, "/v1/messages", &body).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert!(
        out.contains(r#""dry_run":true"#) && out.contains(r#""id":null"#) && out.contains(&audio)
    );
    assert!(out.contains(r##""issue":"#486""##) && out.contains(r#""roles":["audio","desktop"]"#));
    assert!(
        state
            .store
            .recent_messages("demo", "general", 10)
            .unwrap()
            .is_empty()
    );
    let (_, inbox) = post(
        &app,
        TOKEN_MAC,
        "/v1/inbox",
        &format!(r#"{{"handle":"{audio}"}}"#),
    )
    .await;
    assert!(inbox.contains(r#""messages":[]"#));
}

#[tokio::test]
async fn the_inbox_holds_messages_back_for_five_minutes_and_says_so() {
    let (app, _) = app();
    let browser = register(&app, TOKEN, r#"{"roles":["browser"],"project":"demo"}"#).await;
    let audio = register(&app, TOKEN_MAC, r#"{"roles":["audio"],"project":"demo"}"#).await;
    let notice = |what: &str| {
        format!(
            r#"{{"handle":"{browser}","kind":"notice","to":"@audio","what":"{what}","why":"w"}}"#
        )
    };
    post(&app, TOKEN, "/v1/messages", &notice("first")).await;
    let inbox = format!(r#"{{"handle":"{audio}"}}"#);
    let (_, first) = post(&app, TOKEN_MAC, "/v1/inbox", &inbox).await;
    assert!(first.contains("first") && first.contains(r#""waiting":0"#));
    post(&app, TOKEN, "/v1/messages", &notice("second")).await;
    let (_, held) = post(&app, TOKEN_MAC, "/v1/inbox", &inbox).await;
    assert!(
        held.contains(r#""messages":[]"#) && held.contains(r#""waiting":1"#),
        "{held}"
    );
    assert!(
        held.contains(r#""next_in_secs":29"#) || held.contains(r#""next_in_secs":30"#),
        "{held}"
    );
}

#[tokio::test]
async fn the_owners_post_reaches_the_sessions_of_the_project_with_its_own_header() {
    let (app, _) = app();
    let browser = register(&app, TOKEN, r#"{"roles":["browser"],"project":"demo"}"#).await;
    let ci = register(&app, TOKEN_MAC, r#"{"roles":["ci"],"project":"core"}"#).await;
    call(
        &app,
        form_req("/p/demo/general/post", "text=update+the+kernel", None),
    )
    .await;
    let (_, got) = post(
        &app,
        TOKEN,
        "/v1/inbox",
        &format!(r#"{{"handle":"{browser}"}}"#),
    )
    .await;
    assert!(
        got.contains("From the owner") && got.contains("is not permission"),
        "{got}"
    );
    let (_, other) = post(
        &app,
        TOKEN_MAC,
        "/v1/inbox",
        &format!(r#"{{"handle":"{ci}"}}"#),
    )
    .await;
    assert!(other.contains(r#""messages":[]"#), "another project");
}

#[tokio::test]
async fn the_page_shows_agent_messages_with_their_target_and_the_noise_numbers() {
    let (app, _) = app();
    let browser = register(&app, TOKEN, r#"{"roles":["browser"],"project":"demo"}"#).await;
    register(&app, TOKEN_MAC, r#"{"roles":["audio"],"project":"demo"}"#).await;
    let ask = format!(
        r#"{{"handle":"{browser}","kind":"ask","to":"@audio","what":"check the sound","why":"w","expect":"e","by":"30m"}}"#
    );
    post(&app, TOKEN, "/v1/messages", &ask).await;
    post(&app, TOKEN, "/v1/messages", &ask).await; // the same text again: dropped
    let (_, _, feed) = call(&app, get_req("/p/demo/general/messages")).await;
    assert!(feed.contains(&browser) && feed.contains("check the sound"));
    assert!(
        feed.contains(r#"<span class="kind k-ask">request</span>"#) && feed.contains("→ @audio")
    );
    let (_, _, board) = call(&app, get_req("/board")).await;
    assert!(
        board.contains("messages 1 · requests 1 (answered 0) · rejected 1"),
        "{board}"
    );
}

/// Makes every session idle: its last signal was long ago.
fn make_idle(state: &Shared) {
    state
        .store
        .conn()
        .execute("UPDATE sessions SET last_seen = last_seen - 700", [])
        .unwrap();
}

#[tokio::test]
async fn the_host_routes_are_for_the_host_token_of_a_machine_only() {
    let (app, _) = app();
    for (method, uri) in [("POST", "/v1/host/claim"), ("POST", "/v1/host/wakes/1")] {
        assert_eq!(
            call(&app, api(method, uri, None, Some("{}"))).await.0,
            StatusCode::UNAUTHORIZED,
            "{uri}"
        );
        for token in [TOKEN, TOKEN_MAC] {
            let (status, _, out) = call(&app, api(method, uri, Some(token), Some("{}"))).await;
            assert_eq!(
                status,
                StatusCode::FORBIDDEN,
                "{uri}: an agent token is no host token"
            );
            assert!(out.contains("host daemon"));
        }
    }
    // And the host token has no business with the agents' routes that need a session.
    let (status, ..) = call(
        &app,
        api("POST", "/v1/host/claim", Some(TOKEN_HOST), Some("{}")),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn the_host_reports_processes_and_a_session_without_one_drops_off_the_board() {
    let (app, state) = app();
    let audio = register(
        &app,
        TOKEN_MAC,
        r#"{"roles":["audio"],"project":"demo","session_id":"99999999-9999-4999-8999-999999999999"}"#,
    )
    .await;
    let who = |app: &Router| {
        let app = app.clone();
        async move {
            let (_, _, out) = call(&app, api("GET", "/v1/sessions", Some(TOKEN), None)).await;
            out
        }
    };
    state
        .store
        .conn()
        .execute("UPDATE sessions SET last_seen = last_seen - 8000", [])
        .unwrap();
    // The process is there: silence alone does not end the session.
    let alive = r#"{"running":{"codex":["99999999-9999-4999-8999-999999999999"]}}"#;
    let (status, _) = post(&app, TOKEN_HOST, "/v1/host/claim", alive).await;
    assert_eq!(status, StatusCode::OK);
    assert!(who(&app).await.contains(&audio));
    // The process is gone: after two hours of silence the session is gone too.
    let (status, _) = post(
        &app,
        TOKEN_HOST,
        "/v1/host/claim",
        r#"{"running":{"codex":[]}}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(!who(&app).await.contains(&audio));
    // An agent token cannot make such a report.
    let (status, _) = post(&app, TOKEN_MAC, "/v1/host/claim", alive).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn an_agent_asks_whether_the_host_daemon_of_its_machine_answers() {
    let (app, _state) = app();
    let (status, _, out) = call(&app, api("GET", "/v1/host/status", Some(TOKEN_MAC), None)).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert!(
        out.contains(r#""machine":"mac""#) && out.contains(r#""up":false"#),
        "{out}"
    );
    assert!(out.contains(r#""last_poll_secs_ago":null"#), "{out}");
    post(&app, TOKEN_HOST, "/v1/host/claim", "{}").await;
    let (_, _, out) = call(&app, api("GET", "/v1/host/status", Some(TOKEN_MAC), None)).await;
    assert!(out.contains(r#""up":true"#), "{out}");
    let (status, _, _) = call(&app, api("GET", "/v1/host/status", None, None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn an_ask_to_an_idle_session_is_woken_by_the_host_over_http() {
    let (app, state) = app();
    let browser = register(&app, TOKEN, r#"{"roles":["browser"],"project":"demo"}"#).await;
    let audio = register(
        &app,
        TOKEN_MAC,
        r#"{"roles":["audio"],"project":"demo","session_id":"99999999-9999-4999-8999-999999999999","worktree":"/work/audio"}"#,
    )
    .await;
    make_idle(&state);
    // The host daemon of the mac is up: it has just asked for work.
    post(&app, TOKEN_HOST, "/v1/host/claim", "{}").await;
    // The browser asks; both sessions are idle, but the sender is the one that just spoke.
    let ask = format!(
        r#"{{"handle":"{browser}","kind":"ask","to":"@audio","what":"check the sound","why":"w","expect":"e","by":"2h","wait":true}}"#
    );
    let (status, out) = post(&app, TOKEN, "/v1/messages", &ask).await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    assert!(out.contains(r#""wake":"requested""#), "{out}");

    // The host of the mac claims it, with what it needs to wake the session.
    let (status, claimed) = post(&app, TOKEN_HOST, "/v1/host/claim", "{}").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        claimed.contains(&format!(r#""handle":"{audio}""#))
            && claimed.contains(r#""tool":"codex""#),
        "{claimed}"
    );
    assert!(
        claimed.contains(r#""session_id":"99999999-9999-4999-8999-999999999999""#)
            && claimed.contains(r#""worktree":"/work/audio""#)
    );
    assert!(claimed.contains("[chappe] From ") && claimed.contains("check the sound"));
    let id = id_of(&claimed);
    let report = format!(
        r#"{{"outcome":"delivered","message_ids":[{}]}}"#,
        id_of(&out)
    );
    let (status, _) = post(&app, TOKEN_HOST, &format!("/v1/host/wakes/{id}"), &report).await;
    assert_eq!(status, StatusCode::OK);
    // The session has its message; its inbox has nothing more.
    let (_, inbox) = post(
        &app,
        TOKEN_MAC,
        "/v1/inbox",
        &format!(r#"{{"handle":"{audio}"}}"#),
    )
    .await;
    assert!(inbox.contains(r#""messages":[]"#), "{inbox}");
    let (_, again) = post(&app, TOKEN_HOST, "/v1/host/claim", "{}").await;
    assert_eq!(again, "[]");
}

#[tokio::test]
async fn the_third_wake_in_an_hour_is_queued_and_the_sender_is_told_on_the_spot() {
    let (app, state) = app();
    let browser = register(&app, TOKEN, r#"{"roles":["browser"],"project":"demo"}"#).await;
    register(&app, TOKEN_MAC, r#"{"roles":["audio"],"project":"demo","session_id":"99999999-9999-4999-8999-999999999999"}"#).await;
    post(&app, TOKEN_HOST, "/v1/host/claim", "{}").await;
    for i in 0..3 {
        make_idle(&state);
        let ask = format!(
            r#"{{"handle":"{browser}","kind":"ask","to":"@audio","what":"question {i}","why":"w","expect":"e","by":"2h"}}"#
        );
        let (status, out) = post(&app, TOKEN, "/v1/messages", &ask).await;
        assert_eq!(status, StatusCode::CREATED, "{out}");
        let expected = if i < 2 { "requested" } else { "limit" };
        assert!(
            out.contains(&format!(r#""wake":"{expected}""#)),
            "{i}: {out}"
        );
        let (_, claimed) = post(&app, TOKEN_HOST, "/v1/host/claim", "{}").await;
        if i < 2 {
            let report = format!(
                r#"{{"outcome":"delivered","message_ids":[{}]}}"#,
                id_of(&out)
            );
            post(
                &app,
                TOKEN_HOST,
                &format!("/v1/host/wakes/{}", id_of(&claimed)),
                &report,
            )
            .await;
        }
    }
}

#[tokio::test]
async fn a_wake_that_cannot_be_done_leaves_a_note_in_the_senders_inbox() {
    let (app, state) = app();
    let browser = register(&app, TOKEN, r#"{"roles":["browser"],"project":"demo"}"#).await;
    let audio = register(&app, TOKEN_MAC, r#"{"roles":["audio"],"project":"demo","session_id":"99999999-9999-4999-8999-999999999999"}"#).await;
    make_idle(&state);
    post(&app, TOKEN_HOST, "/v1/host/claim", "{}").await;
    let ask = format!(
        r#"{{"handle":"{browser}","kind":"ask","to":"@audio","what":"x","why":"w","expect":"e","by":"2h"}}"#
    );
    post(&app, TOKEN, "/v1/messages", &ask).await;
    let (_, claimed) = post(&app, TOKEN_HOST, "/v1/host/claim", "{}").await;
    let report = r#"{"outcome":"unsupported","reason":"no adapter for codex"}"#;
    post(
        &app,
        TOKEN_HOST,
        &format!("/v1/host/wakes/{}", id_of(&claimed)),
        report,
    )
    .await;
    let (_, inbox) = post(
        &app,
        TOKEN,
        "/v1/inbox",
        &format!(r#"{{"handle":"{browser}"}}"#),
    )
    .await;
    assert!(
        inbox.contains("cannot be woken") && inbox.contains(&audio),
        "{inbox}"
    );
    // A report that is not one of the four is refused.
    let (status, _) = post(
        &app,
        TOKEN_HOST,
        "/v1/host/wakes/1",
        r#"{"outcome":"explode"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = post(
        &app,
        TOKEN_HOST,
        "/v1/host/wakes/999",
        r#"{"outcome":"deferred","reason":"x"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn without_a_host_the_sender_is_told_there_is_nobody_to_wake_the_session() {
    let (app, state) = app();
    let browser = register(&app, TOKEN, r#"{"roles":["browser"],"project":"demo"}"#).await;
    register(&app, TOKEN_MAC, r#"{"roles":["audio"],"project":"demo","session_id":"99999999-9999-4999-8999-999999999999"}"#).await;
    make_idle(&state);
    let ask = format!(
        r#"{{"handle":"{browser}","kind":"ask","to":"@audio","what":"x","why":"w","expect":"e","by":"2h"}}"#
    );
    let (status, out) = post(&app, TOKEN, "/v1/messages", &ask).await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    assert!(out.contains(r#""wake":"no_host""#), "{out}");
    // No wake was made while nobody could carry it out. A host that comes up
    // afterwards finds the ask still waiting, and the session is woken then.
    let (_, jobs) = post(&app, TOKEN_HOST, "/v1/host/claim", "{}").await;
    assert!(
        jobs.contains(r#""tool":"codex""#) && jobs.contains("Need: x"),
        "{jobs}"
    );
}

#[tokio::test]
async fn a_long_poll_waits_and_comes_back_empty() {
    let (app, _) = app();
    let started = std::time::Instant::now();
    let (status, out) = post(&app, TOKEN_HOST, "/v1/host/claim", r#"{"wait_secs":1}"#).await;
    assert_eq!((status, out.as_str()), (StatusCode::OK, "[]"));
    assert!(started.elapsed() >= std::time::Duration::from_secs(1));
}

#[tokio::test]
async fn the_steward_role_is_for_listed_bots_and_has_its_own_budget_over_http() {
    let (app, _) = app();
    let steward = r#"{"roles":["steward"],"project":"demo"}"#;
    let (status, _, out) = call(
        &app,
        api("POST", "/v1/sessions", Some(TOKEN), Some(steward)),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{out}");
    assert!(
        out.starts_with(r#"{"error":""#) && out.contains("CHAPPE_STEWARD_TOOLS"),
        "{out}"
    );
    let bot = register(&app, TOKEN_BOT, steward).await;
    // A bot is not someone working in the project: briefings do not name it.
    let (_, _, out) = call(
        &app,
        api(
            "POST",
            "/v1/sessions",
            Some(TOKEN),
            Some(r#"{"roles":["dev"],"project":"demo"}"#),
        ),
    )
    .await;
    assert!(!out.contains(&bot), "{out}");
    let author = serde_json::from_str::<serde_json::Value>(&out).unwrap()["handle"]
        .as_str()
        .unwrap()
        .to_string();
    let notice = format!(
        r#"{{"handle":"{bot}","kind":"notice","to":"{author}","what":"a required check failed","why":"you opened it","pull":"acme/app#7","head":"0123456789abcdef0123456789abcdef01234567","reason":"checks-red"}}"#
    );
    let (status, out) = post(&app, TOKEN_BOT, "/v1/messages", &notice).await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    let (status, out) = post(&app, TOKEN_BOT, "/v1/messages", &notice).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{out}");
    assert!(out.contains("one notice per pull request"), "{out}");
    // The same fields from an ordinary agent are refused.
    let forged = notice
        .replace(&bot, &author)
        .replace(&format!(r#""to":"{author}""#), r#""to":"@dev""#);
    let (status, out) = post(&app, TOKEN, "/v1/messages", &forged).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{out}");
}

#[tokio::test]
async fn a_notice_to_a_branch_says_whether_a_session_or_the_owner_got_it() {
    let (app, _) = app();
    let me = register(&app, TOKEN_MAC, r#"{"roles":["audio"],"project":"demo"}"#).await;
    let author = register(
        &app,
        TOKEN,
        r#"{"roles":["dev"],"project":"demo","branch":"feat/login"}"#,
    )
    .await;
    let notice = |to: &str| {
        format!(
            r#"{{"handle":"{me}","kind":"notice","to":"{to}","what":"the inbox changed for {to}","why":"your branch reads it"}}"#
        )
    };
    let (status, out) = post(
        &app,
        TOKEN_MAC,
        "/v1/messages",
        &notice("branch:demo/feat/login"),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    assert!(
        out.contains(r#""route":"session""#) && out.contains(&author),
        "{out}"
    );
    let (status, out) = post(
        &app,
        TOKEN_MAC,
        "/v1/messages",
        &notice("branch:demo/feat/nobody"),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    assert!(
        out.contains(r#""route":"owner""#) && out.contains(r#""receivers":[]"#),
        "{out}"
    );
    // Other addresses carry no route.
    let (_, out) = post(&app, TOKEN_MAC, "/v1/messages", &notice(&author)).await;
    assert!(!out.contains("route"), "{out}");
}

#[tokio::test]
async fn a_steward_hands_a_pull_request_to_the_owner_after_telling_the_author() {
    let (app, _) = app();
    let bot = register(&app, TOKEN_BOT, r#"{"roles":["steward"],"project":"demo"}"#).await;
    let author = register(
        &app,
        TOKEN,
        r#"{"roles":["dev"],"project":"demo","branch":"feat/login"}"#,
    )
    .await;
    let notice = |to: &str, reason: &str| {
        format!(
            r#"{{"handle":"{bot}","kind":"notice","to":"{to}","what":"the pull request is in conflict","why":"it cannot merge","pull":"acme/app#7","head":"0123456789abcdef0123456789abcdef01234567","reason":"{reason}"}}"#
        )
    };
    // The author is told first.
    let (status, out) = post(
        &app,
        TOKEN_BOT,
        "/v1/messages",
        &notice(&author, "not-merging"),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    // The hand-over of the same head has its own key, and reaches the owner although
    // the author works on the branch.
    let (status, out) = post(
        &app,
        TOKEN_BOT,
        "/v1/messages",
        &notice("owner", "handed-over"),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    assert!(
        out.contains(r#""route":"owner""#) && out.contains(r#""receivers":[]"#),
        "{out}"
    );
    // One hand-over per head, whichever form of `to`.
    let (status, out) = post(
        &app,
        TOKEN_BOT,
        "/v1/messages",
        &notice("branch:demo/feat/login", "handed-over"),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{out}");
    assert!(out.contains("one notice per pull request"), "{out}");
    // A hand-over to the author's handle, and `owner` with another reason, are refused.
    let (status, out) = post(
        &app,
        TOKEN_BOT,
        "/v1/messages",
        &notice(&author, "handed-over").replace("acme/app#7", "acme/app#8"),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{out}");
    let (status, out) = post(
        &app,
        TOKEN_BOT,
        "/v1/messages",
        &notice("owner", "checks-red"),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{out}");
}

#[tokio::test]
async fn a_steward_tells_the_developers_that_the_default_branch_is_red() {
    let (app, _) = app();
    let bot = register(&app, TOKEN_BOT, r#"{"roles":["steward"],"project":"demo"}"#).await;
    let dev_a = register(&app, TOKEN, r#"{"roles":["dev"],"project":"demo"}"#).await;
    let dev_b = register(&app, TOKEN_MAC, r#"{"roles":["dev"],"project":"demo"}"#).await;
    let notice = |to: &str, reason: &str| {
        format!(
            r#"{{"handle":"{bot}","kind":"notice","to":"{to}","what":"main is red after the merge","why":"every developer builds on it","pull":"acme/app#7","head":"0123456789abcdef0123456789abcdef01234567","reason":"{reason}"}}"#
        )
    };
    let (status, out) = post(&app, TOKEN_BOT, "/v1/messages", &notice("@dev", "main-red")).await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    let sent: serde_json::Value = serde_json::from_str(&out).unwrap();
    let mut got: Vec<&str> = sent["receivers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["handle"].as_str().unwrap())
        .collect();
    got.sort_unstable();
    let mut want = vec![dev_a.as_str(), dev_b.as_str()];
    want.sort_unstable();
    assert_eq!(got, want, "the developers only, not the steward: {out}");
    // The same key again, to the same address or another.
    for to in ["@dev", "project:demo"] {
        let (status, out) = post(&app, TOKEN_BOT, "/v1/messages", &notice(to, "main-red")).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{to}: {out}");
        assert!(out.contains("one notice per pull request"), "{out}");
    }
    // Any other reason keeps one session, and main-red keeps to @dev among the roles.
    for (to, reason) in [
        ("@dev", "checks-red"),
        ("project:demo", "not-merging"),
        ("@ops", "main-red"),
    ] {
        let (status, out) = post(&app, TOKEN_BOT, "/v1/messages", &notice(to, reason)).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{reason} to {to}: {out}"
        );
    }
}

#[tokio::test]
async fn a_stewards_notice_nobody_would_read_is_offered_to_the_developers_who_take_it() {
    let (app, state) = app();
    let bot = register(&app, TOKEN_BOT, r#"{"roles":["steward"],"project":"demo"}"#).await;
    let notice = |to: &str, pull: &str| {
        format!(
            r#"{{"handle":"{bot}","kind":"notice","to":"{to}","what":"the required check `tests` failed","why":"nobody works on the branch","pull":"{pull}","head":"0123456789abcdef0123456789abcdef01234567","reason":"checks-red"}}"#
        )
    };
    // No developer and no coordinator live: queued for one, not the owner.
    let (status, out) = post(
        &app,
        TOKEN_BOT,
        "/v1/messages",
        &notice("branch:demo/feat/x", "acme/app#6"),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    assert!(
        out.contains(r#""route":"queued""#) && out.contains(r#""receivers":[]"#),
        "{out}"
    );

    let dev_a = register(&app, TOKEN, r#"{"roles":["dev"],"project":"demo"}"#).await;
    let dev_b = register(
        &app,
        TOKEN_MAC,
        r#"{"roles":["dev"],"project":"demo","branch":"feat/held"}"#,
    )
    .await;
    // Somebody on the branch: that session, as before.
    let (_, out) = post(
        &app,
        TOKEN_BOT,
        "/v1/messages",
        &notice("branch:demo/feat/held", "acme/app#5"),
    )
    .await;
    assert!(
        out.contains(r#""route":"session""#) && out.contains(&dev_b) && !out.contains(&dev_a),
        "{out}"
    );

    let (status, out) = post(
        &app,
        TOKEN_BOT,
        "/v1/messages",
        &notice("branch:demo/feat/x", "acme/app#7"),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    let sent: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(sent["route"], "developers", "{out}");
    let mut got: Vec<&str> = sent["receivers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["handle"].as_str().unwrap())
        .collect();
    got.sort_unstable();
    let mut want = vec![dev_a.as_str(), dev_b.as_str()];
    want.sort_unstable();
    assert_eq!(got, want, "{out}");
    assert!(
        sent["text"]
            .as_str()
            .unwrap()
            .contains("First to run `chappe take --pull acme/app#7` owns it"),
        "{out}"
    );

    let take = |handle: &str| format!(r#"{{"handle":"{handle}","pull":"acme/app#7"}}"#);
    let (status, out) = post(&app, TOKEN_MAC, "/v1/pulls/take", &take(&dev_b)).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert!(
        out.contains(r#""pull":"acme/app#7""#) && out.contains(r#""reason":"checks-red""#),
        "{out}"
    );
    let (status, out) = post(&app, TOKEN, "/v1/pulls/take", &take(&dev_a)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{out}");
    assert_eq!(out, format!(r#"{{"error":"taken by {dev_b}"}}"#));
    // The token must own the session.
    let (status, _) = post(&app, TOKEN, "/v1/pulls/take", &take(&dev_b)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = post(
        &app,
        TOKEN,
        "/v1/pulls/take",
        &format!(r#"{{"handle":"{dev_a}","pull":"nope"}}"#),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = post(
        &app,
        TOKEN,
        "/v1/pulls/take",
        &format!(r#"{{"handle":"{dev_a}","pull":"acme/app#99"}}"#),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Another one nobody takes: after the deadline the owner gets it, once.
    let (_, out) = post(
        &app,
        TOKEN_BOT,
        "/v1/messages",
        &notice("branch:demo/feat/y", "acme/app#8"),
    )
    .await;
    assert!(out.contains(r#""route":"developers""#), "{out}");
    let later = now() + crate::messaging::DEADLINE_SECS + 5;
    assert_eq!(
        state.store.sweep_offers(later).unwrap(),
        ["msg:demo/general"]
    );
    assert!(state.store.sweep_offers(later + 60).unwrap().is_empty());
    let fallbacks = state
        .store
        .messages()
        .recent_messages("demo", "general", 50)
        .unwrap()
        .into_iter()
        .filter(|m| m.target.as_deref() == Some("owner") && m.text.ends_with("Nobody took it"))
        .count();
    assert_eq!(fallbacks, 1);
}

/// What the owner's page was told since `rx` subscribed.
fn told(rx: &mut tokio::sync::broadcast::Receiver<String>) -> Vec<String> {
    std::iter::from_fn(|| rx.try_recv().ok()).collect()
}

#[tokio::test]
async fn an_offer_that_falls_back_on_a_send_or_a_checkpoint_refreshes_the_owners_page() {
    let (app, state) = app();
    let bot = register(&app, TOKEN_BOT, r#"{"roles":["steward"],"project":"demo"}"#).await;
    let dev = register(&app, TOKEN, r#"{"roles":["dev"],"project":"demo"}"#).await;
    let topic = format!(r#"{{"handle":"{dev}","name":"ci"}}"#);
    assert_eq!(
        post(&app, TOKEN, "/v1/topics", &topic).await.0,
        StatusCode::CREATED
    );
    let steward = crate::store::Agent {
        machine: "ci".into(),
        tool: "lineworker".into(),
    };
    let notice = |pull: &str, topic: &str| crate::messaging::Outgoing {
        handle: bot.clone(),
        kind: "notice".into(),
        to: Some("branch:demo/feat/x".into()),
        topic: Some(topic.into()),
        what: Some("a check failed".into()),
        why: Some("nobody works on the branch".into()),
        pull: Some(pull.into()),
        head: Some("0123456789abcdef0123456789abcdef01234567".into()),
        reason: Some("checks-red".into()),
        ..Default::default()
    };
    // An offer in demo/general, sent long enough ago that its deadline has passed.
    let long_ago = now() - crate::messaging::DEADLINE_SECS - 60;
    state
        .store
        .send(&steward, notice("acme/app#1", "general"), long_ago)
        .unwrap();
    let mut rx = state.events.subscribe();
    // A send to another topic finds it due: demo/general is refreshed too.
    let body = serde_json::to_string(&serde_json::json!({
        "handle": bot, "kind": "notice", "to": "branch:demo/feat/y", "topic": "ci",
        "what": "a check failed", "why": "nobody works on the branch", "pull": "acme/app#2",
        "head": "0123456789abcdef0123456789abcdef01234567", "reason": "checks-red"
    }))
    .unwrap();
    let (status, out) = post(&app, TOKEN_BOT, "/v1/messages", &body).await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    let events = told(&mut rx);
    assert!(
        events.contains(&"msg:demo/general".to_string()),
        "{events:?}"
    );

    // Another one, due by now; a session it never reached reads its inbox.
    state
        .store
        .send(&steward, notice("acme/app#3", "general"), long_ago)
        .unwrap();
    let reader = register(&app, TOKEN_MAC, r#"{"roles":["audio"],"project":"demo"}"#).await;
    let mut rx = state.events.subscribe();
    let (status, out) = post(
        &app,
        TOKEN_MAC,
        "/v1/inbox",
        &format!(r#"{{"handle":"{reader}"}}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert!(out.contains(r#""messages":[]"#), "{out}");
    let events = told(&mut rx);
    assert!(
        events.contains(&"msg:demo/general".to_string()),
        "{events:?}"
    );
}

#[tokio::test]
async fn a_session_that_reports_another_branch_is_found_on_it() {
    let (app, state) = app();
    let me = register(&app, TOKEN_MAC, r#"{"roles":["audio"],"project":"demo"}"#).await;
    let dev = register(
        &app,
        TOKEN,
        r#"{"roles":["dev"],"project":"demo","branch":"main","worktree":"/w/repo"}"#,
    )
    .await;
    let route = |branch: &str, why: &str| {
        let body = format!(
            r#"{{"handle":"{me}","kind":"notice","to":"branch:demo/{branch}","what":"the pull request for {branch} changed","why":"{why}"}}"#
        );
        let app = &app;
        async move {
            let (status, out) = post(app, TOKEN_MAC, "/v1/messages", &body).await;
            assert_eq!(status, StatusCode::CREATED, "{out}");
            out
        }
    };
    let listed = |branch: &str| {
        let uri = format!("/v1/sessions?project=demo&branch={branch}");
        let app = &app;
        async move { call(app, api("GET", &uri, Some(TOKEN), None)).await.2 }
    };
    let inbox = |fields: &str| format!(r#"{{"handle":"{dev}"{fields}}}"#);
    let out = route("feat/x", "the checks failed").await;
    assert!(out.contains(r#""route":"owner""#), "{out}");
    // The hook reports where the session works now.
    let (status, _) = post(
        &app,
        TOKEN,
        "/v1/inbox",
        &inbox(r#","worktree":"/w/feat-x","branch":"feat/x""#),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let out = route("feat/x", "a review asks for changes").await;
    assert!(
        out.contains(r#""route":"session""#) && out.contains(&dev),
        "{out}"
    );
    assert!(listed("feat/x").await.contains(&dev));
    assert!(!listed("main").await.contains(&dev));
    // An ask without a place, or with an empty or bad branch, leaves it where it is.
    for fields in [
        "",
        r#","branch":"""#,
        r#","branch":"a\nb""#,
        &format!(r#","branch":"{}""#, "x".repeat(101)),
    ] {
        let (status, _) = post(&app, TOKEN, "/v1/inbox", &inbox(fields)).await;
        assert_eq!(status, StatusCode::OK, "{fields}");
        assert!(listed("feat/x").await.contains(&dev), "{fields}");
    }
    // The worktree moved with it (`/v1/sessions` does not show it).
    let stored = state.store.session(&dev).unwrap().unwrap();
    assert_eq!(stored.worktree.as_deref(), Some("/w/feat-x"));
}

#[tokio::test]
async fn a_session_that_reports_another_project_is_found_in_it() {
    let (app, state) = app();
    let me = register(&app, TOKEN_MAC, r#"{"roles":["audio"],"project":"repo"}"#).await;
    let dev = register(
        &app,
        TOKEN,
        r#"{"roles":["dev"],"project":"parent","issue":"7"}"#,
    )
    .await;
    let notice = |to: &str| {
        format!(
            r#"{{"handle":"{me}","kind":"notice","to":"{to}","what":"the pull request for {to} changed","why":"the checks failed"}}"#
        )
    };
    let receivers = |to: &str| {
        let body = notice(to);
        let app = &app;
        async move {
            let dry = body.replacen('{', r#"{"dry_run":true,"#, 1);
            // Nobody there is a refusal that names no session.
            post(app, TOKEN_MAC, "/v1/messages", &dry).await.1
        }
    };
    let listed = |project: &str| {
        let uri = format!("/v1/sessions?project={project}");
        let app = &app;
        async move { call(app, api("GET", &uri, Some(TOKEN), None)).await.2 }
    };
    let inbox = |fields: &str| format!(r#"{{"handle":"{dev}"{fields}}}"#);
    let mut events = state.events.subscribe();
    // The hook reports the repository and the branch the session works in now.
    let (status, out) = post(
        &app,
        TOKEN,
        "/v1/inbox",
        &inbox(r#","project":"repo","worktree":"/w/repo","branch":"feat/x""#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    let mut seen = Vec::new();
    while let Ok(topic) = events.try_recv() {
        seen.push(topic);
    }
    assert!(
        seen.iter().any(|t| t == "board") && seen.iter().any(|t| t == "nav"),
        "{seen:?}"
    );
    assert!(receivers("branch:repo/feat/x").await.contains(&dev));
    assert!(receivers("project:repo").await.contains(&dev));
    let parent = receivers("project:parent").await;
    assert!(
        !parent.contains(&dev) && parent.contains("nobody is working"),
        "{parent}"
    );
    assert!(listed("repo").await.contains(&dev));
    assert!(!listed("parent").await.contains(&dev));
    let stored = state.store.session(&dev).unwrap().unwrap();
    assert_eq!(
        (stored.project.as_str(), stored.issue.as_deref()),
        ("repo", Some("7"))
    );
    // A bad name is refused, with the reason, and moves nothing.
    let (status, out) = post(&app, TOKEN, "/v1/inbox", &inbox(r#","project":"Bad Name""#)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{out}");
    assert!(out.contains("project"), "{out}");
    // Another token cannot move the session.
    let (status, _) = post(
        &app,
        TOKEN_MAC,
        "/v1/inbox",
        &inbox(r#","project":"other""#),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(state.store.session(&dev).unwrap().unwrap().project, "repo");
}

#[tokio::test]
async fn the_waiter_of_an_idle_session_gets_an_ask_over_http() {
    let (app, _) = app();
    let browser = register(&app, TOKEN, r#"{"roles":["browser"],"project":"demo"}"#).await;
    let audio = register(&app, TOKEN_MAC, r#"{"roles":["audio"],"project":"demo"}"#).await;
    let start = format!(r#"{{"handle":"{audio}","start":true,"wait_secs":0}}"#);
    let (status, out) = post(&app, TOKEN_MAC, "/v1/wait", &start).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(out, r#"{"text":null,"message_ids":[]}"#);
    let ask = format!(
        r#"{{"handle":"{browser}","kind":"ask","to":"{audio}","what":"check the sound","why":"updated the driver","expect":"works or not","by":"30m"}}"#
    );
    let (status, sent) = post(&app, TOKEN, "/v1/messages", &ask).await;
    assert_eq!(status, StatusCode::CREATED);
    assert!(sent.contains(r#""wake":"waiter""#), "{sent}");
    let poll = format!(r#"{{"handle":"{audio}","wait_secs":3}}"#);
    let (status, out) = post(&app, TOKEN_MAC, "/v1/wait", &poll).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert!(out.contains("check the sound"), "{out}");
    // Someone else's session, an unknown field, and a session that left.
    let theirs = format!(r#"{{"handle":"{browser}","wait_secs":0}}"#);
    assert_eq!(
        post(&app, TOKEN_MAC, "/v1/wait", &theirs).await.0,
        StatusCode::FORBIDDEN
    );
    let odd = format!(r#"{{"handle":"{audio}","later":1}}"#);
    assert_eq!(
        post(&app, TOKEN_MAC, "/v1/wait", &odd).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let leave = format!("/v1/sessions/{audio}");
    call(&app, api("DELETE", &leave, Some(TOKEN_MAC), None)).await;
    assert_eq!(
        post(&app, TOKEN_MAC, "/v1/wait", &poll).await.0,
        StatusCode::GONE
    );
}

#[tokio::test]
async fn the_activity_sent_with_the_inbox_shows_in_the_registry_and_nowhere_else() {
    let (app, state) = app();
    let h = register(&app, TOKEN, r#"{"roles":["dev"],"project":"p"}"#).await;
    let who = || call(&app, api("GET", "/v1/sessions", Some(TOKEN), None));
    assert!(!who().await.2.contains("activity"));
    let mut stream = state.events.subscribe();
    while stream.try_recv().is_ok() {}
    let long = "x".repeat(300);
    let body = format!(
        r#"{{"handle":"{h}","activity":{{"tool":"Bash","command":"{long}","files":["src/a.rs"],"turn_start":true}}}}"#
    );
    assert_eq!(
        post(&app, TOKEN, "/v1/inbox", &body).await.0,
        StatusCode::OK
    );
    assert_eq!(stream.try_recv().ok().as_deref(), Some("board"));
    let out = who().await.2;
    assert!(out.contains(r#""tool":"Bash""#), "{out}");
    assert!(out.contains(r#""files":["src/a.rs"]"#), "{out}");
    assert!(out.contains('…') && !out.contains(&long), "{out}");
    // A record the service cannot take must not cost the session its inbox.
    let bad = format!(r#"{{"handle":"{h}","activity":{{"tool":"a b","files":[]}}}}"#);
    assert_eq!(post(&app, TOKEN, "/v1/inbox", &bad).await.0, StatusCode::OK);
}

#[tokio::test]
async fn the_daemon_reports_its_setup_with_the_claim_and_the_service_keeps_it_bounded() {
    let (app, state) = app();
    // An old daemon sends no report: nothing is kept, the claim works.
    let (status, _) = post(&app, TOKEN_HOST, "/v1/host/claim", r#"{"running":{}}"#).await;
    assert_eq!(status, StatusCode::OK);
    assert!(state.store.host_area().host_reports().unwrap().is_empty());
    let secret = "0a1b".repeat(16);
    let report = format!(
        r#"{{"running":{{}},"host":{{"version":"1.2.3","os":"linux","served_tools":["claude","codex"],
            "tools":{{"claude":{{"binary_found":true}}}},
            "checks":[{{"name":"hooks_on_path","ok":false,"detail":"not in /home/u/.local/bin"}},
                      {{"name":"token_files","ok":true,"detail":"{secret}"}},
                      {{"name":"not_a_check","ok":true,"detail":"x"}}]}}}}"#
    );
    let (status, out) = post(&app, TOKEN_HOST, "/v1/host/claim", &report).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    let kept = state.store.host_area().host_reports().unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].machine, "mac");
    assert!(!kept[0].body.contains(&secret), "{}", kept[0].body);
    assert!(!kept[0].body.contains("/home/u"), "{}", kept[0].body);
    assert!(!kept[0].body.contains("not_a_check"), "{}", kept[0].body);
    assert!(
        kept[0]
            .body
            .contains(r#""served_tools":["claude","codex"]"#)
    );
    // An unknown key is refused, as in the rest of the claim: a daemon can tell and send the
    // claim again without its report (what a service older than the report answers too).
    let (status, out) = post(
        &app,
        TOKEN_HOST,
        "/v1/host/claim",
        r#"{"host":{"version":"1","token":"x"}}"#,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(out.contains("unknown field"), "{out}");
    // An agent token cannot report a machine's setup.
    let (status, _) = post(&app, TOKEN_MAC, "/v1/host/claim", r#"{"host":{}}"#).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_session_replies_in_a_thread_over_http() {
    let (app, state) = app();
    let a = register(&app, TOKEN, r#"{"roles":["audio"],"project":"demo"}"#).await;
    let b = register(&app, TOKEN, r#"{"roles":["video"],"project":"demo"}"#).await;
    let c = register(&app, TOKEN, r#"{"roles":["net"],"project":"demo"}"#).await;
    let ask = format!(
        r#"{{"handle":"{a}","kind":"ask","to":"{b}","what":"ready?","why":"w","expect":"e","by":"5m"}}"#
    );
    let (status, out) = post(&app, TOKEN, "/v1/messages", &ask).await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    let root = id_of(&out);
    let mut events = state.events.subscribe();
    let reply = |handle: &str, text: &str| {
        format!(r#"{{"handle":"{handle}","thread":{root},"text":"{text}"}}"#)
    };
    let (status, out) = post(&app, TOKEN, "/v1/threads/reply", &reply(&b, "yes")).await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    assert!(out.contains(&format!(r#""receivers":["{a}"]"#)), "{out}");
    assert_eq!(events.try_recv().unwrap(), "msg:demo/general");
    // A session outside the thread, an unknown thread, a bad text and a foreign handle.
    let (status, _) = post(&app, TOKEN, "/v1/threads/reply", &reply(&c, "hi")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let missing = format!(r#"{{"handle":"{b}","thread":99999,"text":"hi"}}"#);
    let (status, _) = post(&app, TOKEN, "/v1/threads/reply", &missing).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = post(&app, TOKEN, "/v1/threads/reply", &reply(&b, "  ")).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = post(&app, TOKEN_MAC, "/v1/threads/reply", &reply(&b, "hi")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = post(&app, "bad", "/v1/threads/reply", &reply(&b, "hi")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn who_lists_the_dormant_claim_of_a_branch_with_its_state() {
    let (app, shared) = app();
    let h = register(
        &app,
        TOKEN,
        r#"{"roles":["dev"],"project":"demo","branch":"feat/a","worktree":"/w/a","session_id":"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"}"#,
    )
    .await;
    let get = || {
        api(
            "GET",
            "/v1/sessions?project=demo&branch=feat%2Fa",
            Some(TOKEN),
            None,
        )
    };
    let (status, _, _) = call(
        &app,
        api("DELETE", &format!("/v1/sessions/{h}"), Some(TOKEN), None),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, _, out) = call(&app, get()).await;
    assert!(
        out.contains(&format!(r#""handle":"{h}""#)) && out.contains(r#""state":"dormant""#),
        "{out}"
    );
    // Its pull request is merged: nobody holds the branch.
    let merged = crate::forge::ForgeEvent::Merged(crate::forge::Merged {
        repo: "acme/demo".into(),
        number: Some(1),
        branch: Some("feat/a".into()),
        head: None,
        base: None,
        default_branch: None,
    });
    shared
        .store
        .forge_event("d1", Some(&merged), crate::store::now())
        .unwrap();
    let (_, _, out) = call(&app, get()).await;
    assert_eq!(out, "[]");
}

#[tokio::test]
async fn who_marks_a_session_whose_host_daemon_went_silent() {
    let (app, state) = app();
    register(&app, TOKEN_MAC, r#"{"roles":["kernel"],"project":"demo"}"#).await;
    let who = |app: &Router| {
        let app = app.clone();
        async move {
            let (_, _, out) = call(
                &app,
                api("GET", "/v1/sessions?project=demo", Some(TOKEN), None),
            )
            .await;
            out
        }
    };
    let out = who(&app).await;
    assert!(!out.contains("host_down"), "no daemon ever polled: {out}");
    state.store.host_is_up("mac", crate::store::now() - 3600);
    let out = who(&app).await;
    assert!(out.contains(r#""host_down":true"#), "{out}");
    state.store.host_is_up("mac", crate::store::now());
    let out = who(&app).await;
    assert!(!out.contains("host_down"), "{out}");
}

#[tokio::test]
async fn a_session_id_the_tool_cannot_resume_is_refused_with_a_hint() {
    let (app, _) = app();
    let body = r#"{"roles":["a"],"project":"p","session_id":"my-session"}"#;
    let (status, _, out) = call(&app, api("POST", "/v1/sessions", Some(TOKEN), Some(body))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{out}");
    assert!(out.contains("CLAUDE_CODE_SESSION_ID"), "{out}");
    let body =
        r#"{"roles":["a"],"project":"p","session_id":"0f8fad5b-d9cb-469f-a165-70867728950e"}"#;
    register(&app, TOKEN, body).await;
}

#[tokio::test]
async fn the_effective_values_of_a_repository_are_told_to_an_agent() {
    let (app, state) = app();
    state
        .store
        .put_repo_file(&crate::storage::RepoFileRow {
            forge: "github".into(),
            repo: "acme/web".into(),
            file: ".chappe.yaml".into(),
            good: Some("project: shop".into()),
            error: Some("line 3: unknown field".into()),
            at: 1,
        })
        .unwrap();
    state.store.reload_repositories().unwrap();
    let get = |token| api("GET", "/v1/repository?repo=Acme/Web", token, None);
    assert_eq!(call(&app, get(None)).await.0, StatusCode::UNAUTHORIZED);
    let (status, _, body) = call(&app, get(Some(TOKEN))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body.contains(r#""project":"shop""#) && body.contains("line 3: unknown field"),
        "{body}"
    );
    let bad = api("GET", "/v1/repository?repo=nope", Some(TOKEN), None);
    assert_eq!(call(&app, bad).await.0, StatusCode::BAD_REQUEST);
}
