//! HTTP response helpers for the mark surface.

use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

use crate::capabilities::mark::domain::hash;
use crate::capabilities::mark::domain::svg::{SVG_CACHE, SVG_EDGE_CACHE};

/// Cache directives are compile-time constants: an invalid header token fails
/// the build instead of panicking on a request path.
const CACHE_CONTROL: HeaderValue = HeaderValue::from_static(SVG_CACHE);
const EDGE_CACHE_CONTROL: HeaderValue = HeaderValue::from_static(SVG_EDGE_CACHE);

/// Live routes (ADR-0005, `MARK-CDN`): hours, not forever. Browsers keep a
/// card for 30 minutes, the edge for 4 hours; the edge may serve a stale copy
/// for a day while it revalidates and for a week while the origin errors.
const LIVE_CACHE: &str =
    "public, max-age=1800, s-maxage=14400, stale-while-revalidate=86400, stale-if-error=604800";
const LIVE_EDGE_CACHE: &str =
    "public, s-maxage=14400, stale-while-revalidate=86400, stale-if-error=604800";
/// A fallback card (upstream failed, nothing cached, or subject not found)
/// must be replaced soon: five minutes everywhere.
const FALLBACK_CACHE: &str = "public, max-age=300, s-maxage=300";

/// How long an SVG body may be reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CachePolicy {
    /// Static marks: a pure function of the URL, cached for a year.
    Immutable,
    /// Live cards and badges rendered from upstream data.
    Live,
    /// Live stand-in when there is no data to render.
    Fallback,
    /// Live data its owner updates often (a user's `endpoint` JSON): minutes.
    Short,
}

impl CachePolicy {
    fn directives(self) -> (HeaderValue, HeaderValue) {
        match self {
            Self::Immutable => (CACHE_CONTROL, EDGE_CACHE_CONTROL),
            Self::Live => (
                HeaderValue::from_static(LIVE_CACHE),
                HeaderValue::from_static(LIVE_EDGE_CACHE),
            ),
            Self::Fallback | Self::Short => (
                HeaderValue::from_static(FALLBACK_CACHE),
                HeaderValue::from_static(FALLBACK_CACHE),
            ),
        }
    }
}

