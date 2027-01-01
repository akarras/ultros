#![recursion_limit = "512"]
pub use ultros_ui_market::analysis;
pub(crate) mod analyzer_kit;
pub use ultros_frontend_core::api;
pub use ultros_frontend_core::columnar_wire;
pub(crate) mod components;
pub(crate) use ultros_api_client::error;
pub use ultros_ui_market::freshness;
pub(crate) mod global_state;
pub(crate) mod list_doc;
// The plan model has no browser handles. Server views use the same target,
// purchase and optimization calculations as the offline editor.
pub use list_doc::craft_project;
pub(crate) use ultros_i18n::fallback as i18n_fallback;
pub use ultros_ui_query::last_view;
pub(crate) mod price_basis;
pub(crate) mod query_defaults;
pub(crate) use ultros_calc::recipe_planner;
pub mod recipe_work;
pub use ultros_game_sources as game_sources;
pub(crate) mod routes;
pub use crate::routes::job_set_detail::job_set_sitemap_paths;
pub use ultros_ui_market::sales_cadence;
pub mod social_card;
pub(crate) mod social_meta;
#[cfg(feature = "ssr")]
pub use ultros_api_client::ssr_api;
#[cfg(feature = "ssr")]
pub use ultros_frontend_core::global_state::{craft_options, notifications::display_body};
pub use ultros_frontend_core::ws;
pub mod workspace;
#[cfg(feature = "ssr")]
pub use crate::analyzer_kit::connected_regions::{CONNECTED_REGIONS, partner_regions};
#[cfg(feature = "ssr")]
pub use crate::analyzer_kit::market::report as market_report;
#[cfg(feature = "ssr")]
pub use crate::components::cart::compare_cart_rows;
#[cfg(feature = "ssr")]
pub use crate::components::job_set_grouping::{GroupableItem, JobSetGroup, group_into_sets};
#[cfg(feature = "ssr")]
pub use crate::components::list::sort::SortSpec as CartSort;
#[cfg(feature = "ssr")]
pub use crate::routes::api_docs::reference as api_reference;
#[cfg(feature = "ssr")]
pub use crate::routes::currency_exchange::{ExchangeQuote, exchange_quote};
#[cfg(feature = "ssr")]
pub use crate::routes::fc_crafting_analyzer::{ProjectCost, Workshop};
#[cfg(feature = "ssr")]
pub use crate::routes::help::{HELP_TOPICS, help_topic};
#[cfg(feature = "ssr")]
pub use crate::routes::item_compare::{FlipSaleEstimates, cheapest_buy};
#[cfg(feature = "ssr")]
pub use crate::routes::item_explorer::{order_explorer_rows, resolve_category_param};
#[cfg(feature = "ssr")]
pub fn resolve_jobset_param(data: &xiv_gen::Data, raw_param: &str) -> Option<String> {
    crate::routes::item_explorer::resolve_jobset_param(data, raw_param)
}
#[cfg(feature = "ssr")]
pub fn collect_job_items_sorted<'a>(
    data: &'a xiv_gen::Data,
    canonical_abbr: &str,
    market_only: bool,
) -> Vec<(&'a xiv_gen::ItemId, &'a xiv_gen::Item)> {
    crate::routes::item_explorer::collect_job_items_sorted(data, canonical_abbr, market_only)
}
#[cfg(feature = "ssr")]
pub use crate::routes::item_explorer_filters::{
    ColumnAvailability, ExplorerRow, column_availability, has_equip_level,
};
#[cfg(feature = "ssr")]
pub use crate::routes::item_explorer_toolbar::{ExplorerJobGroup, explorer_job_groups};
pub use crate::routes::job_set_detail::{
    MaterialEntry, aggregate_set_targets, marketable_job_sets, materials_for_targets,
    slot_label_from_name,
};
#[cfg(feature = "ssr")]
pub use crate::routes::npc_view::{
    collectables_for_npc, exchanges_for_npc, placements_by_map, scrip_sources_href, shops_for_npc,
};
#[cfg(feature = "ssr")]
pub use crate::routes::recipe_analyzer::market_report as recipe_report;
#[cfg(feature = "ssr")]
pub use crate::routes::recipe_view::planner_inputs;
#[cfg(feature = "ssr")]
pub use crate::routes::retainer_live::retainer_market_filter;
#[cfg(feature = "ssr")]
pub use crate::routes::retainers::sort_retainer_offers;
#[cfg(feature = "ssr")]
pub use crate::routes::scrip_sources::{ScripIngredient, ingredient_prices};
#[cfg(feature = "ssr")]
pub use crate::routes::vendor_resale::{
    resale_margin, resale_summary, resale_vendor_price, sale_interval,
};
#[cfg(feature = "ssr")]
pub use ultros_ui_charts::components::{chart_query, chart_toolbar::ChartView};
#[cfg(feature = "ssr")]
pub use ultros_ui_crafting::components::related_items::{related_item_ids, vendor_sources_in};
#[cfg(feature = "ssr")]
pub use ultros_ui_game::components::npc_locations::placement_text;
#[cfg(feature = "ssr")]
pub use ultros_ui_game::components::stats_display::item_params;

// Keep existing imports stable while the generated translations compile separately.
pub use ultros_i18n::i18n;

use crate::components::app_link::AppLink;
use i18n::*;

use crate::components::icon::Icon;
use crate::components::recently_viewed::RecentItems;
pub use crate::global_state::{
    BootstrapUser, ListsReadonly, LocalWorldData,
    home_world::{GuessedRegion, provide_unpicked_region},
    xiv_data::LoadedGameDataLocale,
};
use crate::global_state::{
    app_update::provide_app_update_context, cheapest_prices::CheapestPrices,
    clipboard_text::GlobalLastCopiedText, cookies::Cookies, guest_alerts::provide_guest_alerts,
    notifications::provide_inbox, platform::provide_platform_hotkeys,
    side_nav::provide_side_nav_settings, theme::provide_theme_settings,
    toasts::provide_toast_context, xiv_data::provide_xiv_data_revision,
};
use crate::{
    components::{
        app_shell::AppShell, guest_alert_evaluator::GuestAlertEvaluator, inbox_live::InboxLive,
        on_hand_input::provide_on_hand_context, toast::*, update_banner::UpdateBanner,
    },
    routes::{
        about::*,
        alerts::Alerts,
        analyzer::*,
        api_docs::ApiDocs,
        bot::BotGuide,
        changelog::Changelog,
        currency_exchange::{CurrencyExchange, CurrencySelection, ExchangeItem},
        edit_retainers::*,
        fc_crafting_analyzer::*,
        gil::GilDashboard,
        group_detail::GroupDetail,
        groups::*,
        guest_lists::GuestListRoute,
        help::*,
        history::*,
        home_page::*,
        item_explorer::*,
        item_view::*,
        job_set_detail::JobSetDetail,
        legal::{cookie_policy::CookiePolicy, privacy_policy::PrivacyPolicy},
        leve_analyzer::*,
        list_view_sync::ListRoute,
        lists::*,
        not_found::NotFound,
        npc_view::NpcView,
        plugin::{PluginDevices, PluginLayout, PluginNotFound, PluginSetup, PluginVerify},
        recipe_analyzer::*,
        recipe_view::RecipeView,
        retainers::*,
        scrip_sources::*,
        settings::*,
        trends::*,
        vendor_resale::*,
        vendor_sell::*,
        venture_analyzer::*,
        welcome::*,
        world_nav::LegacyAnalyzerRedirect,
    },
};
use icondata as i;
use leptos::html::Div;
use leptos::prelude::*;
#[cfg(feature = "hydrate")]
use leptos_hotkeys::{provide_hotkeys_context, scopes};
use leptos_meta::*;
use leptos_router::components::{ParentRoute, Route, Router, Routes};
use leptos_router::{SsrMode, path};
use log::info;

/// Axum's spelling of the app's catch-all 404 route. The server must not
/// register it: it would take every request meant for the static file fallback.
/// That fallback already renders the app, and so this route, for unknown paths.
pub const CATCH_ALL_ROUTE: &str = "/{*any}";

