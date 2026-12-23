//! A deliberate choice for this table overrides the old landing view only
//! in the beta. The cookie contains query parameters, never a destination.
//! Use the same redirect as the classic grid so the first server pass prices
//! only the requested view. Never replace an explicit shared URL.
use super::*;

// A classic grid cookie is scoped to a path prefix. The job gear pages
// and the currency directory share those prefixes but have no grid to
// restore. Preserve the original behavior when a reader opts out.
fn catalog_grid(tool: &str, path: &str) -> bool {
    let path = path.trim_end_matches('/');
    match tool {
        "items" => {
            path == "/items"
                || path
                    .strip_prefix("/items/category/")
                    .is_some_and(|slug| !slug.is_empty() && !slug.contains('/'))
        }
        "currency-exchange" => path
            .strip_prefix("/currency-exchange/")
            .is_some_and(|id| id.parse::<i32>().is_ok_and(|v| v > 0)),
        _ => false,
    }
}

pub(crate) fn redirect(
    uri: &Uri,
    headers: &HeaderMap,
    controller: Option<&crate::topcoat::rollout::Controller>,
) -> Option<String> {
    let tool = ultros_app::last_view::analyzer(uri.path())?;
    let treatment = controller.is_some_and(|c| c.restore_view(uri, headers));
    restore(
        tool,
        uri,
        headers,
        if treatment {
            Rollout::Assigned
        } else {
            Rollout::configured()
        },
    )
}

fn restore(tool: &str, uri: &Uri, headers: &HeaderMap, rollout: Rollout) -> Option<String> {
    // HTTP/2 permits split Cookie fields. Use all of them for both
    // renderers while borrowing the common single-header case.
    let mut values = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|c| c.to_str().ok());
    let mut cookies = std::borrow::Cow::Borrowed(values.next()?);
    for more in values {
        let joined = cookies.to_mut();
        joined.push_str("; ");
        joined.push_str(more);
    }
    if !cookies.contains("ultros_default_")
        && !cookies.contains("ultros_last_")
        && !cookies.contains("ultros_tc_view_")
    {
        return None;
    }
    let selected = rollout.selected(headers);
    if matches!(tool, "items" | "currency-exchange") && !catalog_grid(tool, uri.path()) && selected
    {
        return None;
    }
    if cookies.contains("ultros_tc_view_")
        && let Some(target) = preferred(tool, uri, headers, rollout)
    {
        return Some(target);
    }
    let target = ultros_app::last_view::cookie_redirect(
        uri.path(),
        uri.query().unwrap_or_default(),
        &cookies,
    )?;
    if selected && !accepts_legacy_redirect(tool, uri.path(), &target) {
        return None;
    }
    Some(target)
}

/// Classic scopes `ultros_last_items` to `Path=/items` and
/// `ultros_last_currency-exchange` to `Path=/currency-exchange`, so sibling
/// routes (`?search=`, `?show-non-market=`, `?market=`, `?currency=`) and
/// `?full=1` Classic-view visits can write params Topcoat's grid rejects.
/// Skip any legacy redirect whose target Topcoat would not render.
fn accepts_legacy_redirect(tool: &str, path: &str, target: &str) -> bool {
    let Ok(uri) = target.parse::<Uri>() else {
        return false;
    };
    let mut restored = Query::parse(&uri);
    if restored.0.contains_key("full") {
        return false;
    }
    if catalog_grid(tool, path) {
        return match tool {
            "items" => explorer::accepts_default(&restored),
            "currency-exchange" => exchange::accepts_default(&restored),
            _ => false,
        };
    }
    if !TOOLS.iter().any(|(key, _)| *key == tool) {
        return false;
    }
    let mut segments = path
        .strip_prefix('/')
        .unwrap_or_default()
        .trim_end_matches('/')
        .split('/')
        .skip(1);
    let path_world = segments.next().filter(|w| !w.is_empty());
    if segments.next().is_some() {
        return false;
    }
    flips::open_view(tool, &mut restored);
    if legacy::translate(tool, &mut restored, path_world).is_none() {
        return false;
    }
    let specs = columns::specs(&columns::menu(tool, &restored));
    let Some(view) = fields::Filters::read(&restored, &specs, &[]) else {
        return false;
    };
    view.problem.is_none() && supports(tool, &view.query)
}

