//! Only named, validated display preferences can be set. These forms never
//! modify a user, extend a session or accept a destination URL.
use super::*;
use ::cookie::{Cookie, SameSite, time::Duration};
use axum::{
    Form,
    extract::State,
    http::{HeaderValue, StatusCode},
    response::{IntoResponse, Redirect, Response},
};
use ultros_api_types::world_helper::WorldHelper;

type Fields = BTreeMap<String, String>;
type Change = (&'static str, String, SameSite);

pub(crate) fn from_site(headers: &HeaderMap) -> Option<bool> {
    // A native form supplies Fetch Metadata or Origin. Reject cross-site
    // and same-site sibling origins even when no session cookies are sent.
    let fetch = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok());
    if fetch.is_some_and(|site| site != "same-origin") {
        return None;
    }
    let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    if fetch == Some("same-origin") {
        return Some(origin.is_none_or(|o| !o.starts_with("http://")));
    }
    let expected = url::Url::parse(&std::env::var("HOSTNAME").ok()?).ok()?;
    (origin? == expected.origin().ascii_serialization()).then_some(expected.scheme() == "https")
}

fn changes(fields: &Fields, worlds: &WorldHelper) -> Option<(&'static str, Vec<Change>)> {
    let get = |key: &str| fields.get(key).map(String::as_str);
    let mut changes = Vec::new();
    let mut set = |key, value: String| changes.push((key, value, SameSite::Lax));
    let destination = match get("section")? {
        section @ ("worlds" | "welcome") => {
            let home = get("home")?;
            if home.is_empty() {
                if section == "welcome" {
                    return None;
                }
                set("HOME_WORLD", String::new());
            } else {
                let name = &worlds.lookup_world_by_name(home)?.as_world()?.name;
                set("HOME_WORLD", name.clone());
            }
            let locale = get("language")?;
            if !language_options().any(|(code, _, _)| code == locale) {
                return None;
            }
            set("i18n_pref_locale", locale.to_owned());
            let zone = get("zone")?;
            let zone = if zone.is_empty() {
                String::new()
            } else {
                worlds.lookup_world_by_name(zone)?.get_name().to_owned()
            };
            changes.push(("PRICE_ZONE", zone, SameSite::Strict));
            if section == "welcome" {
                "/"
            } else {
                "/settings?saved=worlds#worlds"
            }
        }
        "levels" => {
            let level = |name: &str| {
                get(name)?
                    .parse::<i32>()
                    .ok()
                    .filter(|value| (0..=100).contains(value))
            };
            let levels = CrafterLevels {
                carpenter: level("carpenter")?,
                blacksmith: level("blacksmith")?,
                armorer: level("armorer")?,
                goldsmith: level("goldsmith")?,
                leatherworker: level("leatherworker")?,
                weaver: level("weaver")?,
                alchemist: level("alchemist")?,
                culinarian: level("culinarian")?,
            };
            set("CRAFTER_LEVELS", levels.to_string());
            "/settings?saved=levels#levels"
        }
        "appearance" => {
            let mode = get("mode")?;
            let palette = get("palette")?;
            if !matches!(mode, "dark" | "light" | "system")
                || !ThemePalette::ALL.iter().any(|p| p.as_str() == palette)
            {
                return None;
            }
            set("theme_mode", mode.to_owned());
            set("theme_palette", palette.to_owned());
            "/settings?saved=appearance#appearance"
        }
        "ads" => {
            set(
                "HIDE_ADS",
                match get("hidden") {
                    Some("true") => "true".to_owned(),
                    Some("false") => String::new(),
                    _ => return None,
                },
            );
            "/settings?saved=ads#ads"
        }
        "plugin" => {
            set(
                DALAMUD_COOKIE,
                get("enabled")?.parse::<bool>().ok()?.to_string(),
            );
            "/settings?saved=plugin#labs"
        }
        choice @ ("classic" | "topcoat") => {
            set(
                "TOPCOAT",
                if choice == "topcoat" { "1" } else { "0" }.into(),
            );
            "/settings#labs"
        }
        _ => return None,
    };
    Some((destination, changes))
}

fn allowed(rollout: Rollout, headers: &HeaderMap, fields: &Fields) -> bool {
    // Switching is idempotent so an old tab can still leave after another
    // tab switched. All other preferences require an opted-in browser.
    rollout != Rollout::Off
        && (matches!(
            fields.get("section").map(String::as_str),
            Some("topcoat" | "classic")
        ) || rollout.selected(headers))
}