/// Id of the sentinel element `shell()` renders as the final child of `<body>`.
///
/// Its presence in the parsed document is the client's proof that the SSR
/// response arrived complete rather than truncated mid-stream. Shared between
/// the server-rendered shell and the client's pre-hydration guard so the two
/// can never drift apart. See the sentinel in `shell()` and the guard in
/// `ultros-client`'s `hydrate()` for the full story (GlitchTip #6831).
pub const SSR_END_SENTINEL_ID: &str = "ultros-ssr-end";

/// Shared Discord server invite link used across side navigation, footer, and about page.
pub const DISCORD_INVITE: &str = "https://discord.gg/pgdq9nGUP2";

#[cfg(feature = "hydrate")]
mod sentry_tags {
    use wasm_bindgen::{JsCast, JsValue};

    /// Set a Sentry tag on every subsequent event. Backed by a queue in
    /// `error_reporting_script` so tags survive even if WASM beats the
    /// Sentry SDK <script> to the punch. Best-effort — no-op when
    /// reporting isn't enabled (no DSN → no inline script → no setter
    /// on window).
    ///
    /// Resolved via `js_sys::Reflect` for the same reason
    /// `__ultrosReportRustPanic` is: a `#[wasm_bindgen]` extern would
    /// throw on environments where the function isn't defined.
    pub fn set_sentry_tag(key: &str, value: &str) {
        let global = js_sys::global();
        let Ok(setter) = js_sys::Reflect::get(&global, &JsValue::from_str("__ultrosSentrySetTag"))
        else {
            return;
        };
        let Some(setter) = setter.dyn_ref::<js_sys::Function>() else {
            return;
        };
        let _ = setter.call2(
            &JsValue::NULL,
            &JsValue::from_str(key),
            &JsValue::from_str(value),
        );
    }
}

#[cfg(not(feature = "hydrate"))]
mod sentry_tags {
    /// SSR no-op: no Sentry on the server side. Allowed-unused because
    /// the call sites that would reference it are themselves gated to
    /// `feature = "hydrate"`.
    #[allow(dead_code)]
    pub fn set_sentry_tag(_key: &str, _value: &str) {}
}

#[cfg(feature = "hydrate")]
use sentry_tags::set_sentry_tag;

fn error_reporting_script() -> Option<String> {
    let dsn = std::env::var("ULTROS_ERROR_REPORTING_DSN").ok()?;
    if dsn.trim().is_empty() {
        return None;
    }

    let environment = std::env::var("ULTROS_ERROR_REPORTING_ENVIRONMENT")
        .or_else(|_| std::env::var("LEPTOS_ENVIRONMENT"))
        .unwrap_or_else(|_| "production".to_string());
    let sample_rate = std::env::var("ULTROS_ERROR_REPORTING_SAMPLE_RATE")
        .ok()
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(1.0);
    let traces_sample_rate = std::env::var("ULTROS_ERROR_REPORTING_TRACES_SAMPLE_RATE")
        .ok()
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(0.0);
    let release = format!("ultros@{}", env!("GIT_HASH"));

    let config = serde_json::json!({
        "dsn": dsn,
        "release": release,
        "environment": environment,
        "sampleRate": sample_rate.clamp(0.0, 1.0),
        "tracesSampleRate": traces_sample_rate.clamp(0.0, 1.0),
        "autoSessionTracking": false,
        "sendDefaultPii": false,
        "attachStacktrace": true,
    });
    let sdk_url = std::env::var("ULTROS_ERROR_REPORTING_SDK_URL")
        .unwrap_or_else(|_| "https://browser.sentry-cdn.com/10.52.0/bundle.min.js".to_string());
    let config = serde_json::to_string(&config).expect("Sentry config should serialize");
    let sdk_url = serde_json::to_string(&sdk_url).expect("SDK URL should serialize");
    // The beforeSend noise filter, injected verbatim via the {filter_js}
    // placeholder below. Lives in its own file so Node can unit-test it.
    let filter_js = include_str!("error_filter.js");
    // The wasm frame symbolicator, likewise its own Node-tested file.
    let symbolicate_js = include_str!("wasm_symbolicate.js");

    Some(format!(
        r#"(function(){{
    var config = {config};
    var sdkUrl = {sdk_url};

    window.__ultrosReportRustPanic = function(message, location, stack) {{
        var Sentry = window.Sentry;
        if (!Sentry || !Sentry.captureException) {{
            return;
        }}

        var error = new Error(message || "Rust WASM panic");
        error.name = "RustWasmPanic";
        // The panic hook captured `stack` on the panicking call stack; this
        // reporter runs from a timer, so the Error created here would only
        // show the timer trampoline. Sentry parses `error.stack`, so swap
        // in the real one (minus its own "Error" header line).
        if (typeof stack === "string" && stack) {{
            try {{
                var lines = stack.split("\n");
                if (lines.length && /^(Error|RustWasmPanic)\b/.test(lines[0])) {{
                    lines.shift();
                }}
                error.stack = "RustWasmPanic: " + error.message + "\n" + lines.join("\n");
            }} catch (_) {{}}
        }}
        Sentry.withScope(function(scope) {{
            scope.setTag("runtime", "wasm");
            if (location) {{
                scope.setContext("rust_panic", {{ location: location }});
            }}
            // Group by the Rust panic site, not the JS stack. This reporter
            // is defined in INLINE page script, so the stack frame Sentry
            // captures for it has the PAGE URL as its filename (e.g.
            // /item/Siren/12412). Default grouping keys off that frame, so a
            // single recurring panic — most of our volume is the external
            // translation-overlay hydration flood, see shell() — fragments
            // into one count=1 issue PER URL (hundreds of them). A stable
            // fingerprint keyed on the panic location collapses them into one
            // issue per site, while genuinely distinct panics (different
            // location) still split out and stay individually actionable.
            scope.setFingerprint(["rust-wasm-panic", location || message || "unknown"]);
            Sentry.captureException(error);
        }});
    }};

    // Unactionable-noise filter. Defines window.__ultrosShouldDropEvent,
    // which classifies WASM/bundle fetch aborts, injected-WebView document
    // TypeErrors, injected-translation tachys hydration panics, and empty
    // promise rejections. Extracted to error_filter.js so it can be unit
    // tested with Node (see integration/error-filter.test.cjs); injected
    // here verbatim. Its single braces are safe because it arrives as a
    // format! argument value, not part of the format string literal.
{filter_js}

    // Wasm frame symbolicator. Defines window.__ultrosSymbolicateEvent,
    // which resolves `wasm-function[N]` frames to Rust function names from
    // the release's /pkg/<hash>/ultros.symbols map (see wasm_symbolicate.js
    // and the wasm-symbols crate). Also injected verbatim; tested by
    // integration/wasm-symbolicate.test.cjs.
{symbolicate_js}

    var existingBeforeSend = config && config.beforeSend;
    config = config || {{}};
    config.beforeSend = function(event, hint) {{
        // Diagnostic-only: annotate hydration-class panics with a DOM-injection
        // snapshot (contexts.dom_injection) BEFORE the drop check, so the
        // #6831 events that still leak through carry the injector's signature.
        if (window.__ultrosAnnotateEvent) {{
            window.__ultrosAnnotateEvent(event);
        }}
        if (window.__ultrosShouldDropEvent && window.__ultrosShouldDropEvent(event)) {{
            return null;
        }}
        // Rule 3 for the bare `RuntimeError: unreachable` trap. Under
        // panic=immediate-abort EVERY prod panic has that shape, so a trap
        // from an injecting population (translation overlay, stale Chrome)
        // is only dropped once its frames resolve to tachys hydration code.
        // Read before symbolicating: that rewrites the value.
        var trapCandidate = !!(window.__ultrosIsInjectedTrapCandidate &&
            window.__ultrosIsInjectedTrapCandidate(event));
        // After the drop check on purpose: a dropped event never costs a
        // symbols download — except a trap candidate, which needs its frames
        // to be classified (one memoized map fetch per session).
        if (window.__ultrosSymbolicateEvent) {{
            return window.__ultrosSymbolicateEvent(event).then(function(ev) {{
                if (trapCandidate && window.__ultrosShouldDropSymbolicatedTrap &&
                    window.__ultrosShouldDropSymbolicatedTrap(ev)) {{
                    return null;
                }}
                if (typeof existingBeforeSend === "function") {{
                    return existingBeforeSend(ev, hint);
                }}
                return ev;
            }});
        }}
        // No symbolicator, so no frames: keep the old suppression.
        if (trapCandidate) {{
            return null;
        }}
        if (typeof existingBeforeSend === "function") {{
            return existingBeforeSend(event, hint);
        }}
        return event;
    }};

    // Tags queued from WASM before the Sentry SDK script finishes
    // loading. The setter writes through to Sentry.setTag if it's
    // ready, otherwise it enqueues; init() flushes the queue. This
    // matters because hydrate() runs almost immediately and may try
    // to tag the session before the async <script> has executed.
    window.__ultrosSentryTagQueue = window.__ultrosSentryTagQueue || [];
    window.__ultrosSentrySetTag = function(key, value) {{
        try {{
            var S = window.Sentry;
            if (S && typeof S.setTag === "function") {{
                S.setTag(key, value);
            }} else {{
                window.__ultrosSentryTagQueue.push([key, value]);
            }}
        }} catch (_) {{}}
    }};

    var init = function() {{
        if (!window.Sentry || !window.Sentry.init) {{
            return;
        }}
        window.Sentry.init(config);
        try {{
            var q = window.__ultrosSentryTagQueue || [];
            for (var i = 0; i < q.length; i++) {{
                try {{ window.Sentry.setTag(q[i][0], q[i][1]); }} catch(_) {{}}
            }}
            window.__ultrosSentryTagQueue = [];
        }} catch (_) {{}}
    }};

    var script = document.createElement("script");
    script.src = sdkUrl;
    script.crossOrigin = "anonymous";
    script.onload = init;
    script.onerror = function() {{
        console.warn("Ultros error reporting SDK failed to load");
    }};
    document.head.appendChild(script);
}})();"#
    ))
}

