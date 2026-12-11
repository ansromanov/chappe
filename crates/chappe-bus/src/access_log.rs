//! A minimal access log on stderr: every webhook and every failed request, one line each.
//! Routine traffic (polls, pages, `/healthz`) is not logged. Only the method, the path
//! (never the query), the status and the time: no headers, no body, no token.

use std::time::Instant;

use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;

/// The line for one finished request, or none when it is routine.
pub(crate) fn line(method: &str, path: &str, status: u16, millis: u128) -> Option<String> {
    let path = path.split('?').next().unwrap_or(path);
    (path.starts_with("/hooks/") || status >= 400)
        .then(|| format!("chappe-bus: {method} {path} -> {status} ({millis} ms)"))
}

pub(crate) async fn access_log(req: Request, next: Next) -> Response {
    let method = req.method().to_string();
    let path = req.uri().path().to_string();
    let started = Instant::now();
    let res = next.run(req).await;
    if let Some(l) = line(
        &method,
        &path,
        res.status().as_u16(),
        started.elapsed().as_millis(),
    ) {
        eprintln!("{l}");
    }
    res
}

#[cfg(test)]
mod tests;
