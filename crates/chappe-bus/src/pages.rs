//! The owner's page: the board, projects and topics, the feed of a topic.
//!
//! The ingress puts all of this behind the single sign-on; the service only
//! checks that a post comes from its own page.

use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;

use crate::chat::NewMessage;
use crate::html;
use crate::message::{GENERAL, Kind, OWNER};
use crate::messaging::SendError;
use crate::registry::Filter;
use crate::store::{StoreError, now};
use crate::web::{Shared, server_error};

/// Messages shown per topic on the page.
const PAGE_MESSAGES: usize = 200;

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/", get(board_page))
        .route("/board", get(board))
        .route("/nav", get(nav))
        .route("/r/{project}", get(old_room))
        .route("/m/{id}", get(message))
        .route("/notifications", get(notifications))
        .route("/stats", get(stats))
        .route("/hosts", get(hosts))
        .route("/hosts.json", get(hosts_json))
        .route("/tasks", get(tasks))
        .route("/tasks.json", get(tasks_json))
        .route("/tasks/{project}", get(project_tasks))
        .route("/p/{project}", get(project_home))
        .route("/p/{project}/people", get(people))
        .route("/p/{project}/topics", post(create_topic))
        .route("/p/{project}/{topic}", get(topic_page))
        .route("/p/{project}/{topic}/messages", get(messages))
        .route("/p/{project}/{topic}/post", post(post_message))
        .route("/t/{id}", get(thread_page))
        .route("/t/{id}/reply", post(post_reply))
        .route("/t/{id}/state", post(set_state))
        .route("/t/{id}/decide", post(decide))
        .route("/s/{handle}", get(session_page))
        .route("/s/{handle}/post", post(post_dm))
}

fn not_found(what: &str) -> Response {
    (StatusCode::NOT_FOUND, what.to_string()).into_response()
}

fn topic_url(project: &str, topic: &str) -> String {
    format!(
        "/p/{}/{}",
        html::path_escape(project),
        html::path_escape(topic)
    )
}

async fn board_page(State(state): State<Shared>) -> Response {
    let now = now();
    let nav = match state.store.nav() {
        Ok(n) => n,
        Err(e) => return server_error(e),
    };
    let counters = match state.store.counters(now) {
        Ok(c) => c,
        Err(e) => return server_error(e),
    };
    let leases = match state.store.leases(now) {
        Ok(l) => l,
        Err(e) => return server_error(e),
    };
    let claims = match state.store.claims() {
        Ok(c) => c,
        Err(e) => return server_error(e),
    };
    let answers = match state.store.answer_stats(now) {
        Ok(a) => a,
        Err(e) => return server_error(e),
    };
    match state.store.sessions(Filter::default(), now) {
        Ok(sessions) => Html(html::board_page(
            &nav, &sessions, &leases, &claims, &counters, &answers, now,
        ))
        .into_response(),
        Err(e) => server_error(e),
    }
}

/// The board alone, for the page to refresh in place.
async fn board(State(state): State<Shared>) -> Response {
    let now = now();
    let counters = match state.store.counters(now) {
        Ok(c) => c,
        Err(e) => return server_error(e),
    };
    let leases = match state.store.leases(now) {
        Ok(l) => l,
        Err(e) => return server_error(e),
    };
    let claims = match state.store.claims() {
        Ok(c) => c,
        Err(e) => return server_error(e),
    };
    let answers = match state.store.answer_stats(now) {
        Ok(a) => a,
        Err(e) => return server_error(e),
    };
    match state.store.sessions(Filter::default(), now) {
        Ok(sessions) => Html(html::board_fragment_with(
            &sessions, &leases, &claims, &counters, &answers, now,
        ))
        .into_response(),
        Err(e) => server_error(e),
    }
}

#[derive(Deserialize)]
struct NavQuery {
    project: Option<String>,
    topic: Option<String>,
}