/// The boot-progress bar and its status label, shown from first paint until
/// hydration. This runs before the wasm loads, so `t!` is unreachable: every
/// locale's strings ship as one small JSON map and the script picks the entry
/// matching `<html lang>`. leptos_meta holds `<head>` back until the app has
/// resolved its locale and injected `lang` into `<html>`, so the attribute is
/// already the page's language when this runs. The strings are only ever
/// assigned through `textContent`, never parsed as HTML.
fn boot_progress_script() -> String {
    use leptos_i18n::Locale as _;
    let strings: serde_json::Map<String, serde_json::Value> = Locale::get_all()
        .iter()
        .map(|&locale| {
            let entry = serde_json::json!({
                "loading": td_string!(locale, boot_loading).to_string(),
                "failed": td_string!(locale, boot_failed).to_string(),
                "crashed": td_string!(locale, boot_crashed).to_string(),
                "slow": td_string!(locale, boot_slow).to_string(),
                "reload": td_string!(locale, boot_reload).to_string(),
            });
            (locale.as_str().to_string(), entry)
        })
        .collect();
    let strings = serde_json::to_string(&strings).expect("boot strings should serialize");
    [
        "(function(){try{var L=",
        &script_escape::escape_for_script_tag(&strings),
        r#";var root=document.documentElement;var S=L[root.getAttribute('lang')]||L.en;var bar=document.createElement('div');bar.id='boot-progress';var inner=document.createElement('div');inner.id='boot-progress-bar';bar.appendChild(inner);var status=document.createElement('span');status.id='boot-progress-status';status.textContent=S.loading;root.appendChild(bar);root.appendChild(status);var done=false;var finish=function(){if(done)return;done=true;clearTimeout(wd);bar.classList.add('done');setTimeout(function(){if(bar.parentNode)bar.parentNode.removeChild(bar);if(status.parentNode)status.parentNode.removeChild(status);},450)};var fail=function(msg){if(done)return;done=true;clearTimeout(wd);bar.classList.add('error');status.textContent=msg+' — ';var a=document.createElement('a');a.href='';a.textContent=S.reload;a.style.cssText='color:inherit;text-decoration:underline';a.onclick=function(){location.reload();return false};status.appendChild(a)};window.addEventListener('ultros:wasm-loaded',function(){bar.classList.add('mid')});window.addEventListener('ultros:hydrated',finish);window.addEventListener('error',function(e){var f=(e&&e.filename)||'';if(f.indexOf('.wasm')!==-1||f.indexOf('/pkg/')!==-1)fail(S.failed)});window.addEventListener('unhandledrejection',function(e){var r=e&&e.reason;var msg=(r&&(r.message||(''+r)))||'';if(msg.indexOf('wasm')!==-1||msg.indexOf('WebAssembly')!==-1)fail(S.crashed)});var wd=setTimeout(function(){fail(S.slow)},30000)}catch(_){}})();"#,
    ]
    .concat()
}

#[cfg(feature = "ssr")]
pub const THEME_BOOTSTRAP_JS: &str = include_str!("theme-bootstrap.js");
#[cfg(feature = "ssr")]
pub const ITEM_READY_JS: &str = include_str!("item-ready.js");
#[cfg(feature = "ssr")]
pub const PLUGIN_LINK_BOOTSTRAP_JS: &str = include_str!("plugin-link-bootstrap.js");
#[cfg(feature = "ssr")]
pub fn error_reporting_script_for_ssr() -> Option<String> {
    error_reporting_script()
}

pub fn shell(options: LeptosOptions, bootstrap_script: String, plugin_page: bool) -> impl IntoView {
    shell_with_ads(options, bootstrap_script, plugin_page, !plugin_page)
}

