//! A single evergreen social preview for every route. This sits above Routes,
//! so nested page titles and async market data cannot add competing OG tags.

use crate::components::meta::MetaImage;
use crate::i18n::Locale;
use crate::social_card::{
    SocialCardContent, SocialCardKind, og_locale, parse_locale, social_card_content,
};
use leptos::prelude::*;
use leptos_i18n::Locale as _;
use leptos_meta::Meta;
use leptos_router::hooks::use_location;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

pub const SOCIAL_ORIGIN: &str = "https://ultros.app";
const URL_COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

pub fn social_image_url(locale: Locale, kind: &SocialCardKind, world: Option<&str>) -> String {
    format!("{SOCIAL_ORIGIN}{}", social_image_path(locale, kind, world))
}

pub(crate) fn social_image_path(
    locale: Locale,
    kind: &SocialCardKind,
    world: Option<&str>,
) -> String {
    let (kind_name, key) = kind.parts();
    let mut url = format!(
        "/social/v2/{}/{}/{}",
        locale.as_str(),
        kind_name,
        utf8_percent_encode(&key, URL_COMPONENT),
    );
    if matches!(kind, SocialCardKind::Item(_))
        && let Some(world) = world
    {
        url.push_str("?world=");
        url.push_str(&utf8_percent_encode(world, URL_COMPONENT).to_string());
    }
    url
}

/// Decode through the router's query parser so duplicate and escaped values
/// have the same interpretation during SSR and client-side navigation.
pub(crate) fn locale_from_query(query: &str) -> Option<Locale> {
    leptos_router::location::RequestUrl::new(&format!("/?{}", query.trim_start_matches('?')))
        .parse()
        .ok()?
        .search_params()
        .get_str("lang")
        .and_then(parse_locale)
}

/// Resolve an explicit share URL before AppInner constructs translated views.
/// Cookie and Accept-Language remain the provider's fallback for ordinary URLs.
pub(crate) fn request_locale() -> Option<Locale> {
    #[cfg(feature = "ssr")]
    {
        use_context::<axum::http::request::Parts>()
            .and_then(|parts| parts.uri.query().and_then(locale_from_query))
    }
    #[cfg(not(feature = "ssr"))]
    {
        web_sys::window()
            .and_then(|window| window.location().search().ok())
            .and_then(|search| locale_from_query(&search))
    }
}

/// World scope is part of an item's explicit path, never the visitor's cookie.
fn item_world(path: &str) -> Option<String> {
    let parts = path.trim_matches('/').split('/').collect::<Vec<_>>();
    match parts.as_slice() {
        ["item", world, _] => percent_encoding::percent_decode_str(world)
            .decode_utf8()
            .ok()
            .map(|world| world.into_owned()),
        _ => None,
    }
}

fn social_page_url(path: &str, locale: Locale, kind: &SocialCardKind) -> String {
    // A fallback card must not expose invite tokens, list ids or account paths.
    let path = if matches!(kind, SocialCardKind::Home) {
        "/"
    } else {
        path
    };
    format!("{SOCIAL_ORIGIN}{path}?lang={}", locale.as_str())
}

fn resolved_card(
    locale: Locale,
    kind: SocialCardKind,
    world: Option<&str>,
) -> (SocialCardKind, SocialCardContent) {
    match social_card_content(locale, &kind, world) {
        Some(content) => (kind, content),
        None => (
            SocialCardKind::Home,
            social_card_content(locale, &SocialCardKind::Home, None)
                .expect("every locale has a home card"),
        ),
    }
}