/// The sidebar alone, for the page to refresh when a topic is created.
async fn nav(State(state): State<Shared>, Query(q): Query<NavQuery>) -> Response {
    match state.store.nav() {
        Ok(nav) => {
            let current = q.project.as_deref().zip(q.topic.as_deref());
            Html(html::nav_fragment(&nav, current)).into_response()
        }
        Err(e) => server_error(e),
    }
}

/// `/r/<room>` was the address of a room before rooms became projects.
async fn old_room(Path(project): Path<String>) -> Redirect {
    Redirect::permanent(&topic_url(&project, GENERAL))
}

/// The address of a message by its number, for a link that is not on the page:
/// the topic it was written in, at that message.
async fn message(State(state): State<Shared>, Path(id): Path<i64>) -> Response {
    match state.store.message_place(id) {
        Ok(Some((project, topic))) => {
            Redirect::to(&format!("{}#m{id}", topic_url(&project, &topic))).into_response()
        }
        Ok(None) => not_found("no such message"),
        Err(e) => server_error(e),
    }
}

async fn project_home(State(state): State<Shared>, Path(project): Path<String>) -> Response {
    match state.store.topic(&project, GENERAL) {
        Ok(Some(_)) => Redirect::to(&topic_url(&project, GENERAL)).into_response(),
        Ok(None) => not_found("no such project"),
        Err(e) => server_error(e),
    }
}

async fn topic_page(
    State(state): State<Shared>,
    Path((project, topic)): Path<(String, String)>,
) -> Response {
    let now = now();
    let info = match state.store.topic(&project, &topic) {
        Ok(Some(info)) => info,
        Ok(None) => return not_found("no such topic"),
        Err(e) => return server_error(e),
    };
    // Opening a topic is reading it: the sidebar below already shows it without a mark.
    if let Err(e) = state.store.mark_read(&project, &topic) {
        eprintln!("chappe-bus: marking {project}/{topic} read: {e}");
    }
    let nav = match state.store.nav() {
        Ok(nav) => nav,
        Err(e) => return server_error(e),
    };
    let messages = match state.store.recent_messages(&project, &topic, PAGE_MESSAGES) {
        Ok(messages) => messages,
        Err(e) => return server_error(e),
    };
    let sessions = match state.store.sessions(Filter::default(), now) {
        Ok(sessions) => sessions,
        Err(e) => return server_error(e),
    };
    // One read of the registry labels the senders of the feed and lists the people.
    let paused = state
        .store
        .agent_run(&project, &topic)
        .ok()
        .filter(|n| *n >= crate::messaging::MAX_AGENT_RUN);
    Html(html::topic_page(
        &nav, &project, &info, &messages, &sessions, paused, now,
    ))
    .into_response()
}

#[derive(Deserialize)]
struct DmQuery {
    woke: Option<String>,
}

/// The card of one session, its recent messages and a composer to write to it.
async fn session_page(
    State(state): State<Shared>,
    Path(handle): Path<String>,
    Query(q): Query<DmQuery>,
) -> Response {
    let now = now();
    let session = match state.store.session(&handle) {
        Ok(Some(s)) => s,
        Ok(None) => return not_found("no such session"),
        Err(e) => return server_error(e),
    };
    let nav = match state.store.nav() {
        Ok(nav) => nav,
        Err(e) => return server_error(e),
    };
    let claims = match state.store.claims() {
        Ok(c) => c,
        Err(e) => return server_error(e),
    };
    match state.store.session_messages(&handle, PAGE_MESSAGES) {
        Ok(messages) => Html(html::dm_page(
            &nav,
            &session,
            &messages,
            &claims,
            q.woke.as_deref(),
            now,
        ))
        .into_response(),
        Err(e) => server_error(e),
    }
}

