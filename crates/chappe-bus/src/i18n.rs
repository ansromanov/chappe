//! The language of the request being rendered. The older pages of the owner take their words
//! from here; the new ones carry a [`crate::dash`] frame. English unless a request asked for
//! Russian, so agents (`/v1`) and the logs stay English.

use axum::extract::{Request, State};
use axum::http::header;
use axum::middleware::Next;
use axum::response::Response;

use crate::dash::Language;
use crate::web::Shared;

tokio::task_local! {
    static RUSSIAN: bool;
}

/// Whether the page being rendered is in Russian.
pub fn ru() -> bool {
    RUSSIAN.try_with(|r| *r).unwrap_or(false)
}

/// The words in the language of the request.
pub fn t<'a>(en: &'a str, russian: &'a str) -> &'a str {
    if ru() { russian } else { en }
}

/// Whether `setting` and the `Accept-Language` of a request ask for Russian.
pub fn russian(setting: Language, accept: Option<&str>) -> bool {
    match setting {
        Language::En => false,
        Language::Ru => true,
        Language::Auto => accept.is_some_and(|a| {
            a.split(',')
                .next()
                .is_some_and(|first| first.trim().to_ascii_lowercase().starts_with("ru"))
        }),
    }
}

/// Renders the owner's pages in the viewer's language.
pub async fn language(State(state): State<Shared>, req: Request, next: Next) -> Response {
    let path = req.uri().path();
    // Agents, the forges and the JSON read English.
    if path.starts_with("/v1/") || path.starts_with("/hooks/") || path.ends_with(".json") {
        return next.run(req).await;
    }
    let accept = req
        .headers()
        .get(header::ACCEPT_LANGUAGE)
        .and_then(|h| h.to_str().ok());
    let chosen = russian(state.store.language(), accept);
    RUSSIAN.scope(chosen, next.run(req)).await
}
