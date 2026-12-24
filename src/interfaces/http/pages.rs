//! Compile-time embedded, boot-time pre-rendered and pre-compressed HTML pages.
//!
//! Zero blocking filesystem reads or template scans run on the Tokio request path.

use std::collections::HashMap;
use std::io::Write;
use std::sync::{Arc, OnceLock, RwLock};

use axum::body::Body;
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::{engine::general_purpose::STANDARD, Engine};
use bytes::Bytes;
use flate2::write::GzEncoder;
use flate2::Compression;
use ring::digest::{digest, SHA256};

use super::response::{etag_header_bytes, etag_matches, if_none_match};

const FOOTER: &str = include_str!("footer.html");
const RAW_INDEX: &str = include_str!("../../../templates/index.html");
const RAW_DOCS: &str = include_str!("../../../templates/docs.html");
const RAW_LEGAL_PRIVACY: &str = include_str!("../../../templates/legal-privacy.html");
const RAW_LEGAL_TERMS: &str = include_str!("../../../templates/legal-terms.html");
const RAW_LEGAL_AUP: &str = include_str!("../../../templates/legal-acceptable-use.html");
const RAW_NOT_FOUND: &str = include_str!("../../../templates/404.html");

const PAGE_CACHE_CONTROL: &str = "public, max-age=300, s-maxage=3600, stale-while-revalidate=86400";
const PAGE_CDN_CACHE_CONTROL: &str = "public, max-age=3600, stale-while-revalidate=86400";
const HTML_CONTENT_TYPE: HeaderValue = HeaderValue::from_static("text/html; charset=utf-8");
const VARY_ACCEPT_ENCODING: HeaderValue = HeaderValue::from_static("Accept-Encoding");

// Allow only the studio's exact inline program, including the escaped boot
// JSON. Hash the uncompressed page once at boot (or per recovery link).
pub(super) fn page_csp(html: &str) -> HeaderValue {
    let script = html
        .split_once("<script>")
        .and_then(|(_, s)| s.split_once("</script>"));
    let source = match script {
        Some((js, _)) => format!(
            "'sha256-{}'",
            STANDARD.encode(digest(&SHA256, js.as_bytes()))
        ),
        None => "'none'".to_string(),
    };
    HeaderValue::from_str(&format!(
        "default-src 'none'; script-src {source}; style-src 'self' 'unsafe-inline'; \
         img-src 'self' https://mark.sylphx.com; connect-src 'self' https://mark.sylphx.com; \
         object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'"
    ))
    .expect("base64 digest is header safe")
}

/// Content-coding negotiated from `Accept-Encoding`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Encoding {
    Br,
    Gzip,
    Identity,
}

impl Encoding {
    /// RFC 9110 §12.5.3 negotiation preferring `br` > `gzip` > `identity`
    /// while honoring explicit q-values (`q=0` rejects an encoding).
    pub(crate) fn negotiate(headers: &HeaderMap) -> Self {
        let mut br_q: Option<f32> = None;
        let mut gzip_q: Option<f32> = None;
        let mut star_q: Option<f32> = None;

        for raw in headers
            .get_all(header::ACCEPT_ENCODING)
            .iter()
            .filter_map(|v| v.to_str().ok())
        {
            for item in raw.split(',') {
                let mut parts = item.split(';');
                let coding = parts.next().unwrap_or("").trim().to_ascii_lowercase();
                if coding.is_empty() {
                    continue;
                }
                let mut q = 1.0_f32;
                for param in parts {
                    if let Some(val) = param.trim().strip_prefix("q=") {
                        if let Ok(parsed) = val.trim().parse::<f32>() {
                            if parsed.is_finite() {
                                q = parsed.clamp(0.0, 1.0);
                            }
                        }
                    }
                }
                match coding.as_str() {
                    "br" => br_q = Some(br_q.map_or(q, |prev| prev.max(q))),
                    "gzip" | "x-gzip" => gzip_q = Some(gzip_q.map_or(q, |prev| prev.max(q))),
                    "*" => star_q = Some(star_q.map_or(q, |prev| prev.max(q))),
                    _ => {}
                }
            }
        }

        let br = br_q.unwrap_or_else(|| star_q.unwrap_or(0.0));
        let gzip = gzip_q.unwrap_or_else(|| star_q.unwrap_or(0.0));

        if br > 0.0 && br >= gzip {
            Self::Br
        } else if gzip > 0.0 {
            Self::Gzip
        } else {
            Self::Identity
        }
    }
}

