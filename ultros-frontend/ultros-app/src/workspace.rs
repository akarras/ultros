//! Adapter between a server-rendered Topcoat view and the shared site services.
//! A full document load owns the toolbar. The Leptos route below it can still
//! hydrate independently for editors with device state.
#[cfg(feature = "ssr")]
pub use crate::components::ad::{AD_CLIENT, ADSENSE_LOADER_URL, slots as ad_slots};
use crate::components::ad::{Ad, slots};
#[cfg(feature = "ssr")]
pub use crate::components::meta::{HREFLANG_LOCALES, localized_alternate_url};
#[cfg(feature = "ssr")]
pub use crate::social_meta::{SocialHead, social_head, social_head_en};
#[cfg(feature = "ssr")]
pub use crate::{
    DISCORD_INVITE, ITEM_READY_JS, PLUGIN_LINK_BOOTSTRAP_JS, SSR_END_SENTINEL_ID,
    THEME_BOOTSTRAP_JS, error_reporting_script_for_ssr,
};
use leptos::prelude::*;
use leptos_meta::{Link, Meta, Title};
use std::sync::Arc;
#[cfg(feature = "ssr")]
pub use ultros_frontend_core::{
    global_state::{
        labs::DALAMUD_COOKIE,
        theme::{ThemeMode, ThemePalette},
    },
    plugin_browser::setup_available,
};
#[cfg(feature = "ssr")]
pub use ultros_ui_shell::components::language_picker::language_options;

#[cfg(feature = "ssr")]
pub mod icons;

/// Keep the landing links, price thresholds, and localized labels in the two
/// renderers in sync without loading the virtual grid in the browser.
#[cfg(feature = "ssr")]
pub fn analyzer_presets(tool: &str, locale: crate::i18n::Locale) -> Vec<(String, String)> {
    use crate::routes::*;
    use ultros_ui_grid::view_policy::{explicit_query, recommended_query};
    let presets = match tool {
        "recipe-analyzer" => recipe_analyzer::recipe_analyzer_presets(locale),
        "scrip-sources" => scrip_sources::scrip_sources_presets(locale),
        "vendor-resale" => vendor_resale::vendor_resale_presets(locale),
        "vendor-sell" => vendor_sell::vendor_sell_presets(locale),
        "fc-crafting-analyzer" => fc_crafting_analyzer::fc_crafting_presets(locale),
        "leve-analyzer" => leve_analyzer::leve_analyzer_presets(locale),
        "venture-analyzer" => venture_analyzer::venture_analyzer_presets(locale),
        "flip-finder" => {
            use crate::components::saved_views::{built_in_label, built_in_views};
            use ultros_ui_grid::components::virtual_grid::saved_views::GridPresetView;
            // Realistic and Recommended have identical conditions. Keep one
            // entry for that query, just as on the other analyzer pages.
            built_in_views()
                .into_iter()
                .filter(|view| view.query != ultros_ui_grid::view_policy::FLIP_RECOMMENDED_QUERY)
                .map(|view| GridPresetView {
                    label: built_in_label(locale, &view.name).to_owned(),
                    query: view.query,
                })
                .collect()
        }
        "trends" => vec![],
        _ => return vec![],
    };
    std::iter::once((
        crate::i18n::td_string!(locale, grid_view_recommended).to_string(),
        recommended_query(tool),
    ))
    .chain(
        presets
            .into_iter()
            .map(|preset| (preset.label, explicit_query(tool, &preset.query))),
    )
    .collect()
}

/// Initial document colors for either renderer, before client preferences
/// are available. Only validated theme names can reach the root attributes.
#[derive(Clone, Copy)]
pub struct InitialTheme {
    pub mode: &'static str,
    pub palette: &'static str,
}

impl Default for InitialTheme {
    fn default() -> Self {
        Self {
            mode: "dark",
            palette: "ultros",
        }
    }
}

#[cfg(feature = "ssr")]
impl InitialTheme {
    pub fn from_cookies(mode: Option<&str>, palette: Option<&str>) -> Self {
        let mode: ThemeMode = mode.and_then(|s| s.parse().ok()).unwrap_or_default();
        let palette: ThemePalette = palette.and_then(|s| s.parse().ok()).unwrap_or_default();
        Self {
            // System mode uses matchMedia in the head before styles paint.
            mode: if mode == ThemeMode::Light {
                "light"
            } else {
                "dark"
            },
            palette: palette.as_str(),
        }
    }
}

/// Only provided when operators enable the same-origin Labs rollout.
#[derive(Clone, Copy)]
pub struct MarketBeta(pub bool);

/// Only present on the first item document of an approved experiment.
#[derive(Clone, Copy)]
pub struct MeasureItemResult;

/// Both renderers show these limitations next to the browser preference.
pub const MARKET_BETA_SUMMARY: &str = "Try compact analyzers and interactive price charts. Your account, saved lists and preferences stay with you.";
pub const MARKET_BETA_GAPS: [&str; 2] = [
    "Some advanced analyzer filters, saved views and grid controls.",
    "Trips with over 1,024 distinct items or very large markets, and conflicting offline list edits.",
];
pub const MARKET_BETA_EXIT: &str = "Choose Classic view for a single page. To leave the beta on this browser, turn off Topcoat here or choose Leave beta in the sidebar.";