/// Free text of the owner to one session; an idle session is woken.
async fn post_dm(
    State(state): State<Shared>,
    Path(handle): Path<String>,
    headers: HeaderMap,
    Form(form): Form<PostForm>,
) -> Response {
    if !same_origin(&headers) {
        return (StatusCode::FORBIDDEN, "foreign origin").into_response();
    }
    let back = format!("/s/{}", html::path_escape(&handle));
    match state.store.owner_dm(&handle, &form.text, now()) {
        Ok(dm) => {
            state.notify(format!("msg:{}/{}", dm.message.project, dm.message.topic));
            Redirect::to(&format!("{back}?woke={}", dm.wake.as_str())).into_response()
        }
        Err(SendError::Invalid(reason)) => {
            refusal(&state, StatusCode::UNPROCESSABLE_ENTITY, &reason, &back)
        }
        Err(SendError::Unavailable(_)) => not_found("no such session"),
        Err(e) => server_error(e),
    }
}

/// A message with the replies of the owner to it.
async fn thread_page(State(state): State<Shared>, Path(id): Path<i64>) -> Response {
    let thread = match state.store.thread(id) {
        Ok(Some(t)) => t,
        Ok(None) => return not_found("no such message"),
        Err(e) => return server_error(e),
    };
    let nav = match state.store.nav() {
        Ok(nav) => nav,
        Err(e) => return server_error(e),
    };
    let now = now();
    let approval = match state.store.approval(id, now) {
        Ok(a) => a,
        Err(e) => return server_error(e),
    };
    let senders = match state.store.sessions(Filter::default(), now) {
        Ok(sessions) => html::senders(&sessions),
        Err(e) => return server_error(e),
    };
    Html(html::thread_page(
        &nav,
        &thread,
        approval.as_ref(),
        &senders,
        now,
    ))
    .into_response()
}

/// Free text of the owner to the author of the first message of a thread.
async fn post_reply(
    State(state): State<Shared>,
    Path(id): Path<i64>,
    headers: HeaderMap,
    Form(form): Form<PostForm>,
) -> Response {
    if !same_origin(&headers) {
        return (StatusCode::FORBIDDEN, "foreign origin").into_response();
    }
    let back = format!("/t/{id}");
    match state.store.owner_reply(id, &form.text, now()) {
        Ok(dm) => {
            state.notify(format!("msg:{}/{}", dm.message.project, dm.message.topic));
            Redirect::to(&back).into_response()
        }
        Err(SendError::Invalid(reason)) => {
            refusal(&state, StatusCode::UNPROCESSABLE_ENTITY, &reason, &back)
        }
        Err(SendError::Unavailable(reason)) => {
            // An unknown message is a 404; a closed thread or a gone author a conflict.
            match state.store.thread(id) {
                Ok(None) => not_found("no such message"),
                _ => refusal(&state, StatusCode::CONFLICT, &reason, &back),
            }
        }
        Err(e) => server_error(e),
    }
}

#[derive(Deserialize)]
struct StateForm {
    state: String,
}

#[derive(Deserialize)]
struct DecideForm {
    decision: String,
}

/// The owner approves or denies an approval request. A second click changes nothing.
async fn decide(
    State(state): State<Shared>,
    Path(id): Path<i64>,
    headers: HeaderMap,
    Form(form): Form<DecideForm>,
) -> Response {
    if !same_origin(&headers) {
        return (StatusCode::FORBIDDEN, "foreign origin").into_response();
    }
    let back = format!("/t/{id}");
    let approve = match form.decision.as_str() {
        "approve" => true,
        "deny" => false,
        _ => {
            return refusal(
                &state,
                StatusCode::UNPROCESSABLE_ENTITY,
                "the decision is approve or deny",
                &back,
            );
        }
    };
    match state.store.decide_approval(id, approve, now()) {
        Ok(Some(_)) => {
            state.notify("approvals".to_string());
            Redirect::to(&back).into_response()
        }
        Ok(None) => not_found("no such approval request"),
        Err(e) => server_error(e),
    }
}

