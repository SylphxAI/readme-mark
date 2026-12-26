//! Axum adapter for the Sylphx Hosting public-static contract.
#![forbid(unsafe_code)]

use axum::{
    extract::Request,
    http::{header, HeaderValue, StatusCode},
    middleware::{from_fn, map_response, Next},
    response::Response,
    routing::MethodRouter,
    Router,
};
use std::path::Path;
use tower_http::services::ServeDir;

/// Mount as `.fallback_service(serve_dir("public", miss))`. Only use a
/// directory of invariant public files. Do not wrap in session middleware
/// which could personalize the response after the file service runs.
pub fn serve_dir(root: impl AsRef<Path>, miss: MethodRouter) -> Router {
    // A dynamic miss can itself return 200. Track provenance, not URL shape.
    let miss = miss.layer(map_response(|mut res: Response| async move {
        res.extensions_mut().insert(Miss);
        res
    }));
    Router::new()
        .fallback_service(ServeDir::new(root).fallback(miss))
        .layer(from_fn(cache_files))
}

#[derive(Clone)]
struct Miss;

async fn cache_files(req: Request, next: Next) -> Response {
    let private = [
        "cookie",
        "authorization",
        "proxy-authorization",
        "sec-gpc",
        "k-network-probe",
    ]
    .iter()
    .any(|name| req.headers().contains_key(*name));
    let plain = req.uri().query().is_none();
    let mut res = next.run(req).await;
    if private || res.headers().contains_key(header::SET_COOKIE) {
        let h = res.headers_mut();
        h.remove("cdn-cache-control");
        h.remove("cloudflare-cdn-cache-control");
        h.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        );
    } else if res.extensions_mut().remove::<Miss>().is_none() {
        // ServeDir only answers GET/HEAD with a 200. Never promote partial
        // responses, redirects, failures or dynamic fallback content.
        if plain && res.status() == StatusCode::OK {
            let h = res.headers_mut();
            h.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static(
                    "public, max-age=0, s-maxage=300, stale-while-revalidate=600",
                ),
            );
            h.insert(
                "cdn-cache-control",
                HeaderValue::from_static("public, max-age=300, stale-while-revalidate=600"),
            );
            for field in ["Cookie", "Authorization", "Sec-GPC"] {
                h.append(header::VARY, HeaderValue::from_static(field));
            }
        } else {
            res.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, no-store"),
            );
        }
    }
    res
}