pub fn shell_with_ads(
    options: LeptosOptions,
    bootstrap_script: String,
    plugin_page: bool,
    preload_ads: bool,
) -> impl IntoView {
    let sheet_url = ["/", options.site_pkg_dir.as_ref(), "/ultros.css"].concat();
    let workspace = use_context::<workspace::Frame>();
    let measure_item = !plugin_page && use_context::<workspace::MeasureItemResult>().is_some();
    let theme = use_context::<workspace::InitialTheme>().unwrap_or_default();
    let hydrate = !workspace
        .as_ref()
        .is_some_and(workspace::Frame::server_only);
    #[cfg(feature = "ssr")]
    if !hydrate {
        provide_context(crate::components::icon::IconSprite(
            workspace::icons::reference,
        ));
    }
    let use_job_icons = workspace.as_ref().is_none_or(|frame| frame.page.is_none());
    let assets = workspace.map(|frame| {
        let version = env!("GIT_HASH");
        let styles = frame.page.as_ref().map(|page| page.styles).unwrap_or_default();
        view! {
            <link rel="stylesheet" href=format!("/static/workspace.css?v={version}") />
            {(!frame.browse_sections.is_empty()).then(|| view! {
                <link id="tc-runtime" rel="modulepreload" href=format!("/static/workspace-runtime.js?v={version}") />
            })}
            <script type="module" src=workspace::script_url()></script>
            {styles.iter().map(|name| view! {
                <link id=format!("tc-css-{name}") rel="stylesheet" href=format!("/static/workspace-{name}.css?v={version}") />
            }).collect_view()}
        }
    });
    let error_reporting_script = (!plugin_page).then(error_reporting_script).flatten();
    let preload_ads = preload_ads && !plugin_page;
    view! {
        <!DOCTYPE html>
        // Chrome's Google Translate rewrites text nodes into `<font>` wrappers
        // before hydration finishes, which shifts tachys' hydration cursor and
        // trips `failed_to_cast_text_node` (panic at `hydration.rs:227`), then
        // cascades into `RefCell already borrowed` in the wasm-bindgen-futures
        // executor and kills the page. We opt out of translation with the full
        // Google trifecta: `translate="no"` (W3C standard), `class="notranslate"`
        // (Google's legacy signal — honored more reliably by older Chrome and the
        // Translate extension, which under-honor the `translate` attribute), and
        // `<meta name="google" content="notranslate">` below (suppresses the
        // page-level translate prompt). The class is repeated on `<body>` because
        // Translate walks the ancestor chain per text node. App has its own
        // locale switcher, so we never want the browser translating our markup.
        <html lang="en" translate="no" class="notranslate" data-theme=theme.mode data-palette=theme.palette>
            <head>
                <meta charset="utf-8" />
                <meta name="google" content="notranslate" />
                {measure_item.then(|| view! {
                    <script inner_html=include_str!("item-ready.js") />
                })}
                {workspace::market_beta().map(|beta| view! {
                    <meta id="ultros-market-beta" name="ultros-market-beta" content=if beta.0 {"1"} else {"0"} />
                })}
                {plugin_page.then(|| view! { <meta id="ultros-plugin-document" name="ultros-plugin-document" content="true" /> })}
                {plugin_page.then(|| view! { <script inner_html=include_str!("plugin-link-bootstrap.js") /> })}
                <link rel="apple-touch-icon" sizes="180x180" href="/static/apple-touch-icon.png" />
                <link rel="icon" type="image/png" sizes="32x32" href="/static/favicon-32x32.png" />
                <link rel="icon" type="image/png" sizes="16x16" href="/static/favicon-16x16.png" />
                <link rel="manifest" href="/static/site.webmanifest" />
                // Bootstrap data injected by the SSR handler. Reading this in
                // hydrate() lets us skip the /world_data, /detectregion, and
                // /current_user round-trips on every cold load.
                {hydrate.then(|| view! { <script inner_html=bootstrap_script /> })}
                <script inner_html=include_str!("theme-bootstrap.js") />
                {hydrate.then(|| view! {
                <style>
    "#boot-progress{position:fixed;top:0;left:0;right:0;height:2px;z-index:99999;pointer-events:none;transition:opacity .4s ease}#boot-progress-bar{height:100%;width:0%;background:linear-gradient(90deg,var(--accent,#a78bfa),var(--accent-decor,#e3a0ca));box-shadow:0 0 8px rgba(167,139,250,.55);animation:boot-progress-grow 12s cubic-bezier(.05,.7,.1,1) forwards}#boot-progress.mid #boot-progress-bar{animation:boot-progress-mid 3s cubic-bezier(.2,.6,.2,1) forwards}#boot-progress.done{opacity:0}#boot-progress.done #boot-progress-bar{width:100%!important;transition:width .25s ease;animation:none}#boot-progress.error #boot-progress-bar{background:#ef4444;width:100%;animation:none;box-shadow:0 0 8px rgba(239,68,68,.55)}#boot-progress-status{position:fixed;top:8px;right:12px;z-index:99999;font:12px/1.2 system-ui,-apple-system,sans-serif;color:rgba(255,255,255,.55);pointer-events:none;letter-spacing:.02em}#boot-progress.error~#boot-progress-status,#boot-progress.error+#boot-progress-status{color:#fca5a5;pointer-events:auto}@keyframes boot-progress-grow{0%{width:0%}30%{width:25%}60%{width:50%}100%{width:75%}}@keyframes boot-progress-mid{0%{width:75%}100%{width:92%}}@media (prefers-reduced-motion:reduce){#boot-progress-bar{animation-duration:1s!important}#boot-progress{transition:none}}"
                </style>
                <script inner_html=boot_progress_script() />
                })}
                {use_job_icons.then(|| view! { <link
                    id="xiv-icons"
                    rel="stylesheet"
                    href="/static/classjob-icons/src/xivicon.css"
                /> })}
                // Classic and hydrated editors still use the full utility sheet.
                // The server workspace shares its palettes, with a smaller shell.
                {if hydrate {
                    view! { <link id="leptos" rel="stylesheet" href=sheet_url /> }.into_any()
                } else {
                    view! { <link rel="stylesheet" href=format!("/static/workspace-foundation.css?v={}", env!("GIT_HASH")) /> }.into_any()
                }}
                {assets}
                <meta name="twitter:card" content="summary_large_image" />
                <meta name="twitter:site" content="@ultros_app" />
                <meta
                    name="viewport"
                    content="initial-scale=1.0,width=device-width,viewport-fit=cover"
                />
                <meta name="theme-color" content="#0f0710" />
                <meta name="application-name" content="Ultros" />
                <meta property="og:type" content="website" />
                <meta property="og:site_name" content="Ultros" />
                {error_reporting_script
                    .map(|script| {
                        view! { <script>{script}</script> }
                    })}
                <AutoReload options=options.clone() />
                {hydrate.then(|| view! { <HydrationScripts options /> })}
                <MetaTags />
                {preload_ads.then(|| view! {
                    // Warm the AdSense connection and fetch the loader script in
                    // parallel with WASM without executing it before hydration:
                    // `Ad` still injects the `<script>` from a post-hydration
                    // Effect so AdSense never mutates the SSR DOM under tachys.
                    <link
                        rel="preconnect"
                        href="https://pagead2.googlesyndication.com"
                        crossorigin="anonymous"
                    />
                    <link
                        rel="dns-prefetch"
                        href="https://googleads.g.doubleclick.net"
                    />
                    <link
                        rel="preload"
                        r#as="script"
                        href=crate::components::ad::ADSENSE_LOADER_URL
                        crossorigin="anonymous"
                    />
                })}
                {(!plugin_page).then(|| view! {
                    <script async src="https://www.googletagmanager.com/gtag/js?id=G-WYVZLM39M3"></script>
                    <script>
    "window.dataLayer = window.dataLayer || [];function gtag(){dataLayer.push(arguments);}gtag('js', new Date());gtag('config', 'G-WYVZLM39M3');"
                    </script>
                })}
            </head>
            <body translate="no" class="notranslate">
                <App />
                // End-of-document sentinel for the client's truncation guard
                // (GlitchTip #6831). The wasm bootstrap `HydrationScripts`
                // emits is a *deferred module script in `<head>`*, so it runs
                // as soon as parsing finishes — and a stalled or cut-off SSR
                // response still "finishes" parsing, just with most of the
                // body missing (`document.readyState === "complete"` with two
                // body children instead of ~10). Hydrating that partial DOM
                // walks tachys straight into `failed_to_cast_element` and
                // panics at `hydration.rs:163`. This element streams last, so
                // the client can tell a complete document from a truncated one
                // by asking whether it arrived. See `hydrate()` in
                // ultros-client. Item routes are `SsrMode::InOrder`, so
                // "sentinel present" really does mean "everything before it
                // arrived".
                <div id=SSR_END_SENTINEL_ID hidden></div>
            </body>
        </html>
    }
}