fn return_lang(fields: &Fields) -> Option<Locale> {
    // A language change supersedes the visiting URL. Other forms, including
    // the renderer switch, carry the explicit override without saving it.
    let key = match fields.get("section")?.as_str() {
        "worlds" | "welcome" => "language",
        _ => "lang",
    };
    ultros_app::social_card::parse_locale(fields.get(key)?)
}

pub(crate) async fn update(
    State(worlds): State<std::sync::Arc<WorldHelper>>,
    headers: HeaderMap,
    Form(fields): Form<Fields>,
) -> Response {
    if !allowed(Rollout::configured(), &headers, &fields) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Some(secure) = from_site(&headers) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let Some((url, updates)) = changes(&fields, &worlds) else {
        let locale = return_lang(&fields)
            .unwrap_or_else(|| i18n::resolve_locale(&Query::default(), &headers, ""));
        let msg = if locale == Locale::en {
            "Check your preferences and try again. No changes were saved."
        } else {
            td_string!(locale, error)
        };
        return (StatusCode::BAD_REQUEST, msg).into_response();
    };
    let mut response = Redirect::to(&shell::nav_href(url, return_lang(&fields))).into_response();
    let choice = match fields.get("section").map(String::as_str) {
        Some("topcoat") => Some(rollout::Choice::Join),
        Some("classic") => Some(rollout::Choice::Leave),
        _ => None,
    };
    if let Some(choice) = choice {
        response.extensions_mut().insert(choice);
    }
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    for (key, value, same_site) in updates {
        let ttl = if value.is_empty() {
            Duration::ZERO
        } else {
            Duration::days(365)
        };
        let value = Cookie::build((key, value))
            .path("/")
            .same_site(same_site)
            .secure(secure)
            .max_age(ttl)
            .build()
            .encoded()
            .to_string();
        let Ok(cookie) = HeaderValue::from_str(&value) else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        response.headers_mut().append(header::SET_COOKIE, cookie);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labs_carries_only_the_explicit_locale_and_a_language_change_wins() {
        for section in ["topcoat", "classic"] {
            let mut fields = Fields::from([
                ("section".into(), section.into()),
                ("lang".into(), "tc".into()),
                ("redirect".into(), "https://example.org/".into()),
            ]);
            assert_eq!(
                shell::nav_href("/settings#labs", return_lang(&fields)),
                "/settings?lang=tc#labs"
            );
            fields.insert("lang".into(), "de&next=//example.org".into());
            assert_eq!(return_lang(&fields), None);
            fields.insert("section".into(), "worlds".into());
            fields.insert("lang".into(), "ja".into());
            fields.insert("language".into(), "en".into());
            assert_eq!(return_lang(&fields), Some(Locale::en));
        }
    }
    #[test]
    fn joining_labs_does_not_open_other_preference_writes() {
        let mut headers = HeaderMap::new();
        for section in ["topcoat", "classic", "plugin", "worlds", ""] {
            let fields = Fields::from([("section".into(), section.into())]);
            assert!(!allowed(Rollout::Off, &headers, &fields));
            assert_eq!(
                allowed(Rollout::Cookie, &headers, &fields),
                matches!(section, "classic" | "topcoat")
            );
        }
        headers.insert(header::COOKIE, HeaderValue::from_static("TOPCOAT=1"));
        let exit = Fields::from([("section".into(), "classic".into())]);
        assert!(!allowed(Rollout::Off, &headers, &exit));
        assert!(allowed(Rollout::Cookie, &headers, &exit));
        headers.insert(header::COOKIE, HeaderValue::from_static("TOPCOAT=0"));
        assert!(allowed(Rollout::Assigned, &headers, &exit));
        assert!(allowed(
            Rollout::Assigned,
            &headers,
            &Fields::from([("section".into(), "topcoat".into())])
        ));
    }

    #[test]
    fn browser_preference_writes_are_same_origin_only() {
        let mut headers = HeaderMap::new();
        assert_eq!(from_site(&headers), None);
        headers.insert(header::ORIGIN, "https://ultros.app".parse().unwrap());
        for source in ["cross-site", "same-site", "none"] {
            headers.insert("sec-fetch-site", source.parse().unwrap());
            assert_eq!(from_site(&headers), None);
        }
        headers.insert("sec-fetch-site", "same-origin".parse().unwrap());
        assert_eq!(from_site(&headers), Some(true));
        headers.insert(header::ORIGIN, "http://localhost:8080".parse().unwrap());
        assert_eq!(from_site(&headers), Some(false));
    }
}
