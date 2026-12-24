//! The receiver of forge webhooks: `POST /hooks/gitea`, `/hooks/github` and
//! `/hooks/gitlab`.
//!
//! A forge cannot sign in to the page, so the ingress routes these paths around the
//! single sign-on, and the request proves itself instead (how is the business of the
//! adapter of the forge: an HMAC of the body, or the secret token itself). The secret
//! is the same for all forges. Without it in the settings the paths are not there at
//! all.

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use serde_json::Value;

use crate::forge::{Delivery, Forge, forges};
use crate::store::now;
use crate::web::Shared;

/// Webhook bodies are bigger than a form post: a pull request is tens of kilobytes.
pub(crate) const MAX_BODY: usize = 1024 * 1024;

pub fn routes(max_body: usize) -> Router<Shared> {
    let mut router = Router::new();
    for forge in forges() {
        router = router.route(
            &format!("/hooks/{}", forge.name()),
            post(
                move |state: State<Shared>, headers: HeaderMap, body: Bytes| {
                    receive(forge, state, headers, body)
                },
            )
            .layer(DefaultBodyLimit::max(max_body)),
        );
    }
    router
}

async fn receive(
    forge: &'static dyn Forge,
    State(state): State<Shared>,
    headers: HeaderMap,
    body: Bytes,
) -> StatusCode {
    // GitHub is checked with the secrets of its Apps, any of them; without one, and every
    // other forge, with the common secret.
    let mut secrets: Vec<&String> = match forge.name() {
        "github" => state.github_secrets.iter().collect(),
        _ => Vec::new(),
    };
    if secrets.is_empty() {
        secrets.extend(state.webhook_secret.as_ref());
    }
    if secrets.is_empty() {
        return StatusCode::NOT_FOUND;
    }
    if !secrets.iter().any(|s| forge.verify(s, &headers, &body)) {
        count(&state, forge, "unknown", "?", "bad_signature");
        return StatusCode::UNAUTHORIZED;
    }
    let Some(delivery) = forge.delivery(&headers) else {
        count(&state, forge, "unknown", "?", "bad_request");
        return StatusCode::BAD_REQUEST;
    };
    let Ok(payload) = serde_json::from_slice::<Value>(&body) else {
        count(&state, forge, "unknown", "?", "bad_request");
        return StatusCode::BAD_REQUEST;
    };
    // Answered before the work: a forge does not wait, and does not send again on its own.
    tokio::spawn(async move { take(&state, forge, &delivery, &payload) });
    StatusCode::OK
}

/// Counts a delivery. The repository is kept for the owner's page only, never as a metric
/// label.
fn count(state: &Shared, forge: &dyn Forge, event: &str, repo: &str, outcome: &str) {
    state.store.metrics().inc(
        "chappe_webhooks_total",
        &[
            ("forge", forge.name()),
            ("event", event),
            ("outcome", outcome),
        ],
    );
    // Before the signature is checked anyone can send this: it is a counter, not a row.
    if outcome != "bad_signature"
        && let Err(e) = state
            .store
            .log_webhook(forge.name(), repo, event, outcome, now())
    {
        eprintln!("chappe-bus: webhook log: {e}");
    }
}

/// Works through a delivery that proved itself: a webhook, or one asked for from the forge.
pub(crate) fn take(state: &Shared, forge: &dyn Forge, delivery: &Delivery, payload: &Value) {
    let event = forge.parse(&delivery.event, payload);
    // The facts of an issue or a pull request for the task board (ADR 0002).
    let task = forge.task(&delivery.event, payload);
    // The kind of event we read, never the forge's own name for it: that is not ours to bound.
    let kind = match (&event, &task) {
        (Some(e), _) => e.kind(),
        (None, Some(_)) => "task",
        (None, None) => "other",
    };
    let repo = event
        .as_ref()
        .map(|e| e.repo())
        .or(task.as_ref().map(|t| t.repo()))
        .or(payload["repository"]["full_name"].as_str())
        .unwrap_or("?");
    match state
        .store
        .forge_delivery(&delivery.id, event.as_ref(), task.as_ref(), now())
    {
        Ok(refresh) => {
            let outcome = match event.is_some() || task.is_some() {
                true => "accepted",
                false => "ignored",
            };
            count(state, forge, kind, repo, outcome);
            // What came, never what it says.
            let posted = refresh.iter().filter(|p| p.starts_with("msg:")).count();
            eprintln!(
                "chappe-bus: {} {} {repo}: {posted} lines",
                forge.name(),
                delivery.event
            );
            for page in refresh {
                state.notify(page);
            }
        }
        Err(e) => {
            count(state, forge, kind, repo, "error");
            eprintln!(
                "chappe-bus: webhook {} {}: {e}",
                forge.name(),
                delivery.event
            );
        }
    }
}

#[cfg(test)]
mod tests;