#[component]
pub fn Footer() -> impl IntoView {
    let git_hash = env!("GIT_HASH");
    let i18n = use_i18n();
    view! {
        <footer class="site-footer bg-[color:var(--color-background)] border-t border-[color:var(--color-outline)] mt-12">
            <div class="mx-auto max-w-7xl px-4 sm:px-6 lg:px-8 py-12 space-y-8">
                <div class="flex flex-wrap justify-center items-center gap-x-8 gap-y-4">
                    <a
                        href=DISCORD_INVITE
                        class="btn-ghost opacity-80 hover:opacity-100"
                    >
                        <Icon aria_hidden=true icon=i::BsDiscord width="1.2em" height="1.2em" /><span>{t!(i18n, discord)}</span>
                    </a>
                    <a
                        href="https://github.com/akarras/ultros"
                        class="btn-ghost opacity-80 hover:opacity-100"
                    >
                        <Icon aria_hidden=true icon=i::IoLogoGithub width="1.2em" height="1.2em" /><span>{t!(i18n, github)}</span>
                    </a>
                    <AppLink
                        href="/api-docs"
                        attr:class="btn-ghost opacity-80 hover:opacity-100"
                    >
                        <Icon aria_hidden=true icon=i::BsCodeSlash width="1.2em" height="1.2em" /><span>{t!(i18n, api_docs)}</span>
                    </AppLink>
                    <AppLink
                        href="/help"
                        attr:class="btn-ghost opacity-80 hover:opacity-100"
                    >
                        <Icon aria_hidden=true icon=i::BsBook width="1.2em" height="1.2em" /><span>{t!(i18n, help_label)}</span>
                    </AppLink>
                    <AppLink
                        href="/about"
                        attr:class="btn-ghost opacity-80 hover:opacity-100"
                    >
                        <Icon aria_hidden=true icon=i::BsInfoCircle width="1.2em" height="1.2em" /><span>{t!(i18n, about)}</span>
                    </AppLink>
                </div>
                <div class="divider opacity-50"></div>
                <div class="text-center space-y-3 muted text-sm max-w-3xl mx-auto">
                    <p>
                        {t!(i18n, ultros_development_suggestion)}
                    </p>
                    <p>
                        <a
                            href="https://universalis.app/"
                            class="text-[color:var(--color-text)] underline decoration-dotted hover:decoration-solid underline-offset-4"
                        >
                            <Icon aria_hidden=true icon=i::FaSpaghettiMonsterFlyingSolid width="1.2em" height="1.2em" attr:class="inline mr-1" />
                            "Universalis"
                        </a>
                        " · " {t!(i18n, made_using_universalis)}
                    </p>
                    <p>
                        {t!(i18n, version)} ": "
                        <a
                            href=format!("https://github.com/akarras/ultros/commit/{git_hash}")
                            class="text-[color:var(--color-text)] font-mono underline decoration-dotted hover:decoration-solid underline-offset-4"
                        >
                            {git_hash}
                        </a>
                    </p>
                    <p class="flex flex-wrap justify-center items-center gap-x-4 gap-y-1">
                        <AppLink
                            href="/privacy"
                            attr:class="text-[color:var(--color-text)] underline decoration-dotted hover:decoration-solid underline-offset-4"
                        >
                            {t!(i18n, privacy_policy_title)}
                        </AppLink>
                        <span aria-hidden="true">"·"</span>
                        <AppLink
                            href="/cookie-policy"
                            attr:class="text-[color:var(--color-text)] underline decoration-dotted hover:decoration-solid underline-offset-4"
                        >
                            {t!(i18n, privacy_policy_cookie_link)}
                        </AppLink>
                    </p>
                    <p class="text-xs pt-4">
                        {t!(i18n, final_fantasy_copyright)}
                    </p>
                </div>
            </div>
        </footer>
    }.into_any()
}

#[component]
pub fn App() -> impl IntoView {
    info!("app run!");
    let cookies = Cookies::new();
    provide_meta_context();
    view! {
        <I18nContextProvider cookie_options=leptos_use::UseCookieOptions::default().path("/")>
            <AppInner cookies />
        </I18nContextProvider>
    }
}

/// Name of the cookie `leptos_i18n` stores an explicit language choice in.
const I18N_PREF_COOKIE: &str = "i18n_pref_locale";

/// The UI locale to start a first-time visitor in, from the region their IP
/// resolved to. `None` means "leave the locale alone".
///
/// This is only an initial guess for visitors who never picked a language:
/// an explicit `?lang=` on the URL or a stored preference cookie always wins,
/// and it only ever moves *off* English (the default), so a visitor whose
/// browser language already resolved to e.g. `ja` is untouched.
pub(crate) fn region_locale_guess(
    region: Option<&str>,
    explicit_locale: Option<Locale>,
    has_pref_cookie: bool,
    current_locale: Locale,
) -> Option<Locale> {
    if explicit_locale.is_some() || has_pref_cookie || current_locale != Locale::en {
        return None;
    }
    match region? {
        "Japan" => Some(Locale::ja),
        "中国" => Some(Locale::cn),
        "한국" => Some(Locale::ko),
        _ => None,
    }
}

