//! Direct streaming HTML document shell for server-rendered Topcoat pages.
//!
//! Renders the shared application frame (`<head>`, sidebar, toolbar, page
//! sections, deferred stream, mobile bar, ad placements, footer) directly into
//! contiguous buffers without allocating a Leptos reactive graph, router,
//! unused client contexts, blocking SSR resources, or tachys hydration markers.
use super::cookie;
use crate::leptos::Document;
use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::Response;
use futures::{StreamExt, stream};
use leptos_i18n::Locale as _;
use std::borrow::Cow;
use std::fmt::Write as _;
use ultros_app::i18n::{Locale, td_string};
use ultros_app::social_card::parse_locale;
use ultros_app::workspace::{
    AD_CLIENT, ADSENSE_LOADER_URL, DALAMUD_COOKIE, DISCORD_INVITE, Frame, ITEM_READY_JS,
    InitialTheme, PLUGIN_LINK_BOOTSTRAP_JS, Page, Placement, SSR_END_SENTINEL_ID,
    THEME_BOOTSTRAP_JS, ad_slots, error_reporting_script_for_ssr, icons, setup_available,
    social_head,
};
use ultros_server_core::lists_readonly::lists_readonly;

const GIT_HASH: &str = env!("GIT_HASH");

// A new browser can paint the first document without another round trip.
// On subsequent visits use the browser's versioned stylesheet cache. Never
// put the sheets in a runtime snapshot, which always shares an open document.
fn initial_css(headers: &HeaderMap, styles: &[&str]) -> Option<String> {
    use crate::web::encoded_body::{ContentEncoding, negotiate_encodings};
    if cookie(headers, "TC_CSS").as_deref() == Some(GIT_HASH)
        || headers
            .get("save-data")
            .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"on"))
        || matches!(
            negotiate_encodings(headers).ordered.first(),
            None | Some(ContentEncoding::Identity)
        )
    {
        return None;
    }
    // Read only the same static files selected by the server. A missing
    // file or a closing tag leaves the ordinary stylesheet links in charge.
    fn append(css: &mut String, name: &str) -> Option<()> {
        let bytes = crate::web::static_files::get_static_file(name)?;
        let text = std::str::from_utf8(bytes.as_ref()).ok()?;
        if text.contains("</") {
            return None;
        }
        css.push_str(text);
        css.push('\n');
        Some(())
    }
    // Keep the shared rules separate. They can survive an early navigation
    // while the versioned sheets download, without leaking page styles.
    let mut css = String::with_capacity(192 * 1024);
    let _ = write!(
        css,
        r#"<style id="tc-initial-css" data-version="{GIT_HASH}">"#
    );
    append(&mut css, "workspace-foundation.css")?;
    append(&mut css, "workspace.css")?;
    if !styles.is_empty() {
        css.push_str(r#"</style><style id="tc-initial-page">"#);
        for style in styles {
            append(&mut css, &format!("workspace-{style}.css"))?;
        }
    }
    css.push_str("</style>");
    Some(css)
}

pub(super) fn write_escaped(out: &mut String, text: &str) {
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

fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    write_escaped(&mut out, text);
    out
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

fn nav_link_attr(browse_sections: &[&str], section: &str) -> &'static str {
    if browse_sections.contains(&section) {
        r#" data-topcoat-link="intent""#
    } else {
        ""
    }
}

/// Carry an explicit language choice across document loads. Leave a destination's
/// own language, query encoding and fragment intact.
pub(crate) fn nav_href<'a>(href: impl Into<Cow<'a, str>>, lang: Option<Locale>) -> Cow<'a, str> {
    let href = href.into();
    let Some(lang) = lang else {
        return href;
    };
    let (base, fragment) = href.split_at(href.find('#').unwrap_or(href.len()));
    let (path, query) = base.split_once('?').unwrap_or((base, ""));
    if !(path.starts_with('/') || base.starts_with('?'))
        || path.starts_with("//")
        || path.contains('\\')
        || path.chars().any(char::is_control)
        || path.split('/').any(|part| matches!(part, "." | ".."))
        || path.starts_with("/list/invite/")
        || path.starts_with("/group/invite/")
        || matches!(
            section_of(path),
            "login"
                | "logout"
                | "redirect"
                | "auth"
                | "oauth"
                | "invitebot"
                | "plugin"
                | "api"
                | "market-beta"
                | "static"
                | "itemcard"
        )
        || url::form_urlencoded::parse(query.as_bytes()).any(|(key, _)| key == "lang")
    {
        return href;
    }
    let join = if path == base {
        "?"
    } else if query.is_empty() || query.ends_with('&') {
        ""
    } else {
        "&"
    };
    Cow::Owned(format!("{base}{join}lang={}{fragment}", lang.as_str()))
}

/// The handler chooses the destination. A form may supply only a locale
/// override, even when it also submits tokens or private account fields.
pub(super) fn form_redirect(target: &str, lang: Option<&str>) -> axum::response::Redirect {
    axum::response::Redirect::to(&nav_href(target, lang.and_then(parse_locale)))
}

