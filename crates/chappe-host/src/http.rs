//! The one place that speaks HTTP: a small trait for the client, its `ureq`
//! adapter, and (in tests) a fake that records requests and answers from a script.

use std::time::Duration;

/// A request as the code builds it; the adapter only carries it out. The
/// daemon only ever posts a JSON body, so that is the one kind there is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Post {
    pub(crate) url: String,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: String,
}

/// Any answer, whatever its status; the body is empty when it cannot be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Response {
    pub(crate) status: u16,
    pub(crate) body: String,
}

/// Sends a request. `Err` is a transport failure (no answer), with its text.
pub(crate) trait HttpClient: Send + Sync {
    fn send(&self, request: &Post) -> Result<Response, String>;
}

/// The real client: every status is an answer, not an error.
#[allow(clippy::disallowed_types, reason = "the ureq adapter (ADR 0004)")]
pub(crate) struct UreqClient {
    agent: ureq::Agent,
}

#[allow(clippy::disallowed_types, reason = "the ureq adapter (ADR 0004)")]
impl UreqClient {
    /// A client whose requests may take up to `timeout`.
    pub(crate) fn new(timeout: Duration) -> UreqClient {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .http_status_as_error(false)
            .build()
            .into();
        UreqClient { agent }
    }
}

impl HttpClient for UreqClient {
    fn send(&self, request: &Post) -> Result<Response, String> {
        let mut r = self.agent.post(&request.url);
        for (name, value) in &request.headers {
            r = r.header(name, value);
        }
        let result = r.send(request.body.as_bytes());
        let mut response = result.map_err(|e| e.to_string())?;
        Ok(Response {
            status: response.status().as_u16(),
            body: response.body_mut().read_to_string().unwrap_or_default(),
        })
    }
}

/// Records every request and answers from a script, in order.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct FakeHttp {
    pub(crate) requests: std::sync::Mutex<Vec<Post>>,
    answers: std::sync::Mutex<std::collections::VecDeque<Result<Response, String>>>,
}

#[cfg(test)]
impl FakeHttp {
    /// Answers `status` with `body` next.
    pub(crate) fn answer(self, status: u16, body: &str) -> FakeHttp {
        self.push(Ok(Response {
            status,
            body: body.into(),
        }))
    }

    /// Fails the next request with a transport error.
    pub(crate) fn fail(self, why: &str) -> FakeHttp {
        self.push(Err(why.into()))
    }

    fn push(self, answer: Result<Response, String>) -> FakeHttp {
        self.answers.lock().unwrap().push_back(answer);
        self
    }

    pub(crate) fn sent(&self) -> Vec<Post> {
        self.requests.lock().unwrap().clone()
    }
}

#[cfg(test)]
impl HttpClient for std::sync::Arc<FakeHttp> {
    fn send(&self, request: &Post) -> Result<Response, String> {
        self.requests.lock().unwrap().push(request.clone());
        self.answers
            .lock()
            .unwrap()
            .pop_front()
            .expect("an answer was scripted for every request")
    }
}
