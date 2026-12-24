//! The HTTP client for the bus and the shapes of what it sends and receives.

use super::*;
use crate::http::{HttpClient, Method, Request, Response, UreqClient};

/// An id that is safe as a file name: letters, digits, `-`, `_`, `.`, no dots first.
pub(crate) fn safe_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && !s.starts_with('.')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// What came back from the service.
pub(crate) enum Reply {
    Ok(String),
    /// The service answered with an error the agent can act on.
    Refused {
        status: u16,
        reason: String,
    },
    /// No answer, or the service itself is failing.
    Down(String),
}

/// The content type `ureq` set for a JSON body.
const JSON: &str = "application/json; charset=utf-8";

pub(crate) struct Client {
    pub(super) base: String,
    pub(super) token: String,
    pub(super) http: Box<dyn HttpClient>,
}

#[derive(Serialize)]
pub(crate) struct RegisterBody<'a> {
    pub(super) roles: &'a [String],
    pub(super) project: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) issue: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) branch: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) worktree: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) session_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) transcript: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) name: Option<&'a str>,
    /// The name was given by hand: the service keeps it over the title of the tool.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) name_by_hand: bool,
    /// Roles were given by hand: hooks do not replace them later.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) roles_by_hand: bool,
    /// Project was given by hand: hooks do not replace it later.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) project_by_hand: bool,
    /// A short-lived run that never leaves: gone soon after its last signal.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) ephemeral: bool,
}

#[derive(Deserialize)]
pub(crate) struct Handle {
    pub(crate) handle: String,
    /// Who else works in the project and which resources are held.
    #[serde(default)]
    pub(crate) briefing: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Row {
    pub(super) handle: String,
    #[serde(default)]
    pub(super) name: Option<String>,
    pub(super) roles: Vec<String>,
    pub(super) agent: String,
    pub(super) project: String,
    pub(super) issue: Option<String>,
    #[serde(default)]
    pub(super) branch: Option<String>,
    pub(super) state: String,
    pub(super) last_seen_secs_ago: i64,
    /// The host daemon of its machine stopped polling.
    #[serde(default)]
    pub(super) host_down: bool,
    /// What the session did last, when its hook reported it.
    #[serde(default)]
    pub(super) activity: Option<ActivityRow>,
}

#[derive(Deserialize)]
pub(super) struct ActivityRow {
    pub(super) tool: Option<String>,
    pub(super) command: Option<String>,
    #[serde(default)]
    pub(super) files: Vec<String>,
    pub(super) secs_ago: i64,
}

#[derive(Deserialize)]
pub(super) struct PolicyRow {
    pub(super) name: String,
    pub(super) value: i64,
    pub(super) source: String,
}

#[derive(Deserialize)]
pub(super) struct TopicRow {
    pub(super) project: String,
    pub(super) name: String,
    pub(super) about: Option<String>,
    pub(super) messages: i64,
}

#[derive(Deserialize)]
pub(super) struct SentAskRow {
    pub(super) id: i64,
    pub(super) to: Option<String>,
    pub(super) state: String,
    pub(super) at: Option<i64>,
    pub(super) reply_by: Option<i64>,
}

#[derive(Serialize)]
pub(super) struct TopicBody<'a> {
    pub(super) handle: &'a str,
    pub(super) name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) about: Option<&'a str>,
}

#[derive(Serialize)]
pub(super) struct MessageBody<'a> {
    pub(super) handle: &'a str,
    pub(super) kind: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) to: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) topic: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) what: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) why: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) expect: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) by: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) link: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) ask: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) result: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) pull: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) head: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) reason: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) action: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) target: Option<&'a str>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) wait: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) queue: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) dry_run: bool,
}

#[derive(Deserialize)]
pub(super) struct ReceiverRow {
    pub(super) handle: String,
    pub(super) agent: String,
    pub(super) roles: Vec<String>,
    pub(super) issue: Option<String>,
    pub(super) active: bool,
}

#[derive(Deserialize)]
pub(super) struct SentRow {
    pub(super) id: Option<i64>,
    pub(super) project: String,
    pub(super) topic: String,
    pub(super) text: String,
    pub(super) receivers: Vec<ReceiverRow>,
    pub(super) wake: Option<String>,
    pub(super) dry_run: bool,
    #[serde(default)]
    pub(super) similar: Vec<SimilarRow>,
    /// For a notice to `branch:<project>/<branch>`: `session`, `issue`, `developers`, `coordinator`, `dormant` or `owner`.
    #[serde(default)]
    pub(super) route: Option<String>,
}

