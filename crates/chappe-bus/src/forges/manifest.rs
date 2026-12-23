//! `chappe-bus github-app create`: the manifest flow. A page on this machine sends the manifest
//! to GitHub, the owner confirms there once, and GitHub comes back with a code that is exchanged
//! for the App's key and secret, which go to files.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::html::escape;
use crate::http::{HttpClient, Request};

/// The App: read only, one webhook for every repository it is installed in.
pub fn manifest(name: &str, hooks_url: &str, redirect: &str) -> Value {
    let hooks_url = hooks_url.trim_end_matches('/');
    json!({
        "name": name,
        // The page GitHub shows for the App: the service's own address.
        "url": hooks_url,
        "hook_attributes": {"url": format!("{hooks_url}/hooks/github"), "active": true},
        "redirect_url": redirect,
        "public": false,
        "default_permissions": {"metadata": "read", "contents": "read", "pull_requests": "read",
                                "checks": "read", "actions": "read", "issues": "read"},
        "default_events": ["issue_comment", "issues", "pull_request", "release", "workflow_run"],
    })
}

/// One run of the manifest flow.
pub struct Flow {
    pub manifest: Value,
    /// The page of the forge the manifest is sent to.
    pub action: String,
    pub api: String,
    pub state: String,
    /// Where `app-id`, `private-key.pem` and `webhook-secret` are written.
    pub dir: PathBuf,
    pub http: Box<dyn HttpClient>,
    /// Told once, when the files are written.
    pub done: tokio::sync::mpsc::Sender<Result<(), String>>,
}

pub fn router(flow: Flow) -> Router {
    Router::new()
        .route("/", get(start))
        .route("/created", get(created))
        .with_state(Arc::new(flow))
}

async fn start(State(flow): State<Arc<Flow>>) -> Html<String> {
    Html(format!(
        "<!doctype html><meta charset=\"utf-8\"><title>Create the GitHub App</title>\
         <form method=\"post\" action=\"{}?state={}\">\
         <input type=\"hidden\" name=\"manifest\" value=\"{}\">\
         <p>GitHub will show what the App may read; confirm there.</p>\
         <button>Continue to GitHub</button></form>",
        escape(&flow.action),
        escape(&flow.state),
        escape(&flow.manifest.to_string()),
    ))
}

#[derive(Deserialize)]
struct Created {
    code: String,
    state: String,
}

async fn created(State(flow): State<Arc<Flow>>, Query(q): Query<Created>) -> Response {
    let code_ok = !q.code.is_empty()
        && q.code
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if q.state != flow.state || !code_ok {
        return (StatusCode::BAD_REQUEST, "not the flow this command started").into_response();
    }
    match convert(&flow, &q.code) {
        Ok(app_url) => {
            let _ = flow.done.try_send(Ok(()));
            Html(format!(
                "<!doctype html><meta charset=\"utf-8\"><p>The App is created. \
                 <a href=\"{0}/installations/new\">Install it</a>: {0}/installations/new</p>",
                escape(&app_url)
            ))
            .into_response()
        }
        Err(e) => {
            let _ = flow.done.try_send(Err(e.clone()));
            (StatusCode::INTERNAL_SERVER_ERROR, e).into_response()
        }
    }
}

/// Exchanges the code for the App and writes its files. Returns the App's page. No error
/// quotes what GitHub sent.
fn convert(flow: &Flow, code: &str) -> Result<String, String> {
    let names = ["app-id", "private-key.pem", "webhook-secret"];
    if let Some(name) = names.iter().find(|n| flow.dir.join(n).exists()) {
        return Err(format!(
            "{} exists already and is not overwritten",
            flow.dir.join(name).display()
        ));
    }
    let url = format!("{}/app-manifests/{code}/conversions", flow.api);
    let response = flow.http.send(&Request {
        method: "POST",
        url,
        headers: vec![
            ("accept", "application/vnd.github+json".to_string()),
            ("user-agent", "chappe-bus".to_string()),
        ],
        body: None,
    })?;
    if response.status != 201 {
        return Err(format!("GitHub answered {}", response.status));
    }
    let app: Value = serde_json::from_str(&response.body).map_err(|_| "not JSON".to_string())?;
    let field = |name: &str| {
        app[name]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| format!("GitHub sent no {name}"))
    };
    let id = app["id"].as_i64().ok_or("GitHub sent no id")?.to_string();
    let values = [id, field("pem")?, field("webhook_secret")?];
    create_private_dir(&flow.dir)?;
    for (name, value) in names.iter().zip(values) {
        write_private(&flow.dir.join(name), &value)?;
    }
    Ok(app["html_url"].as_str().unwrap_or_default().to_string())
}

fn create_private_dir(dir: &Path) -> Result<(), String> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))
}

/// A new file only its owner reads.
fn write_private(path: &Path, value: &str) -> Result<(), String> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .and_then(|mut f| f.write_all(value.as_bytes()))
        .map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests;