#[component]
pub fn AppInner(cookies: Cookies) -> impl IntoView {
    let i18n = use_i18n();
    let explicit_locale = social_meta::request_locale();
    if let Some(locale) = explicit_locale {
        i18n.set_locale(locale);
    }
    let region = use_context::<GuessedRegion>();
    #[cfg(feature = "hydrate")]
    let region_for_tags = region.clone();
    // The region guess is applied synchronously, on both sides, exactly like
    // the explicit `?lang=` above. `GuessedRegion` comes from the same request
    // (server: the resolved IP region; client: the SSR bootstrap payload), so
    // the server renders ja/cn/ko HTML with a matching `<html lang>`, the
    // client loads that locale's game-data pack before hydrating, and the
    // hydration walk meets a DOM built from the very same locale.
    //
    // This used to run in an `Effect`, i.e. only on the client: the server
    // rendered English, and the client's switch rewrote every translated text
    // node while tachys was still hydrating across `Suspense` boundaries. The
    // cursor then landed on a node the view tree did not expect and panicked
    // (`Element::cast_from(cursor.current()).unwrap()`, tachys `svg/mod.rs:306`)
    // — GlitchTip #7309, still firing from CN clients after deferring the
    // switch by an animation frame (#1405), because the item page's boundaries
    // hydrate several frames later than that.
    let has_pref_cookie = cookies
        .get_cookie(I18N_PREF_COOKIE)
        .0
        .get_untracked()
        .is_some();
    if let Some(new_locale) = region_locale_guess(
        region.as_ref().map(|r| r.0.as_str()),
        explicit_locale,
        has_pref_cookie,
        i18n.get_locale_untracked(),
    ) {
        i18n.set_locale(new_locale);
        #[cfg(feature = "hydrate")]
        {
            // The client picked its game-data pack from the SSR `<html lang>`,
            // so after a server-side guess the right pack is already loaded and
            // there is nothing to swap. Only a page whose HTML was not rendered
            // with this guess (a mount without SSR, a cached English page)
            // needs the pack reloaded — and that must not touch `DataRevision`
            // until hydration is over, for the same reason as above.
            let loaded = use_context::<LoadedGameDataLocale>();
            if loaded.as_ref().map(|l| l.0.as_str()) != Some(new_locale.as_str()) {
                // `reload_locale_data` reads `DataRevision` out of context, and
                // a raw animation-frame callback runs with no reactive owner,
                // so carry this one across.
                let owner = Owner::current();
                let apply = move || components::language_picker::reload_locale_data(new_locale);
                leptos::leptos_dom::helpers::request_animation_frame(move || match owner {
                    Some(owner) => owner.with(apply),
                    None => apply(),
                });
            }
        }
    }
    ultros_ui::components::hover_card::provide_hover_card_context();
    provide_context(cookies);
    ultros_frontend_core::plugin_browser::provide_availability();
    provide_unpicked_region();
    provide_context(CheapestPrices::new());
    provide_context(GlobalLastCopiedText(RwSignal::new(None)));
    provide_context(RecentItems::new());
    provide_theme_settings();
    provide_side_nav_settings();
    provide_platform_hotkeys();
    provide_toast_context();
    provide_app_update_context();
    provide_xiv_data_revision();
    provide_on_hand_context();
    ws::realtime::provide_realtime_context();
    provide_inbox();
    provide_guest_alerts();
    // The device-list runtime only exists in a browser tab; without it the
    // add-to-list modals offer account lists only.
    #[cfg(feature = "hydrate")]
    list_doc::bridge::provide_local_lists();
    // AnimationContext::provide();
    let root_node_ref = NodeRef::<Div>::new();
    #[cfg(feature = "hydrate")]
    {
        provide_hotkeys_context(root_node_ref, false, scopes!());
    }
    // Sentry context tags — locale + guessed region track the user's
    // i18n state. The route tag lives in <SentryRouteTag/> below since
    // use_location() requires Router context.
    #[cfg(feature = "hydrate")]
    {
        Effect::new(move |_| {
            let locale = i18n.get_locale();
            set_sentry_tag("locale", locale.as_str());
            if let Some(region) = region_for_tags.as_ref() {
                set_sentry_tag("region.guessed", &region.0);
            }
        });
    }

    view! {
        <Title text="Ultros" />
        // Start the hydration data download while WASM is loading. Resolve
        // this after query/cookie/region locale selection so the preload and
        // the client's fetch use the same content-addressed language pack.
        // Fetch preloads need CORS mode even for same-origin URLs to be reused.
        {(!workspace::server_only()).then(|| view! { <Link
            id="game-data-preload"
            rel="preload"
            as_="fetch"
            crossorigin="anonymous"
            fetchpriority="low"
            href=xiv_gen_db::startup_url(i18n.get_locale_untracked().as_str())
        /> })}
        // Background gradient
        <div class="fixed inset-0 -z-10" style="background-color: var(--color-background);">
            <div class="absolute inset-0" style="background-image: radial-gradient(80% 60% at 50% 30%, var(--decor-spot), transparent 60%);" />
        </div>
        <div node_ref=root_node_ref class="min-h-screen flex flex-col m-0">
            <ToastContainer />
            <InboxLive />
            <GuestAlertEvaluator />
            <UpdateBanner />
            <Router>
                <SentryRouteTag />
                <ReloadWhenStale />
                <social_meta::ShareLocale />
                <social_meta::SocialMetadata />
                <AppShell>
                    <Routes fallback=NotFound>
                        <components::virtual_grid::fixture::GridFixtureRoutes/>
                        <Route path=path!("") view=HomePage />
                        <ParentRoute path=path!("plugin") view=PluginLayout ssr=SsrMode::InOrder>
                            <Route path=path!("") view=PluginSetup ssr=SsrMode::InOrder />
                            <Route path=path!("verify") view=PluginVerify ssr=SsrMode::InOrder />
                            <Route path=path!("devices") view=PluginDevices ssr=SsrMode::InOrder />
                            <Route path=path!("*any") view=PluginNotFound ssr=SsrMode::InOrder />
                        </ParentRoute>
                        <ParentRoute path=path!("retainers") view=Retainers>
                            <Route path=path!("edit") view=EditRetainers />
                            <Route path=path!("undercuts") view=RetainerUndercuts />
                            <Route path=path!("listings") view=RetainerListings />
                            <Route path=path!("listings/:id") view=SingleRetainerListings />
                            <Route path=path!("") view=RetainersBasePath />
                        </ParentRoute>
                        <Route path=path!("alerts") view=Alerts />
                        <Route path=path!("groups") view=Groups />
                        <Route path=path!("groups/:id") view=GroupDetail />
                        <Route path=path!("group/invite/:invite_id") view=GroupInviteAccept />
                        <ParentRoute path=path!("list") view=Lists>
                            <Route path=path!("invite/:invite_id") view=ListInviteAccept />
                            <Route path=path!("device/:device_id") view=GuestListRoute />
                            <Route path=path!(":id") view=ListRoute />
                            <Route path=path!("") view=EditLists />
                        </ParentRoute>
                        <ParentRoute path=path!("items") view=ItemExplorer>
                            <Route path=path!("jobset/:jobset/set/:ilvl") view=JobSetDetail />
                            <Route path=path!("jobset/:jobset") view=JobItems />
                            <Route path=path!("category/:category") view=CategoryItems />
                            <Route path=path!("") view=DefaultItems />
                        </ParentRoute>
                        // #6831: the item page's data (`listing_resource`) is
                        // slow in production, so its several `<Suspense>`/`<Transition>`
                        // boundaries actually suspend and stream out-of-order. That OOO
                        // template-relocation is what desyncs tachys' hydration marker
                        // walk (`hydration.rs` `failed_to_cast_marker_node`, "expected a
                        // marker node, found <tr>") — the single largest GlitchTip issue.
                        // Two component-level fixes (#933, #939) that reshaped the
                        // listings `<For>` did not stop it. Locally the resource resolves
                        // instantly, so the page renders in document order and hydrates
                        // cleanly — which is exactly what `InOrder` streaming reproduces
                        // in production. Force it here so the item page never streams OOO.
                        <Route
                            path=path!("item/:world/:id")
                            view=ItemView
                            ssr=SsrMode::InOrder
                        />
                        <Route path=path!("item/:id") view=ItemView ssr=SsrMode::InOrder />
                        <Route path=path!("flip-finder") view=Analyzer />
                        <Route path=path!("analyzer") view=LegacyAnalyzerRedirect />
                        <Route path=path!("flip-finder/:world") view=AnalyzerWorldView />
                        <Route path=path!("vendor-resale") view=VendorResale />
                        <Route path=path!("vendor-resale/:world") view=VendorWorldView />
                        <Route path=path!("recipe-analyzer/:world?") view=RecipeAnalyzer />
                        <Route path=path!("recipe/:id") view=RecipeView />
                        <Route path=path!("npc/:id") view=NpcView />
                        <Route path=path!("fc-crafting-analyzer") view=FCCraftingAnalyzer />
                        <Route path=path!("fc-crafting-analyzer/:world") view=FCCraftingAnalyzer />
                        <Route path=path!("leve-analyzer/:world?") view=LeveAnalyzer />
                        <Route path=path!("scrip-sources/:world?") view=ScripSources />
                        <Route path=path!("venture-analyzer/:world?") view=VentureAnalyzer />
                        <Route path=path!("vendor-sell/:world?") view=VendorSell />
                        <Route path=path!("analyzer/:world") view=LegacyAnalyzerRedirect />
                        <Route path=path!("trends/:world") view=Trends />
                        <Route path=path!("trends") view=Trends />
                        <Route path=path!("settings") view=Settings />
                        <Route path=path!("welcome") view=Welcome />
                        <Route path=path!("help") view=HelpIndex />
                        <Route path=path!("help/:topic") view=HelpArticle />
                        // The history is fetched from `/api/v1/changelog` rather
                        // than compiled into the bundle, so the page's content
                        // sits behind a `Suspense`. `InOrder` keeps that content
                        // in the initial HTML, in document order, the way it was
                        // when the entries were a static array — out-of-order
                        // streaming would hand crawlers the skeleton instead.
                        <Route
                            path=path!("changelog")
                            view=Changelog
                            ssr=SsrMode::InOrder
                        />
                        <Route
                            path=path!("api-docs")
                            view=ApiDocs
                            ssr=SsrMode::InOrder
                        />
                        <Route path=path!("profile") view=Profile />
                        <Route path=path!("profile/gil") view=GilDashboard />
                        <Route path=path!("privacy") view=PrivacyPolicy />
                        <Route path=path!("cookie-policy") view=CookiePolicy />
                        <Route path=path!("about") view=About />
                        <Route path=path!("bot") view=BotGuide />
                        <Route path=path!("history") view=History />
                        <ParentRoute path=path!("currency-exchange") view=CurrencyExchange>
                            <Route path=path!(":id") view=ExchangeItem />
                            <Route path=path!("") view=CurrencySelection />
                        </ParentRoute>
                        // Unknown addresses are a route, not only the `fallback`.
                        // For a `fallback` the router disposes the page being left
                        // right away, before that page's pending effects have run,
                        // and they panic on the disposed signals: the 404 shows but
                        // the client is dead. Between routes it swaps in a safe
                        // order. Must stay last. The server leaves this pattern out
                        // of its own route table (see `CATCH_ALL_ROUTE`).
                        <Route path=path!("*any") view=NotFound />
                    </Routes>
                </AppShell>
            </Router>
        </div>
        <Footer />
    }
}

/// Sets a Sentry `route` tag whenever the URL path changes. Lives inside
/// `<Router>` because `use_location()` requires Router context. SSR
/// renders nothing and never hits the effect.
#[component]
fn SentryRouteTag() -> impl IntoView {
    #[cfg(feature = "hydrate")]
    {
        let location = leptos_router::hooks::use_location();
        Effect::new(move |_| {
            let path = location.pathname.get();
            set_sentry_tag("route", &path);
        });
    }
}