pub(crate) fn parse_bool(v: Option<&str>, default: bool) -> bool {
    match v {
        None => default,
        Some(s) => matches!(s.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"),
    }
}

pub(crate) fn decode_text(s: String) -> String {
    let decoded = urlencoding::decode(&s).map(|c| c.into_owned()).unwrap_or(s);
    decoded.replace("-nl-", "\n")
}

/// The raw `If-None-Match` request header, if any.
pub(crate) fn if_none_match(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
}

/// Stable strong ETag for byte-identical SVG URLs (FNV-1a/64 over the bytes).
///
/// std `DefaultHasher` is explicitly unstable across releases, so ETags use
/// [`hash::fnv1a_64`] — deterministic across processes and deploys for
/// identical bytes, with no new dependency. The tag changes iff the bytes
/// change, which is exactly the immutable-by-URL contract (query-pinned
/// content).
///
/// The emitted tag is always `"` + 16 lowercase hex digits + `"`, so the header
/// conversion below cannot fail for any input.
pub(crate) fn etag_header_bytes(bytes: &[u8]) -> HeaderValue {
    let h = hash::fnv1a_64(bytes);
    let tag = format!("\"{h:016x}\"");
    HeaderValue::from_str(&tag).expect("hex digest tag is a valid header value")
}

pub(crate) fn etag_header(svg: &str) -> HeaderValue {
    etag_header_bytes(svg.as_bytes())
}

fn cache_headers(headers: &mut HeaderMap, etag: &HeaderValue, policy: CachePolicy) {
    let (browser, edge) = policy.directives();
    headers.insert(header::CACHE_CONTROL, browser);
    // Explicit edge TTL: Cloudflare honors Cloudflare-CDN-Cache-Control >
    // CDN-Cache-Control > Cache-Control for edge. Origin headers are this
    // product's write; they cannot flip cf-cache-status on dest extensionless
    // `/api/v1/mark*` + `/badge/*`. Live edge HIT is Apps (SaaS Custom
    // Hostname + Cache Rule keyed on the full query string). The edge
    // directive must be present so that rule has TTL to honor.
    headers.insert(
        header::HeaderName::from_static("cdn-cache-control"),
        edge.clone(),
    );
    headers.insert(
        header::HeaderName::from_static("cloudflare-cdn-cache-control"),
        edge,
    );
    headers.insert(header::ETAG, etag.clone());
}

/// Shared origin floor, including redirects, static files and errors. Pages
/// provide their own CSP; never replace it on conditional responses.
pub(super) async fn protect(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(
        header::STRICT_TRANSPORT_SECURITY,
        HeaderValue::from_static("max-age=31536000; includeSubDomains"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    if headers
        .get(header::CONTENT_TYPE)
        .is_some_and(|v| v.as_bytes().starts_with(b"image/"))
    {
        image_headers(headers);
    }
    response
}

fn image_headers(headers: &mut HeaderMap) {
    headers.insert(
        header::HeaderName::from_static("access-control-allow-origin"),
        HeaderValue::from_static("*"),
    );
    headers.insert(
        header::HeaderName::from_static("cross-origin-resource-policy"),
        HeaderValue::from_static("cross-origin"),
    );
    // Defense-in-depth: SVG is served as a navigable document on a public
    // first-party origin. Inputs are validated/escaped; CSP blocks script
    // execution even if a future render bug slips an attribute through.
    // `img-src data:` lets a validated base64 badge logo paint when the SVG
    // is opened directly (image-mode SVG never runs script).
    headers.insert(
        header::HeaderName::from_static("content-security-policy"),
        HeaderValue::from_static(
            "default-src 'none'; img-src data:; style-src 'unsafe-inline'; script-src 'none'; object-src 'none'; base-uri 'none'",
        ),
    );
}

/// Returns true when `If-None-Match` matches `etag` (exact, weak, or `*`).
pub(crate) fn etag_matches(if_none_match: Option<&str>, etag: &HeaderValue) -> bool {
    let Some(mut rest) = if_none_match.map(|s| s.trim_matches([' ', '\t'])) else {
        return false;
    };
    if rest == "*" {
        return true;
    }
    let want = etag.to_str().unwrap_or_default();
    let mut matched = false;
    // RFC 9110 sections 8.8.3 and 13.1.2: commas are legal inside an opaque
    // tag. Only a comma outside quotes separates validators. Invalid syntax
    // is ignored as a whole so it cannot suppress the image with a false 304.
    loop {
        rest = rest.trim_start_matches([' ', '\t']);
        if rest.is_empty() {
            return matched;
        }
        // HTTP lists allow empty elements (section 5.6.1).
        if let Some(tail) = rest.strip_prefix(',') {
            rest = tail;
            continue;
        }
        rest = rest.strip_prefix("W/").unwrap_or(rest);
        let Some(opaque) = rest.strip_prefix('"') else {
            return false;
        };
        let Some(end) = opaque.find('"') else {
            return false;
        };
        if !opaque[..end]
            .bytes()
            .all(|b| b == 0x21 || b >= 0x23 && b != 0x7f)
        {
            return false;
        }
        matched |= &rest[..end + 2] == want;
        rest = opaque[end + 1..].trim_start_matches([' ', '\t']);
        if rest.is_empty() {
            return matched;
        }
        let Some(tail) = rest.strip_prefix(',') else {
            return false;
        };
        rest = tail;
    }
}

/// SVG response with immutable long-cache + ETag + conditional-GET support.
///
/// `if_none_match` is the raw `If-None-Match` request header value, if any.
/// On match returns `304 Not Modified` with the same cache/ETag headers and
/// no body (HIT-equivalent verifiable without a CDN); otherwise `200` with
/// identical bytes. 304 preserves the image policy without a Content-Type.
///
/// Static SVG bodies are immutable by URL contract (`MARK-CDN`); live routes
/// use [`svg_response_cached`] with their own policy.
pub(crate) fn svg_response_conditional(svg: &str, if_none_match: Option<&str>) -> Response {
    svg_response_cached(svg, if_none_match, CachePolicy::Immutable)
}

/// SVG response under an explicit cache policy (live routes), with the same
/// ETag, `304`, and security headers as the static routes.
pub(crate) fn svg_response_cached(
    svg: &str,
    if_none_match: Option<&str>,
    policy: CachePolicy,
) -> Response {
    let etag = etag_header(svg);
    if etag_matches(if_none_match, &etag) {
        let mut headers = HeaderMap::new();
        cache_headers(&mut headers, &etag, policy);
        image_headers(&mut headers);
        return (StatusCode::NOT_MODIFIED, headers).into_response();
    }
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("image/svg+xml; charset=utf-8"),
    );
    cache_headers(&mut headers, &etag, policy);
    (headers, svg.to_string()).into_response()
}

// Render is total by construction (ADR-0003): every spec normalizes, nothing
// fails, so there is no error-SVG path and no clock sampling.

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn etag_header_is_a_quoted_hex_digest() {
        let tag = etag_header("<svg/>");
        let s = tag.to_str().expect("etag is ASCII by construction");
        assert!(s.starts_with('"') && s.ends_with('"'), "quoted: {s}");
        let hex = &s[1..s.len() - 1];
        assert_eq!(hex.len(), 16, "FNV-1a/64 is 16 hex digits: {s}");
        assert!(
            hex.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "lowercase hex only: {s}"
        );
        assert_eq!(tag, etag_header("<svg/>"), "same bytes, same tag");
        assert_ne!(
            tag,
            etag_header("<svg />"),
            "different bytes, different tag"
        );
    }

    #[test]
    fn etag_matches_exact_weak_and_star() {
        let tag = etag_header("<svg/>");
        let strong = tag.to_str().unwrap().to_string();
        let weak = format!("W/{}", strong);
        assert!(etag_matches(Some(&strong), &tag));
        assert!(etag_matches(Some(&weak), &tag));
        assert!(etag_matches(Some("*"), &tag));
        assert!(etag_matches(Some(&format!("{}, {}", weak, strong)), &tag));
        assert!(!etag_matches(Some("\"deadbeefdeadbeef\""), &tag));
        assert!(!etag_matches(None, &tag));
    }

    #[test]
    fn opaque_tags_keep_commas_and_backslashes() {
        let comma = HeaderValue::from_static("\"left,right\"");
        assert!(etag_matches(Some("\"left,right\""), &comma));
        assert!(etag_matches(Some("W/\"left,right\", \"other\""), &comma));
        assert!(!etag_matches(Some("\"left\", \"right\""), &comma));
        let slash = HeaderValue::from_static(r#""left\right""#);
        assert!(etag_matches(Some(r#"W/"left\right""#), &slash));
        assert!(!etag_matches(Some(r#""left\\right""#), &slash));
    }
}
