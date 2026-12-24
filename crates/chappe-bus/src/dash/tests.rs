use axum::Router;
use axum::http::{StatusCode, header};
use tokio::sync::watch;

use super::*;
use crate::auth;
use crate::store::{Store, TokenEntry, now};
use crate::web::testutil::{TOKEN, TOKEN_MAC, api, call, form_req, get_req};
use crate::web::{AppState, Shared, router};

const OWN: Option<&str> = Some("https://chappe-bus.test");

fn app_with(tests: &str, language: Language) -> (Router, Shared) {
    let mut store = Store::open_in_memory().unwrap();
    store
        .ensure_projects(&["all".into(), "demo".into()])
        .unwrap();
    store.set_dashboard(TestProjects::parse(tests).unwrap(), language);
    let entry = |name: &str, machine: &str, tool: &str, token: &str| TokenEntry {
        name: name.into(),
        machine: machine.into(),
        tool: tool.into(),
        hash: auth::hash_token(token),
    };
    store
        .sync_tokens(&[
            entry("host-a.claude", "host-a", "claude", TOKEN),
            entry("mac.codex", "mac", "codex", TOKEN_MAC),
        ])
        .unwrap();
    let state = AppState::new(store, watch::channel(false).1);
    (router(state.clone()), state)
}

fn app() -> (Router, Shared) {
    app_with("", Language::Auto)
}

async fn post_json(app: &Router, token: &str, uri: &str, body: String) -> String {
    let (status, _, out) = call(app, api("POST", uri, Some(token), Some(&body))).await;
    assert!(status.is_success(), "{uri}: {status} {out}");
    out
}