fn preferred(tool: &str, uri: &Uri, headers: &HeaderMap, rollout: Rollout) -> Option<String> {
    if !rollout.selected(headers) {
        return None;
    }
    let catalog = catalog_grid(tool, uri.path());
    let path_world = if catalog {
        false
    } else {
        if !TOOLS.iter().any(|(key, _)| *key == tool) {
            return None;
        }
        let mut path = uri
            .path()
            .strip_prefix('/')?
            .trim_end_matches('/')
            .split('/')
            .skip(1);
        let world = path.next();
        if path.next().is_some()
            || world.is_some_and(|w| w.is_empty() || !w.bytes().all(|b| b.is_ascii_alphabetic()))
        {
            return None;
        }
        world.is_some()
    };
    let raw = cookie(headers, &format!("ultros_tc_view_{tool}"))?;
    if raw.len() > 3500 || raw.is_empty() {
        return None;
    }
    let context = Query::parse(uri);
    if !context
        .0
        .keys()
        .all(|key| key == "lang" || key == "world" && !path_world)
    {
        return None;
    }

    let mut stored = Query::parse(&format!("/?{raw}").parse().ok()?);
    if stored.get("page") != "1"
        || ["lang", "world", "full"]
            .iter()
            .any(|k| stored.0.contains_key(*k))
    {
        return None;
    }
    let mut params = form_urlencoded::Serializer::new(String::new());
    params
        .extend_pairs(stored.0.iter())
        .extend_pairs(context.0.iter());
    if catalog {
        let valid = match tool {
            "items" => !stored.0.contains_key("category") && explorer::accepts_default(&stored),
            "currency-exchange" => {
                !stored.0.contains_key("currency_amount") && exchange::accepts_default(&stored)
            }
            _ => false,
        };
        return valid.then(|| format!("{}?{}", uri.path(), params.finish()));
    }
    legacy::translate(tool, &mut stored, None)?;
    let specs = columns::specs(&columns::menu(tool, &stored));
    let view = fields::Filters::read(&stored, &specs, &[])?;
    if view.problem.is_some() || !supports(tool, &view.query) {
        return None;
    }
    Some(format!("{}?{}", uri.path(), params.finish()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;
    fn beta(uri: &Uri, headers: &HeaderMap, rollout: Rollout) -> Option<String> {
        preferred(
            ultros_app::last_view::analyzer(uri.path())?,
            uri,
            headers,
            rollout,
        )
    }
    fn headers() -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE,HeaderValue::from_static("TOPCOAT=1; ultros_tc_view_vendor-sell=page%3D1%26profit%3D525%26q%3DIron%2BOre; ultros_default_vendor-sell=profit%3D999"));
        headers
    }
    #[test]
    fn follows_current_market_once_and_never_replaces_explicit_links() {
        let request = "/vendor-sell?world=Cactuar&lang=en".parse().unwrap();
        let headers = headers();
        assert_eq!(beta(&request, &headers, Rollout::Off), None);
        let dest = beta(&request, &headers, Rollout::Cookie).unwrap();
        let target = dest.parse().unwrap();
        let parsed = Query::parse(&target);
        assert_eq!(parsed.get("world"), "Cactuar");
        assert_eq!(parsed.get("q"), "Iron Ore");
        assert_eq!(parsed.get("profit"), "525");
        assert_eq!(parsed.get("lang"), "en");
        assert_eq!(beta(&target, &headers, Rollout::Cookie), None);
        let de_dest = beta(
            &"/vendor-sell/Faerie?lang=de".parse().unwrap(),
            &headers,
            Rollout::Cookie,
        )
        .unwrap();
        let de_parsed = Query::parse(&de_dest.parse().unwrap());
        assert_eq!(de_parsed.get("lang"), "de");
        assert_eq!(de_parsed.get("profit"), "525");
        for path in [
            "/vendor-sell?full=1",
            "/vendor-sell?profit=0",
            "/vendor-sell?v=1",
            "/vendor-sell?page=1",
            "/vendor-sell/a/b",
            "/vendor-resale",
            "/items",
            "//vendor-sell",
        ] {
            assert_eq!(
                beta(&path.parse().unwrap(), &headers, Rollout::Cookie),
                None,
                "{path}"
            );
        }
    }
    #[test]
    fn ignores_stale_incompatible_or_foreign_preferences() {
        let mut headers = headers();
        let uri = "/vendor-sell/Gilgamesh".parse().unwrap();
        // Regional IP headers stay eligible for Topcoat defaults now that all 7 locales render in Topcoat.
        headers.insert("cf-ipcountry", HeaderValue::from_static("JP"));
        assert!(beta(&uri, &headers, Rollout::Cookie).is_some());
        headers.remove("cf-ipcountry");
        for bad in [
            "https://example.org",
            "page=1&full=1",
            "page=1&lang=en",
            "page=1&unknown=1",
            "page=1&world=Faerie",
            "page=2",
            "q=test",
        ] {
            headers.insert(
                header::COOKIE,
                format!("TOPCOAT=1; ultros_tc_view_vendor-sell={bad}")
                    .parse()
                    .unwrap(),
            );
            assert_eq!(beta(&uri, &headers, Rollout::Cookie), None, "{bad}");
        }
    }

    #[test]
    fn catalog_defaults_follow_the_link_and_never_hijack_directory_or_gear_pages() {
        for (tool, path, other) in [
            ("items", "/items/category/48", "/items/jobset/SAM"),
            (
                "currency-exchange",
                "/currency-exchange/25",
                "/currency-exchange",
            ),
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(header::COOKIE, HeaderValue::from_static("TOPCOAT=1"));
            headers.append(
                header::COOKIE,
                format!(
                    "ultros_default_{tool}=window%3D7; ultros_tc_view_{tool}=page%3D1%26window%3D30"
                )
                .parse()
                .unwrap(),
            );
            let entry = format!("{path}?world=Cactuar&lang=en").parse().unwrap();
            let dest = restore(tool, &entry, &headers, Rollout::Cookie).unwrap();
            let target: Uri = dest.parse().unwrap();
            assert_eq!(target.path(), path);
            let parsed = Query::parse(&target);
            assert_eq!(parsed.get("world"), "Cactuar");
            assert_eq!(parsed.get("window"), "30");
            assert_eq!(restore(tool, &target, &headers, Rollout::Cookie), None);
            for query in ["?v=1", "?page=1", "?full=1"] {
                let uri = format!("{path}{query}").parse().unwrap();
                assert_eq!(restore(tool, &uri, &headers, Rollout::Cookie), None);
            }
            let uri = other.parse().unwrap();
            assert_eq!(restore(tool, &uri, &headers, Rollout::Cookie), None);
            let classic = restore(tool, &uri, &headers, Rollout::Off).unwrap();
            assert_eq!(Query::parse(&classic.parse().unwrap()).get("window"), "7");
        }
    }

    #[test]
    fn stale_or_contextual_catalog_preferences_are_ignored() {
        for (path, query) in [
            ("/items", "category=Metal"),
            ("/items", "min-ilvl=invalid"),
            ("/items", "sort=bogus"),
            ("/items", "unknown=x"),
            ("/currency-exchange/25", "currency_amount=200"),
            ("/currency-exchange/25", "show=bogus"),
            ("/currency-exchange/25", "window=3"),
        ] {
            let tool = ultros_app::last_view::analyzer(path).unwrap();
            let mut headers = HeaderMap::new();
            headers.insert(
                header::COOKIE,
                format!("TOPCOAT=1; ultros_tc_view_{tool}=page=1&{query}")
                    .parse()
                    .unwrap(),
            );
            assert_eq!(
                beta(&path.parse().unwrap(), &headers, Rollout::Cookie),
                None,
                "{query}"
            );
        }
    }

    #[test]
    fn poisoned_classic_item_cookies_do_not_redirect_topcoat() {
        let cookie_headers = |value: &str| {
            let encoded = cookie::Cookie::new("ultros_last_items", value)
                .encoded()
                .to_string();
            let mut headers = HeaderMap::new();
            headers.insert(
                header::COOKIE,
                format!("TOPCOAT=1; {encoded}").parse().unwrap(),
            );
            headers
        };
        for bad in [
            "?search=iron&v=1",
            "?show-non-market=true&v=1",
            "?market=Gilgamesh&v=1",
            "?full=1&v=1",
            "?sort=bogus&v=1",
            "?cols=unknown&v=1",
        ] {
            let headers = cookie_headers(bad);
            for path in ["/items", "/items/category/48"] {
                let uri: Uri = path.parse().unwrap();
                assert_eq!(
                    restore("items", &uri, &headers, Rollout::Cookie),
                    None,
                    "topcoat should ignore poisoned {bad} on {path}"
                );
                assert!(
                    restore("items", &uri, &headers, Rollout::Off).is_some(),
                    "classic should preserve {bad} on {path}"
                );
            }
        }
        let valid_gf = r#"?gf=%7B%22item%22%3A%7B%22op%22%3A%22contains%22%2C%22value%22%3A%22iron%22%7D%7D&v=1"#;
        for good in ["?q=iron&v=1", valid_gf] {
            let headers = cookie_headers(good);
            for path in ["/items", "/items/category/48"] {
                let uri: Uri = format!("{path}?world=Cactuar").parse().unwrap();
                let dest = restore("items", &uri, &headers, Rollout::Cookie)
                    .unwrap_or_else(|| panic!("expected redirect for {good} on {path}"));
                let parsed = Query::parse(&dest.parse().unwrap());
                assert_eq!(parsed.get("world"), "Cactuar");
                assert_eq!(parsed.get("v"), "1");
            }
        }
    }

    #[test]
    fn poisoned_classic_exchange_and_analyzer_cookies_do_not_redirect_topcoat() {
        let make = |name: &str, value: &str| {
            let encoded = cookie::Cookie::new(name.to_owned(), value.to_owned())
                .encoded()
                .to_string();
            let mut headers = HeaderMap::new();
            headers.insert(
                header::COOKIE,
                format!("TOPCOAT=1; {encoded}").parse().unwrap(),
            );
            headers
        };
        let exchange_uri: Uri = "/currency-exchange/25".parse().unwrap();
        for bad in [
            "?currency=scrip&v=1",
            "?currency_amount=abc&v=1",
            "?full=1&v=1",
        ] {
            let headers = make("ultros_last_currency-exchange", bad);
            assert_eq!(
                restore(
                    "currency-exchange",
                    &exchange_uri,
                    &headers,
                    Rollout::Cookie
                ),
                None,
                "{bad}"
            );
            assert!(
                restore("currency-exchange", &exchange_uri, &headers, Rollout::Off).is_some(),
                "classic should preserve {bad}"
            );
        }
        let good_exchange = make("ultros_last_currency-exchange", "?show=all&v=1");
        let dest = restore(
            "currency-exchange",
            &exchange_uri,
            &good_exchange,
            Rollout::Cookie,
        )
        .unwrap();
        assert_eq!(Query::parse(&dest.parse().unwrap()).get("show"), "all");

        let vendor_uri: Uri = "/vendor-sell/Gilgamesh".parse().unwrap();
        let full_cookie = make("ultros_last_vendor-sell", "?full=1&v=1");
        assert_eq!(
            restore("vendor-sell", &vendor_uri, &full_cookie, Rollout::Cookie),
            None
        );
        assert!(restore("vendor-sell", &vendor_uri, &full_cookie, Rollout::Off).is_some());

        let valid_analyzer = make("ultros_default_vendor-sell", "?profit=200&v=1");
        let dest = restore("vendor-sell", &vendor_uri, &valid_analyzer, Rollout::Cookie).unwrap();
        assert_eq!(Query::parse(&dest.parse().unwrap()).get("profit"), "200");

        // Non-English Topcoat visitors also skip poisoned Classic cookies (while Classic off keeps them).
        let german: Uri = "/items?lang=de".parse().unwrap();
        let search_cookie = make("ultros_last_items", "?search=iron&v=1");
        assert_eq!(
            restore("items", &german, &search_cookie, Rollout::Cookie),
            None
        );
        assert!(restore("items", &german, &search_cookie, Rollout::Off).is_some());
    }
}
