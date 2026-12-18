//! Direct streaming HTML document shell for server-rendered Topcoat pages.
//!
//! Renders the shared application frame (`<head>`, sidebar, toolbar, page
//! sections, deferred stream, mobile bar, ad placements, footer) directly into
//! contiguous buffers without allocating a Leptos reactive graph, router,
//! unused client contexts, blocking SSR resources, or tachys hydration markers.
use super::cookie;
use crate::leptos::Document;
use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use futures::{StreamExt, stream};
use std::fmt::Write as _;
use ultros_app::workspace::{
    AD_CLIENT, ADSENSE_LOADER_URL, DALAMUD_COOKIE, DISCORD_INVITE, Frame, ITEM_READY_JS,
    InitialTheme, PLUGIN_LINK_BOOTSTRAP_JS, Page, Placement, SSR_END_SENTINEL_ID,
    THEME_BOOTSTRAP_JS, ad_slots, error_reporting_script_for_ssr, icons, setup_available,
    social_head_en,
};
use ultros_server_core::lists_readonly::lists_readonly;

const GIT_HASH: &str = env!("GIT_HASH");

fn write_escaped(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
}

fn section_of(path: &str) -> &str {
    let path = path.trim_matches('/');
    match path {
        "profile/gil" => "profile/gil",
        _ if path.starts_with("group/invite/") => "groups",
        _ => path.split('/').next().unwrap_or_default(),
    }
}

fn request_hides_ads(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(';'))
        .any(|pair| {
            let Some((name, value)) = pair.split_once('=') else {
                return false;
            };
            name.trim() == "HIDE_ADS" && value.trim().eq_ignore_ascii_case("true")
        })
}

fn nav_link_attr(browse_sections: &[&str], section: &str, signed_in: bool) -> &'static str {
    if !browse_sections.contains(&section) {
        return "";
    }
    if signed_in {
        r#" data-topcoat-link="never""#
    } else {
        r#" data-topcoat-link="intent""#
    }
}

fn world_href(home: Option<&str>, with_world: &str, no_world: &str) -> String {
    match home {
        Some(world) => {
            let encoded = url::form_urlencoded::byte_serialize(world.as_bytes())
                .collect::<String>()
                .replace('+', "%20");
            with_world.replace("{world}", &encoded)
        }
        None => no_world.to_owned(),
    }
}

fn write_ad_unit(out: &mut String, ad_class: &str, ad_slot: &str, placement: &str) {
    let info_icon = icons::svg("BsInfoCircle", Some("0.95em"), Some("0.95em"), None);
    let _ = write!(
        out,
        r#"<div class="ad" data-placement="{placement}"><div class="flex flex-col items-start gap-1 h-full"><div class="ad-badge-wrap"><button type="button" class="ad-badge-trigger" aria-haspopup="dialog" aria-expanded="false"><span>Advertisements</span>{info_icon}</button></div><ins class="adsbygoogle block {ad_class}" data-ad-client="{AD_CLIENT}" data-ad-slot="{ad_slot}"></ins></div></div>"#
    );
}

struct NavWriter<'a> {
    out: &'a mut String,
    active: &'a str,
    browse: &'a [&'a str],
    signed_in: bool,
}

impl NavWriter<'_> {
    fn item(&mut self, href: &str, section: &str, icon_name: &str, label: &str) {
        self.write(href, section, icon_name, label, "", false);
    }

    fn write(
        &mut self,
        href: &str,
        section: &str,
        icon_name: &str,
        label: &str,
        extra_html: &str,
        hero: bool,
    ) {
        let class = if hero {
            "side-nav-item side-nav-item-hero"
        } else {
            "side-nav-item"
        };
        let current = if self.active == section {
            r#" aria-current="page""#
        } else {
            ""
        };
        let link_attr = nav_link_attr(self.browse, section, self.signed_in);
        self.out.push_str(r#"<a href=""#);
        write_escaped(self.out, href);
        let _ = write!(
            self.out,
            r#"" class="{class}"{current}{link_attr}>{}<span class="side-nav-label">"#,
            icons::svg(icon_name, None, None, None)
        );
        write_escaped(self.out, label);
        self.out.push_str("</span>");
        self.out.push_str(extra_html);
        self.out.push_str("</a>");
    }
}

