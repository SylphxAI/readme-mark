use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::routing::get;
use http_body_util::BodyExt;
use mark::{app, AppState};
use tower::ServiceExt;

#[tokio::test]
async fn only_anonymous_files_opt_in() {
    let router = app(AppState::for_tests());
    for name in ["og.png", "robots.txt", "sitemap.xml"] {
        let uri = format!("/{name}");
        let request = || Request::get(&uri);
        let res = router
            .clone()
            .oneshot(request().body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            res.headers()[header::CACHE_CONTROL],
            "public, max-age=0, s-maxage=300, stale-while-revalidate=600"
        );
        assert_eq!(
            res.headers()["cdn-cache-control"],
            "public, max-age=300, stale-while-revalidate=600"
        );
        assert!(!res.headers().contains_key(header::SET_COOKIE));
        assert_eq!(
            res.into_body().collect().await.unwrap().to_bytes(),
            std::fs::read(format!("static/{name}")).unwrap()
        );
        for field in [
            "cookie",
            "authorization",
            "sec-gpc",
            "k-network-probe",
            "proxy-authorization",
        ] {
            let res = router
                .clone()
                .oneshot(request().header(field, "1").body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(res.headers()[header::CACHE_CONTROL], "private, no-store");
            assert!(!res.headers().contains_key("cdn-cache-control"));
        }
    }
}

#[tokio::test]
async fn dynamic_success_is_not_a_file_and_set_cookie_forces_no_store() {
    let miss = get(|uri: axum::http::Uri| async move {
        let mut res = axum::response::Response::new(Body::empty());
        if uri.path() == "/session" {
            for name in ["cdn-cache-control", "cloudflare-cdn-cache-control"] {
                res.headers_mut().insert(name, "public".parse().unwrap());
            }
            res.headers_mut()
                .insert(header::SET_COOKIE, "example=1".parse().unwrap());
        }
        res
    });
    let router = sylphx_public_static::serve_dir("static", miss);
    for path in ["/missing.png", "/session"] {
        let res = router
            .clone()
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let h = res.headers();
        if path == "/session" {
            assert_eq!(h[header::CACHE_CONTROL], "private, no-store");
            assert_eq!(h[header::SET_COOKIE], "example=1");
        } else {
            assert!(!h.contains_key(header::CACHE_CONTROL));
        }
        assert!(!h.contains_key("cdn-cache-control"));
        assert!(!h.contains_key("cloudflare-cdn-cache-control"));
    }
}
