//! The one place of the service that speaks HTTP, to the forges it syncs with: a small trait
//! and its `ureq` adapter. Errors name the method and the address, never a header.

use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub body: String,
}

/// Sends a request. `Err` is a transport failure (no answer).
pub trait HttpClient: Send + Sync {
    fn send(&self, request: &Request) -> Result<Response, String>;
}

/// The real client: every status is an answer, not an error.
#[allow(clippy::disallowed_types, reason = "the ureq adapter (ADR 0004)")]
pub struct UreqClient {
    agent: ureq::Agent,
}

#[allow(clippy::disallowed_types, reason = "the ureq adapter (ADR 0004)")]
impl UreqClient {
    pub fn new(timeout: Duration) -> UreqClient {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let tls = ureq::tls::TlsConfig::builder()
            .unversioned_rustls_crypto_provider(provider)
            .build();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .http_status_as_error(false)
            .tls_config(tls)
            .build()
            .into();
        UreqClient { agent }
    }
}

impl HttpClient for UreqClient {
    fn send(&self, request: &Request) -> Result<Response, String> {
        let url = request.url.as_str();
        let result = match (request.method, &request.body) {
            ("GET", _) => {
                let mut r = self.agent.get(url);
                for (name, value) in &request.headers {
                    r = r.header(*name, value);
                }
                r.call()
            }
            ("DELETE", _) => {
                let mut r = self.agent.delete(url);
                for (name, value) in &request.headers {
                    r = r.header(*name, value);
                }
                r.call()
            }
            (_, body) => {
                let mut r = self.agent.post(url);
                for (name, value) in &request.headers {
                    r = r.header(*name, value);
                }
                match body {
                    Some(body) => r.send(body.as_bytes()),
                    None => r.send_empty(),
                }
            }
        };
        let mut response = result.map_err(|e| format!("{} {url}: {e}", request.method))?;
        Ok(Response {
            status: response.status().as_u16(),
            body: response
                .body_mut()
                .read_to_string()
                .map_err(|e| format!("{} {url}: {e}", request.method))?,
        })
    }
}

/// Answers by method and address, and records what was asked.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct FakeHttp {
    routes: std::collections::BTreeMap<String, (u16, String)>,
    pub(crate) sent: std::sync::Mutex<Vec<Request>>,
}

#[cfg(test)]
impl FakeHttp {
    /// Answers `"GET https://…"` with `status` and `body`; anything else is a 404.
    pub(crate) fn on(mut self, route: &str, status: u16, body: &str) -> FakeHttp {
        self.routes.insert(route.into(), (status, body.into()));
        self
    }

    pub(crate) fn asked(&self) -> Vec<String> {
        let sent = self.sent.lock().unwrap();
        sent.iter()
            .map(|r| format!("{} {}", r.method, r.url))
            .collect()
    }
}

#[cfg(test)]
impl HttpClient for Arc<FakeHttp> {
    fn send(&self, request: &Request) -> Result<Response, String> {
        self.sent.lock().unwrap().push(request.clone());
        let route = format!("{} {}", request.method, request.url);
        let (status, body) = self
            .routes
            .get(&route)
            .cloned()
            .unwrap_or((404, "{}".into()));
        Ok(Response { status, body })
    }
}