#[component]
pub(crate) fn SocialMetadata() -> impl IntoView {
    let location = use_location();
    // Unlocalized URLs have one reproducible crawler preview. The browser's
    // ShareLocale writes the selected UI language into URLs before sharing.
    let locale = Memo::new(move |_| {
        location
            .query
            .with(|query| query.get_str("lang").and_then(parse_locale))
            .unwrap_or(Locale::en)
    });
    let data_revision = use_context::<crate::global_state::xiv_data::DataRevision>();
    let npc = social_npc(locale, location.pathname);
    // Synchronous, and deliberately NOT inside a <Suspense>. leptos_meta
    // hydrates head tags by walking one shared cursor through the <head> in
    // the order the client view tree reaches them, while the server emits them
    // in the order they were *registered*. Behind a Suspense these tags
    // registered only after the resource resolved — i.e. after the page's own
    // synchronous <Meta>s — yet hydrated before them (this component sits
    // above Routes). Every tag was then bound to its neighbour's element, so
    // the first reactive update wrote og:title onto <meta name=description>
    // and duplicated og:* keys; and any time the Suspense's tags were missing
    // from the SSR head, the client walked 19 tags past the end of <head> and
    // trapped in tachys (GlitchTip #7964/#7976). Rendering them synchronously
    // registers them in view order on the server and keeps them in the head
    // regardless of streaming timing.
    //
    // The first value comes from the server. Hydration keeps the SSR attribute
    // text and only writes a tag once its value *changes*, so a first client
    // value that differs from the server's (the browser holds only its own
    // locale's game-data pack, so an English card computes a translated item
    // name) would leave a stale tag behind after the next update.
    let server_card = StoredValue::new(Some(
        SharedValue::new(move || {
            card_for(
                locale.get_untracked(),
                &location.pathname.get_untracked(),
                npc.get_untracked().as_ref(),
            )
        })
        .into_inner(),
    ));
    let card = Memo::new(move |_| {
        if let Some(rev) = data_revision {
            rev.0.track();
        }
        let card = card_for(locale.get(), &location.pathname.get(), npc.get().as_ref());
        server_card
            .try_update_value(Option::take)
            .flatten()
            .unwrap_or(card)
    });
    let title = move || card.with(|card| format!("{} · Ultros", card.2.title));
    let description = move || card.with(|card| card.2.description.clone());

    view! {
        <Meta property="og:title" content=title />
        <Meta name="twitter:title" content=title />
        <Meta property="og:description" content=description />
        <Meta name="twitter:description" content=description />
        <Meta property="og:url" content=move || card.with(|card| card.1.clone()) />
        <Meta property="og:locale" content=move || og_locale(locale.get()) />
        <MetaImage
            url=move || card.with(|card| card.0.clone())
            alt=move || card.with(|card| format!("Ultros. {}. {}", card.2.title, card.2.subtitle))
        />
        {move || {
            [Locale::en, Locale::ja, Locale::de, Locale::fr, Locale::ko, Locale::cn, Locale::tc]
                .into_iter()
                .filter(|alternate| *alternate != locale.get())
                .map(|alternate| view! { <Meta property="og:locale:alternate" content=og_locale(alternate) /> })
                .collect_view()
        }}
    }
}

/// Pre-computed evergreen social metadata for server-only documents rendered
/// without a Leptos reactive graph.
#[cfg(feature = "ssr")]
pub struct SocialHead {
    pub image_url: String,
    pub image_alt: String,
    pub page_url: String,
    pub locale: &'static str,
    pub alternates: [&'static str; 6],
}

#[cfg(feature = "ssr")]
pub fn social_head(locale: Locale, path: &str) -> SocialHead {
    let npc = match SocialCardKind::from_route(path) {
        SocialCardKind::Npc(id) => xiv_gen_db::data_for(crate::social_card::game_language(locale))
            .e_npc_residents
            .get(&xiv_gen::ENpcResidentId(id)),
        _ => None,
    };
    let (image_url, page_url, content) = card_for(locale, path, npc);
    let mut alternates = [""; 6];
    let mut idx = 0;
    for candidate in [
        Locale::en,
        Locale::ja,
        Locale::de,
        Locale::fr,
        Locale::ko,
        Locale::cn,
        Locale::tc,
    ] {
        if candidate != locale {
            alternates[idx] = og_locale(candidate);
            idx += 1;
        }
    }
    debug_assert_eq!(idx, 6);
    SocialHead {
        image_url,
        image_alt: format!("Ultros. {}. {}", content.title, content.subtitle),
        page_url,
        locale: og_locale(locale),
        alternates,
    }
}

#[cfg(feature = "ssr")]
pub fn social_head_en(path: &str) -> SocialHead {
    social_head(Locale::en, path)
}

/// Image URL, page URL and preview copy for the route at `path`.
fn card_for(
    locale: Locale,
    path: &str,
    npc: Option<&xiv_gen::ENpcResident>,
) -> (String, String, SocialCardContent) {
    let kind = SocialCardKind::from_route(path);
    let world = item_world(path);
    let content =
        crate::social_card::social_card_content_with_npc(locale, &kind, world.as_deref(), npc);
    let (kind, content) = match content {
        Some(content) => (kind, content),
        None => resolved_card(locale, SocialCardKind::Home, None),
    };
    (
        social_image_url(locale, &kind, world.as_deref()),
        social_page_url(path, locale, &kind),
        content,
    )
}

/// The NPC an `/npc/:id` social card names. The server reads it straight from
/// the embedded game data so the SSR head carries it; the browser fetches it
/// after hydration and the tags update in place (hydration keeps the server's
/// attribute values until then).
fn social_npc(
    locale: Memo<Locale>,
    pathname: Memo<String>,
) -> Signal<Option<xiv_gen::ENpcResident>> {
    let npc_id = Memo::new(move |_| match SocialCardKind::from_route(&pathname.get()) {
        SocialCardKind::Npc(id) => Some(id),
        _ => None,
    });
    #[cfg(feature = "ssr")]
    {
        use futures::FutureExt;
        Signal::derive(move || {
            let id = npc_id.get()?;
            // The SSR branch of npc_detail never awaits.
            crate::global_state::xiv_data::npc_detail(locale.get(), id)
                .now_or_never()?
                .ok()
                .flatten()
        })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let npc = LocalResource::new(move || {
            let key = npc_id.get().map(|id| (locale.get(), id));
            async move {
                let (locale, id) = key?;
                crate::global_state::xiv_data::npc_detail(locale, id)
                    .await
                    .ok()
                    .flatten()
            }
        });
        Signal::derive(move || npc.get().flatten())
    }
}

/// How `ShareLocale` rewrites the URL to carry `?lang=`.
#[cfg(any(not(feature = "ssr"), test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShareLocaleHistory {
    /// The address bar already shows this path (landing without `?lang=`,
    /// locale picked in place, back/forward): rewrite the current entry.
    Replace,
    /// The router has moved on but the address bar has not: its pushState is
    /// still pending, so this navigation takes it over as a push.
    Push,
}