struct ShellParts {
    prefix: String,
    suffix: String,
    deferred: Option<futures::future::Shared<futures::future::BoxFuture<'static, String>>>,
    deferred_is_history: bool,
}

async fn build_parts(
    doc: &Document,
    path: &str,
    headers: &HeaderMap,
    frame: Frame,
    streaming: bool,
) -> ShellParts {
    let page = frame.page.expect("shell only handles Topcoat pages");
    let plugin_page = crate::web::plugin::browser::is_page(path);
    let hide_ads = request_hides_ads(headers);
    let allow_ads = !plugin_page && !hide_ads;
    let signed_in = doc.user.is_some();
    let theme = InitialTheme::from_cookies(
        cookie(headers, "theme_mode").as_deref(),
        cookie(headers, "theme_palette").as_deref(),
    );
    let collapsed = cookie(headers, "side_nav_collapsed").as_deref() == Some("true");
    let dalamud_labs = cookie(headers, DALAMUD_COOKIE).as_deref() == Some("true");
    let home = cookie(headers, "HOME_WORLD").and_then(|name| {
        doc.state
            .world_helper
            .lookup_world_by_name(&name)?
            .as_world()
            .map(|w| w.name.as_str())
    });

    // Skip blocking DB/plugin checks entirely for guests and default visitors.
    let (gil_nav_visible, plugin_available) = tokio::join!(
        async {
            let Some(user) = doc.user.as_ref() else {
                return false;
            };
            if dalamud_labs {
                return true;
            }
            doc.state
                .db
                .has_gil_history(user.id as i64)
                .await
                .unwrap_or(false)
        },
        async {
            if !dalamud_labs || plugin_page {
                return false;
            }
            let mut req_headers = HeaderMap::new();
            if let Some(host) = headers.get(header::HOST) {
                req_headers.insert(header::HOST, host.clone());
            }
            let Ok((status, bytes)) = doc
                .api
                .request(
                    axum::http::Method::GET,
                    "/api/v1/plugin/browser/info",
                    req_headers,
                    None,
                )
                .await
            else {
                return false;
            };
            if !status.is_success() {
                return false;
            }
            serde_json::from_slice::<ultros_api_types::plugin::PluginWebsiteInfo>(&bytes)
                .ok()
                .as_ref()
                .is_some_and(setup_available)
        }
    );

    let social = social_head_en(path);
    let browse = frame.browse_sections;
    let active = section_of(path);
    let theme_color = if theme.mode == "light" {
        "#f7f5fb"
    } else {
        "#100c19"
    };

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
        styles,
        ..
    } = page;

    let mut prefix = String::with_capacity(content.len() + secondary.len() + 14_000);
    let _ = write!(
        prefix,
        r#"<!DOCTYPE html><html lang="en" translate="no" class="notranslate" data-theme="{}" data-palette="{}"><head><meta charset="utf-8"><meta name="google" content="notranslate">"#,
        theme.mode, theme.palette
    );
    if doc.measure && !plugin_page {
        let _ = write!(prefix, "<script>{ITEM_READY_JS}</script>");
    }
    if let Some(beta) = doc.beta {
        let _ = write!(
            prefix,
            r#"<meta id="ultros-market-beta" name="ultros-market-beta" content="{}">"#,
            if beta.0 { "1" } else { "0" }
        );
    }
    if plugin_page {
        let _ = write!(
            prefix,
            r#"<meta id="ultros-plugin-document" name="ultros-plugin-document" content="true"><script>{PLUGIN_LINK_BOOTSTRAP_JS}</script>"#
        );
    }
    prefix.push_str(
        r#"<link rel="apple-touch-icon" sizes="180x180" href="/static/apple-touch-icon.png"><link rel="icon" type="image/png" sizes="32x32" href="/static/favicon-32x32.png"><link rel="icon" type="image/png" sizes="16x16" href="/static/favicon-16x16.png"><link rel="manifest" href="/static/site.webmanifest">"#,
    );
    let _ = write!(prefix, "<script>{THEME_BOOTSTRAP_JS}</script>");
    let _ = write!(
        prefix,
        r#"<link rel="stylesheet" href="/static/workspace-foundation.css?v={GIT_HASH}"><link rel="stylesheet" href="/static/workspace.css?v={GIT_HASH}">"#
    );
    for style in styles {
        let _ = write!(
            prefix,
            r#"<link rel="stylesheet" href="/static/workspace-{style}.css?v={GIT_HASH}">"#
        );
    }
    let _ = write!(
        prefix,
        r#"<link rel="preload" as="image" href="/static/workspace-icons.svg?v={GIT_HASH}">"#
    );
    if !browse.is_empty() {
        let _ = write!(
            prefix,
            r#"<link id="tc-runtime" rel="modulepreload" href="/static/workspace-runtime.js?v={GIT_HASH}">"#
        );
    }
    let viewer = doc.user.as_ref().map(|u| u.id);
    let readonly = lists_readonly();
    let _ = write!(
        prefix,
        r#"<script type="module" src="/static/workspace.js?v={GIT_HASH}#{viewer:?}-{readonly}"></script>"#
    );
    prefix.push_str("<title>");
    write_escaped(&mut prefix, &title);
    prefix.push_str(r#"</title><meta name="description" content=""#);
    write_escaped(&mut prefix, &description);
    prefix.push_str(r#""><meta property="og:title" content=""#);
    write_escaped(&mut prefix, &title);
    prefix.push_str(r#""><meta name="twitter:title" content=""#);
    write_escaped(&mut prefix, &title);
    prefix.push_str(r#""><meta property="og:description" content=""#);
    write_escaped(&mut prefix, &description);
    prefix.push_str(r#""><meta name="twitter:description" content=""#);
    write_escaped(&mut prefix, &description);
    let _ = write!(
        prefix,
        r#""><meta name="twitter:card" content="summary_large_image"><meta name="twitter:site" content="@ultros_app"><meta name="viewport" content="initial-scale=1.0,width=device-width,viewport-fit=cover"><meta name="theme-color" content="{theme_color}"><meta name="application-name" content="Ultros"><meta property="og:type" content="website"><meta property="og:site_name" content="Ultros"><meta property="og:url" content=""#
    );
    write_escaped(&mut prefix, &social.page_url);
    let _ = write!(
        prefix,
        r#""><meta property="og:locale" content="{}"><meta property="og:image" content=""#,
        social.locale
    );
    write_escaped(&mut prefix, &social.image_url);
    prefix.push_str(r#""><meta name="twitter:image" content=""#);
    write_escaped(&mut prefix, &social.image_url);
    prefix.push_str(r#""><meta property="og:image:alt" content=""#);
    write_escaped(&mut prefix, &social.image_alt);
    prefix.push_str(r#"">"#);
    for alt in social.alternates {
        let _ = write!(
            prefix,
            r#"<meta property="og:locale:alternate" content="{alt}">"#
        );
    }
    if noindex {
        prefix.push_str(r#"<meta name="robots" content="noindex">"#);
    }
    prefix.push_str(r#"<link rel="canonical" href=""#);
    write_escaped(&mut prefix, &canonical);
    prefix.push_str(r#"">"#);

    if !plugin_page && let Some(script) = error_reporting_script_for_ssr() {
        prefix.push_str("<script>");
        prefix.push_str(&script);
        prefix.push_str("</script>");
    }
    if allow_ads {
        let _ = write!(
            prefix,
            r#"<link rel="preconnect" href="https://pagead2.googlesyndication.com" crossorigin="anonymous"><link rel="dns-prefetch" href="https://googleads.g.doubleclick.net"><link rel="preload" as="script" href="{ADSENSE_LOADER_URL}" crossorigin="anonymous">"#
        );
    }
    if !plugin_page {
        prefix.push_str(
            r#"<script async src="https://www.googletagmanager.com/gtag/js?id=G-WYVZLM39M3"></script><script>window.dataLayer = window.dataLayer || [];function gtag(){dataLayer.push(arguments);}gtag('js', new Date());gtag('config', 'G-WYVZLM39M3');</script>"#,
        );
    }

    // Body + AppShell + SideNav
    prefix.push_str(r#"</head><body translate="no" class="notranslate"><div class="fixed inset-0 -z-10" style="background-color: var(--color-background);"><div class="absolute inset-0" style="background-image: radial-gradient(80% 60% at 50% 30%, var(--decor-spot), transparent 60%);"></div></div><div class="min-h-screen flex flex-col m-0"><div class="app-shell"#);
    if plugin_page {
        prefix.push_str(" app-shell-plugin");
    }
    if collapsed {
        prefix.push_str(" app-shell-collapsed");
    }
    prefix.push_str(r##""><a class="skip-content" href="#main-content">Skip to content</a>"##);

    // SideNav
    let home_link_attr = nav_link_attr(browse, "", signed_in);
    let _ = write!(
        prefix,
        r##"<aside class="side-nav" aria-label="Sidebar navigation" id="tc-site-nav" tabindex="-1"><div class="side-nav-brand"><a href="/" class="side-nav-brand-link" aria-label="Ultros Home"{home_link_attr}>{}<span class="side-nav-brand-text">ULTROS</span></a><a href="#main-content" class="tc-menu-return">Back to page</a><button class="side-nav-collapse hidden lg:inline-flex" aria-label="Toggle sidebar" aria-pressed="{}">{}</button></div><nav class="side-nav-sections" aria-label="Primary navigation"><button class="side-nav-item side-nav-item-hero" aria-keyshortcuts="Control+k Meta+k">{}<span class="side-nav-label">Search</span><span class="side-nav-kbd" aria-hidden="true">Ctrl K</span></button>"##,
        icons::svg("MdiJellyfish", Some("1.6em"), Some("1.6em"), None),
        if collapsed { "true" } else { "false" },
        icons::svg("BiChevronLeftSolid", None, None, None),
        icons::svg("AiSearchOutlined", None, None, None),
    );
    let mut nav = NavWriter {
        out: &mut prefix,
        active,
        browse,
        signed_in,
    };
    nav.write(
        "/items",
        "items",
        "FaCompassSolid",
        "Item Explorer",
        "",
        true,
    );
    nav.out.push_str(r#"<div class="side-nav-rule"></div>"#);
    nav.item("/", "", "AiHomeFilled", "Home");
    nav.out
        .push_str(r#"<div class="side-nav-section-header">Analyzers</div>"#);
    for (with_w, no_w, section, icon, label) in [
        (
            "/flip-finder/{world}",
            "/flip-finder",
            "flip-finder",
            "FaMoneyBillTrendUpSolid",
            "Flip Finder",
        ),
        (
            "/vendor-resale/{world}",
            "/vendor-resale",
            "vendor-resale",
            "FaShopSolid",
            "Vendor Resale",
        ),
        (
            "/vendor-sell/{world}",
            "/vendor-sell",
            "vendor-sell",
            "FaCashRegisterSolid",
            "Vendor Sell",
        ),
        (
            "/recipe-analyzer/{world}",
            "/recipe-analyzer",
            "recipe-analyzer",
            "FaHammerSolid",
            "Recipes",
        ),
        (
            "/fc-crafting-analyzer/{world}",
            "/fc-crafting-analyzer",
            "fc-crafting-analyzer",
            "MdiSubmarine",
            "FC Crafting",
        ),
        (
            "/leve-analyzer/{world}",
            "/leve-analyzer",
            "leve-analyzer",
            "FaScrollSolid",
            "Leves",
        ),
        (
            "/trends/{world}",
            "/trends",
            "trends",
            "FaChartLineSolid",
            "Market Trends",
        ),
        (
            "/scrip-sources/{world}",
            "/scrip-sources",
            "scrip-sources",
            "FaCoinsSolid",
            "Scrip Sources",
        ),
        (
            "/venture-analyzer/{world}",
            "/venture-analyzer",
            "venture-analyzer",
            "FaBriefcaseSolid",
            "Ventures",
        ),
    ] {
        let href = world_href(home, with_w, no_w);
        nav.item(&href, section, icon, label);
    }
    nav.item(
        "/currency-exchange",
        "currency-exchange",
        "BsArrowLeftRight",
        "Currency Exchange",
    );
    nav.out
        .push_str(r#"<div class="side-nav-section-header">Saved</div>"#);
    nav.item("/list", "list", "AiOrderedListOutlined", "Lists");
    nav.item("/groups", "groups", "BiGroupSolid", "Groups");
    nav.item(
        "/retainers/listings",
        "retainers",
        "FaUserTieSolid",
        "Retainers",
    );
    if gil_nav_visible {
        nav.item("/profile/gil", "profile/gil", "FaCoinsSolid", "Gil");
    }
    nav.out
        .push_str(r#"</nav><nav class="side-nav-info" aria-label="Help">"#);
    if plugin_available {
        nav.write(
            "/plugin",
            "plugin",
            "BsController",
            "Plugin",
            r#"<span class="ml-2 text-xs text-[color:var(--color-text-muted)]">Labs</span>"#,
            false,
        );
    }
    nav.item("/bot", "bot", "BsDiscord", "Discord Bot");
    nav.item("/help", "help", "BsBook", "Help");
    nav.item("/changelog", "changelog", "BsMegaphone", "Changelog");
    let alerts_current = if active == "alerts" {
        r#" aria-current="page""#
    } else {
        ""
    };
    let settings_current = if active == "settings" {
        r#" aria-current="page""#
    } else {
        ""
    };
    let profile_current = if signed_in && active == "profile" {
        r#" aria-current="page""#
    } else {
        ""
    };
    let profile_href = if signed_in { "/profile" } else { "/login" };
    let profile_label = if signed_in {
        "Profile"
    } else {
        "Sign in with Discord"
    };
    let alerts_badge = if !plugin_page {
        r#"<span class="tc-unread" data-badge="true"></span>"#
    } else {
        ""
    };
    let signout_html = if signed_in {
        r#"<a class="side-nav-item" href="/logout" title="Sign out of Ultros"><svg width="1em" height="1em" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4"/><polyline points="16 17 21 12 16 7"/><line x1="21" y1="12" x2="9" y2="12"/></svg><span class="side-nav-label">Sign out</span></a>"#
    } else {
        ""
    };
    let _ = write!(
        prefix,
        r#"</nav><div class="tc-nav-account"><form method="post" action="/market-beta/preferences" data-testid="leave-market-beta"><input type="hidden" name="section" value="classic"><button class="side-nav-item" type="submit" title="Return to classic Ultros on this browser" aria-label="Leave beta and return to classic Ultros">{}<span class="side-nav-label">Leave beta</span></button></form><a class="side-nav-item"{alerts_current} href="/alerts" title="Alerts">{}<span class="side-nav-label">Alerts</span>{alerts_badge}</a><a class="side-nav-item"{settings_current} href="/settings" title="World, language and theme">{}<span class="side-nav-label">Settings</span></a><a class="side-nav-item"{profile_current} href="{profile_href}">{}<span class="side-nav-label">{profile_label}</span></a>{signout_html}</div><div class="side-nav-footer"><a href="{DISCORD_INVITE}" class="side-nav-icon-link" aria-label="Discord">{}</a><a href="https://github.com/akarras/ultros" class="side-nav-icon-link" aria-label="GitHub">{}</a><a href="https://github.com/akarras/ultros/commit/{GIT_HASH}" class="side-nav-version" title="Version">{GIT_HASH}</a></div></aside>"#,
        icons::svg("BsArrowLeftCircle", None, None, None),
        icons::svg("BsBell", None, None, None),
        icons::svg("BsGear", None, None, None),
        icons::svg("BsPerson", None, None, None),
        icons::svg("BsDiscord", None, None, None),
        icons::svg("IoLogoGithub", None, None, None),
    );

    // Main + Workspace toolbar + Page
    prefix.push_str(r#"<main id="main-content" tabindex="-1" class="app-shell-content" role="main"><div id="ultros-workspace">"#);
    prefix.push_str(&frame.toolbar);
    prefix.push_str(r#"</div><div id="tc-page">"#);
    if let Some(id) = section_id {
        let _ = write!(prefix, r#"<section id="{id}">"#);
    }

    let middle = match placement {
        Placement::Item | Placement::ItemHistory => Some((ad_slots::ITEM_MID, "item_mid")),
        Placement::Home => Some((ad_slots::HOME_BANNER, "home_banner")),
        Placement::Guide => Some((ad_slots::CONTENT_INLINE, "help_article")),
        Placement::Recipe => Some((ad_slots::CONTENT_INLINE, "recipe_view")),
        Placement::Vendor => Some((ad_slots::CONTENT_INLINE, "npc_view")),
        Placement::Exchange => Some((ad_slots::CURRENCY_INLINE, "currency_inline")),
        Placement::Gear => Some((ad_slots::CONTENT_INLINE, "job_set_detail")),
        Placement::None => None,
    };
    let bottom = match placement {
        Placement::Item | Placement::ItemHistory => Some((ad_slots::ITEM_BOTTOM, "item_bottom")),
        Placement::Home => Some((ad_slots::HOME_SIDEBAR, "home_sidebar")),
        _ => None,
    };
    let hide_with_rail = !matches!(placement, Placement::Home);
    let is_history = matches!(placement, Placement::ItemHistory);
    let deferred_before_ad = matches!(placement, Placement::Item);

    prefix.push_str(r#"<div class="tc-primary""#);
    if is_history {
        prefix.push_str(r#" data-history="summary""#);
    }
    prefix.push('>');
    prefix.push_str(&content);
    prefix.push_str("</div>");

    if streaming && is_history {
        prefix.push_str(
            r#"<div class="tc-chart-loading" role="status">Loading price history…</div>"#,
        );
    }

    let write_middle_and_secondary = |out: &mut String| {
        if let Some((slot, place)) = middle {
            if hide_with_rail {
                out.push_str(r#"<div class="app-inline-ad"><div class="tc-inline">"#);
            } else {
                out.push_str(r#"<div><div class="tc-inline">"#);
            }
            if allow_ads {
                write_ad_unit(out, "ad-banner-ins", slot, place);
            }
            out.push_str("</div></div>");
        }
        if !secondary.is_empty() {
            out.push_str(r#"<div class="tc-secondary">"#);
            out.push_str(&secondary);
            out.push_str("</div>");
        }
    };

    let mut suffix = String::with_capacity(6_000);
    if !deferred_before_ad {
        write_middle_and_secondary(&mut prefix);
    } else {
        write_middle_and_secondary(&mut suffix);
    }

    if let Some((slot, place)) = bottom {
        suffix.push_str(r#"<div class="tc-inline">"#);
        if allow_ads {
            write_ad_unit(&mut suffix, "ad-rect-ins", slot, place);
        }
        suffix.push_str("</div>");
    }
    if section_id.is_some() {
        suffix.push_str("</section>");
    }
    suffix.push_str("</div></main>");

    // MobileBar
    let items_link_attr = nav_link_attr(browse, "items", signed_in);
    let items_current = if active == "items" {
        r#" aria-current="page""#
    } else {
        ""
    };
    let _ = write!(
        suffix,
        r#"<nav class="mobile-bar" aria-label="Mobile navigation"><button class="mobile-bar-slot" aria-label="Menu" aria-expanded="false">{}<span class="mobile-bar-label">Menu</span></button><button class="mobile-bar-slot" aria-label="Search">{}<span class="mobile-bar-label">Search</span></button><a href="/items" class="mobile-bar-slot"{items_current}{items_link_attr}>{}<span class="mobile-bar-label">Items</span></a></nav>"#,
        icons::svg("AiMenuOutlined", Some("1.4em"), Some("1.4em"), None),
        icons::svg("AiSearchOutlined", Some("1.4em"), Some("1.4em"), None),
        icons::svg("FaCompassSolid", Some("1.4em"), Some("1.4em"), None),
    );

    // Desktop rail & Laptop bottom anchor ads
    suffix.push_str(r#"<div class="app-shell-ad-rail">"#);
    if allow_ads {
        suffix.push_str(r#"<aside class="app-ad-rail" aria-label="Advertisement"><div class="ad-rail-slot sticky top-4">"#);
        write_ad_unit(
            &mut suffix,
            "ad-rail-ins",
            ad_slots::DESKTOP_RAIL,
            "desktop_rail",
        );
        suffix.push_str(r#"</div></aside>"#);
    }
    suffix.push_str(r#"</div>"#);
    if allow_ads {
        suffix.push_str(r#"<aside class="app-bottom-anchor-ad" aria-label="Advertisement"><div class="app-bottom-anchor-inner">"#);
        write_ad_unit(
            &mut suffix,
            "ad-anchor-ins",
            ad_slots::LAPTOP_ANCHOR,
            "laptop_anchor",
        );
        suffix.push_str(r#"<button type="button" class="app-bottom-anchor-dismiss" aria-label="Close">×</button></div></aside>"#);
    }

    // Close app-shell + min-h-screen wrapper + Footer + sentinel
    let api_link_attr = nav_link_attr(browse, "api-docs", signed_in);
    let help_link_attr = nav_link_attr(browse, "help", signed_in);
    let _ = write!(
        suffix,
        r#"</div></div><footer class="site-footer bg-[color:var(--color-background)] border-t border-[color:var(--color-outline)] mt-12"><div class="mx-auto max-w-7xl px-4 sm:px-6 lg:px-8 py-12 space-y-8"><div class="flex flex-wrap justify-center items-center gap-x-8 gap-y-4"><a href="{DISCORD_INVITE}" class="btn-ghost opacity-80 hover:opacity-100">{}<span>Discord</span></a><a href="https://github.com/akarras/ultros" class="btn-ghost opacity-80 hover:opacity-100">{}<span>GitHub</span></a><a href="/api-docs" class="btn-ghost opacity-80 hover:opacity-100"{api_link_attr}>{}<span>API Docs</span></a><a href="/help" class="btn-ghost opacity-80 hover:opacity-100"{help_link_attr}>{}<span>Help</span></a><a href="/about" class="btn-ghost opacity-80 hover:opacity-100">{}<span>About</span></a></div><div class="divider opacity-50"></div><div class="text-center space-y-3 muted text-sm max-w-3xl mx-auto"><p>Ultros is built in the open. Suggestions, bug reports and contributions are welcome on Discord or GitHub.</p><p><a href="https://universalis.app/" class="text-[color:var(--color-text)] underline decoration-dotted hover:decoration-solid underline-offset-4">{}Universalis</a> · Market data powered by Universalis</p><p>Version: <a href="https://github.com/akarras/ultros/commit/{GIT_HASH}" class="text-[color:var(--color-text)] font-mono underline decoration-dotted hover:decoration-solid underline-offset-4">{GIT_HASH}</a></p><p class="flex flex-wrap justify-center items-center gap-x-4 gap-y-1"><a href="/privacy" class="text-[color:var(--color-text)] underline decoration-dotted hover:decoration-solid underline-offset-4">Privacy Policy</a><span aria-hidden="true">·</span><a href="/cookie-policy" class="text-[color:var(--color-text)] underline decoration-dotted hover:decoration-solid underline-offset-4">Cookie Policy</a></p><p class="text-xs pt-4">FINAL FANTASY is a registered trademark of Square Enix Holdings Co., Ltd. © SQUARE ENIX</p></div></div></footer><div id="{SSR_END_SENTINEL_ID}" hidden></div></body></html>"#,
        icons::svg("BsDiscord", Some("1.2em"), Some("1.2em"), None),
        icons::svg("IoLogoGithub", Some("1.2em"), Some("1.2em"), None),
        icons::svg("BsCodeSlash", Some("1.2em"), Some("1.2em"), None),
        icons::svg("BsBook", Some("1.2em"), Some("1.2em"), None),
        icons::svg("BsInfoCircle", Some("1.2em"), Some("1.2em"), None),
        icons::svg(
            "FaSpaghettiMonsterFlyingSolid",
            Some("1.2em"),
            Some("1.2em"),
            Some("inline mr-1"),
        ),
    );

    ShellParts {
        prefix,
        suffix,
        deferred,
        deferred_is_history: is_history,
    }
}

fn wrap_deferred(html: String, is_history: bool) -> String {
    let mut out = String::with_capacity(html.len() + 64);
    out.push_str(r#"<div class="tc-deferred""#);
    if is_history {
        out.push_str(r#" data-history="chart""#);
    }
    out.push('>');
    out.push_str(&html);
    out.push_str("</div>");
    out
}

/// Stream a direct GET document for a Topcoat `Page`.
pub(crate) async fn stream(
    doc: &Document,
    path: &str,
    headers: &HeaderMap,
    frame: Frame,
) -> Response {
    let parts = build_parts(doc, path, headers, frame, true).await;
    let body = match parts.deferred {
        Some(deferred) => {
            let prefix = parts.prefix;
            let suffix = parts.suffix;
            let is_history = parts.deferred_is_history;
            let first = stream::once(async move { Ok::<_, std::convert::Infallible>(prefix) });
            let rest = stream::once(async move {
                let html = deferred.await;
                let mut tail = wrap_deferred(html, is_history);
                tail.push_str(&suffix);
                Ok::<_, std::convert::Infallible>(tail)
            });
            Body::from_stream(first.chain(rest))
        }
        None => {
            let mut full = parts.prefix;
            full.push_str(&parts.suffix);
            Body::from(full)
        }
    };
    let mut response = Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/html; charset=utf-8"),
        )
        .header(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        )
        .body(body)
        .expect("valid HTML shell response");
    if doc.beta.is_some() {
        response
            .headers_mut()
            .insert("x-ultros-renderer", HeaderValue::from_static("server"));
    }
    response
}

/// Render a complete HTML string in one pass for Topcoat runtime POSTs
/// (avoids streaming into `Body`, re-buffering `to_bytes`, and re-validating UTF-8).
pub(crate) async fn complete(
    doc: &Document,
    path: &str,
    headers: &HeaderMap,
    frame: Frame,
) -> String {
    let parts = build_parts(doc, path, headers, frame, false).await;
    let mut full = parts.prefix;
    if let Some(deferred) = parts.deferred {
        let html = deferred.await;
        full.push_str(&wrap_deferred(html, parts.deferred_is_history));
    }
    full.push_str(&parts.suffix);
    full
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nav_links_disable_speculative_prefetch_for_signed_in_users() {
        let sections = &["items", "help"];
        assert_eq!(
            nav_link_attr(sections, "items", false),
            r#" data-topcoat-link="intent""#
        );
        assert_eq!(
            nav_link_attr(sections, "items", true),
            r#" data-topcoat-link="never""#
        );
        assert_eq!(nav_link_attr(sections, "settings", false), "");
    }

    #[test]
    fn html_escaping_handles_all_special_characters() {
        let mut out = String::new();
        write_escaped(&mut out, r#"A & B <"test">'s"#);
        assert_eq!(out, "A &amp; B &lt;&quot;test&quot;&gt;&#39;s");
    }

    #[test]
    fn section_matching_preserves_gil_and_group_invites() {
        assert_eq!(section_of("/profile/gil"), "profile/gil");
        assert_eq!(section_of("/group/invite/abc"), "groups");
        assert_eq!(section_of("/item/Gilgamesh/5057"), "item");
        assert_eq!(section_of("/"), "");
    }
}