pub(crate) fn market_beta() -> Option<MarketBeta> {
    #[cfg(feature = "hydrate")]
    {
        let meta = document().get_element_by_id("ultros-market-beta")?;
        Some(MarketBeta(meta.get_attribute("content")? == "1"))
    }
    #[cfg(not(feature = "hydrate"))]
    use_context::<MarketBeta>()
}

#[derive(Clone)]
pub struct Frame {
    /// Sidebar sections served by Topcoat. Empty on conventional documents.
    pub browse_sections: &'static [&'static str],
    pub toolbar: Arc<str>,
    pub page: Option<Page>,
    /// A static document keeps its existing localized content and route
    /// metadata. Only its surrounding workspace needs client behavior.
    pub static_document: bool,
}

#[derive(Clone)]
pub struct Page {
    pub title: String,
    pub description: String,
    pub canonical: String,
    /// A market picker can resolve to a different path in Classic. Keep
    /// the same destination on the first response and later partial updates.
    pub classic_href: String,
    pub noindex: bool,
    // Only HTML generated by the server-side view renderer belongs here.
    pub content: Arc<str>,
    pub secondary: Arc<str>,
    /// Optional common landmark around controls and their in-order results.
    pub section_id: Option<&'static str>,
    /// An in-order HTML fragment, shared across the shell's context clones.
    /// No serialized resource or replacement script is sent to the browser.
    pub deferred: Option<futures::future::Shared<futures::future::BoxFuture<'static, String>>>,
    pub placement: Placement,
    /// Additional CSS for this tool only. The server supplies asset names.
    pub styles: &'static [&'static str],
}

#[derive(Clone, Copy, Debug, Default)]
pub enum Placement {
    #[default]
    None,
    Home,
    Item,
    ItemHistory,
    Guide,
    Recipe,
    Vendor,
    Exchange,
    Gear,
}

impl Frame {
    pub fn server_only(&self) -> bool {
        self.static_document || self.page.is_some()
    }
}

// Topcoat falls back to a document load if a new executable script is
// required. Keep account transitions on that path, even between two public
// URLs. The fragment is local to the browser and never sent to the CDN.
pub(crate) fn script_url() -> String {
    let viewer = use_context::<crate::BootstrapUser>()
        .and_then(|bootstrap| bootstrap.0)
        .map(|user| user.id);
    let readonly = use_context::<crate::ListsReadonly>().is_some_and(|flag| flag.0);
    format!(
        "/static/workspace.js?v={}#{viewer:?}-{readonly}",
        env!("GIT_HASH")
    )
}

pub(crate) fn server_only() -> bool {
    use_context::<Frame>().is_some_and(|frame| frame.server_only())
}

pub(crate) fn frame() -> Option<Frame> {
    #[cfg(feature = "hydrate")]
    {
        // inner_html is a server-owned opaque subtree. Hydration leaves the
        // existing markup in place. Never round-trip browser markup as HTML.
        document()
            .get_element_by_id("ultros-workspace")
            .map(|_| Frame {
                browse_sections: &[],
                toolbar: Arc::default(),
                page: None,
                static_document: false,
            })
    }
    #[cfg(not(feature = "hydrate"))]
    use_context::<Frame>()
}

