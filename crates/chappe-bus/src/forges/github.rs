//! A GitHub App: its token, the repositories of its installations, their files, and the
//! deliveries of its one webhook (for installations nothing can reach).

use std::collections::BTreeMap;
use std::sync::Mutex;

use rustls::SignatureScheme;
use rustls::pki_types::PrivateKeyDer;
use rustls::pki_types::pem::PemObject;
use rustls::sign::SigningKey;
use serde_json::{Value, json};

use super::{RepoHost, RepoInfo};
use crate::http::{HttpClient, Request, Response};

/// At most this many pages of a list, or of deliveries, are read in one run.
const MAX_PAGES: usize = 20;
/// Pages of deliveries read in one poll (100 each): three days of a busy installation.
const DELIVERY_PAGES: usize = 100;

/// The App's id and private key.
pub struct AppCreds {
    id: String,
    key: std::sync::Arc<dyn SigningKey>,
}

impl AppCreds {
    /// `pem` is the key GitHub gave; an error never quotes it.
    pub fn new(id: &str, pem: &str) -> Result<AppCreds, String> {
        let der = PrivateKeyDer::from_pem_slice(pem.as_bytes())
            .map_err(|_| "the App's private key is not a PEM key".to_string())?;
        let key = rustls::crypto::aws_lc_rs::sign::any_supported_type(&der)
            .map_err(|_| "the App's private key cannot be used to sign".to_string())?;
        Ok(AppCreds {
            id: id.trim().to_string(),
            key,
        })
    }

    /// The token the App proves itself with, good for ten minutes.
    pub fn jwt(&self, now: i64) -> Result<String, String> {
        let header = json!({"alg": "RS256", "typ": "JWT"}).to_string();
        // A minute back, for a clock that runs ahead of GitHub's.
        let claims = json!({"iat": now - 60, "exp": now + 540, "iss": self.id}).to_string();
        let signed = format!(
            "{}.{}",
            base64url(header.as_bytes()),
            base64url(claims.as_bytes())
        );
        let signature = self
            .key
            .choose_scheme(&[SignatureScheme::RSA_PKCS1_SHA256])
            .ok_or("the App's private key is not an RSA key")?
            .sign(signed.as_bytes())
            .map_err(|e| format!("cannot sign: {e}"))?;
        Ok(format!("{signed}.{}", base64url(&signature)))
    }
}

fn base64url(bytes: &[u8]) -> String {
    const SET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len() * 4 / 3 + 3);
    for chunk in bytes.chunks(3) {
        let mut n = 0u32;
        for i in 0..3 {
            n = (n << 8) | u32::from(chunk.get(i).copied().unwrap_or(0));
        }
        for i in 0..=chunk.len() {
            out.push(char::from(SET[((n >> (18 - 6 * i)) & 63) as usize]));
        }
    }
    out
}

/// A delivery of the App's webhook, read with the App's own credentials.
#[derive(Clone, Debug, PartialEq)]
pub struct Delivered {
    /// The `X-GitHub-Delivery` id, the same as a webhook would have.
    pub id: String,
    pub event: String,
    pub payload: Value,
}

pub struct GitHubApp {
    api: String,
    creds: AppCreds,
    http: Box<dyn HttpClient>,
    clock: fn() -> i64,
    /// The installation token each listed repository is read with.
    tokens: Mutex<BTreeMap<String, String>>,
}

impl GitHubApp {
    pub fn new(api: &str, creds: AppCreds, http: Box<dyn HttpClient>, clock: fn() -> i64) -> Self {
        GitHubApp {
            api: api.trim_end_matches('/').to_string(),
            creds,
            http,
            clock,
            tokens: Mutex::default(),
        }
    }

    fn send(
        &self,
        method: &'static str,
        path: &str,
        token: &str,
        accept: &str,
    ) -> Result<Response, String> {
        self.http.send(&Request {
            method,
            url: format!("{}{path}", self.api),
            headers: vec![
                ("authorization", format!("Bearer {token}")),
                ("accept", accept.to_string()),
                ("user-agent", "chappe-bus".to_string()),
                ("x-github-api-version", "2022-11-28".to_string()),
            ],
            body: None,
        })
    }

    /// A JSON answer of a successful request.
    fn json(&self, method: &'static str, path: &str, token: &str) -> Result<Value, String> {
        let response = self.send(method, path, token, "application/vnd.github+json")?;
        if !(200..300).contains(&response.status) {
            return Err(format!("{method} {path}: status {}", response.status));
        }
        serde_json::from_str(&response.body).map_err(|_| format!("{method} {path}: not JSON"))
    }