/// One static HTML page pre-compressed in all wire encodings with strong ETags.
pub(crate) struct PreRenderedPage {
    csp: HeaderValue,
    identity: Bytes,
    gzip: Bytes,
    br: Bytes,
    etag_identity: HeaderValue,
    etag_gzip: HeaderValue,
    etag_br: HeaderValue,
}

impl PreRenderedPage {
    fn from_html(html: String) -> Self {
        let csp = page_csp(&html);
        let raw = html.into_bytes();
        let gzip_bytes = compress_gzip(&raw);
        let br_bytes = compress_brotli(&raw);

        let etag_identity = etag_header_bytes(&raw);
        let etag_gzip = etag_header_bytes(&gzip_bytes);
        let etag_br = etag_header_bytes(&br_bytes);

        Self {
            csp,
            identity: Bytes::from(raw),
            gzip: Bytes::from(gzip_bytes),
            br: Bytes::from(br_bytes),
            etag_identity,
            etag_gzip,
            etag_br,
        }
    }

    fn select(&self, encoding: Encoding) -> (&Bytes, &HeaderValue, Option<HeaderValue>) {
        match encoding {
            Encoding::Br => (
                &self.br,
                &self.etag_br,
                Some(HeaderValue::from_static("br")),
            ),
            Encoding::Gzip => (
                &self.gzip,
                &self.etag_gzip,
                Some(HeaderValue::from_static("gzip")),
            ),
            Encoding::Identity => (&self.identity, &self.etag_identity, None),
        }
    }

    /// Serve as `200 OK` with edge cache headers, strong `ETag`, `Vary: Accept-Encoding`,
    /// and `304 Not Modified` on matching `If-None-Match`.
    pub(crate) fn serve_cached(&self, req_headers: &HeaderMap) -> Response {
        let encoding = Encoding::negotiate(req_headers);
        let (body, etag, content_encoding) = self.select(encoding);

        let mut headers = page_cache_headers();
        headers.insert(header::ETAG, etag.clone());
        headers.insert(header::VARY, VARY_ACCEPT_ENCODING);
        headers.insert(header::CONTENT_SECURITY_POLICY, self.csp.clone());

        if etag_matches(if_none_match(req_headers), etag) {
            return (StatusCode::NOT_MODIFIED, headers).into_response();
        }

        headers.insert(header::CONTENT_TYPE, HTML_CONTENT_TYPE);
        if let Some(ce) = content_encoding {
            headers.insert(header::CONTENT_ENCODING, ce);
        }
        (StatusCode::OK, headers, Body::from(body.clone())).into_response()
    }

    /// Serve as `404 Not Found` with pre-compressed body (never cached or 304).
    pub(crate) fn serve_not_found(&self, req_headers: &HeaderMap) -> Response {
        let encoding = Encoding::negotiate(req_headers);
        let (body, _etag, content_encoding) = self.select(encoding);

        let mut headers = HeaderMap::new();
        headers.insert(header::CONTENT_TYPE, HTML_CONTENT_TYPE);
        headers.insert(header::VARY, VARY_ACCEPT_ENCODING);
        headers.insert(header::CONTENT_SECURITY_POLICY, self.csp.clone());
        if let Some(ce) = content_encoding {
            headers.insert(header::CONTENT_ENCODING, ce);
        }
        (StatusCode::NOT_FOUND, headers, Body::from(body.clone())).into_response()
    }
}

/// All static HTML pages pre-rendered once for a given `public_base`.
pub(crate) struct PreRenderedPages {
    pub(crate) index_default: PreRenderedPage,
    pub(crate) index_prefix: String,
    pub(crate) index_suffix: String,
    pub(crate) docs: PreRenderedPage,
    pub(crate) legal_privacy: PreRenderedPage,
    pub(crate) legal_terms: PreRenderedPage,
    pub(crate) legal_acceptable_use: PreRenderedPage,
    pub(crate) not_found: PreRenderedPage,
}

impl PreRenderedPages {
    /// Returns the process-cached pre-rendered bundle for `public_base`,
    /// building and pre-compressing it once on first call (at server boot).
    pub(crate) fn for_base(public_base: &str) -> Arc<Self> {
        static CACHE: OnceLock<RwLock<HashMap<String, Arc<PreRenderedPages>>>> = OnceLock::new();
        let cache = CACHE.get_or_init(|| RwLock::new(HashMap::new()));
        if let Some(hit) = cache
            .read()
            .expect("pages cache read lock")
            .get(public_base)
            .cloned()
        {
            return hit;
        }
        let built = Arc::new(Self::build(public_base));
        let mut guard = cache.write().expect("pages cache write lock");
        Arc::clone(
            guard
                .entry(public_base.to_string())
                .or_insert_with(|| Arc::clone(&built)),
        )
    }

