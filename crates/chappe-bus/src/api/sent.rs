//! The asks a sender has sent and their delivery state.

use axum::Json;
use axum::extract::{Path, Query, State};
use serde::{Deserialize, Serialize};

use crate::chat::{AskState, Message};
use crate::messaging::{Receiver, Sent};
use crate::store::now;
use crate::web::Shared;

use super::{ApiError, Authenticated};

#[derive(Serialize)]
struct ReceiverView {
    handle: String,
    agent: String,
    roles: Vec<String>,
    issue: Option<String>,
    active: bool,
    /// For a steward's offer to the developers: as `wake` below, for this developer.
    #[serde(skip_serializing_if = "Option::is_none")]
    wake: Option<&'static str>,
}

#[derive(Serialize)]
pub(super) struct SentView {
    /// Absent for a dry run.
    id: Option<i64>,
    project: String,
    topic: String,
    kind: &'static str,
    text: String,
    receivers: Vec<ReceiverView>,
    /// For an ask: `requested`, `waiter`, `pending`, `limit`, `no_host` or `not_needed`.
    wake: Option<&'static str>,
    dry_run: bool,
    /// For an ask that only looks: earlier asks about the same and their answers.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    similar: Vec<SimilarView>,
    /// For a message to `branch:<project>/<branch>`: `session` (it reached the
    /// sessions on the branch), `issue` (a session of the project on the issue the branch
    /// names), `coordinator`, `owner` (nobody could take it) or, for a steward's notice,
    /// `developers` (offered to the project's developers).
    #[serde(skip_serializing_if = "Option::is_none")]
    route: Option<&'static str>,
}

#[derive(Serialize)]
struct SimilarView {
    id: i64,
    question: String,
    answer: String,
}

pub(super) fn sent_view(s: Sent) -> SentView {
    let receiver = |r: Receiver| ReceiverView {
        handle: r.handle,
        agent: r.agent,
        roles: r.roles,
        issue: r.issue,
        active: r.active,
        wake: r.wake.map(|w| w.as_str()),
    };
    SentView {
        id: s.id,
        project: s.project,
        topic: s.topic,
        kind: s.kind.as_str(),
        text: s.text,
        receivers: s.receivers.into_iter().map(receiver).collect(),
        wake: s.wake.map(|w| w.as_str()),
        dry_run: s.dry_run,
        route: s.route.map(|r| r.as_str()),
        similar: s
            .similar
            .into_iter()
            .map(|x| SimilarView {
                id: x.id,
                question: x.question,
                answer: x.answer,
            })
            .collect(),
    }
}

#[derive(Deserialize)]
pub(super) struct SentQuery {
    id: Option<i64>,
}

#[derive(Serialize)]
pub(super) struct SentAskView {
    id: i64,
    to: Option<String>,
    state: &'static str,
    at: Option<i64>,
    reply_by: Option<i64>,
}

fn sent_ask_view(message: &Message, now: i64) -> Option<SentAskView> {
    let ask = message.ask.as_ref()?;
    if message.kind != crate::message::Kind::Ask {
        return None;
    }
    let (state, at) = match ask.state(now) {
        AskState::Queued => ("queued", None),
        AskState::Handed => ("handed", None),
        AskState::Delivered(at) => ("delivered", Some(at)),
        AskState::Answered(at) => ("answered", Some(at)),
        AskState::NotDelivered if ask.delivery.as_deref() == Some("expired") => ("expired", None),
        AskState::NotDelivered => ("not_delivered", None),
        AskState::Expired => ("expired", ask.delivered_at),
    };
    Some(SentAskView {
        id: message.id,
        to: message.target.clone(),
        state,
        at,
        reply_by: ask.reply_by,
    })
}

/// The sender's last asks, or one ask by message number.
pub(super) async fn sent_asks(
    State(state): State<Shared>,
    Authenticated(agent): Authenticated,
    Path(handle): Path<String>,
    Query(query): Query<SentQuery>,
) -> Result<Json<Vec<SentAskView>>, ApiError> {
    state.store.live_session(&agent, &handle, now())?;
    let messages = match query.id {
        Some(id) => state.store.sent_ask(&handle, id)?.into_iter().collect(),
        None => state.store.session_messages(&handle, 1_000)?,
    };
    let mut asks: Vec<SentAskView> = messages
        .iter()
        .filter(|message| message.sender == handle)
        .filter_map(|message| sent_ask_view(message, now()))
        .filter(|ask| query.id.is_none_or(|id| ask.id == id))
        .collect();
    asks.reverse();
    asks.truncate(20);
    Ok(Json(asks))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::AskInfo;
    use crate::message::Kind;

    #[test]
    fn an_ask_expired_in_the_delivery_queue_is_reported_as_expired() {
        let message = Message {
            id: 7,
            project: "demo".into(),
            topic: "general".into(),
            sender: "browser".into(),
            sender_name: None,
            kind: Kind::Ask,
            text: "check this".into(),
            created_at: 1,
            target: Some("@audio".into()),
            ask: Some(AskInfo {
                delivery: Some("expired".into()),
                delivered_at: None,
                answered_at: None,
                reply_by: None,
            }),
            answers: None,
            reply_to: None,
            to_handle: None,
            route: None,
            meant_for: None,
        };

        let view = sent_ask_view(&message, 2).unwrap();

        assert_eq!(view.state, "expired");
    }
}