/// For anchor clicks the router publishes the new URL signal first and only
/// calls pushState once the route's loaders finish. `ShareLocale`'s effect runs
/// inside that window, and a `replace` there would overwrite the history entry
/// the user is *leaving* (the router then skips its own push because the URL
/// signal moved on) — the back button would jump past the previous page. Push
/// while the address bar still shows the old path, and keep the link's
/// scroll-to-top; otherwise rewrite in place without scrolling.
#[cfg(any(not(feature = "ssr"), test))]
fn share_locale_history_mode(
    address_bar_path: Option<&str>,
    router_path: &str,
) -> ShareLocaleHistory {
    match address_bar_path {
        Some(current) if current != router_path => ShareLocaleHistory::Push,
        _ => ShareLocaleHistory::Replace,
    }
}

/// Keep browser URLs shareable after picking a language or navigating to a new
/// page. Explicit URLs also work without JavaScript through request_locale().
#[component]
pub(crate) fn ShareLocale() -> impl IntoView {
    #[cfg(not(feature = "ssr"))]
    {
        use leptos_router::{NavigateOptions, hooks::use_navigate};
        let i18n = crate::i18n::use_i18n();
        let location = use_location();
        let navigate = use_navigate();
        Effect::new(move |previous: Option<(String, Locale)>| {
            let path = location.pathname.get();
            let search = location.search.get();
            let locale = i18n.get_locale();
            let requested = locale_from_query(&search);
            let url_changed = previous
                .as_ref()
                .is_none_or(|(url, _)| *url != format!("{path}{search}"));
            let selected = if url_changed {
                requested.unwrap_or(locale)
            } else {
                locale
            };
            if selected != locale {
                i18n.set_locale(selected);
                crate::components::language_picker::reload_locale_data(selected);
            }
            if requested != Some(selected) {
                let mut query = location.query.get_untracked();
                query.remove("lang");
                query.insert("lang".to_string(), selected.as_str().to_string());
                let target = format!(
                    "{path}{}{}",
                    query.to_query_string(),
                    location.hash.get_untracked()
                );
                let address_bar_path = window().location().pathname().ok();
                let history = share_locale_history_mode(address_bar_path.as_deref(), &path);
                navigate(
                    &target,
                    NavigateOptions {
                        replace: history == ShareLocaleHistory::Replace,
                        scroll: history == ShareLocaleHistory::Push,
                        ..Default::default()
                    },
                );
            }
            (format!("{path}{search}"), selected)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_locale_pushes_only_while_the_router_push_is_pending() {
        // Anchor click: router already on /items, address bar still on /.
        assert_eq!(
            share_locale_history_mode(Some("/"), "/items"),
            ShareLocaleHistory::Push
        );
        // Landing without `?lang=`, locale picker, back/forward: same path.
        assert_eq!(
            share_locale_history_mode(Some("/items"), "/items"),
            ShareLocaleHistory::Replace
        );
        // Unknown address bar: never destroy history on a guess.
        assert_eq!(
            share_locale_history_mode(None, "/items"),
            ShareLocaleHistory::Replace
        );
    }

    #[test]
    fn explicit_query_locales_are_strict_and_decode_like_the_router() {
        assert_eq!(locale_from_query("?lang=ja"), Some(Locale::ja));
        assert_eq!(
            locale_from_query("lang=%74%63&sort=price"),
            Some(Locale::tc)
        );
        assert_eq!(locale_from_query("?lang=invalid"), None);
        assert_eq!(locale_from_query("?world=Gilgamesh"), None);
    }

    #[test]
    fn image_urls_have_explicit_locale_version_and_encoded_scope() {
        assert_eq!(
            social_image_url(
                Locale::ja,
                &SocialCardKind::Item(49318),
                Some("North-America")
            ),
            "https://ultros.app/social/v2/ja/item/49318?world=North-America"
        );
        assert_eq!(
            social_image_url(Locale::tc, &SocialCardKind::Home, Some("Gilgamesh")),
            "https://ultros.app/social/v2/tc/home/default"
        );
    }

    #[test]
    fn fallback_preview_urls_do_not_reveal_private_paths() {
        assert_eq!(
            social_page_url("/list/invite/secret", Locale::de, &SocialCardKind::Home),
            "https://ultros.app/?lang=de"
        );
        assert_eq!(
            item_world("/item/North%2DAmerica/49318"),
            Some("North-America".into())
        );
        assert_eq!(item_world("/item/49318"), None);
    }

    #[cfg(feature = "ssr")]
    #[test]
    fn unavailable_regional_items_resolve_to_the_localized_public_preview() {
        let english = xiv_gen_db::data_for(xiv_gen::Language::En);
        for locale in [Locale::cn, Locale::ko, Locale::tc] {
            let regional = xiv_gen_db::data_for(crate::social_card::game_language(locale));
            let missing = english.items.iter().find(|(id, item)| {
                id.0 > 0
                    && !item.name.trim().is_empty()
                    && regional
                        .items
                        .get(*id)
                        .is_none_or(|item| item.name.trim().is_empty())
            });
            // Also cover invalid IDs if a future release synchronizes packs.
            let id = missing.map_or(i32::MAX, |(id, _)| id.0);
            let (kind, content) =
                resolved_card(locale, SocialCardKind::Item(id), Some("Gilgamesh"));
            assert_eq!(kind, SocialCardKind::Home);
            assert_eq!(
                content,
                social_card_content(locale, &SocialCardKind::Home, None).unwrap()
            );
            assert!(social_image_url(locale, &kind, Some("Gilgamesh")).ends_with("/home/default"));
        }
    }

    #[cfg(feature = "ssr")]
    #[test]
    fn social_head_localizes_metadata_and_excludes_active_locale_from_alternates() {
        let ja = social_head(Locale::ja, "/flip-finder");
        assert_eq!(ja.locale, "ja_JP");
        assert_eq!(ja.page_url, "https://ultros.app/flip-finder?lang=ja");
        assert_eq!(
            ja.image_url,
            "https://ultros.app/social/v2/ja/tool/flip-finder"
        );
        assert!(!ja.alternates.contains(&"ja_JP"));
        assert_eq!(
            ja.alternates,
            ["en_US", "de_DE", "fr_FR", "ko_KR", "zh_CN", "zh_TW"]
        );
        let en = social_head_en("/flip-finder");
        let en_direct = social_head(Locale::en, "/flip-finder");
        assert_eq!(en.locale, en_direct.locale);
        assert_eq!(en.page_url, en_direct.page_url);
        assert_eq!(en.image_url, en_direct.image_url);
        assert_eq!(en.image_alt, en_direct.image_alt);
        assert_eq!(en.alternates, en_direct.alternates);
        assert_ne!(ja.image_alt, en.image_alt);
    }
}