/// Opens, closes or archives a thread.
async fn set_state(
    State(state): State<Shared>,
    Path(id): Path<i64>,
    headers: HeaderMap,
    Form(form): Form<StateForm>,
) -> Response {
    if !same_origin(&headers) {
        return (StatusCode::FORBIDDEN, "foreign origin").into_response();
    }
    let back = format!("/t/{id}");
    let Some(new) = crate::messaging::ThreadState::parse(&form.state) else {
        return refusal(
            &state,
            StatusCode::UNPROCESSABLE_ENTITY,
            "the state is open, closed or archived",
            &back,
        );
    };
    match state.store.set_thread_state(id, new, now()) {
        Ok(()) => Redirect::to(&back).into_response(),
        Err(SendError::Unavailable(_)) => not_found("no such message"),
        Err(e) => server_error(e),
    }
}

/// What needs the owner. Opening the page is looking at it: the badge clears afterwards.
async fn notifications(State(state): State<Shared>) -> Response {
    let now = now();
    let items = match state.store.notifications(now) {
        Ok(items) => items,
        Err(e) => return server_error(e),
    };
    if let Err(e) = state.store.mark_notifications_seen(&items, now) {
        eprintln!("chappe-bus: marking notifications seen: {e}");
    }
    let nav = match state.store.nav() {
        Ok(nav) => nav,
        Err(e) => return server_error(e),
    };
    Html(html::notifications_page(&nav, &items, now)).into_response()
}

async fn stats(State(state): State<Shared>) -> Response {
    let now = now();
    let stats = match state.store.stats(now) {
        Ok(stats) => stats,
        Err(e) => return server_error(e),
    };
    let nav = match state.store.nav() {
        Ok(nav) => nav,
        Err(e) => return server_error(e),
    };
    Html(html::stats_page(&nav, &stats, now)).into_response()
}

/// The Hosts page (ADR 0005), behind the sign-on like every page.
async fn hosts(State(state): State<Shared>) -> Response {
    let (view, nav) = match (state.store.hosts(now()), state.store.nav()) {
        (Ok(view), Ok(nav)) => (view, nav),
        (Err(e), _) | (_, Err(e)) => return server_error(e),
    };
    Html(html::hosts_page(&nav, &view)).into_response()
}

/// The data of the Hosts page as JSON for the owner: under the sign-on, not under `/v1`,
/// which the ingress routes around it.
async fn hosts_json(State(state): State<Shared>) -> Response {
    match state.store.hosts(now()) {
        Ok(view) => axum::Json(view).into_response(),
        Err(e) => server_error(e),
    }
}

/// The task board (ADR 0002): read-only, from signed webhooks and claims.
async fn tasks(State(state): State<Shared>) -> Response {
    tasks_html(&state, None)
}

async fn project_tasks(State(state): State<Shared>, Path(project): Path<String>) -> Response {
    tasks_html(&state, Some(&project))
}

fn tasks_html(state: &Shared, project: Option<&str>) -> Response {
    let receiving = state.webhook_secret.is_some();
    match (
        state.store.task_board(now(), receiving, project),
        state.store.nav(),
    ) {
        (Ok(view), Ok(nav)) => Html(html::tasks_page(&nav, &view, project)).into_response(),
        (Err(e), _) | (_, Err(e)) => server_error(e),
    }
}

/// The data of the task board as JSON for the owner: under the sign-on, like `/hosts.json`.
async fn tasks_json(State(state): State<Shared>) -> Response {
    let receiving = state.webhook_secret.is_some();
    match state.store.task_board(now(), receiving, None) {
        Ok(view) => axum::Json(view).into_response(),
        Err(e) => server_error(e),
    }
}

async fn messages(
    State(state): State<Shared>,
    Path((project, topic)): Path<(String, String)>,
) -> Response {
    match state.store.topic(&project, &topic) {
        Ok(Some(_)) => {
            // Mark first, then read: the mark can only be older than what is shown, so a message
            // that arrives in between stays unread instead of being lost.
            if let Err(e) = state.store.mark_read(&project, &topic) {
                eprintln!("chappe-bus: marking {project}/{topic} read: {e}");
            }
            let now = now();
            let messages = match state.store.recent_messages(&project, &topic, PAGE_MESSAGES) {
                Ok(messages) => messages,
                Err(e) => return server_error(e),
            };
            match state.store.sessions(Filter::default(), now) {
                Ok(sessions) => Html(html::messages_fragment_with(
                    &messages,
                    &html::senders(&sessions),
                    now,
                ))
                .into_response(),
                Err(e) => server_error(e),
            }
        }
        Ok(None) => not_found("no such topic"),
        Err(e) => server_error(e),
    }
}

