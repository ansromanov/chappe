use super::*;
use crate::web::testutil::*;
use axum::http::header::LOCATION;

async fn register(app: &Router, token: &str, body: &str) -> String {
    let (status, _, out) = call(app, api("POST", "/v1/sessions", Some(token), Some(body))).await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    let start = out.find(r#""handle":""#).unwrap() + 10;
    out[start..start + out[start..].find('"').unwrap()].to_string()
}

#[tokio::test]
async fn the_board_shows_the_answer_numbers_of_the_day() {
    let (app, _) = app();
    let browser = register(&app, TOKEN, r#"{"roles":["browser"],"project":"demo"}"#).await;
    register(&app, TOKEN_MAC, r#"{"roles":["audio"],"project":"demo"}"#).await;
    let (_, _, page) = call(&app, get_req("/")).await;
    assert!(
        page.contains("Requests in the last 24 hours: none"),
        "{page}"
    );
    let ask = format!(
        r#"{{"handle":"{browser}","kind":"ask","to":"@audio","what":"check the sound","why":"w","expect":"e","by":"2h"}}"#
    );
    let (status, _, out) = call(&app, api("POST", "/v1/messages", Some(TOKEN), Some(&ask))).await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    let (_, _, fragment) = call(&app, get_req("/board")).await;
    assert!(
        fragment
            .contains("Requests in the last 24 hours: 1 · answered 0% (0 of 1) · no answers yet"),
        "{fragment}"
    );
}

#[tokio::test]
async fn the_board_is_the_front_page_inside_the_shell() {
    let (app, _) = app();
    let (status, _, page) = call(&app, get_req("/")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(page.contains("Who works on what") && page.contains(r#"id="side""#));
    assert!(
        page.contains(r#"href="/p/all/general""#) && page.contains(r#"href="/p/demo/general""#)
    );
    assert!(page.contains("Nobody is working"));
}

#[tokio::test]
async fn every_project_has_a_general_topic_page_with_a_composer() {
    let (app, _) = app();
    for project in ["all", "demo"] {
        let (status, _, page) = call(&app, get_req(&format!("/p/{project}/general"))).await;
        assert_eq!(status, StatusCode::OK, "{project}");
        assert!(page.contains("<h1># general</h1>") && page.contains("Nothing here yet"));
        assert!(page.contains(&format!(r#"action="/p/{project}/general/post""#)));
    }
}

#[tokio::test]
async fn a_project_address_leads_to_its_general_topic() {
    let (app, _) = app();
    let (status, headers, _) = call(&app, get_req("/p/demo")).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(headers[LOCATION], "/p/demo/general");
    let (status, headers, _) = call(&app, get_req("/r/demo")).await;
    assert_eq!(
        status,
        StatusCode::PERMANENT_REDIRECT,
        "the old address of a room"
    );
    assert_eq!(headers[LOCATION], "/p/demo/general");
    assert_eq!(
        call(&app, get_req("/p/nope")).await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn unknown_topics_are_not_found() {
    let (app, _) = app();
    for uri in ["/p/demo/nope", "/p/nope/general", "/p/demo/nope/messages"] {
        assert_eq!(
            call(&app, get_req(uri)).await.0,
            StatusCode::NOT_FOUND,
            "{uri}"
        );
    }
    let (status, ..) = call(&app, form_req("/p/demo/nope/post", "text=x", None)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_owner_posts_into_a_topic_and_sees_it_in_the_feed() {
    let (app, state) = app();
    let mut events = state.events.subscribe();
    let body = "text=ready+https%3A%2F%2Fexample.test%2Fx";
    let (status, headers, _) = call(
        &app,
        form_req("/p/all/general/post", body, Some("https://chappe-bus.test")),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(headers[LOCATION], "/p/all/general");
    assert_eq!(events.try_recv().unwrap(), "msg:all/general");

    let (_, _, page) = call(&app, get_req("/p/all/general")).await;
    assert!(page.contains("owner") && page.contains("ready"));
    assert!(page.contains(r#"<a href="https://example.test/x""#));
    let (_, _, feed) = call(&app, get_req("/p/all/general/messages")).await;
    assert!(feed.contains("ready") && !feed.contains("<form"));
    let (_, _, other) = call(&app, get_req("/p/demo/general")).await;
    assert!(other.contains("Nothing here yet"), "projects do not mix");
    let (_, _, sidebar) = call(&app, get_req("/nav?project=all&topic=general")).await;
    assert!(
        sidebar.contains(r#"<span class="count">1</span>"#) && sidebar.contains("topic current")
    );
}

#[tokio::test]
async fn a_message_of_an_agent_is_unread_until_the_topic_is_opened() {
    let (app, state) = app();
    state
        .store
        .add_message(&NewMessage {
            project: "demo",
            topic: "general",
            sender: "dev-1",
            kind: Kind::Announce,
            text: "done",
        })
        .unwrap();
    let (_, _, nav) = call(&app, get_req("/nav")).await;
    assert!(
        nav.contains(r#"<span class="unread" title="1 unread">1</span>"#),
        "{nav}"
    );
    // Opening the topic reads it: its own sidebar shows no mark.
    let (_, _, page) = call(&app, get_req("/p/demo/general")).await;
    assert!(!page.contains(r#"class="unread""#), "{page}");
    let (_, _, nav) = call(&app, get_req("/nav")).await;
    assert!(!nav.contains(r#"class="unread""#), "{nav}");
}

#[tokio::test]
async fn the_owner_writes_to_one_session_and_reads_the_conversation() {
    let (app, state) = app();
    let dev = register(&app, TOKEN, r#"{"roles":["dev"],"project":"demo"}"#).await;
    let other = register(&app, TOKEN_MAC, r#"{"roles":["audio"],"project":"demo"}"#).await;
    let (status, _, page) = call(&app, get_req(&format!("/s/{dev}"))).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        page.contains(&format!(r#"action="/s/{dev}/post""#)),
        "{page}"
    );
    let url = format!("/s/{dev}/post");
    // A post from another site is refused; the owner's own goes through and says what became of
    // the wake.
    let evil = Some("https://evil.test");
    assert_eq!(
        call(&app, form_req(&url, "text=hi", evil)).await.0,
        StatusCode::FORBIDDEN
    );
    let (status, headers, _) = call(
        &app,
        form_req(
            &url,
            "text=look+at+the+driver",
            Some("https://chappe-bus.test"),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(
        headers[LOCATION],
        format!("/s/{dev}?woke=not_needed").as_str()
    );
    let (_, _, page) = call(&app, get_req(&format!("/s/{dev}?woke=not_needed"))).await;
    assert!(page.contains("look at the driver"), "{page}");
    assert!(page.contains("reads it at its next step"), "{page}");
    // Only that session has it queued.
    assert_eq!(state.store.dm_messages(&other, 10).unwrap().len(), 0);
    // Empty text and unknown sessions are refused inside the page.
    let (status, _, _) = call(&app, form_req(&url, "text=+", None)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        call(&app, get_req("/s/nobody-0000")).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&app, form_req("/s/nobody-0000/post", "text=x", None))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn every_page_that_shows_a_message_of_a_session_labels_it_from_the_registry() {
    let (app, state) = app();
    register(&app, TOKEN, r#"{"roles":["audio"],"project":"demo"}"#).await;
    let codex = register(
        &app,
        TOKEN_MAC,
        r#"{"roles":["browser"],"project":"demo","branch":"feat/x"}"#,
    )
    .await;
    let ask = format!(
        r#"{{"handle":"{codex}","kind":"ask","to":"@audio","what":"check the sound","why":"w","expect":"e","by":"2h"}}"#
    );
    let (status, _, out) = call(
        &app,
        api("POST", "/v1/messages", Some(TOKEN_MAC), Some(&ask)),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    let id = state.store.recent_messages("demo", "general", 1).unwrap()[0].id;
    let line = "codex on mac, demo/feat/x</span> · <span class=\"sagent\">codex@mac</span> · <span class=\"splace\">demo/feat/x</span>";
    for url in [
        "/p/demo/general".to_string(),
        "/p/demo/general/messages".to_string(),
        format!("/t/{id}"),
        format!("/s/{codex}"),
    ] {
        let (status, _, page) = call(&app, get_req(&url)).await;
        assert_eq!(status, StatusCode::OK, "{url}");
        assert!(
            page.contains(r#"<span class="who"><span class="slabel""#) && page.contains(line),
            "{url}: {page}"
        );
    }
    // The card of the session lists its message in the topic too.
    let (_, _, card) = call(&app, get_req(&format!("/s/{codex}"))).await;
    assert!(
        card.contains("check the sound") && card.contains("<dt>Branch</dt><dd>feat/x</dd>"),
        "{card}"
    );
}

#[tokio::test]
async fn a_message_number_leads_to_its_topic_at_that_message() {
    let (app, state) = app();
    call(&app, form_req("/p/all/general/post", "text=hello", None)).await;
    let id = state.store.recent_messages("all", "general", 1).unwrap()[0].id;
    let (status, headers, _) = call(&app, get_req(&format!("/m/{id}"))).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(headers[LOCATION], format!("/p/all/general#m{id}").as_str());
    assert_eq!(
        call(&app, get_req("/m/99999")).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&app, get_req("/m/abc")).await.0,
        StatusCode::BAD_REQUEST
    );
    // The page itself carries the anchor and the link.
    let (_, _, page) = call(&app, get_req("/p/all/general")).await;
    assert!(page.contains(&format!(r#"id="m{id}""#)) && page.contains(&format!("#m{id}\"")));
}

#[tokio::test]
async fn posted_markup_is_escaped_on_the_page() {
    let (app, _) = app();
    let body = "text=%3Cscript%3Ealert%281%29%3C%2Fscript%3E";
    call(&app, form_req("/p/all/general/post", body, None)).await;
    let (_, _, page) = call(&app, get_req("/p/all/general")).await;
    assert!(!page.contains("<script>alert"));
    assert!(page.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
}

#[tokio::test]
async fn invalid_posts_are_refused_inside_the_page_and_not_stored() {
    let (app, state) = app();
    let (status, _, body) = call(&app, form_req("/p/all/general/post", "text=+", None)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body.contains("text cannot be empty") && body.contains(r#"id="side""#));
    let long = format!("text={}", "x".repeat(2001));
    assert_eq!(
        call(&app, form_req("/p/all/general/post", &long, None))
            .await
            .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert!(
        state
            .store
            .recent_messages("all", "general", 10)
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn oversized_body_is_refused() {
    let (app, _) = app();
    let big = format!("text={}", "x".repeat(16 * 1024));
    assert_eq!(
        call(&app, form_req("/p/all/general/post", &big, None))
            .await
            .0,
        StatusCode::PAYLOAD_TOO_LARGE
    );
}

#[tokio::test]
async fn a_post_from_another_site_is_refused() {
    let (app, state) = app();
    let evil = Some("https://evil.test");
    let (status, ..) = call(&app, form_req("/p/all/general/post", "text=x", evil)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, ..) = call(&app, form_req("/p/all/topics", "name=x", evil)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(
        state
            .store
            .recent_messages("all", "general", 10)
            .unwrap()
            .is_empty()
    );
    assert_eq!(state.store.nav().unwrap()[0].topics.len(), 2);
}

#[test]
fn origin_check() {
    let headers = |origin: Option<&str>, host: Option<&str>| {
        let mut h = HeaderMap::new();
        if let Some(o) = origin {
            h.insert(header::ORIGIN, o.parse().unwrap());
        }
        if let Some(v) = host {
            h.insert(header::HOST, v.parse().unwrap());
        }
        h
    };
    assert!(same_origin(&headers(None, Some("a.test"))));
    assert!(same_origin(&headers(
        Some("https://a.test"),
        Some("a.test")
    )));
    assert!(same_origin(&headers(
        Some("http://localhost:8080"),
        Some("localhost:8080")
    )));
    assert!(!same_origin(&headers(
        Some("https://a.test.evil.test"),
        Some("a.test")
    )));
    assert!(!same_origin(&headers(Some("null"), Some("a.test"))));
    assert!(!same_origin(&headers(Some("https://a.test"), None)));
}

#[tokio::test]
async fn the_owner_creates_a_topic_from_the_sidebar() {
    let (app, state) = app();
    let mut events = state.events.subscribe();
    let (status, headers, _) =
        call(&app, form_req("/p/demo/topics", "name=Audio+driver", None)).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(headers[LOCATION], "/p/demo/audio-driver");
    assert_eq!(events.try_recv().unwrap(), "nav");
    let (status, _, page) = call(&app, get_req("/p/demo/audio-driver")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(page.contains("<h1># audio-driver</h1>"));
    assert!(page.contains(r#"href="/p/demo/audio-driver" class="topic current""#));
    // An empty general is not listed; the open topic is, even while empty.
    assert!(!page.contains(r#"href="/p/demo/general" class="topic""#));
}

#[tokio::test]
async fn topics_with_non_latin_names_have_working_addresses() {
    let (app, _) = app();
    let name = "name=Z%C3%BCrich+in+browser";
    let (_, headers, _) = call(&app, form_req("/p/demo/topics", name, None)).await;
    let location = headers[LOCATION].to_str().unwrap().to_string();
    assert!(location.starts_with("/p/demo/z%C3%BC"), "{location}");
    let (status, _, page) = call(&app, get_req(&location)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(page.contains("# zürich-in-browser"));
}

#[tokio::test]
async fn bad_or_repeated_topics_are_refused_inside_the_page() {
    let (app, state) = app();
    let (status, _, body) = call(&app, form_req("/p/demo/topics", "name=a%2Fb", None)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body.contains("topic name"));
    let (status, ..) = call(&app, form_req("/p/demo/topics", "name=general", None)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, ..) = call(&app, form_req("/p/nope/topics", "name=x", None)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        state.store.nav().unwrap()[1].topics.len(),
        2,
        "nothing was created"
    );
}

#[tokio::test]
async fn the_people_panel_lists_the_sessions_of_the_project() {
    let (app, _) = app();
    let a = register(&app, TOKEN, r#"{"roles":["browser"],"project":"demo"}"#).await;
    let b = register(&app, TOKEN_MAC, r#"{"roles":["audio"],"project":"core"}"#).await;
    let (_, _, studio) = call(&app, get_req("/p/demo/people")).await;
    assert!(studio.contains(&a) && !studio.contains(&b));
    let (_, _, all) = call(&app, get_req("/p/all/people")).await;
    assert!(
        all.contains(&a) && all.contains(&b),
        "all is the project of everyone"
    );
    let (_, _, page) = call(&app, get_req("/p/demo/general")).await;
    assert!(page.contains(&a) && !page.contains(&b));
}

#[tokio::test]
async fn a_session_in_a_new_project_creates_it_with_general() {
    let (app, _) = app();
    register(&app, TOKEN, r#"{"roles":["ci"],"project":"core"}"#).await;
    let (status, _, page) = call(&app, get_req("/p/core/general")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(page.contains(r#"href="/p/core/general""#));
    let (_, _, sidebar) = call(&app, get_req("/nav")).await;
    assert_eq!(sidebar.matches(r#"<details class="proj""#).count(), 3);
}

#[tokio::test]
async fn two_sessions_from_two_machines_appear_on_the_board() {
    let (app, state) = app();
    let a = register(
        &app,
        TOKEN,
        r##"{"roles":["browser"],"project":"demo","issue":"#471 svcd"}"##,
    )
    .await;
    let b = register(
        &app,
        TOKEN_MAC,
        r#"{"roles":["audio","desktop"],"project":"demo"}"#,
    )
    .await;
    let (_, _, page) = call(&app, get_req("/")).await;
    assert!(page.contains(&a) && page.contains(&b));
    assert!(
        page.contains("claude@host-a") && page.contains("codex@mac"),
        "agent comes from the token"
    );
    assert_eq!(page.matches("<table>").count(), 1);
    let (_, _, fragment) = call(&app, get_req("/board")).await;
    assert!(fragment.contains(&a) && !fragment.contains("<h1>"));
    assert!(
        state
            .store
            .recent_messages("all", "general", 10)
            .unwrap()
            .is_empty(),
        "the board adds no messages"
    );
    assert!(
        state
            .store
            .recent_messages("demo", "general", 10)
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn leaving_removes_the_session_from_the_board() {
    let (app, _) = app();
    let h = register(&app, TOKEN, r#"{"roles":["browser"],"project":"demo"}"#).await;
    call(
        &app,
        api("DELETE", &format!("/v1/sessions/{h}"), Some(TOKEN), None),
    )
    .await;
    let (_, _, fragment) = call(&app, get_req("/board")).await;
    assert!(!fragment.contains(&h) && fragment.contains("Nobody is working"));
}

#[tokio::test]
async fn the_page_hears_about_registry_changes() {
    let (app, state) = app();
    let mut events = state.events.subscribe();
    let h = register(&app, TOKEN, r#"{"roles":["browser"],"project":"demo"}"#).await;
    assert_eq!(events.try_recv().unwrap(), "board");
    assert_eq!(events.try_recv().unwrap(), "nav", "the project may be new");
    call(
        &app,
        api("POST", &format!("/v1/sessions/{h}/beat"), Some(TOKEN), None),
    )
    .await;
    assert!(
        events.try_recv().is_err(),
        "a beat of an active session changes nothing on the board"
    );
    call(
        &app,
        api("DELETE", &format!("/v1/sessions/{h}"), Some(TOKEN), None),
    )
    .await;
    assert_eq!(events.try_recv().unwrap(), "board");
}

#[tokio::test]
async fn the_owner_replies_in_a_thread_closes_and_archives_it() {
    let (app, state) = app();
    let dev = register(&app, TOKEN, r#"{"roles":["dev"],"project":"demo"}"#).await;
    let root = state
        .store
        .add_message(&NewMessage {
            project: "demo",
            topic: "general",
            sender: &dev,
            kind: Kind::Announce,
            text: "the driver is ready",
        })
        .unwrap()
        .id;
    let (status, _, page) = call(&app, get_req(&format!("/t/{root}"))).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        page.contains("the driver is ready")
            && page.contains(&format!(r#"action="/t/{root}/reply""#)),
        "{page}"
    );
    let reply = format!("/t/{root}/reply");
    assert_eq!(
        call(&app, form_req(&reply, "text=hi", Some("https://evil.test")))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let (status, headers, _) = call(&app, form_req(&reply, "text=ship+it", None)).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(headers[LOCATION], format!("/t/{root}").as_str());
    let (_, _, page) = call(&app, get_req(&format!("/t/{root}"))).await;
    assert!(page.contains("ship it"), "{page}");
    // The feed carries the reply with a link to its thread.
    let (_, _, feed) = call(&app, get_req("/p/demo/general")).await;
    assert!(
        feed.contains("ship it") && feed.contains(&format!(r#"href="/t/{root}""#)),
        "{feed}"
    );
    // Closed: no reply; archived: out of the feed; open again: back.
    let state_url = format!("/t/{root}/state");
    call(&app, form_req(&state_url, "state=closed", None)).await;
    let (status, _, _) = call(&app, form_req(&reply, "text=late", None)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    call(&app, form_req(&state_url, "state=archived", None)).await;
    let (_, _, feed) = call(&app, get_req("/p/demo/general")).await;
    assert!(!feed.contains("the driver is ready"), "{feed}");
    call(&app, form_req(&state_url, "state=open", None)).await;
    let (_, _, feed) = call(&app, get_req("/p/demo/general")).await;
    assert!(feed.contains("the driver is ready"));
    assert_eq!(
        call(&app, form_req(&state_url, "state=nonsense", None))
            .await
            .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        call(&app, get_req("/t/99999")).await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn the_owner_decides_an_approval_on_the_page_once() {
    let (app, state) = app();
    let dev = register(&app, TOKEN, r#"{"roles":["dev"],"project":"demo"}"#).await;
    let card = format!(
        r#"{{"handle":"{dev}","kind":"approve","action":"merge","target":"o/r#7","why":"green","head":"abc"}}"#
    );
    let (status, _, out) = call(&app, api("POST", "/v1/messages", Some(TOKEN), Some(&card))).await;
    assert_eq!(status, StatusCode::CREATED, "{out}");
    let id = state.store.pending_approvals(crate::store::now()).unwrap()[0].id;
    let (_, _, nav) = call(&app, get_req("/nav")).await;
    assert!(nav.contains(r#"title="1 new""#), "{nav}");
    let (_, _, page) = call(&app, get_req(&format!("/t/{id}"))).await;
    assert!(
        page.contains(&format!(r#"action="/t/{id}/decide""#)),
        "{page}"
    );
    let url = format!("/t/{id}/decide");
    assert_eq!(
        call(
            &app,
            form_req(&url, "decision=approve", Some("https://evil.test"))
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&app, form_req(&url, "decision=maybe", None)).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let (status, headers, _) = call(&app, form_req(&url, "decision=approve", None)).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(headers[LOCATION], format!("/t/{id}").as_str());
    // A second click, even the other button, changes nothing.
    call(&app, form_req(&url, "decision=deny", None)).await;
    let (_, _, page) = call(&app, get_req(&format!("/t/{id}"))).await;
    assert!(
        page.contains("approved.") && !page.contains("/decide"),
        "{page}"
    );
    assert_eq!(
        call(&app, form_req("/t/9999/decide", "decision=deny", None))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn the_hosts_page_shows_each_machine_its_health_and_reasons_escaped_and_no_token() {
    let (app, _) = app();
    register(&app, TOKEN_MAC, r#"{"roles":["audio"],"project":"demo"}"#).await;
    let report = r#"{"running":{},"host":{"version":"1.2.3","os":"linux","served_tools":["claude"],
        "tools":{"codex":{"binary_found":false}},
        "checks":[{"name":"wait_hook","ok":false,"detail":"<script>x</script> missing"}]}}"#;
    let (status, _, out) = call(
        &app,
        api("POST", "/v1/host/claim", Some(TOKEN_HOST), Some(report)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    let (status, _, page) = call(&app, get_req("/hosts")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        page.contains(r#"href="/hosts""#),
        "the sidebar links the page"
    );
    for text in [
        "<h2>mac ",
        "<h2>host-a ",
        "<h2>ci ",
        r#"<span class="health h-degraded">● degraded</span>"#,
        "idle sessions are not woken: the host daemon has no adapter for",
        "wait_hook failed: &lt;script&gt;x&lt;/script&gt; missing",
        "Host daemon: online",
        "Host daemon: no host daemon token",
        "audio-",
        r#"<span class="sagent">codex@mac</span>"#,
    ] {
        assert!(page.contains(text), "{text}: {page}");
    }
    assert!(!page.contains("<script>x"), "escaped");
    for token in [TOKEN, TOKEN_MAC, TOKEN_HOST, TOKEN_BOT] {
        assert!(!page.contains(token));
    }
    let (status, headers, json) = call(&app, get_req("/hosts.json")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "application/json");
    let view: serde_json::Value = serde_json::from_str(&json).unwrap();
    let machines: Vec<&str> = view["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["machine"].as_str().unwrap())
        .collect();
    assert_eq!(machines, vec!["ci", "host-a", "mac"]);
    assert_eq!(view["hosts"][2]["daemon"]["status"], "online");
    assert!(!json.contains(TOKEN_HOST));
}

#[tokio::test]
async fn the_task_board_shows_issues_from_webhooks_per_project_and_as_json() {
    use crate::forge::{Forge, GitHub};
    let (app, state) = app();
    let (_, _, empty) = call(&app, get_req("/tasks")).await;
    assert!(
        empty.contains(r#"href="/tasks""#),
        "the sidebar links the page"
    );
    assert!(empty.contains("The webhook receivers are off"), "{empty}");
    let payload: serde_json::Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/webhooks/github-issues-opened.json"
    ))
    .unwrap();
    let task = GitHub.task("issues", &payload);
    state
        .store
        .forge_delivery("d-1", None, task.as_ref(), crate::store::now())
        .unwrap();
    for path in ["/tasks", "/tasks/app"] {
        let (status, _, page) = call(&app, get_req(path)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            page.contains("Found a bug") && page.contains("bob (assigned)"),
            "{page}"
        );
    }
    let (_, _, other) = call(&app, get_req("/tasks/web")).await;
    assert!(!other.contains("Found a bug"), "{other}");
    let (status, headers, json) = call(&app, get_req("/tasks.json")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "application/json");
    let view: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(view["projects"][0]["project"], "app");
    assert_eq!(view["projects"][0]["tasks"][0]["number"], 1347);
    assert_eq!(view["projects"][0]["tasks"][0]["state"], "open");
    assert_eq!(view["receiving"], false);
}