fn changelog_badge(headers: &HeaderMap, active: &str, locale: Locale) -> String {
    // Opening the changelog marks it read. First visits start at today's
    // latest entry, and Labs-only releases never turn on the dot.
    if active != "changelog"
        && cookie(headers, "CHANGELOG_SEEN")
            .is_some_and(|seen| seen.as_str() < ultros_changelog::LATEST_ANNOUNCED_CHANGELOG_DATE)
    {
        format!(
            r#"<span class="side-nav-badge" aria-hidden="true"></span><span class="sr-only">{}</span>"#,
            escaped(td_string!(locale, changelog_whats_new))
        )
    } else {
        String::new()
    }
}

/// Modules `workspace.js` imports for what a page contains. Naming them in the
/// head lets the browser fetch them alongside it, instead of one after another
/// once each has run.
fn module_hints(
    parts: &[&str],
    section_id: Option<&str>,
    styles: &[&str],
    locale: Locale,
    signed_in: bool,
) -> impl Iterator<Item = &'static str> {
    let has = |marker: &str| parts.iter().any(|html| html.contains(marker));
    // The shell supplies the outer section. The chart may still be streaming
    // when we write the head, but its kind is already known from the page.
    let analysis = has(r#"id="tc-analysis""#);
    let tables = analysis || matches!(section_id, Some("tc-explorer" | "tc-exchange"));
    let study = styles.contains(&"study");
    let item = !study && styles.contains(&"item");
    [
        (has(r#"class="tc-bar"#), "bar"),
        (has(r#"data-place="true""#), "locations"),
        (tables, "tables"),
        (analysis, "analysis"),
        (item, "item"),
        (item, "market"),
        (item, "plot"),
        (study, "study"),
        (has(r#"id="tc-plan""#), "plan"),
        (has(r#"id="tc-history""#), "history"),
        (has(r#"id="tc-set-owned""#), "gear"),
        (has(r#"id="tc-consent""#), "wallet"),
        (has(r#"id="tc-wallet-charts""#), "chart"),
        (
            has(r#"id="tc-shopping""#) || has(r#"id="tc-project""#) || has(r#"id="tc-devices""#),
            "lists",
        ),
        (locale != Locale::en, "i18n"),
        (signed_in || has(r#"id="tc-alerts""#), "inbox"),
    ]
    .into_iter()
    .filter_map(|(needed, module)| needed.then_some(module))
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

fn write_ad_unit(out: &mut String, locale: Locale, ad_class: &str, ad_slot: &str, placement: &str) {
    let info_icon = icons::svg("BsInfoCircle", Some("0.95em"), Some("0.95em"), None);
    let label = escaped(td_string!(locale, ads_label));
    let _ = write!(
        out,
        r#"<div class="ad" data-placement="{placement}"><div class="flex flex-col items-start gap-1 h-full"><div class="ad-badge-wrap"><button type="button" class="ad-badge-trigger" aria-haspopup="dialog" aria-expanded="false"><span>{label}</span>{info_icon}</button></div><ins class="adsbygoogle block {ad_class}" data-ad-client="{AD_CLIENT}" data-ad-slot="{ad_slot}"></ins></div></div>"#
    );
}

struct NavWriter<'a> {
    out: &'a mut String,
    active: &'a str,
    browse: &'a [&'a str],
    lang: Option<Locale>,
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
        let link_attr = nav_link_attr(self.browse, section);
        self.out.push_str(r#"<a href=""#);
        write_escaped(self.out, &nav_href(href, self.lang));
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
    uri: &Uri,
    headers: &HeaderMap,
    frame: Frame,
    streaming: bool,
) -> ShellParts {
    let page = frame.page.expect("shell only handles Topcoat pages");
    let path = uri.path();
    let query = super::Query::parse(uri);
    let locale = super::i18n::resolve_locale(&query, headers, &doc.region);
    let is_en = locale == Locale::en;
    let lang = locale.as_str();
    let html_lang = super::i18n::bcp47(locale);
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

    let social = social_head(locale, path);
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

    let initial = if streaming && !plugin_page {
        initial_css(headers, styles)
    } else {
        None
    };
    let disabled = if initial.is_some() { " disabled" } else { "" };
    let mut prefix = String::with_capacity(
        content.len() + secondary.len() + 14_000 + initial.as_ref().map_or(0, String::len),
    );
    let _ = write!(
        prefix,
        r#"<!DOCTYPE html><html lang="{html_lang}" data-locale="{lang}" translate="no" class="notranslate" data-theme="{}" data-palette="{}"><head><meta charset="utf-8"><meta name="viewport" content="initial-scale=1.0,width=device-width,viewport-fit=cover"><meta name="google" content="notranslate">"#,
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
    if streaming && content.contains(r#"id="tc-analysis""#) {
        // The full ranking adds filters and changes the table widths. Data
        // Saver keeps the paged table, so give it the right layout at paint.
        // In-place visits do this in tables(). Adding a new inline script
        // to the snapshot would tell Topcoat to reload the whole document.
        prefix.push_str(
            r#"<script>if(navigator.connection?.saveData)document.documentElement.classList.add('tc-save-data')</script>"#,
        );
    }
    // The currency icon is otherwise discovered only after style calculation.
    // Let SVG <use> fetch the sprite itself. An image preload fetches it twice.
    if content.contains("tc-gil") || secondary.contains("tc-gil") || styles.contains(&"item") {
        prefix.push_str(r#"<link rel="preload" as="image" href="/static/images/gil.webp">"#);
    }
    prefix.push_str("<title>");
    write_escaped(&mut prefix, &title);
    prefix.push_str("</title>");
    // Synchronous scripts wait on preceding stylesheets. Initialize the
    // reporters first so parsing the streamed body can overlap CSS downloads.
    if !plugin_page && let Some(script) = error_reporting_script_for_ssr() {
        prefix.push_str("<script>");
        prefix.push_str(&script);
        prefix.push_str("</script>");
    }
    if !plugin_page {
        prefix.push_str(
            r#"<script>window.dataLayer = window.dataLayer || [];function gtag(){dataLayer.push(arguments);}gtag('js', new Date());gtag('config', 'G-WYVZLM39M3');</script>"#,
        );
    }

    let _ = write!(
        prefix,
        r#"<link rel="stylesheet" href="/static/workspace-foundation.css?v={GIT_HASH}"{disabled}><link rel="stylesheet" href="/static/workspace.css?v={GIT_HASH}"{disabled}>"#
    );
    for style in styles {
        let _ = write!(
            prefix,
            // The browser runtime loads these before it shows the page. The id
            // keeps the loaded link in place while the head is updated.
            r#"<link id="tc-css-{style}" rel="stylesheet" href="/static/workspace-{style}.css?v={GIT_HASH}"{disabled}>"#
        );
    }
    // A font preload can hold up first paint even when all the CSS is
    // inline. Let the size-adjusted fallback work while warming the face.
    let font_hint = if initial.is_some() {
        "prefetch"
    } else {
        "preload"
    };
    let _ = write!(
        prefix,
        r#"<link rel="{font_hint}" as="font" type="font/woff2" href="/static/workspace-display.woff2" crossorigin="anonymous">"#
    );
    if !browse.is_empty() {
        let _ = write!(
            prefix,
            r#"<link id="tc-runtime" rel="modulepreload" href="/static/workspace-runtime.js?v={GIT_HASH}" data-browse="{}" data-private="{}">"#,
            *super::routes::BROWSE_PATHS,
            *super::routes::PRIVATE_PATHS,
        );
    }
    let viewer = doc.user.as_ref().map(|u| u.id);
    let readonly = lists_readonly();
    let _ = write!(
        prefix,
        r#"<script type="module" src="/static/workspace.js?v={GIT_HASH}#{viewer:?}-{readonly}"></script>"#
    );
    if !is_en {
        let _ = write!(
            prefix,
            r#"<link rel="preload" as="fetch" crossorigin="anonymous" href="/static/workspace-i18n/{lang}.json?v={GIT_HASH}" fetchpriority="low">"#
        );
    }
    // Consent pages run only their own controls, never the account inbox.
    let inbox = signed_in && !plugin_page;
    for module in module_hints(&[&content, &secondary], section_id, styles, locale, inbox) {
        // A closed phone chart is a native SVG preview. Only request the
        // interactive plot when it can be visible or was explicitly opened.
        let media = if matches!(module, "market" | "plot")
            && query.get("period").is_empty()
            && query.get("against").is_empty()
        {
            r#" media="(min-width: 54rem)""#
        } else {
            ""
        };
        let _ = write!(
            prefix,
            r#"<link rel="modulepreload" href="/static/workspace-{module}.js?v={GIT_HASH}"{media} fetchpriority="low">"#
        );
    }
    prefix.push_str(r#"<meta name="description" content=""#);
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
        r#""><meta name="twitter:card" content="summary_large_image"><meta name="twitter:site" content="@ultros_app"><meta name="theme-color" content="{theme_color}"><meta name="application-name" content="Ultros"><meta property="og:type" content="website"><meta property="og:site_name" content="Ultros"><meta property="og:url" content=""#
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

    if allow_ads {
        let _ = write!(
            prefix,
            r#"<link rel="preconnect" href="https://pagead2.googlesyndication.com" crossorigin="anonymous"><link rel="dns-prefetch" href="https://googleads.g.doubleclick.net"><link rel="preload" as="script" href="{ADSENSE_LOADER_URL}" crossorigin="anonymous">"#
        );
    }
    if !plugin_page {
        prefix.push_str(r#"<script async fetchpriority="low" src="https://www.googletagmanager.com/gtag/js?id=G-WYVZLM39M3"></script>"#);
    }

    // Put the bytes after the resource hints so the font and modules can
    // download in parallel. This is also the complete no-script stylesheet.
    if let Some(css) = initial {
        prefix.push_str(&css);
    }

    // Body + AppShell + SideNav
    prefix.push_str(r#"</head><body translate="no" class="notranslate"><div class="fixed inset-0 -z-10" style="background-color: var(--color-background);"><div class="absolute inset-0" style="background-image: radial-gradient(80% 60% at 50% 30%, var(--decor-spot), transparent 60%);"></div></div><div class="min-h-screen flex flex-col m-0"><div class="app-shell"#);
    if plugin_page {
        prefix.push_str(" app-shell-plugin");
    }
    if collapsed {
        prefix.push_str(" app-shell-collapsed");
    }
    let skip_content = escaped(td_string!(locale, a11y_skip_content));
    let _ = write!(
        prefix,
        r##""><a class="skip-content" href="#main-content">{skip_content}</a>"##
    );

    // SideNav
    let explicit_lang = query.explicit_lang();
    let home_href = nav_href("/", explicit_lang);
    let home_link_attr = nav_link_attr(browse, "");
    let sidebar_aria = escaped(if is_en {
        "Sidebar navigation"
    } else {
        td_string!(locale, side_nav_aria_primary)
    });
    let brand_aria = escaped(&format!("Ultros {}", td_string!(locale, home)));
    let back_to_page = escaped(if is_en {
        "Back to page"
    } else {
        td_string!(locale, a11y_skip_content)
    });
    let toggle_sidebar = escaped(td_string!(locale, side_nav_toggle_sidebar));
    let primary_nav_aria = escaped(if is_en {
        "Primary navigation"
    } else {
        td_string!(locale, side_nav_aria_primary)
    });
    let search_label = escaped(td_string!(locale, search));
    let ctrl_k = escaped(td_string!(locale, hotkey_ctrl_k));
    let _ = write!(
        prefix,
        r##"<aside class="side-nav" aria-label="{sidebar_aria}" id="tc-site-nav" tabindex="-1"><div class="side-nav-brand"><a href="{home_href}" class="side-nav-brand-link" aria-label="{brand_aria}"{home_link_attr}>{}<span class="side-nav-brand-text">ULTROS</span></a><a href="#main-content" class="tc-menu-return">{back_to_page}</a><button class="side-nav-collapse hidden lg:inline-flex" aria-label="{toggle_sidebar}" aria-pressed="{}">{}</button></div><nav class="side-nav-sections" aria-label="{primary_nav_aria}"><button class="side-nav-item side-nav-item-hero" aria-keyshortcuts="Control+k Meta+k">{}<span class="side-nav-label">{search_label}</span><span class="side-nav-kbd" aria-hidden="true">{ctrl_k}</span></button>"##,
        icons::svg("MdiJellyfish", Some("1.6em"), Some("1.6em"), None),
        if collapsed { "true" } else { "false" },
        icons::svg("BiChevronLeftSolid", None, None, None),
        icons::svg("AiSearchOutlined", None, None, None),
    );
    let mut nav = NavWriter {
        out: &mut prefix,
        active,
        browse,
        lang: explicit_lang,
    };
    nav.write(
        "/items",
        "items",
        "FaCompassSolid",
        td_string!(locale, item_explorer),
        "",
        true,
    );
    nav.out.push_str(r#"<div class="side-nav-rule"></div>"#);
    nav.item("/", "", "AiHomeFilled", td_string!(locale, home));
    nav.out.push_str(r#"<div class="side-nav-section-header">"#);
    write_escaped(nav.out, td_string!(locale, side_nav_tools));
    nav.out.push_str("</div>");
    for (with_w, no_w, section, icon, label) in [
        (
            "/flip-finder/{world}",
            "/flip-finder",
            "flip-finder",
            "FaMoneyBillTrendUpSolid",
            td_string!(locale, flip_finder),
        ),
        (
            "/vendor-resale/{world}",
            "/vendor-resale",
            "vendor-resale",
            "FaShopSolid",
            td_string!(locale, vendor_resale),
        ),
        (
            "/vendor-sell/{world}",
            "/vendor-sell",
            "vendor-sell",
            "FaCashRegisterSolid",
            td_string!(locale, vendor_sell),
        ),
        (
            "/recipe-analyzer/{world}",
            "/recipe-analyzer",
            "recipe-analyzer",
            "FaHammerSolid",
            td_string!(locale, recipe_analyzer),
        ),
        (
            "/fc-crafting-analyzer/{world}",
            "/fc-crafting-analyzer",
            "fc-crafting-analyzer",
            "MdiSubmarine",
            td_string!(locale, fc_crafting),
        ),
        (
            "/leve-analyzer/{world}",
            "/leve-analyzer",
            "leve-analyzer",
            "FaScrollSolid",
            td_string!(locale, leve_analyzer),
        ),
        (
            "/trends/{world}",
            "/trends",
            "trends",
            "FaChartLineSolid",
            td_string!(locale, market_trends),
        ),
        (
            "/scrip-sources/{world}",
            "/scrip-sources",
            "scrip-sources",
            "FaCoinsSolid",
            td_string!(locale, scrip_sources),
        ),
        (
            "/venture-analyzer/{world}",
            "/venture-analyzer",
            "venture-analyzer",
            "FaBriefcaseSolid",
            td_string!(locale, venture_analyzer),
        ),
    ] {
        let href = world_href(home, with_w, no_w);
        nav.item(&href, section, icon, label);
    }
    nav.item(
        "/currency-exchange",
        "currency-exchange",
        "BsArrowLeftRight",
        td_string!(locale, currency_exchange),
    );
    nav.out.push_str(r#"<div class="side-nav-section-header">"#);
    write_escaped(nav.out, td_string!(locale, side_nav_saved));
    nav.out.push_str("</div>");
    nav.item(
        "/list",
        "list",
        "AiOrderedListOutlined",
        td_string!(locale, lists),
    );
    nav.item(
        "/groups",
        "groups",
        "BiGroupSolid",
        td_string!(locale, groups),
    );
    nav.item(
        "/retainers/listings",
        "retainers",
        "FaUserTieSolid",
        td_string!(locale, retainers),
    );
    if gil_nav_visible {
        nav.item(
            "/profile/gil",
            "profile/gil",
            "FaCoinsSolid",
            td_string!(locale, gil_nav),
        );
    }
    let help_text = escaped(td_string!(locale, help_label));
    let _ = write!(
        nav.out,
        r#"</nav><nav class="side-nav-info" aria-label="{help_text}">"#
    );
    if plugin_available {
        let labs_badge = format!(
            r#"<span class="ml-2 text-xs text-[color:var(--color-text-muted)]">{}</span>"#,
            escaped(td_string!(locale, labs_title))
        );
        nav.write(
            "/plugin",
            "plugin",
            "BsController",
            if is_en {
                "Plugin"
            } else {
                td_string!(locale, plugin_nav)
            },
            &labs_badge,
            false,
        );
    }
    nav.item("/bot", "bot", "BsDiscord", td_string!(locale, discord_bot));
    nav.item("/help", "help", "BsBook", td_string!(locale, help_label));
    nav.write(
        "/changelog",
        "changelog",
        "BsMegaphone",
        td_string!(locale, changelog_label),
        &changelog_badge(headers, active, locale),
        false,
    );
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
    let alerts_href = nav_href("/alerts", explicit_lang);
    let settings_href = nav_href("/settings", explicit_lang);
    let profile_href = if signed_in {
        nav_href("/profile", explicit_lang)
    } else if explicit_lang.is_some() {
        Cow::Owned(query.login_to("/"))
    } else {
        Cow::Borrowed("/login")
    };
    let profile_label = escaped(if signed_in {
        td_string!(locale, profile)
    } else {
        td_string!(locale, sign_in_discord)
    });
    let alerts_badge = if !plugin_page {
        r#"<span class="tc-unread" data-badge="true"></span>"#
    } else {
        ""
    };
    let leave_beta_title = escaped(if is_en {
        "Return to classic Ultros on this browser"
    } else {
        td_string!(locale, labs_topcoat_return)
    });
    let leave_beta_aria = escaped(if is_en {
        "Leave beta and return to classic Ultros"
    } else {
        td_string!(locale, labs_topcoat_return)
    });
    let leave_beta_label = escaped(if is_en {
        "Leave beta"
    } else {
        td_string!(locale, labs_topcoat_return)
    });
    let alerts_label = escaped(td_string!(locale, alerts));
    let settings_title = escaped(if is_en {
        "World, language and theme"
    } else {
        td_string!(locale, settings)
    });
    let settings_label = escaped(td_string!(locale, settings));
    let discord_label = escaped(td_string!(locale, discord));
    let github_label = escaped(td_string!(locale, github));
    let version_label = escaped(td_string!(locale, version));
    let signout_html = if signed_in {
        let signout_title = escaped(if is_en {
            "Sign out of Ultros"
        } else {
            td_string!(locale, logout)
        });
        let signout_label = escaped(if is_en {
            "Sign out"
        } else {
            td_string!(locale, logout)
        });
        format!(
            r#"<a class="side-nav-item" href="/logout" title="{signout_title}"><svg width="1em" height="1em" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4"/><polyline points="16 17 21 12 16 7"/><line x1="21" y1="12" x2="9" y2="12"/></svg><span class="side-nav-label">{signout_label}</span></a>"#
        )
    } else {
        String::new()
    };
    let _ = write!(
        prefix,
        r#"</nav><div class="tc-nav-account"><form method="post" action="/market-beta/preferences" data-testid="leave-market-beta"><input type="hidden" name="section" value="classic">{}<button class="side-nav-item" type="submit" title="{leave_beta_title}" aria-label="{leave_beta_aria}">{}<span class="side-nav-label">{leave_beta_label}</span></button></form><a class="side-nav-item"{alerts_current} href="{alerts_href}" title="{alerts_label}">{}<span class="side-nav-label">{alerts_label}</span>{alerts_badge}</a><a class="side-nav-item"{settings_current} href="{settings_href}" title="{settings_title}">{}<span class="side-nav-label">{settings_label}</span></a><a class="side-nav-item"{profile_current} href="{profile_href}">{}<span class="side-nav-label">{profile_label}</span></a>{signout_html}</div><div class="side-nav-footer"><a href="{DISCORD_INVITE}" class="side-nav-icon-link" aria-label="{discord_label}">{}</a><a href="https://github.com/akarras/ultros" class="side-nav-icon-link" aria-label="{github_label}">{}</a><a href="https://github.com/akarras/ultros/commit/{GIT_HASH}" class="side-nav-version" title="{version_label}">{GIT_HASH}</a></div></aside>"#,
        query.lang_field().as_str(),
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
        let loading_history = escaped(if is_en {
            "Loading price history…"
        } else {
            td_string!(locale, extended_history_loading)
        });
        let _ = write!(
            prefix,
            r#"<div class="tc-chart-loading" role="status">{loading_history}</div>"#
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
                write_ad_unit(out, locale, "ad-banner-ins", slot, place);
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
            write_ad_unit(&mut suffix, locale, "ad-rect-ins", slot, place);
        }
        suffix.push_str("</div>");
    }
    if section_id.is_some() {
        suffix.push_str("</section>");
    }
    suffix.push_str("</div></main>");

    // MobileBar
    let items_href = nav_href("/items", explicit_lang);
    let items_link_attr = nav_link_attr(browse, "items");
    let items_current = if active == "items" {
        r#" aria-current="page""#
    } else {
        ""
    };
    let mobile_nav_aria = escaped(if is_en {
        "Mobile navigation"
    } else {
        td_string!(locale, side_nav_aria_primary)
    });
    let menu_label = escaped(td_string!(locale, menu));
    let items_label = escaped(td_string!(locale, lists_workspace_composer_items));
    let _ = write!(
        suffix,
        r#"<nav class="mobile-bar" aria-label="{mobile_nav_aria}"><button class="mobile-bar-slot" aria-label="{menu_label}" aria-expanded="false">{}<span class="mobile-bar-label">{menu_label}</span></button><button class="mobile-bar-slot" aria-label="{search_label}">{}<span class="mobile-bar-label">{search_label}</span></button><a href="{items_href}" class="mobile-bar-slot"{items_current}{items_link_attr}>{}<span class="mobile-bar-label">{items_label}</span></a></nav>"#,
        icons::svg("AiMenuOutlined", Some("1.4em"), Some("1.4em"), None),
        icons::svg("AiSearchOutlined", Some("1.4em"), Some("1.4em"), None),
        icons::svg("FaCompassSolid", Some("1.4em"), Some("1.4em"), None),
    );

    // Desktop rail & Laptop bottom anchor ads
    let ad_region_aria = escaped(if is_en {
        "Advertisement"
    } else {
        td_string!(locale, ad_aria_label)
    });
    let close_label = escaped(td_string!(locale, close));
    suffix.push_str(r#"<div class="app-shell-ad-rail">"#);
    if allow_ads {
        let _ = write!(
            suffix,
            r#"<aside class="app-ad-rail" aria-label="{ad_region_aria}"><div class="ad-rail-slot sticky top-4">"#
        );
        write_ad_unit(
            &mut suffix,
            locale,
            "ad-rail-ins",
            ad_slots::DESKTOP_RAIL,
            "desktop_rail",
        );
        suffix.push_str(r#"</div></aside>"#);
    }
    suffix.push_str(r#"</div>"#);
    if allow_ads {
        let _ = write!(
            suffix,
            r#"<aside class="app-bottom-anchor-ad" aria-label="{ad_region_aria}"><div class="app-bottom-anchor-inner">"#
        );
        write_ad_unit(
            &mut suffix,
            locale,
            "ad-anchor-ins",
            ad_slots::LAPTOP_ANCHOR,
            "laptop_anchor",
        );
        let _ = write!(
            suffix,
            r#"<button type="button" class="app-bottom-anchor-dismiss" aria-label="{close_label}">×</button></div></aside>"#
        );
    }

    // Close app-shell + min-h-screen wrapper + Footer + sentinel
    let api_href = nav_href("/api-docs", explicit_lang);
    let help_href = nav_href("/help", explicit_lang);
    let about_href = nav_href("/about", explicit_lang);
    let privacy_href = nav_href("/privacy", explicit_lang);
    let cookie_href = nav_href("/cookie-policy", explicit_lang);
    let api_link_attr = nav_link_attr(browse, "api-docs");
    let help_link_attr = nav_link_attr(browse, "help");
    let about_site_aria = escaped(if is_en {
        "About this site"
    } else {
        td_string!(locale, about)
    });
    let api_docs_label = escaped(if is_en {
        "API docs"
    } else {
        td_string!(locale, api_docs)
    });
    let about_text = escaped(td_string!(locale, about));
    let privacy_text = escaped(if is_en {
        "Privacy policy"
    } else {
        td_string!(locale, privacy_policy_title)
    });
    let cookie_text = escaped(if is_en {
        "Cookie policy"
    } else {
        td_string!(locale, privacy_policy_cookie_link)
    });
    let commit_title = escaped(if is_en {
        "This version on GitHub"
    } else {
        td_string!(locale, version)
    });
    let copyright_text = escaped(if is_en {
        "FINAL FANTASY is a registered trademark of Square Enix Holdings Co., Ltd. © SQUARE ENIX"
    } else {
        td_string!(locale, final_fantasy_copyright)
    });
    if is_en {
        let _ = write!(
            suffix,
            r#"</div></div><footer class="site-footer"><div><p><strong>Ultros</strong> is built in the open. Suggestions, bug reports and contributions are welcome on <a href="{DISCORD_INVITE}">Discord</a> or <a href="https://github.com/akarras/ultros">GitHub</a>. Market data comes from <a href="https://universalis.app/">Universalis</a>.</p><nav aria-label="{about_site_aria}"><a href="{api_href}"{api_link_attr}>{api_docs_label}</a><a href="{help_href}"{help_link_attr}>{help_text}</a><a href="{about_href}">{about_text}</a><a href="{privacy_href}">{privacy_text}</a><a href="{cookie_href}">{cookie_text}</a><a href="https://github.com/akarras/ultros/commit/{GIT_HASH}" title="{commit_title}">{GIT_HASH}</a></nav><small>{copyright_text}</small></div></footer><div id="{SSR_END_SENTINEL_ID}" hidden></div></body></html>"#,
        );
    } else {
        let dev_note = escaped(td_string!(locale, ultros_development_suggestion));
        let universalis_note = escaped(td_string!(locale, made_using_universalis));
        let _ = write!(
            suffix,
            r#"</div></div><footer class="site-footer"><div><p><strong>Ultros</strong> — {dev_note} (<a href="{DISCORD_INVITE}">{discord_label}</a> · <a href="https://github.com/akarras/ultros">{github_label}</a>) · <a href="https://universalis.app/">Universalis</a>: {universalis_note}</p><nav aria-label="{about_site_aria}"><a href="{api_href}"{api_link_attr}>{api_docs_label}</a><a href="{help_href}"{help_link_attr}>{help_text}</a><a href="{about_href}">{about_text}</a><a href="{privacy_href}">{privacy_text}</a><a href="{cookie_href}">{cookie_text}</a><a href="https://github.com/akarras/ultros/commit/{GIT_HASH}" title="{commit_title}">{GIT_HASH}</a></nav><small>{copyright_text}</small></div></footer><div id="{SSR_END_SENTINEL_ID}" hidden></div></body></html>"#,
        );
    }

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

/// Stream a direct GET document for a Topcoat `Page` with an explicit HTTP status.
pub(crate) async fn stream_status(
    doc: &Document,
    status: StatusCode,
    uri: &Uri,
    headers: &HeaderMap,
    frame: Frame,
) -> Response {
    let parts = build_parts(doc, uri, headers, frame, true).await;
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
        .status(status)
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

/// Stream a direct GET document for a Topcoat `Page`.
pub(crate) async fn stream(
    doc: &Document,
    uri: &Uri,
    headers: &HeaderMap,
    frame: Frame,
) -> Response {
    stream_status(doc, StatusCode::OK, uri, headers, frame).await
}

/// Render a complete HTML string in one pass for Topcoat runtime POSTs
/// (avoids streaming into `Body`, re-buffering `to_bytes`, and re-validating UTF-8).
pub(crate) async fn complete(
    doc: &Document,
    uri: &Uri,
    headers: &HeaderMap,
    frame: Frame,
) -> String {
    let parts = build_parts(doc, uri, headers, frame, false).await;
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
    fn first_paint_uses_only_the_requested_sheets_once_per_version() {
        let mut headers = HeaderMap::new();
        let styles = &["item"];
        assert!(initial_css(&headers, styles).is_none());
        headers.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("br, gzip"),
        );
        let css = initial_css(&headers, styles).unwrap();
        let (common, item) = css
            .split_once(r#"</style><style id="tc-initial-page">"#)
            .unwrap();
        assert!(common.contains("@font-face"));
        assert!(common.contains("--tc-page:"));
        let item_css = include_str!("../../static/workspace-item.css");
        assert!(!common.contains(item_css));
        assert!(item.starts_with(item_css));
        assert!(
            !initial_css(&headers, &[])
                .unwrap()
                .contains("tc-initial-page")
        );
        assert!(!css.contains(".tc-study-head"));
        assert!(initial_css(&headers, &["missing"]).is_none());

        headers.insert("save-data", HeaderValue::from_static("on"));
        assert!(initial_css(&headers, styles).is_none());
        headers.remove("save-data");
        headers.insert(
            header::COOKIE,
            format!("TC_CSS={GIT_HASH}").parse().unwrap(),
        );
        assert!(initial_css(&headers, styles).is_none());
        headers.insert(header::COOKIE, HeaderValue::from_static("TC_CSS=previous"));
        assert!(initial_css(&headers, styles).is_some());
    }

    #[test]
    fn sidebar_language_survives_an_opposing_preference_cookie() {
        use crate::topcoat::{Query, i18n};

        for locale in i18n::ALL_LOCALES {
            let pref = if locale == Locale::en { "ja" } else { "en" };
            let mut headers = HeaderMap::new();
            headers.insert(
                header::COOKIE,
                format!("i18n_pref_locale={pref}").parse().unwrap(),
            );
            let lang = locale.as_str();
            let query = Query::parse(&format!("/?lang={lang}&page=5").parse().unwrap());
            let mut out = String::new();
            NavWriter {
                out: &mut out,
                active: "",
                browse: &["items"],
                lang: parse_locale(query.get("lang")),
            }
            .item("/items", "items", "FaCompassSolid", "Items");
            let href = out.split('"').nth(1).unwrap();
            assert_eq!(href, format!("/items?lang={lang}"));
            let next = Query::parse(&href.parse().unwrap());
            assert_eq!(i18n::resolve_locale(&next, &headers, ""), locale);
        }
    }

    #[test]
    fn navigation_preserves_destination_queries_fragments_and_auth_links() {
        let lang = Some(Locale::fr);
        assert_eq!(
            nav_href("/items?search=Iron%20Ore&hq=1#results", lang),
            "/items?search=Iron%20Ore&hq=1&lang=fr#results"
        );
        assert_eq!(nav_href("/settings#labs", lang), "/settings?lang=fr#labs");
        assert_eq!(nav_href("?tab=rules#edit", lang), "?tab=rules&lang=fr#edit");
        assert_eq!(nav_href("/", parse_locale("xx")), "/");
        assert_eq!(nav_href("/items", None), "/items");
        for href in [
            "/items?lang=de#results",
            "/items?%6cang=ko",
            "/api/v1/list",
            "/list/invite/key",
            "/group/invite/key",
            "/plugin/consent",
            "/items/../login",
            "/\\example.org/",
            "#main-content",
            "/login?next=/profile",
            "/logout",
            "/redirect?code=123",
            "//example.org/",
            DISCORD_INVITE,
        ] {
            assert_eq!(nav_href(href, lang), href);
        }
    }

    #[test]
    fn language_controls_only_submit_supported_explicit_codes() {
        use crate::topcoat::Query;

        for lang in ["en", "de", "fr", "ja", "cn", "tc", "ko"] {
            let q = Query::parse(&format!("/?private=draft&lang={lang}").parse().unwrap());
            assert_eq!(
                q.lang_field().as_str(),
                format!(r#"<input type="hidden" name="lang" value="{lang}">"#)
            );
            assert_eq!(q.nav("/alerts"), format!("/alerts?lang={lang}"));
        }
        for input in ["/", "/?lang=xx", "/?lang=ja%26next%3Dlogin"] {
            let q = Query::parse(&input.parse().unwrap());
            assert!(q.lang_field().as_str().is_empty());
            assert_eq!(q.nav("/alerts"), "/alerts");
        }
    }

    #[test]
    fn changelog_dot_only_marks_unread_announcements() {
        let mut headers = HeaderMap::new();
        assert!(changelog_badge(&headers, "", Locale::en).is_empty());
        for seen in [
            ultros_changelog::LATEST_ANNOUNCED_CHANGELOG_DATE,
            ultros_changelog::LATEST_CHANGELOG_DATE,
            "9999-12-31",
        ] {
            headers.insert(
                header::COOKIE,
                format!("CHANGELOG_SEEN={seen}").parse().unwrap(),
            );
            assert!(changelog_badge(&headers, "", Locale::en).is_empty());
        }
        headers.insert(
            header::COOKIE,
            HeaderValue::from_static("CHANGELOG_SEEN=2000-01-01"),
        );
        let dot = changelog_badge(&headers, "items", Locale::ja);
        assert!(dot.contains("side-nav-badge"));
        assert!(dot.contains(td_string!(Locale::ja, changelog_whats_new)));
        assert!(changelog_badge(&headers, "changelog", Locale::ja).is_empty());
    }

    #[test]
    fn only_browse_sections_preload_from_the_sidebar() {
        let sections = &["items", "help"];
        assert_eq!(
            nav_link_attr(sections, "items"),
            r#" data-topcoat-link="intent""#
        );
        assert_eq!(nav_link_attr(sections, "settings"), "");
    }

    #[test]
    fn module_hints_name_real_files_the_page_will_import() {
        let hints = |html: &str, locale, signed_in| {
            module_hints(&[html, ""], None, &[], locale, signed_in).collect::<Vec<_>>()
        };
        assert!(hints("<h1>About</h1>", Locale::en, false).is_empty());
        // The no-script API catalogue includes an example runner. Only
        // an active console needs to download its implementation.
        assert!(hints(r#"<form id="tc-runner">"#, Locale::en, false).is_empty());
        assert_eq!(
            hints(
                r#"<form class="tc-bar"></form><section id="tc-analysis">"#,
                Locale::de,
                true
            ),
            ["bar", "tables", "analysis", "i18n", "inbox"]
        );
        for section in ["tc-explorer", "tc-exchange"] {
            assert_eq!(
                module_hints(
                    &[r#"data-place="true""#],
                    Some(section),
                    &[],
                    Locale::en,
                    false
                )
                .collect::<Vec<_>>(),
                ["locations", "tables"]
            );
        }
        let item = |styles: &[&str]| {
            module_hints(&[""], None, styles, Locale::en, false).collect::<Vec<_>>()
        };
        assert_eq!(item(&["item"]), ["item", "market", "plot"]);
        assert_eq!(item(&["item", "study"]), ["study"]);
        let every = r#"class="tc-bar" id="tc-analysis" id="tc-plan" id="tc-shopping" id="tc-project" id="tc-history" id="tc-set-owned" id="tc-runner" id="tc-consent" id="tc-wallet-charts" data-place="true""#;
        assert_eq!(
            hints(every, Locale::en, false)
                .iter()
                .filter(|&&m| m == "lists")
                .count(),
            1
        );
        for module in hints(every, Locale::de, true)
            .into_iter()
            .chain(item(&["item"]))
            .chain(item(&["item", "study"]))
        {
            let file = format!(
                "{}/static/workspace-{module}.js",
                env!("CARGO_MANIFEST_DIR")
            );
            assert!(std::path::Path::new(&file).exists(), "{file}");
        }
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