/// The people panel of a project.
async fn people(State(state): State<Shared>, Path(project): Path<String>) -> Response {
    let now = now();
    match state.store.sessions(Filter::default(), now) {
        Ok(sessions) => Html(html::people_fragment(
            &html::people_of(&sessions, &project),
            now,
            state.store.quiet_after_secs(),
        ))
        .into_response(),
        Err(e) => server_error(e),
    }
}

#[derive(Deserialize)]
struct PostForm {
    text: String,
}

#[derive(Deserialize)]
struct TopicForm {
    name: String,
    about: Option<String>,
}

/// The owner's cookie is sent with any request the browser makes, including
/// one a foreign page triggers, so a post must come from this site.
fn same_origin(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
    let origin_host = origin
        .to_str()
        .ok()
        .and_then(|o| o.split_once("://"))
        .map(|(_, authority)| authority);
    matches!((origin_host, host), (Some(o), Some(h)) if o.eq_ignore_ascii_case(h))
}

/// A refusal shown inside the page, with a way back.
fn refusal(state: &Shared, status: StatusCode, reason: &str, back: &str) -> Response {
    let nav = state.store.nav().unwrap_or_default();
    let page = html::error_page(&nav, "That didn't work", reason, back);
    (status, Html(page)).into_response()
}

async fn post_message(
    State(state): State<Shared>,
    Path((project, topic)): Path<(String, String)>,
    headers: HeaderMap,
    Form(form): Form<PostForm>,
) -> Response {
    if !same_origin(&headers) {
        return (StatusCode::FORBIDDEN, "foreign origin").into_response();
    }
    let new = NewMessage {
        project: &project,
        topic: &topic,
        sender: OWNER,
        kind: Kind::Announce,
        text: &form.text,
    };
    match state.store.add_message(&new) {
        Ok(message) => {
            // The sessions of the project read it at their next checkpoint.
            if let Err(e) = state.store.deliver_owner_message(&message, now()) {
                eprintln!("chappe-bus: delivering the owner's message: {e}");
            }
            state.notify(format!("msg:{}/{}", message.project, message.topic));
            Redirect::to(&topic_url(&message.project, &message.topic)).into_response()
        }
        Err(StoreError::NoSuchTopic) => not_found("no such topic"),
        Err(StoreError::Invalid(reason)) => refusal(
            &state,
            StatusCode::UNPROCESSABLE_ENTITY,
            &reason.to_string(),
            &topic_url(&project, &topic),
        ),
        Err(e) => server_error(e),
    }
}

async fn create_topic(
    State(state): State<Shared>,
    Path(project): Path<String>,
    headers: HeaderMap,
    Form(form): Form<TopicForm>,
) -> Response {
    if !same_origin(&headers) {
        return (StatusCode::FORBIDDEN, "foreign origin").into_response();
    }
    let back = topic_url(&project, GENERAL);
    match state
        .store
        .create_topic(&project, &form.name, form.about.as_deref(), OWNER, now())
    {
        Ok(topic) => {
            state.notify("nav".into());
            Redirect::to(&topic_url(&project, &topic.name)).into_response()
        }
        Err(StoreError::NoSuchProject) => not_found("no such project"),
        Err(e @ (StoreError::Invalid(_) | StoreError::TopicExists | StoreError::TopicLimit(_))) => {
            let status = match e {
                StoreError::TopicExists => StatusCode::CONFLICT,
                StoreError::TopicLimit(_) => StatusCode::TOO_MANY_REQUESTS,
                _ => StatusCode::UNPROCESSABLE_ENTITY,
            };
            refusal(&state, status, &e.to_string(), &back)
        }
        Err(e) => server_error(e),
    }
}

#[cfg(test)]
mod tests;