/// Once an update is pending, the next client-side route change becomes a
/// full page load, so the user lands on the requested page with the current
/// wasm bundle. Only `pathname` is watched: query-string changes (filters,
/// sort, world pickers) keep the user on the page and never reload. Must be
/// mounted inside `<Router>` because `use_location()` needs router context.
#[component]
fn ReloadWhenStale() -> impl IntoView {
    #[cfg(feature = "hydrate")]
    {
        use crate::global_state::app_update::use_app_update;
        let location = leptos_router::hooks::use_location();
        let update = use_app_update();
        Effect::new(move |previous: Option<String>| {
            let path = location.pathname.get();
            // Skip the first run: the path the page loaded on is not a navigation.
            let navigated = previous.as_deref().is_some_and(|p| p != path);
            // Untracked on purpose: fire on navigation, not on detection.
            let stale = update.is_some_and(|u| u.pending.get_untracked().is_some());
            if navigated && stale {
                // The router publishes its destination before suspended routes
                // finish and pushState updates the address bar. Reloading the
                // browser's current URL here can send the user back to the page
                // they are leaving; load the router's destination explicitly.
                let search = location.search.get_untracked();
                let hash = location.hash.get_untracked();
                let mut destination = path.clone();
                if !search.is_empty() {
                    destination.push('?');
                    destination.push_str(&search);
                }
                destination.push_str(&hash);
                let browser_location = window().location();
                if let Ok(origin) = browser_location.origin() {
                    let _ = browser_location.set_href(&format!("{origin}{destination}"));
                }
            }
            path
        });
    }
}

pub mod script_escape;

#[cfg(all(test, feature = "ssr"))]
mod boot_progress_tests {
    /// The pre-wasm boot script embeds every locale's strings, so a locale
    /// missing from the map would silently fall back to English.
    #[test]
    fn boot_script_carries_every_locale() {
        let script = super::boot_progress_script();
        for locale in ["en", "ja", "de", "fr", "cn", "ko", "tc"] {
            assert!(script.contains(&format!("\"{locale}\":{{")), "{locale}");
        }
        assert!(script.contains("Loading is taking longer than expected"));
        assert!(script.contains("読み込み中…"));
        // Nothing in the payload may close the inline <script> element.
        assert!(!script.contains("</"));
        // Translations reach the DOM only as text, never as markup.
        assert!(!script.contains("innerHTML"));
    }
}

#[cfg(all(test, feature = "ssr"))]
mod translation_boundary_tests {
    use crate::i18n::*;
    use leptos::prelude::*;

    #[test]
    fn shared_context_translates_and_renders_across_the_crate_boundary() {
        let _ = any_spawner::Executor::init_futures_executor();
        let owner = Owner::new();
        owner.with(|| {
            let context = leptos_i18n::context::init_i18n_context::<ultros_i18n::i18n::Locale>();
            provide_context(context);
            let i18n = crate::i18n_fallback::use_i18n_or_default();

            i18n.set_locale(Locale::fr);
            assert_eq!(context.get_locale_untracked(), Locale::fr);
            assert_eq!(
                t_string!(i18n, market_ingredient_label, item = "Bronze").to_string(),
                "Ingrédient : Bronze"
            );
            let html = view! { <span>{t!(i18n, npc_location_unknown)}</span> }.to_html();
            assert!(html.contains("Emplacement indisponible"));

            context.set_locale(Locale::en);
            assert_eq!(
                t_string!(i18n, npc_location_unknown).to_string(),
                "Location unavailable"
            );
        });
    }

    #[test]
    fn ad_renders_configured_slot_format_and_clean_chrome() {
        use crate::components::ad::{Ad, DesktopAdRail};
        let _ = any_spawner::Executor::init_futures_executor();
        let owner = Owner::new();
        owner.with(|| {
            provide_context(leptos_i18n::context::init_i18n_context::<
                ultros_i18n::i18n::Locale,
            >());
            provide_context(axum::http::Request::new(()).into_parts().0);
            provide_context(crate::global_state::cookies::Cookies::new());

            let html = view! {
                <Ad
                    class="ad-banner-ins"
                    ad_slot="9999999999"
                    format="horizontal"
                    full_width_responsive=true
                />
            }
            .to_html();
            assert!(html.contains("data-ad-slot=\"9999999999\""), "{html}");
            assert!(html.contains("data-ad-format=\"horizontal\""), "{html}");
            assert!(
                html.contains("data-full-width-responsive=\"true\""),
                "{html}"
            );
            assert!(html.contains("ad-banner-ins"), "{html}");
            assert!(html.contains("ad-badge-trigger"), "{html}");
            assert!(html.contains("aria-haspopup=\"dialog\""), "{html}");
            assert!(html.contains("aria-expanded=\"false\""), "{html}");
            assert!(
                !html.contains("href=\"/settings"),
                "ad wrapper should keep the settings disclaimer inside its closed badge popover: {html}"
            );

            let rail_html = view! { <DesktopAdRail /> }.to_html();
            assert!(rail_html.contains("sticky top-4"), "{rail_html}");
            assert!(!rail_html.contains("top-24"), "{rail_html}");
            assert!(rail_html.contains("ad-rail-ins"), "{rail_html}");
        });
    }

    #[test]
    fn ad_block_notice_renders_only_when_detected_and_ads_enabled() {
        use crate::components::ad::{AdBlockNotice, provide_ad_block_state};
        let _ = any_spawner::Executor::init_futures_executor();

        let owner = Owner::new();
        owner.with(|| {
            provide_context(leptos_i18n::context::init_i18n_context::<
                ultros_i18n::i18n::Locale,
            >());
            provide_context(axum::http::Request::new(()).into_parts().0);
            provide_context(crate::global_state::cookies::Cookies::new());
            let ad_block = provide_ad_block_state();

            let initial_html = view! { <AdBlockNotice /> }.to_html();
            assert!(
                !initial_html.contains("ad-block-notice"),
                "notice must stay hidden until an ad blocker is detected: {initial_html}"
            );

            ad_block.mark_detected();
            let detected_html = view! { <AdBlockNotice /> }.to_html();
            assert!(detected_html.contains("ad-block-notice"), "{detected_html}");
            assert!(
                detected_html.contains("Using an ad blocker?"),
                "{detected_html}"
            );
            assert!(detected_html.contains("Turn off ads"), "{detected_html}");
            assert!(detected_html.contains("Dismiss"), "{detected_html}");
        });

        let opted_out_owner = Owner::new();
        opted_out_owner.with(|| {
            provide_context(leptos_i18n::context::init_i18n_context::<
                ultros_i18n::i18n::Locale,
            >());
            let req = axum::http::Request::builder()
                .header("Cookie", "HIDE_ADS=true")
                .body(())
                .unwrap();
            provide_context(req.into_parts().0);
            provide_context(crate::global_state::cookies::Cookies::new());
            let ad_block = provide_ad_block_state();
            ad_block.mark_detected();

            let opted_out_html = view! { <AdBlockNotice /> }.to_html();
            assert!(
                !opted_out_html.contains("ad-block-notice"),
                "notice must stay hidden when HIDE_ADS=true cookie is set: {opted_out_html}"
            );
        });
    }

    #[test]
    fn footer_links_privacy_and_cookie_policies() {
        let _ = any_spawner::Executor::init_futures_executor();
        let owner = Owner::new();
        owner.with(|| {
            let context = leptos_i18n::context::init_i18n_context::<ultros_i18n::i18n::Locale>();
            provide_context(context);
            let html = view! { <super::Footer /> }.to_html();
            assert!(html.contains("href=\"/privacy\""), "{html}");
            assert!(html.contains("href=\"/cookie-policy\""), "{html}");
            assert!(html.contains("Privacy Policy"), "{html}");
            assert!(html.contains("Cookie Policy"), "{html}");
            assert!(html.contains("href=\"/api-docs\""), "{html}");
            assert!(html.contains("API Docs"), "{html}");
            assert!(!html.contains("Patreon"), "{html}");
            assert!(!html.contains("leekspin"), "{html}");
            assert!(!html.contains("ratata"), "{html}");
        });
    }
}

#[cfg(test)]
mod error_filter_wiring {
    /// The beforeSend noise filter is maintained in error_filter.js and
    /// pulled into the reporting script via `include_str!`. The JS logic is
    /// exercised by `integration/error-filter.test.cjs`; this test guards the
    /// Rust↔JS contract — that the file is still compiled in and still carries
    /// each predicate's load-bearing token. If someone deletes one of these,
    /// the corresponding GlitchTip flood silently returns.
    const FILTER_JS: &str = include_str!("error_filter.js");

