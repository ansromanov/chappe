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

use crate::forge::{Forge, forges};
use crate::store::now;
use crate::web::Shared;

/// Webhook bodies are bigger than a form post: a pull request is tens of kilobytes.
const MAX_BODY: usize = 2 * 1024 * 1024;

pub fn routes() -> Router<Shared> {
    let mut router = Router::new();
    for forge in forges() {
        router = router.route(
            &format!("/hooks/{}", forge.name()),
            post(
                move |state: State<Shared>, headers: HeaderMap, body: Bytes| {
                    receive(forge, state, headers, body)
                },
            )
            .layer(DefaultBodyLimit::max(MAX_BODY)),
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
    let Some(secret) = state.webhook_secret.as_deref() else {
        return StatusCode::NOT_FOUND;
    };
    // The repository is kept for the owner's page only, never as a metric label.
    let count = |event: &str, repo: &str, outcome: &str| {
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
    };
    if !forge.verify(secret, &headers, &body) {
        count("unknown", "?", "bad_signature");
        return StatusCode::UNAUTHORIZED;
    }
    let Some(delivery) = forge.delivery(&headers) else {
        count("unknown", "?", "bad_request");
        return StatusCode::BAD_REQUEST;
    };
    let Ok(payload) = serde_json::from_slice::<serde_json::Value>(&body) else {
        count("unknown", "?", "bad_request");
        return StatusCode::BAD_REQUEST;
    };
    let event = forge.parse(&delivery.event, &payload);
    // The facts of an issue or a pull request for the task board (ADR 0002): read only here,
    // after the signature was checked.
    let task = forge.task(&delivery.event, &payload);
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
            count(
                kind,
                repo,
                if event.is_some() || task.is_some() {
                    "accepted"
                } else {
                    "ignored"
                },
            );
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
            StatusCode::OK
        }
        Err(e) => {
            count(kind, repo, "error");
            eprintln!(
                "chappe-bus: webhook {} {}: {e}",
                forge.name(),
                delivery.event
            );
            StatusCode::INTERNAL_SERVER_ERROR
        }
    }
}

#[cfg(test)]
mod tests;
