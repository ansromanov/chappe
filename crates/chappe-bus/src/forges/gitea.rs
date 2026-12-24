//! A Gitea, as a bot account sees it: the repositories, their files, and a webhook in each
//! repository it administers.

use serde_json::{Value, json};

use super::{RepoHost, RepoInfo};
use crate::http::{HttpClient, Request, Response};

const MAX_PAGES: usize = 40;

/// What a hook of ours sends; what a repository's file does not ask for is dropped by the
/// receiver.
const EVENTS: [&str; 12] = [
    "issues",
    "issue_assign",
    "issue_label",
    "issue_milestone",
    "issue_comment",
    "pull_request",
    "pull_request_assign",
    "pull_request_label",
    "pull_request_milestone",
    "pull_request_sync",
    "release",
    "workflow_run",
];

pub struct Gitea {
    url: String,
    token: String,
    /// Where our hooks point; a hook with another address is somebody else's.
    hook_url: String,
    secret: String,
    http: Box<dyn HttpClient>,
}

impl Gitea {
    pub fn new(
        url: &str,
        token: &str,
        hook_url: &str,
        secret: &str,
        http: Box<dyn HttpClient>,
    ) -> Gitea {
        Gitea {
            url: url.trim_end_matches('/').to_string(),
            token: token.to_string(),
            hook_url: hook_url.to_string(),
            secret: secret.to_string(),
            http,
        }
    }

    fn send(
        &self,
        method: &'static str,
        path: &str,
        body: Option<String>,
    ) -> Result<Response, String> {
        self.http.send(&Request {
            method,
            url: format!("{}/api/v1{path}", self.url),
            headers: vec![
                ("authorization", format!("token {}", self.token)),
                ("content-type", "application/json".to_string()),
                ("user-agent", "chappe-bus".to_string()),
            ],
            body,
        })
    }

    fn list(&self, path: &str) -> Result<Vec<Value>, String> {
        let response = self.send("GET", path, None)?;
        if response.status != 200 {
            return Err(format!("GET {path}: status {}", response.status));
        }
        serde_json::from_str(&response.body).map_err(|_| format!("GET {path}: not a list"))
    }
}

/// A successful answer, or the error it is.
fn success(method: &str, path: &str, r: Response) -> Result<(), String> {
    match r.status {
        200..300 => Ok(()),
        status => Err(format!("{method} {path}: status {status}")),
    }
}

impl Gitea {
    /// The ids of the webhooks of `repo` that point at us.
    fn ours(&self, repo: &RepoInfo) -> Result<Vec<i64>, String> {
        Ok(self
            .list(&format!("/repos/{}/hooks?limit=50", repo.full_name))?
            .iter()
            .filter(|h| h["config"]["url"].as_str() == Some(self.hook_url.as_str()))
            .filter_map(|h| h["id"].as_i64())
            .collect())
    }

    fn create_hook(&self, repo: &RepoInfo) -> Result<(), String> {
        let hooks = format!("/repos/{}/hooks", repo.full_name);
        let body = json!({
            "type": "gitea",
            "active": true,
            "events": EVENTS,
            "config": {"url": self.hook_url, "content_type": "json", "secret": self.secret},
        });
        let answer = self.send("POST", &hooks, Some(body.to_string()))?;
        success("POST", &hooks, answer)
    }

    fn delete_hooks(&self, repo: &RepoInfo, ids: &[i64]) -> Result<(), String> {
        for id in ids {
            let path = format!("/repos/{}/hooks/{id}", repo.full_name);
            let answer = self.send("DELETE", &path, None)?;
            success("DELETE", &path, answer)?;
        }
        Ok(())
    }
}

impl RepoHost for Gitea {
    fn forge(&self) -> &'static str {
        "gitea"
    }

    fn repositories(&self) -> Result<Vec<RepoInfo>, String> {
        let mut out = Vec::new();
        for page in 1..=MAX_PAGES {
            let items = self.list(&format!("/user/repos?limit=50&page={page}"))?;
            if items.is_empty() {
                return Ok(out);
            }
            out.extend(items.iter().filter_map(|r| {
                Some(RepoInfo {
                    full_name: r["full_name"].as_str()?.to_string(),
                    default_branch: r["default_branch"].as_str().unwrap_or("main").to_string(),
                    admin: r["permissions"]["admin"].as_bool() == Some(true),
                    archived: r["archived"].as_bool() == Some(true),
                })
            }));
        }
        Err(format!("more than {MAX_PAGES} pages of repositories"))
    }

    fn file(&self, repo: &RepoInfo, path: &str) -> Result<Option<String>, String> {
        let url = format!(
            "/repos/{}/raw/{path}?ref={}",
            repo.full_name,
            super::query_value(&repo.default_branch)
        );
        let response = self.send("GET", &url, None)?;
        match response.status {
            200 => Ok(Some(response.body)),
            404 => Ok(None),
            status => Err(format!("GET {url}: status {status}")),
        }
    }

    fn renew(&self, repo: &RepoInfo, apply: bool) -> Result<Option<String>, String> {
        let ours = self.ours(repo)?;
        if ours.is_empty() {
            return Ok(None);
        }
        if apply {
            // The new one first: the old one signs with the old secret and is refused anyway,
            // so nothing comes twice and nothing is lost in between.
            self.create_hook(repo)?;
            self.delete_hooks(repo, &ours)?;
        }
        Ok(Some("renew webhook".into()))
    }

    fn hook(&self, repo: &RepoInfo, wanted: bool, apply: bool) -> Result<Option<String>, String> {
        let ours = self.ours(repo)?;
        match (wanted, ours.is_empty()) {
            (true, true) => {
                if apply {
                    self.create_hook(repo)?;
                }
                Ok(Some("create webhook".into()))
            }
            (false, false) => {
                if apply {
                    self.delete_hooks(repo, &ours)?;
                }
                Ok(Some("delete webhook".into()))
            }
            _ => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests;