    #[test]
    fn filter_defines_the_drop_predicate_called_by_before_send() {
        assert!(
            FILTER_JS.contains("window.__ultrosShouldDropEvent ="),
            "error_filter.js must define the predicate beforeSend invokes",
        );
    }

    #[test]
    fn filter_keeps_each_noise_category_signal() {
        // Category 1: bundle fetch aborts, incl. the dynamic-import variant.
        assert!(FILTER_JS.contains("Failed to fetch dynamically imported module"));
        assert!(FILTER_JS.contains("WebAssembly compilation aborted"));
        // Category 2: injected-WebView document TypeError.
        assert!(FILTER_JS.contains("HTMLDocument.c"));
        // Category 3: hydration-panic flood, gated behind an injecting-
        // population fingerprint. The stale-Chrome check must read the live UA
        // (the browser tag is server-derived and absent in beforeSend), so the
        // navigator read is the load-bearing part.
        assert!(FILTER_JS.contains("isStaleChromeMajor"));
        // Google's rendering crawlers run a current Chrome, so they're matched
        // by UA instead (#8064).
        assert!(FILTER_JS.contains("isGoogleCrawlerUA"));
        assert!(FILTER_JS.contains("navigator.userAgent"));
        assert!(FILTER_JS.contains("hydration.rs"));
        // The cascade shapes are recognized WITHOUT the tachys breadcrumb (it
        // is not in the array the SDK hands beforeSend): the `RefCell already
        // borrowed` cascade via the js-sys futures-executor rust_panic location,
        // and the unhandled wasm trap via its anchored RuntimeError value in
        // every engine's wording. Deleting either silently re-opens the
        // #6661/#4908/#6570 flood.
        assert!(FILTER_JS.contains("ULTROS_JSSYS_EXECUTOR_RE"));
        assert!(FILTER_JS.contains("BARE_TRAP_VALUE_RE.test(ex.value)"));
        // Under panic=immediate-abort every prod panic is that bare trap, so
        // the trap is dropped only AFTER symbolication, and only when its top
        // frames are tachys hydration code. beforeSend calls both hooks;
        // losing the second would drop every candidate trap, losing the first
        // would re-open the flood.
        assert!(FILTER_JS.contains("window.__ultrosIsInjectedTrapCandidate ="));
        assert!(FILTER_JS.contains("window.__ultrosShouldDropSymbolicatedTrap ="));
        assert!(FILTER_JS.contains("tachys::hydration::"));
        // Category 3 (modern-Chrome translation population): the injected
        // <font> DOM fingerprint that catches the flood the stale-UA check
        // misses. Removing it silently re-opens the #3005/#4911/#6406 flood.
        assert!(FILTER_JS.contains("hasInjectedTranslationFont"));
        assert!(FILTER_JS.contains("getElementsByTagName"));
        // Category 4: empty promise rejections.
        assert!(FILTER_JS.contains("Non-Error promise rejection captured with value: undefined"));
        // Category 5: leptos hydration-bootstrap ReferenceErrors stripped by a
        // proxy/crawler. Removing it re-opens the #6620/#6667/#6760/#6761 flood.
        assert!(FILTER_JS.contains("isStrippedHydrationBootstrap"));
        // Category 6 is retired on purpose: production wasm is built with
        // `panic = "immediate-abort"`, so the onerror `RuntimeError:
        // unreachable` IS the panic report (symbolicated by
        // wasm_symbolicate.js) and must never be dropped on frame shape.
        // Guard against the dedup being reintroduced.
        assert!(!FILTER_JS.contains("isRedundantWasmUnreachableTrap"));
        // Category 7: the redundant `RefCell already borrowed` executor cascade,
        // dropped unconditionally when its rust_panic.location is the js-sys
        // futures executor. Deleting it silently re-opens the #6758 flood (the
        // single largest issue).
        assert!(FILTER_JS.contains("isExecutorReentryCascade"));
        assert!(FILTER_JS.contains("RefCell already borrowed"));
        // Category 8: errors thrown entirely inside a third-party analytics /
        // ads / CDN-telemetry script (Cloudflare Insights beacon, gtag, AdSense,
        // funding-choices). Removing it re-opens the external-script noise (the
        // #6836 Cloudflare-beacon class). The host allowlist must NOT contain
        // ultros.app / the pkg bundle, or a real Ultros bug could be swept up.
        assert!(FILTER_JS.contains("isThirdPartyScriptError"));
        assert!(FILTER_JS.contains("ULTROS_THIRD_PARTY_SCRIPT_HOST_RE"));
        // Cloudflare's edge scripts under /cdn-cgi/ on our own origin (#7996).
        assert!(FILTER_JS.contains("ULTROS_CLOUDFLARE_EDGE_PATH_RE"));
        // Category 11: a bundle module whose body a scraper emptied
        // (#8165-#8169).
        assert!(FILTER_JS.contains("isStubbedBundleModule"));
        assert!(FILTER_JS.contains("mod.default is not a function"));
        // Category 12: a frameless AbortError rejection nobody observed
        // (third-party teardown on client-side navigation, #8170/#8171).
        assert!(FILTER_JS.contains("isUnobservedAbortRejection"));
        // Category 13: every frame is a browser extension's or an injected
        // bare-named script's (#8172/#8173).
        assert!(FILTER_JS.contains("isExtensionScriptError"));
        assert!(FILTER_JS.contains("chrome|moz|safari|safari-web|ms-browser"));
    }

    /// Same contract for the wasm symbolicator: beforeSend calls
    /// `window.__ultrosSymbolicateEvent`, production traps rely on its
    /// `rust-wasm-trap` fingerprint to group across deploys, and every map
    /// URL is a module URL with `.wasm` swapped for `.symbols` — which is
    /// what lets a `--split` chunk's frames resolve against that chunk's own
    /// map. The JS logic is exercised by
    /// `integration/wasm-symbolicate.test.cjs`.
    const SYMBOLICATE_JS: &str = include_str!("wasm_symbolicate.js");

    #[test]
    fn symbolicator_defines_the_hook_called_by_before_send() {
        assert!(SYMBOLICATE_JS.contains("window.__ultrosSymbolicateEvent ="));
        assert!(SYMBOLICATE_JS.contains("\"rust-wasm-trap\""));
        assert!(SYMBOLICATE_JS.contains("\".symbols\""));
    }
}

#[cfg(test)]
mod region_locale_guess_tests {
    use super::region_locale_guess;
    use crate::i18n::Locale;

    #[test]
    fn first_visit_from_a_guessed_region_starts_in_that_language() {
        assert_eq!(
            region_locale_guess(Some("Japan"), None, false, Locale::en),
            Some(Locale::ja)
        );
        assert_eq!(
            region_locale_guess(Some("中国"), None, false, Locale::en),
            Some(Locale::cn)
        );
        assert_eq!(
            region_locale_guess(Some("한국"), None, false, Locale::en),
            Some(Locale::ko)
        );
    }

    #[test]
    fn other_regions_and_no_region_leave_the_locale_alone() {
        assert_eq!(
            region_locale_guess(Some("North-America"), None, false, Locale::en),
            None
        );
        assert_eq!(region_locale_guess(None, None, false, Locale::en), None);
    }

    #[test]
    fn an_explicit_choice_always_wins() {
        // `?lang=en` from Japan stays English.
        assert_eq!(
            region_locale_guess(Some("Japan"), Some(Locale::en), false, Locale::en),
            None
        );
        // A stored preference (including one for English) is never overridden,
        // otherwise switching back to English would undo itself on reload.
        assert_eq!(
            region_locale_guess(Some("中国"), None, true, Locale::en),
            None
        );
    }

    #[test]
    fn a_browser_language_that_already_resolved_is_kept() {
        assert_eq!(
            region_locale_guess(Some("中国"), None, false, Locale::ja),
            None
        );
    }
}
