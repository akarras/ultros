//! Keep the site on one hostname in search indexes.
//!
//! The edge proxy routes `beta.ultros.app` and `www.ultros.app` to the same
//! web container as `ultros.app`, so without this layer every page is
//! crawlable on several hosts. The HTML `<link rel="canonical">` already
//! points at [`SITE_ORIGIN`](super::agent::SITE_ORIGIN), but canonical is
//! only a hint. `www` therefore redirects crawlers and new visitors to the same
//! page on the canonical host, and whatever is still answered elsewhere carries
//! `X-Robots-Tag: noindex`, which is a directive.
//!
//! `robots.txt` is deliberately left unchanged on those hosts. A crawler
//! that `Disallow: /` blocks never fetches the page, so it never sees the
//! noindex header and can still index the bare URL from inbound links.

use axum::{
    extract::Request,
    http::{HeaderName, HeaderValue, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};

const X_ROBOTS_TAG: &str = "x-robots-tag";

/// Axum middleware: redirect `www` pages to the canonical host, and stamp
/// `X-Robots-Tag: noindex, nofollow` on every other response whose request was
/// not addressed to it.
pub(crate) async fn canonicalize_host(req: Request, next: Next) -> Response {
    if let Some(location) = www_redirect(&req) {
        return (
            StatusCode::MOVED_PERMANENTLY,
            [
                (header::LOCATION, location),
                (header::VARY, HeaderValue::from_static("cookie")),
            ],
        )
            .into_response();
    }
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

/// Where a request to `www` belongs instead, if it may move.
///
/// Home world, sign-in and guest lists are stored per hostname, so anybody who
/// has been to `www` before (they send a cookie) stays there and keeps them. The
/// files and API calls of an open page stay too: a cross-origin redirect would
/// break them.
fn www_redirect(req: &Request) -> Option<HeaderValue> {
    let host = strip_port(request_host(req)?.trim()).trim_end_matches('.');
    let is_www = host.split_once('.').is_some_and(|(label, rest)| {
        label.eq_ignore_ascii_case("www") && rest.eq_ignore_ascii_case(canonical_host())
    });
    let headers = req.headers();
    let is_page = matches!(*req.method(), Method::GET | Method::HEAD)
        && !headers.contains_key(header::UPGRADE)
        && headers
            .get("sec-fetch-dest")
            .is_none_or(|dest| dest == "document")
        && !["/api/", "/pkg/", "/static/", "/robots.txt"]
            .iter()
            .any(|prefix| req.uri().path().starts_with(prefix));
    if !is_www || !is_page || headers.contains_key(header::COOKIE) {
        return None;
    }
    let path = req.uri().path_and_query().map_or("/", |path| path.as_str());
    HeaderValue::from_str(&format!("{}{path}", super::agent::SITE_ORIGIN)).ok()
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
            .layer(axum::middleware::from_fn(canonicalize_host));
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
    async fn tags_beta_but_not_apex() {
        assert_eq!(
            robots_header(Some("beta.ultros.app"), "/").await.as_deref(),
            Some("noindex, nofollow")
        );
        assert_eq!(robots_header(Some("ultros.app"), "/").await, None);
    }

    fn location(method: Method, uri: &str, headers: &[(&str, &str)]) -> Option<String> {
        let mut req = Request::builder().method(method).uri(uri);
        for (name, value) in headers {
            req = req.header(*name, *value);
        }
        www_redirect(&req.body(Body::empty()).unwrap())
            .map(|location| location.to_str().unwrap().to_owned())
    }

    #[test]
    fn www_pages_move_to_the_canonical_host() {
        const WWW: (&str, &str) = ("host", "www.ultros.app");
        let page = "/item/%E4%B8%AD%E5%9B%BD/5057?lang=ja";
        for headers in [
            &[WWW][..],
            &[("host", "WWW.ultros.app:443")],
            &[WWW, ("sec-fetch-dest", "document")],
        ] {
            assert_eq!(
                location(Method::GET, page, headers).as_deref(),
                Some("https://ultros.app/item/%E4%B8%AD%E5%9B%BD/5057?lang=ja"),
                "{headers:?}"
            );
        }
        // Only the path moves; it cannot pick another host.
        assert_eq!(
            location(Method::GET, "//attacker.invalid/", &[WWW]).as_deref(),
            Some("https://ultros.app//attacker.invalid/")
        );
    }

    #[test]
    fn www_visitors_with_saved_data_and_open_pages_stay() {
        const WWW: (&str, &str) = ("host", "www.ultros.app");
        for (method, uri, headers) in [
            (Method::GET, "/", &[WWW, ("cookie", "HOME_WORLD=Siren")][..]),
            (Method::GET, "/", &[WWW, ("upgrade", "websocket")]),
            (Method::GET, "/data/en", &[WWW, ("sec-fetch-dest", "empty")]),
            (Method::POST, "/", &[WWW]),
            (Method::GET, "/api/v1/world_data", &[WWW]),
            (Method::GET, "/pkg/ultros.js", &[WWW]),
            (Method::GET, "/static/logo.png", &[WWW]),
            (Method::GET, "/robots.txt", &[WWW]),
            (Method::GET, "/", &[("host", "ultros.app")]),
            (Method::GET, "/", &[("host", "beta.ultros.app")]),
            (Method::GET, "/", &[("host", "www.attacker.invalid")]),
        ] {
            assert_eq!(location(method, uri, headers), None, "{uri} {headers:?}");
        }
    }

    /// Answered on `www`, but still not for the index.
    #[tokio::test]
    async fn www_redirects_and_tags_the_rest() {
        assert_eq!(
            robots_header(Some("www.ultros.app"), "/robots.txt")
                .await
                .as_deref(),
            Some("noindex, nofollow")
        );
        assert_eq!(robots_header(Some("www.ultros.app"), "/").await, None);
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
