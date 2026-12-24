//! Generator UI surface.

use axum::http::{header, HeaderMap, Uri};
use axum::response::{Html, IntoResponse, Response};
use serde::Serialize;

use super::pages::{page_csp, PreRenderedPages};
use crate::capabilities::mark::domain::recovery::parse_public_mark_url;

/// Fast path for `GET /` with no query string: serves boot-time pre-rendered
/// and pre-compressed HTML with strong `ETag` and `304 Not Modified` support.
pub(crate) fn index_page_static(pages: &PreRenderedPages, headers: &HeaderMap) -> Response {
    pages.index_default.serve_cached(headers)
}

/// Dynamic studio boot path for `GET /?<query>` (e.g. composer recovery links).
pub(crate) fn index_page_dynamic(pages: &PreRenderedPages, uri: &Uri) -> Response {
    let locator = match uri.query() {
        Some(q) => format!("{}?{q}", uri.path()),
        None => uri.path().to_string(),
    };
    let boot_json = match parse_public_mark_url(&locator) {
        Some(boot) => json_for_script(&boot),
        None => "null".to_string(),
    };
    let html = pages.render_index_with_boot(&boot_json);
    (
        [(header::CONTENT_SECURITY_POLICY, page_csp(&html))],
        Html(html),
    )
        .into_response()
}

fn json_for_script(value: &impl Serialize) -> String {
    let json = serde_json::to_string(value).unwrap_or_else(|_| "null".into());
    json.replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}