pub(crate) fn server_page(page: Page) -> impl IntoView {
    let Page {
        title,
        description,
        canonical,
        noindex,
        content,
        secondary,
        section_id,
        deferred,
        placement,
        ..
    } = page;
    let middle = match placement {
        Placement::Item | Placement::ItemHistory => Some((slots::ITEM_MID, "item_mid")),
        Placement::Home => Some((slots::HOME_BANNER, "home_banner")),
        Placement::Guide => Some((slots::CONTENT_INLINE, "help_article")),
        Placement::Recipe => Some((slots::CONTENT_INLINE, "recipe_view")),
        Placement::Vendor => Some((slots::CONTENT_INLINE, "npc_view")),
        Placement::Exchange => Some((slots::CURRENCY_INLINE, "currency_inline")),
        Placement::Gear => Some((slots::CONTENT_INLINE, "job_set_detail")),
        Placement::None => None,
    };
    let bottom = match placement {
        Placement::Item | Placement::ItemHistory => Some((slots::ITEM_BOTTOM, "item_bottom")),
        Placement::Home => Some((slots::HOME_SIDEBAR, "home_sidebar")),
        Placement::None
        | Placement::Guide
        | Placement::Recipe
        | Placement::Vendor
        | Placement::Gear
        | Placement::Exchange => None,
    };
    // Keep breakpoint visibility on the outer wrapper. The inner flex layout
    // must never override the shared shell when a desktop rail is present.
    let hide_with_rail = !matches!(placement, Placement::Home);
    // The item book is already available. Let it stream ahead of optional
    // analytics without moving the chart below the fold or waiting for JS.
    // Keep the placeholder and result in light DOM. Declarative shadow roots
    // are only created on initial HTML parsing, not on Topcoat navigation.
    let history = matches!(placement, Placement::ItemHistory);
    let streamed = deferred.map(move |part| Suspend::new(async move {
        let html = part.await;
        view! { <div class="tc-deferred" data-history=history.then_some("chart") inner_html=html></div> }
    }));
    let (before_ad, after_ad) = if matches!(placement, Placement::Item) {
        (streamed, None)
    } else {
        (None, streamed)
    };
    let body = view! {
        <div class="tc-primary" data-history=history.then_some("summary") inner_html=content></div>
        {history.then(||view!{ <div class="tc-chart-loading" role="status">"Loading price history…"</div> })}
        {before_ad}
        {middle.map(|(ad_slot,placement)|view!{
            <div class:app-inline-ad=hide_with_rail>
                <div class="tc-inline"><Ad class="ad-banner-ins" ad_slot placement lazy=true /></div>
            </div>
        })}
        {(!secondary.is_empty()).then(|| view! { <div class="tc-secondary" inner_html=secondary></div> })}
        {after_ad}
        {bottom.map(|(ad_slot,placement)|view!{
            <div class="tc-inline"><Ad class="ad-rect-ins" ad_slot placement lazy=true /></div>
        })}
    };
    let body = if let Some(id) = section_id {
        view! { <section id=id>{body}</section> }.into_any()
    } else {
        body.into_any()
    };
    view! {
        <Title text=title.clone() />
        <Meta name="description" content=description.clone() />
        <Meta property="og:title" content=title />
        <Meta property="og:description" content=description />
        {noindex.then(||view!{<Meta name="robots" content="noindex" />})}
        <Link rel="canonical" href=canonical />
        <div id="tc-page">
            {body}
        </div>
    }
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;
    use futures::{FutureExt, StreamExt, channel::oneshot};

    #[tokio::test]
    async fn listings_and_filters_are_sent_while_the_result_is_pending() {
        let _ = any_spawner::Executor::init_futures_executor();
        for (placement, early) in [
            (Placement::ItemHistory, "listing prices"),
            (Placement::None, "analyzer filters"),
        ] {
            // The slow section cannot finish until the reader actually sees
            // the useful part of the document. Ordering in a fully collected
            // string would miss a regression to buffering the whole response.
            let (send, receive) = oneshot::channel::<String>();
            let owner = Owner::new();
            let (meta, _head) = leptos_meta::ServerMetaContext::new();
            let mut stream = owner.with(|| {
                provide_context(meta);
                provide_context(leptos_i18n::context::init_i18n_context::<crate::i18n::Locale>());
                leptos_meta::provide_meta_context();
                provide_context(axum::http::Request::new(()).into_parts().0);
                provide_context(crate::global_state::cookies::Cookies::new());
                let item = matches!(placement, Placement::ItemHistory);
                server_page(Page {
                    title: "Market".into(),
                    description: String::new(),
                    canonical: "https://ultros.app/".into(),
                    classic_href: "?full=1".into(),
                    noindex: true,
                    content: if item { "prices" } else { early }.into(),
                    secondary: if item { early } else { "" }.into(),
                    section_id: (!item).then_some("tc-explorer"),
                    placement,
                    styles: &[],
                    deferred: Some(async move { receive.await.unwrap() }.boxed().shared()),
                })
                .to_html_stream_in_order()
            });
            let mut start = String::new();
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while !start.contains(early) {
                    start.push_str(
                        &stream
                            .next()
                            .await
                            .expect("stream ended before the controls"),
                    );
                }
            })
            .await
            .expect("waiting for the deferred section held back the controls");
            if matches!(placement, Placement::ItemHistory) {
                assert!(start.contains("tc-chart-loading"));
            }
            if matches!(placement, Placement::None) {
                assert!(start.contains("<section id=\"tc-explorer\""));
            }
            send.send("<p>later result</p>".to_owned()).unwrap();
            let rest = stream.collect::<String>().await;
            assert!(rest.contains("<p>later result</p>"));
            assert!(!rest.contains("/static/workspace.js"));
        }
    }

    #[test]
    fn every_classic_flip_query_is_offered_once() {
        for locale in [crate::i18n::Locale::en, crate::i18n::Locale::ja] {
            let presets = analyzer_presets("flip-finder", locale);
            for view in crate::components::saved_views::built_in_views() {
                let query = ultros_ui_grid::view_policy::explicit_query("flip-finder", &view.query);
                assert_eq!(
                    presets.iter().filter(|(_, q)| q == &query).count(),
                    1,
                    "{}",
                    view.name
                );
            }
        }
    }

    #[test]
    fn analyzer_presets_localizes_recommended_label() {
        let en = analyzer_presets("recipe-analyzer", crate::i18n::Locale::en);
        let ja = analyzer_presets("recipe-analyzer", crate::i18n::Locale::ja);
        let de = analyzer_presets("recipe-analyzer", crate::i18n::Locale::de);
        assert_eq!(en[0].0, "Recommended");
        assert_eq!(ja[0].0, "おすすめ");
        assert_eq!(de[0].0, "Empfohlen");
        assert_eq!(en[0].1, ja[0].1);
    }
}
