//! Keep non-canonical hostnames out of search indexes.
//!
//! The edge proxy routes `beta.ultros.app` and `www.ultros.app` to the same
//! web container as `ultros.app`, so without this layer every page is
//! crawlable on several hosts. The HTML `<link rel="canonical">` already
//! points at [`SITE_ORIGIN`](super::agent::SITE_ORIGIN), but canonical is
//! only a hint; `X-Robots-Tag: noindex` is a directive.
//!
//! `robots.txt` is deliberately left unchanged on those hosts. A crawler
//! that `Disallow: /` blocks never fetches the page, so it never sees the
//! noindex header and can still index the bare URL from inbound links.

use axum::{
    extract::Request,
    http::{HeaderName, HeaderValue, header},
    middleware::Next,
    response::Response,
};

const X_ROBOTS_TAG: &str = "x-robots-tag";

/// Axum middleware: stamp `X-Robots-Tag: noindex, nofollow` on every
/// response whose request was not addressed to the canonical host.
pub(crate) async fn noindex_non_canonical_host(req: Request, next: Next) -> Response {
    let canonical = is_canonical_host(request_host(&req));
    let mut response = next.run(req).await;
    if !canonical {
        response.headers_mut().insert(
            HeaderName::from_static(X_ROBOTS_TAG),
            HeaderValue::from_static("noindex, nofollow"),
        );
    }
    response
}

fn request_host(req: &Request) -> Option<&str> {
    req.headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        // HTTP/2 carries the host in `:authority`, which hyper puts on the URI.
        .or_else(|| req.uri().authority().map(|a| a.as_str()))
}

fn canonical_host() -> &'static str {
    super::agent::SITE_ORIGIN
        .trim_start_matches("https://")
        .trim_start_matches("http://")
}

/// A request with no host at all is not tagged: nothing public reaches the
/// app without one, so guessing would only affect internal probes.
fn is_canonical_host(host: Option<&str>) -> bool {
    let Some(host) = host.map(str::trim).filter(|h| !h.is_empty()) else {
        return true;
    };
    strip_port(host)
        .trim_end_matches('.')
        .eq_ignore_ascii_case(canonical_host())
}

fn strip_port(host: &str) -> &str {
    if let Some(rest) = host.strip_prefix('[') {
        // IPv6 literal: `[::1]:8080`
        return rest.split(']').next().unwrap_or(rest);
    }
    host.split(':').next().unwrap_or(host)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, body::Body, http::Request, routing::get};
    use tower::ServiceExt;

    #[test]
    fn canonical_host_matches_site_origin() {
        assert_eq!(canonical_host(), "ultros.app");
    }

    #[test]
    fn only_the_apex_is_canonical() {
        for host in ["ultros.app", "ULTROS.app", "ultros.app:443", "ultros.app."] {
            assert!(is_canonical_host(Some(host)), "{host}");
        }
        for host in [
            "beta.ultros.app",
            "www.ultros.app",
            "ultros.app.attacker.invalid",
            "localhost:8080",
            "[::1]:8080",
            "192.168.1.17:8080",
        ] {
            assert!(!is_canonical_host(Some(host)), "{host}");
        }
        assert!(is_canonical_host(None));
        assert!(is_canonical_host(Some("  ")));
    }

    async fn robots_header(host: Option<&str>, uri: &str) -> Option<String> {
        let app = Router::new()
            .route("/", get(|| async { "ok" }))
            .layer(axum::middleware::from_fn(noindex_non_canonical_host));
        let mut req = Request::builder().uri(uri);
        if let Some(host) = host {
            req = req.header(header::HOST, host);
        }
        let response = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
        response
            .headers()
            .get(X_ROBOTS_TAG)
            .map(|v| v.to_str().unwrap().to_owned())
    }

    #[tokio::test]
    async fn tags_beta_and_www_but_not_apex() {
        assert_eq!(
            robots_header(Some("beta.ultros.app"), "/").await.as_deref(),
            Some("noindex, nofollow")
        );
        assert_eq!(
            robots_header(Some("www.ultros.app"), "/").await.as_deref(),
            Some("noindex, nofollow")
        );
        assert_eq!(robots_header(Some("ultros.app"), "/").await, None);
    }

    #[tokio::test]
    async fn tags_not_found_responses_too() {
        assert_eq!(
            robots_header(Some("beta.ultros.app"), "/missing")
                .await
                .as_deref(),
            Some("noindex, nofollow")
        );
    }

    #[tokio::test]
    async fn falls_back_to_uri_authority() {
        assert_eq!(
            robots_header(None, "https://beta.ultros.app/")
                .await
                .as_deref(),
            Some("noindex, nofollow")
        );
        assert_eq!(robots_header(None, "https://ultros.app/").await, None);
    }
}