fn field(out: &str, key: &str) -> String {
    let value: serde_json::Value = serde_json::from_str(out).unwrap();
    match &value[key] {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

async fn register(app: &Router, token: &str, project: &str, role: &str, name: &str) -> String {
    let body =
        format!(r#"{{"roles":["{role}"],"project":"{project}","name":"{name}","branch":"main"}}"#);
    field(&post_json(app, token, "/v1/sessions", body).await, "handle")
}

/// Two sessions of `demo`, a question to the owner and an ask between them.
async fn seeded(app: &Router) -> (String, String, i64) {
    let a = register(app, TOKEN, "demo", "dev", "Builder").await;
    let b = register(app, TOKEN_MAC, "demo", "audio", "Synth").await;
    let ask = post_json(
        app,
        TOKEN,
        "/v1/messages",
        format!(r#"{{"handle":"{a}","kind":"ask","to":"@audio","what":"check the sound","why":"it changed","expect":"yes or no","by":"30m","link":"https://forge.example/acme/demo/issues/1"}}"#),
    )
    .await;
    post_json(
        app,
        TOKEN,
        "/v1/messages",
        format!(r#"{{"handle":"{a}","kind":"owner","topic":"general","what":"which database?","why":"two exist","expect":"a name"}}"#),
    )
    .await;
    (a, b, field(&ask, "id").parse().unwrap())
}

#[tokio::test]
async fn home_shows_what_needs_attention_and_the_pulse_in_the_browsers_language() {
    let (app, _) = app();
    seeded(&app).await;
    let (status, _, page) = call(&app, get_req("/")).await;
    assert_eq!(status, StatusCode::OK);
    for part in [
        "Needs attention",
        "which database?",
        "Project pulse",
        "Question for you",
        r#"id="p-demo""#,
    ] {
        assert!(page.contains(part), "{part}: {page}");
    }
    assert!(
        !page.contains("check the sound"),
        "the pulse shows no message text"
    );
    let mut req = get_req("/");
    req.headers_mut().insert(
        header::ACCEPT_LANGUAGE,
        "ru-RU,ru;q=0.9,en;q=0.8".parse().unwrap(),
    );
    let (_, _, ru) = call(&app, req).await;
    for part in [
        r#"<html lang="ru""#,
        "Требует внимания",
        "Пульс проектов",
        "Вопрос тебе",
    ] {
        assert!(ru.contains(part), "{part}: {ru}");
    }
}

#[tokio::test]
async fn the_language_setting_wins_and_test_projects_are_left_out() {
    let (app, _) = app_with("dem*", Language::Ru);
    seeded(&app).await;
    let (_, _, page) = call(&app, get_req("/")).await;
    assert!(page.contains(r#"<html lang="ru""#));
    assert!(
        !page.contains("which database?") && !page.contains(r#"id="p-demo""#),
        "{page}"
    );
    assert!(page.contains("Всё спокойно"), "{page}");
}

#[tokio::test]
async fn messages_are_a_live_view_of_the_last_ones_with_their_way() {
    let (app, _) = app();
    seeded(&app).await;
    let (status, _, page) = call(&app, get_req("/live")).await;
    assert_eq!(status, StatusCode::OK);
    for part in [
        "check the sound",
        "Builder → Synth",
        "queued",
        "in the last 10 min",
    ] {
        assert!(page.contains(part), "{part}: {page}");
    }
}

#[tokio::test]
async fn sessions_show_who_works_with_resources_and_machines_and_filter_by_the_address() {
    let (app, _) = app();
    let (a, ..) = seeded(&app).await;
    post_json(
        &app,
        TOKEN,
        "/v1/leases",
        format!(r#"{{"handle":"{a}","resource":"host:host-a","mode":"exclusive","for":"1h"}}"#),
    )
    .await;
    let (status, _, page) = call(&app, get_req("/sessions")).await;
    assert_eq!(status, StatusCode::OK);
    for part in [
        "Builder",
        "Synth",
        "host-a",
        "host:host-a",
        "unread",
        "Release",
    ] {
        assert!(page.contains(part), "{part}: {page}");
    }
    let (_, _, page) = call(&app, get_req("/sessions?machine=mac")).await;
    assert!(
        page.contains("Synth") && !page.contains("<b>Builder</b>"),
        "{page}"
    );
}

#[tokio::test]
async fn what_a_session_does_is_the_tool_and_the_repository_only_on_the_new_pages() {
    let (app, _) = app();
    let (a, ..) = seeded(&app).await;
    let activity = format!(
        r#"{{"handle":"{a}","activity":{{"tool":"Bash","command":"cat /made/up/private/file","turn_start":true,"repo":"forge.example/acme/demo"}}}}"#
    );
    post_json(&app, TOKEN, "/v1/inbox", activity).await;
    for uri in ["/", "/sessions", "/live", "/stats"] {
        let (_, _, page) = call(&app, get_req(uri)).await;
        assert!(
            !page.contains("/made/up/private") && !page.contains("forge.example/acme"),
            "{uri}: {page}"
        );
    }
}

#[tokio::test]
async fn metrics_show_accounts_agents_limits_and_delivery() {
    let (app, state) = app();
    seeded(&app).await;
    state.store.set_usage(true, None);
    let (status, _, page) = call(&app, get_req("/stats")).await;
    assert_eq!(status, StatusCode::OK);
    for part in [
        "Usage and talk",
        "Accounts and subscriptions",
        "Who spends what",
        "Delivery",
        "Who talks with whom",
    ] {
        assert!(page.contains(part), "{part}: {page}");
    }
}

/// Usage of one session on two machines and tools: an hour, three and twenty days ago.
fn usage_of(state: &Shared) {
    state.store.set_usage(true, None);
    let t = now();
    for (machine, tool, session, age) in [
        ("host-a", "claude", "s-new", 3600),
        ("host-a", "claude", "s-week", 3 * 86_400),
        ("mac", "codex", "s-old", 20 * 86_400),
    ] {
        let report = serde_json::from_value(serde_json::json!({
            "version": 1,
            "accounts": [],
            "rows": [{"account": "0123456789abcdef", "tool": tool, "project": "demo",
                      "session": session, "subagent": "", "model": "m", "at": t - age,
                      "input": 1000, "cache_read": 0, "cache_write": 0, "output": 1,
                      "calls": 1, "direct": 0}],
            "limits": [],
            "unknown": []
        }))
        .unwrap();
        state
            .store
            .ingest_usage(machine, &report, t)
            .unwrap()
            .unwrap();
    }
}

fn sessions_row(machine: &str, tool: &str, n: i64) -> String {
    format!(r#"<tr><td><b>{machine}</b></td><td>{tool}</td><td class="n">{n}</td>"#)
}

#[tokio::test]
async fn metrics_have_a_period_selector_and_count_sessions_by_machine_and_tool() {
    let (app, state) = app();
    usage_of(&state);
    let get = async |uri: &str| call(&app, get_req(uri)).await.2;

    let week = get("/stats").await;
    for part in [
        r#"href="/stats?period=24h""#,
        r#"href="/stats?period=30d""#,
        r#"href="/stats?period=7d" aria-current="true""#,
        "Sessions by machine and tool",
        &sessions_row("host-a", "claude", 2),
    ] {
        assert!(week.contains(part), "{part}: {week}");
    }
    assert!(!week.contains("<b>mac</b>"), "{week}");

    let day = get("/stats?period=24h").await;
    assert!(day.contains(&sessions_row("host-a", "claude", 1)), "{day}");
    assert!(day.contains("over 24 h"), "{day}");

    let month = get("/stats?period=30d").await;
    for part in [
        sessions_row("host-a", "claude", 2),
        sessions_row("mac", "codex", 1),
        "messages are kept for 14 d".to_string(),
    ] {
        assert!(month.contains(&part), "{part}: {month}");
    }
    assert!(!week.contains("messages are kept for"), "{week}");
    assert!(month.contains(r#"href="/stats?period=7d""#), "{month}");
    assert!(
        get("/stats?period=nonsense")
            .await
            .contains(r#"period=7d" aria-current"#)
    );
}

#[tokio::test]
async fn the_periods_of_the_metrics_come_from_the_policy() {
    use crate::policy::{self, Policy};
    let (app, state) = app();
    state.store.set_policy(Policy::with_env(&[
        (policy::DASH_PERIOD_SHORT, 12 * 3600, "test"),
        (policy::DASH_PERIOD_LONG, 14 * 86_400, "test"),
    ]));
    let page = call(&app, get_req("/stats")).await.2;
    for part in ["period=12h", "period=14d"] {
        assert!(page.contains(part), "{part}: {page}");
    }
    assert!(!page.contains("period=30d"), "{page}");
}

#[tokio::test]
async fn owner_actions_need_the_own_origin_and_do_their_job() {
    let (app, state) = app();
    let (a, b, ask) = seeded(&app).await;
    post_json(
        &app,
        TOKEN,
        "/v1/leases",
        format!(r#"{{"handle":"{a}","resource":"host:host-a","mode":"exclusive","for":"1h"}}"#),
    )
    .await;
    let end = format!("/sessions/{b}/end");
    let release = format!("scope=&resource=host%3Ahost-a&holder={a}");
    let redeliver = format!("/m/{ask}/redeliver");
    for (uri, body) in [
        (end.as_str(), ""),
        ("/leases/release", release.as_str()),
        (redeliver.as_str(), ""),
        ("/read-all", ""),
    ] {
        let status = call(&app, form_req(uri, body, Some("https://evil.test")))
            .await
            .0;
        assert_eq!(status, StatusCode::FORBIDDEN, "{uri}");
    }
    assert_eq!(
        call(&app, form_req(&redeliver, "", OWN)).await.0,
        StatusCode::SEE_OTHER
    );
    assert_eq!(
        call(&app, form_req("/leases/release", &release, OWN))
            .await
            .0,
        StatusCode::SEE_OTHER
    );
    assert!(state.store.bus_leases_of(None, now()).unwrap().is_empty());
    assert_eq!(
        call(&app, form_req(&end, "", OWN)).await.0,
        StatusCode::SEE_OTHER
    );
    assert!(state.store.session(&b).unwrap().unwrap().ended(now()));
    assert_eq!(
        call(&app, form_req("/read-all", "", OWN)).await.0,
        StatusCode::SEE_OTHER
    );
    let (_, _, nav) = call(&app, get_req("/nav")).await;
    assert!(!nav.contains(r#"title="1 unread""#), "{nav}");
    // The question still waits: one rule for the counter and for the list.
    let (_, _, page) = call(&app, get_req("/")).await;
    assert!(page.contains("which database?"), "{page}");
}

#[tokio::test]
async fn the_assets_of_the_pages_are_served() {
    let (app, _) = app();
    for (uri, kind) in [("/dash.css", "text/css"), ("/dash.js", "text/javascript")] {
        let (status, headers, _) = call(&app, get_req(uri)).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        assert!(
            headers[header::CONTENT_TYPE]
                .to_str()
                .unwrap()
                .starts_with(kind)
        );
    }
}

#[tokio::test]
async fn the_statistics_agents_read_leave_test_projects_out() {
    let (app, state) = app_with("dem*", Language::En);
    let (a, _, _) = seeded(&app).await;
    // Enough unanswered asks for the review to speak of them.
    for what in ["check the mix", "check the tuning"] {
        post_json(
            &app,
            TOKEN,
            "/v1/messages",
            format!(r#"{{"handle":"{a}","kind":"ask","to":"@audio","what":"{what}","why":"it changed","expect":"yes or no","by":"30m"}}"#),
        )
        .await;
    }
    let at = now() + 1;
    let query = crate::usage::report::Query {
        since: at - 3600,
        now: at,
        ..Default::default()
    };
    let report = state.store.stats_report(&query).unwrap();
    assert!(report.projects.is_empty(), "{:?}", report.projects);
    assert!(report.messages.messages.iter().all(|m| m.project != "demo"));
    assert_eq!((report.messages.asks, report.messages.answered), (0, 0));
    // The review says nothing about them either.
    let review = state.store.review_report(at - 3600, at + 86_400).unwrap();
    assert!(
        review.findings.iter().all(|f| !f.subject.contains("demo")),
        "{:?}",
        review.findings
    );
}

#[tokio::test]
async fn the_counter_and_the_list_of_what_waits_follow_one_rule() {
    let (app, state) = app();
    let (_, _, page) = call(&app, get_req("/")).await;
    assert!(page.contains("nothing waits for you"), "{page}");
    assert!(!page.contains(r#"pill bad">"#), "{page}");
    seeded(&app).await;
    assert_eq!(state.store.waiting_count(now()).unwrap(), 1);
    let (_, _, page) = call(&app, get_req("/")).await;
    assert!(
        page.contains(r#" <span class="pill bad">1</span>"#),
        "{page}"
    );
    let (_, _, nav) = call(&app, get_req("/nav")).await;
    assert!(nav.contains(r#"title="1 new""#), "{nav}");
}

#[tokio::test]
async fn the_old_board_address_leads_to_the_sessions() {
    let (app, _) = app();
    let (status, headers, _) = call(&app, get_req("/board")).await;
    assert_eq!(status, StatusCode::PERMANENT_REDIRECT);
    assert_eq!(headers[header::LOCATION], "/sessions");
}

#[tokio::test]
async fn quiet_projects_fold_into_one_line() {
    let (app, state) = app();
    let many: Vec<String> = (0..5).map(|n| format!("p{n}")).collect();
    state.store.ensure_projects(&many).unwrap();
    let (_, _, page) = call(&app, get_req("/")).await;
    assert!(
        page.contains("6 more quiet") && !page.contains(r#"class="prj""#),
        "{page}"
    );
}

#[tokio::test]
async fn a_quiet_live_view_says_when_someone_last_wrote() {
    let (app, state) = app();
    seeded(&app).await;
    state
        .store
        .conn()
        .execute("UPDATE messages SET created_at = created_at - 7200", [])
        .unwrap();
    let (_, _, page) = call(&app, get_req("/live")).await;
    assert!(
        page.contains("Quiet now; the last message was 2 h ago"),
        "{page}"
    );
}

#[tokio::test]
async fn the_older_pages_are_in_russian_for_a_russian_browser() {
    let (app, _) = app();
    let (a, _, ask) = seeded(&app).await;
    post_json(
        &app,
        TOKEN,
        "/v1/leases",
        format!(r#"{{"handle":"{a}","resource":"host:host-a","mode":"exclusive","for":"1h"}}"#),
    )
    .await;
    let pages = [
        (
            "/p/demo/general".to_string(),
            vec![
                "Сообщение в",
                "Отправить",
                "Сейчас в проекте",
                "Фильтр",
                "Вопрос",
            ],
        ),
        (format!("/t/{ask}"), vec!["Ветка", "Закрыть", "Ответить"]),
        (
            format!("/s/{a}"),
            vec!["Машина", "Ветка", "Последний сигнал", "Отправить"],
        ),
        ("/hosts".to_string(), vec!["Машины", "служб"]),
        ("/tasks".to_string(), vec!["Задачи"]),
        (
            "/notifications".to_string(),
            vec!["Уведомления", "Только то, что ждёт тебя"],
        ),
    ];
    for (uri, words) in pages {
        let mut req = get_req(&uri);
        req.headers_mut()
            .insert(header::ACCEPT_LANGUAGE, "ru".parse().unwrap());
        let (status, _, page) = call(&app, req).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        assert!(page.contains(r#"<html lang="ru""#), "{uri}");
        for w in words {
            assert!(page.contains(w), "{uri}: {w}: {page}");
        }
        for english in [
            ">Send<",
            ">Close<",
            ">Reply<",
            ">Hosts<",
            ">Machine<",
            "Who works",
            "just now",
            "In the project now",
        ] {
            assert!(!page.contains(english), "{uri}: {english}: {page}");
        }
    }
    // And they stay English for everyone else.
    let (_, _, page) = call(&app, get_req("/p/demo/general")).await;
    assert!(page.contains(">Send<") && page.contains(r#"<html lang="en""#));
}

#[tokio::test]
async fn a_delivery_that_named_no_repository_is_not_a_webhook_of_one() {
    let (app, state) = app();
    for _ in 0..30 {
        state
            .store
            .log_webhook("gitea", "?", "other", "ignored", now())
            .unwrap();
    }
    for uri in ["/hosts", "/stats"] {
        let (_, _, page) = call(&app, get_req(uri)).await;
        assert!(
            !page.contains("<b>?</b>") && !page.contains("<td>?</td>"),
            "{uri}: {page}"
        );
    }
}

#[tokio::test]
async fn mark_all_as_read_drops_the_unanswered_ask_and_not_the_question() {
    let (app, state) = app();
    seeded(&app).await;
    state
        .store
        .conn()
        .execute("UPDATE messages SET created_at = created_at - 7200, reply_by = reply_by - 7200 WHERE kind = 'ask'", [])
        .unwrap();
    assert_eq!(state.store.waiting_count(now()).unwrap(), 2);
    assert_eq!(
        call(&app, form_req("/read-all", "", OWN)).await.0,
        StatusCode::SEE_OTHER
    );
    assert_eq!(
        state.store.waiting_count(now()).unwrap(),
        1,
        "the question waits"
    );
}

#[tokio::test]
async fn messages_through_chappe_are_counted_from_the_messages_themselves() {
    let (app, state) = app();
    let (a, b, _) = seeded(&app).await;
    // Counted when stored, or not at all: the report must not depend on it.
    state
        .store
        .conn()
        .execute("DELETE FROM usage_bus", [])
        .unwrap();
    let at = now() + 1;
    let report = state
        .store
        .usage_report(&crate::usage::report::Query {
            since: at - 3600,
            now: at,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        report.total.bus, 1,
        "the ask of {a} to {b}; the question to the owner is not"
    );
}

#[tokio::test]
async fn a_wake_through_the_listener_is_the_start_of_the_wake_numbers() {
    let (app, state) = app();
    seeded(&app).await;
    for outcome in ["failed", "failed", "woken"] {
        state
            .store
            .log_wake("host-a", outcome, now() - 100)
            .unwrap();
    }
    let facts = state.store.dash_facts(now()).unwrap();
    assert!(
        facts.wakes.is_empty(),
        "nothing from before the listener is counted"
    );
    state
        .store
        .log_wake("host-a", "listener", now() - 50)
        .unwrap();
    state
        .store
        .log_wake("host-a", "failed", now() - 20)
        .unwrap();
    let d = crate::dash::model::delivery(
        &state.store.dash_facts(now()).unwrap(),
        &state.store.thresholds(),
    );
    assert_eq!((d.woken, d.wake_tries), (1, 2));
}

#[tokio::test]
async fn the_home_line_says_who_is_on_what() {
    let (app, _) = app();
    let builder = register(&app, TOKEN, "demo", "dev", "Builder").await;
    let architect = register(&app, TOKEN_MAC, "demo", "architect", "Architect").await;
    let _ = (builder, architect);
    let (_, _, page) = call(&app, get_req("/")).await;
    assert!(
        page.contains("Architect, Builder · main") || page.contains("Builder, Architect · main"),
        "{page}"
    );
    assert!(
        page.contains("model calls") && !page.contains("model replies"),
        "{page}"
    );
}

#[tokio::test]
async fn the_notifications_leave_test_projects_out() {
    let (app, state) = app_with("dem*", Language::En);
    seeded(&app).await;
    assert!(state.store.notifications(now()).unwrap().is_empty());
    let (_, _, page) = call(&app, get_req("/notifications")).await;
    assert!(!page.contains("which database?"), "{page}");
}

async fn report_subagent(
    app: &Router,
    token: &str,
    handle: &str,
    agent: &str,
    done: bool,
) -> StatusCode {
    let body = format!(r#"{{"handle":"{handle}","agent":"{agent}","done":{done}}}"#);
    call(app, api("POST", "/v1/subagents", Some(token), Some(&body)))
        .await
        .0
}

#[tokio::test]
async fn sessions_count_the_subagents_that_work_right_now() {
    let (app, _) = app();
    let (a, ..) = seeded(&app).await;
    let (_, _, page) = call(&app, get_req("/sessions")).await;
    assert!(!page.contains("subagent"), "{page}");
    for agent in ["a1", "a2", "a2"] {
        let status = report_subagent(&app, TOKEN, &a, agent, false).await;
        assert!(status.is_success(), "{status}");
    }
    let (_, _, page) = call(&app, get_req("/sessions")).await;
    assert!(page.contains("claude · dev · 2 subagents"), "{page}");
    assert!(page.contains("2 machines · 2 subagents"), "{page}");
    report_subagent(&app, TOKEN, &a, "a1", true).await;
    let (_, _, page) = call(&app, get_req("/sessions")).await;
    assert!(page.contains("claude · dev · 1 subagent<"), "{page}");
    assert_eq!(
        report_subagent(&app, TOKEN_MAC, &a, "a3", false).await,
        StatusCode::FORBIDDEN,
        "only the session's own machine and tool report its subagents"
    );
}

#[tokio::test]
async fn metrics_advise_to_move_work_from_a_full_account_to_one_with_room() {
    let (app, state) = app();
    state.store.set_usage(true, None);
    let reading = |account: &str, used_permille: i64, observed_at: i64| crate::storage::LimitRow {
        account: account.into(),
        tool: "claude".into(),
        window: "seven_day".into(),
        at: observed_at / 3600 * 3600,
        used_permille,
        resets_at: now() + 86_400,
        observed_at,
    };
    let put = |rows: &[crate::storage::LimitRow]| {
        state.store.atomic(|tx| tx.put_limits(rows)).unwrap();
    };
    put(&[reading("aaaa", 960, now()), reading("bbbb", 800, now())]);
    let (_, _, page) = call(&app, get_req("/stats")).await;
    assert!(!page.contains("Advice:"), "nobody has room: {page}");
    put(&[reading("bbbb", 310, now())]);
    let (_, _, page) = call(&app, get_req("/stats")).await;
    assert!(
        page.contains("Advice: move part of the work from aaaa to bbbb, which has 69 % of its weekly limit free"),
        "{page}"
    );
}

#[tokio::test]
async fn a_machine_says_how_its_wakes_of_the_last_day_went() {
    let (app, state) = app();
    seeded(&app).await;
    for (outcome, ago) in [
        ("listener", 200_000),
        ("failed", 190_000),
        ("woken", 60),
        ("failed", 50),
        ("unsupported", 40),
    ] {
        state
            .store
            .log_wake("host-a", outcome, now() - ago)
            .unwrap();
    }
    let (_, _, page) = call(&app, get_req("/sessions")).await;
    assert!(page.contains("wakes in 1 d: 1 of 2"), "{page}");
}