    /// Every page of a list; `key` names the array when the answer is an object.
    fn pages(&self, path: &str, token: &str, key: Option<&str>) -> Result<Vec<Value>, String> {
        let mut all = Vec::new();
        for page in 1..=MAX_PAGES {
            let mut body = self.json("GET", &format!("{path}?per_page=100&page={page}"), token)?;
            let items = match key {
                Some(key) => body[key].take(),
                None => body,
            };
            let Value::Array(items) = items else {
                return Err(format!("GET {path}: not a list"));
            };
            let last = items.len() < 100;
            all.extend(items);
            if last {
                return Ok(all);
            }
        }
        Err(format!("GET {path}: over {MAX_PAGES} pages"))
    }

    /// The deliveries newer than number `after`, oldest first, and the newest number seen.
    /// The list is paged back until `after` (GitHub keeps them for three days), so what came
    /// while nobody asked is not missed.
    pub fn deliveries(&self, after: i64) -> Result<(Vec<Delivered>, i64), String> {
        let jwt = self.creds.jwt((self.clock)())?;
        let mut path = "/app/hook/deliveries?per_page=100".to_string();
        let mut new: Vec<i64> = Vec::new();
        for _ in 0..DELIVERY_PAGES {
            let response = self.send("GET", &path, &jwt, "application/vnd.github+json")?;
            if response.status != 200 {
                return Err(format!("GET {path}: status {}", response.status));
            }
            let list: Vec<Value> = serde_json::from_str(&response.body)
                .map_err(|_| format!("GET {path}: not a list"))?;
            let ids: Vec<i64> = list.iter().filter_map(|d| d["id"].as_i64()).collect();
            new.extend(ids.iter().copied().filter(|id| *id > after));
            let older_seen = ids.iter().any(|id| *id <= after);
            // The link is a full address; `send` wants the part after the API's own.
            match response
                .next
                .as_deref()
                .and_then(|n| n.strip_prefix(&self.api))
            {
                Some(next) if !older_seen => path = next.to_string(),
                _ => break,
            }
        }
        new.sort_unstable();
        new.dedup();
        let mut out = Vec::new();
        let mut last = after;
        for id in new {
            let mut d = match self.json("GET", &format!("/app/hook/deliveries/{id}"), &jwt) {
                Ok(d) => d,
                // What was read is taken; the rest at the next poll (a rate limit, say).
                Err(e) if out.is_empty() => return Err(e),
                Err(e) => {
                    eprintln!("chappe-bus: poll: {e}");
                    break;
                }
            };
            if let (Some(guid), Some(event)) = (d["guid"].as_str(), d["event"].as_str()) {
                out.push(Delivered {
                    id: guid.to_string(),
                    event: event.to_string(),
                    payload: d["request"]["payload"].take(),
                });
            }
            last = id;
        }
        Ok((out, last))
    }
}

impl RepoHost for GitHubApp {
    fn forge(&self) -> &'static str {
        "github"
    }

    fn repositories(&self) -> Result<Vec<RepoInfo>, String> {
        let jwt = self.creds.jwt((self.clock)())?;
        let mut out = Vec::new();
        let mut tokens = BTreeMap::new();
        for installation in self.pages("/app/installations", &jwt, None)? {
            let id = installation["id"]
                .as_i64()
                .ok_or("an installation without an id")?;
            let path = format!("/app/installations/{id}/access_tokens");
            let answer = self.json("POST", &path, &jwt)?;
            let token = answer["token"].as_str().ok_or("no installation token")?;
            let list = self.pages("/installation/repositories", token, Some("repositories"))?;
            for repo in list {
                let Some(name) = repo["full_name"].as_str() else {
                    continue;
                };
                tokens.insert(name.to_string(), token.to_string());
                out.push(RepoInfo {
                    full_name: name.to_string(),
                    default_branch: repo["default_branch"]
                        .as_str()
                        .unwrap_or("main")
                        .to_string(),
                    admin: false,
                    archived: repo["archived"].as_bool() == Some(true),
                });
            }
        }
        *self
            .tokens
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = tokens;
        Ok(out)
    }

    fn file(&self, repo: &RepoInfo, path: &str) -> Result<Option<String>, String> {
        let token = self
            .tokens
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&repo.full_name)
            .cloned()
            .ok_or("the repository was not listed")?;
        let url = format!(
            "/repos/{}/contents/{path}?ref={}",
            repo.full_name,
            super::query_value(&repo.default_branch)
        );
        let response = self.send("GET", &url, &token, "application/vnd.github.raw+json")?;
        match response.status {
            200 => Ok(Some(response.body)),
            404 => Ok(None),
            status => Err(format!("GET {url}: status {status}")),
        }
    }
}

#[cfg(test)]
mod tests;