    fn build(public_base: &str) -> Self {
        let index_base = render_raw(RAW_INDEX, public_base);
        let (index_prefix, index_suffix) = match index_base.split_once("{{BOOT}}") {
            Some((prefix, suffix)) => (prefix.to_string(), suffix.to_string()),
            None => (index_base, String::new()),
        };
        let mut index_null = String::with_capacity(index_prefix.len() + 4 + index_suffix.len());
        index_null.push_str(&index_prefix);
        index_null.push_str("null");
        index_null.push_str(&index_suffix);

        Self {
            index_default: PreRenderedPage::from_html(index_null),
            index_prefix,
            index_suffix,
            docs: PreRenderedPage::from_html(render_raw(RAW_DOCS, public_base)),
            legal_privacy: PreRenderedPage::from_html(render_raw(RAW_LEGAL_PRIVACY, public_base)),
            legal_terms: PreRenderedPage::from_html(render_raw(RAW_LEGAL_TERMS, public_base)),
            legal_acceptable_use: PreRenderedPage::from_html(render_raw(
                RAW_LEGAL_AUP,
                public_base,
            )),
            not_found: PreRenderedPage::from_html(render_raw(RAW_NOT_FOUND, public_base)),
        }
    }

    /// Render the studio page with an injected boot JSON payload without touching disk
    /// or re-scanning `{{FOOTER}}`/`{{BASE}}`.
    pub(crate) fn render_index_with_boot(&self, boot_json: &str) -> String {
        let mut out = String::with_capacity(
            self.index_prefix.len() + boot_json.len() + self.index_suffix.len(),
        );
        out.push_str(&self.index_prefix);
        out.push_str(boot_json);
        out.push_str(&self.index_suffix);
        out
    }
}

fn render_raw(template: &str, public_base: &str) -> String {
    template
        .replace("{{FOOTER}}", FOOTER)
        .replace("{{BASE}}", public_base)
}

fn compress_gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::with_capacity(data.len() / 3), Compression::best());
    encoder
        .write_all(data)
        .expect("in-memory gzip write cannot fail");
    encoder.finish().expect("in-memory gzip finish cannot fail")
}

fn compress_brotli(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / 4);
    {
        let mut writer = brotli::CompressorWriter::new(&mut out, 4096, 6, 22);
        writer
            .write_all(data)
            .expect("in-memory brotli write cannot fail");
        writer.flush().expect("in-memory brotli flush cannot fail");
    }
    out
}

pub(crate) fn page_cache_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(PAGE_CACHE_CONTROL),
    );
    let edge = HeaderValue::from_static(PAGE_CDN_CACHE_CONTROL);
    headers.insert(HeaderName::from_static("cdn-cache-control"), edge.clone());
    headers.insert(
        HeaderName::from_static("cloudflare-cdn-cache-control"),
        edge,
    );
    headers
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accept_encoding(value: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_str(value).unwrap(),
        );
        h
    }

    #[test]
    fn negotiates_encoding_with_qvalues() {
        assert_eq!(Encoding::negotiate(&HeaderMap::new()), Encoding::Identity);
        assert_eq!(
            Encoding::negotiate(&accept_encoding("gzip, deflate, br")),
            Encoding::Br
        );
        assert_eq!(
            Encoding::negotiate(&accept_encoding("gzip, deflate")),
            Encoding::Gzip
        );
        assert_eq!(
            Encoding::negotiate(&accept_encoding("br;q=0, gzip")),
            Encoding::Gzip
        );
        assert_eq!(
            Encoding::negotiate(&accept_encoding("br;q=0.5, gzip;q=0.9")),
            Encoding::Gzip
        );
        assert_eq!(
            Encoding::negotiate(&accept_encoding("br;q=0, gzip;q=0")),
            Encoding::Identity
        );
        assert_eq!(Encoding::negotiate(&accept_encoding("*")), Encoding::Br);
    }

    #[test]
    fn pre_rendered_index_compresses_well() {
        let pages = PreRenderedPages::for_base("https://mark.sylphx.com");
        assert!(pages.index_default.identity.len() > 50_000);
        assert!(
            pages.index_default.br.len() < 20_000,
            "brotli index should be <20KB, got {}",
            pages.index_default.br.len()
        );
        assert!(
            pages.index_default.gzip.len() < 25_000,
            "gzip index should be <25KB, got {}",
            pages.index_default.gzip.len()
        );
        assert_ne!(
            pages.index_default.etag_identity,
            pages.index_default.etag_br
        );
        assert_ne!(pages.index_default.etag_gzip, pages.index_default.etag_br);
    }
}