#[derive(Serialize)]
pub(super) struct TakeBody<'a> {
    pub(super) handle: &'a str,
    pub(super) pull: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) head: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) reason: Option<&'a str>,
}

#[derive(Serialize)]
pub(super) struct ReplyBody<'a> {
    pub(super) handle: &'a str,
    pub(super) thread: i64,
    pub(super) text: &'a str,
}

#[derive(Deserialize)]
pub(super) struct RepliedRow {
    pub(super) id: i64,
    /// The first message of the thread.
    pub(super) thread: i64,
    pub(super) receivers: Vec<String>,
}

#[derive(Deserialize)]
pub(super) struct TakenRow {
    pub(super) id: i64,
    pub(super) pull: String,
    pub(super) head: String,
    pub(super) reason: String,
}

#[derive(Deserialize)]
pub(super) struct SimilarRow {
    pub(super) id: i64,
    pub(super) question: String,
    pub(super) answer: String,
}

#[derive(Serialize)]
pub(crate) struct InboxBody<'a> {
    pub(super) handle: &'a str,
    /// The tool's current name for the session, so that a rename reaches the page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) name: Option<&'a str>,
    /// The project of the repository the session moved into.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) project: Option<&'a str>,
    /// Where the session is now, for the board to find its issue.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) worktree: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) branch: Option<&'a str>,
    /// What the session did since the last checkpoint, for the registry.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) activity: Option<&'a crate::activity::ActivityBody>,
}

#[derive(Deserialize)]
pub(super) struct InboxRow {
    pub(super) rendered: String,
}

#[derive(Deserialize)]
pub(crate) struct InboxAnswer {
    #[serde(default)]
    pub(super) notes: Vec<String>,
    pub(super) messages: Vec<InboxRow>,
    pub(super) waiting: usize,
    pub(super) next_in_secs: Option<i64>,
}

#[derive(Deserialize)]
pub(super) struct ErrorBody {
    pub(super) error: String,
}

impl Client {
    pub(crate) fn new(base: &str, token: String) -> Client {
        Client::with_timeout(base, token, TIMEOUT)
    }

    /// A client whose requests may take up to `timeout` (a waiting read).
    pub(crate) fn with_timeout(base: &str, token: String, timeout: Duration) -> Client {
        Client::with_http(base, token, Box::new(UreqClient::new(timeout)))
    }

    pub(crate) fn with_http(base: &str, token: String, http: Box<dyn HttpClient>) -> Client {
        Client {
            base: base.trim_end_matches('/').to_string(),
            token,
            http,
        }
    }

    fn finish(result: Result<Response, String>) -> Reply {
        let Response { status, body } = match result {
            Ok(r) => r,
            Err(e) => return Reply::Down(e),
        };
        match status {
            200..=299 => Reply::Ok(body),
            500..=599 => Reply::Down(format!("the service answered {status}")),
            _ => {
                let reason = serde_json::from_str::<ErrorBody>(&body)
                    .map(|e| e.error)
                    .unwrap_or_else(|_| {
                        if status == 401 {
                            "the token was rejected".into()
                        } else {
                            format!("status {status}")
                        }
                    });
                Reply::Refused { status, reason }
            }
        }
    }

    /// Sends `method` to `path` with the token and, if any, a JSON body.
    fn send(&self, method: Method, path: &str, body: Option<String>) -> Reply {
        let mut headers = vec![
            ("Authorization".into(), format!("Bearer {}", self.token)),
            ("X-Chappe-Version".into(), crate::version::VERSION.into()),
        ];
        if body.is_some() {
            headers.push(("Content-Type".into(), JSON.into()));
        }
        Client::finish(self.http.send(&Request {
            method,
            url: format!("{}{path}", self.base),
            headers,
            body,
        }))
    }

    pub(crate) fn get(&self, path: &str) -> Reply {
        self.send(Method::Get, path, None)
    }

    pub(crate) fn delete(&self, path: &str) -> Reply {
        self.send(Method::Delete, path, None)
    }

    pub(crate) fn post_empty(&self, path: &str) -> Reply {
        self.send(Method::Post, path, None)
    }

    pub(crate) fn post_json(&self, path: &str, body: &impl Serialize) -> Reply {
        // As `ureq`'s `send_json` did: pretty JSON, UTF-8.
        match serde_json::to_string_pretty(body) {
            Ok(body) => self.send(Method::Post, path, Some(body)),
            Err(e) => Reply::Down(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests;
