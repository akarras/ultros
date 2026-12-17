//! Server views for the opt-in Ultros beta. Each request is independent. A
//! missing route, custom legacy filter or failed read delegates to the existing
//! page, including its resource/error handling. Both sites share one session.
use crate::web::{
    WebState,
    agent::{item_category_name, item_name, world_name_by_id},
};
use axum::http::{HeaderMap, Method, Uri, header};
use futures::FutureExt;
use serde::de::DeserializeOwned;
use std::collections::BTreeMap;
use ultros_api_types::user::UserData;
use ultros_app::{
    ssr_api::SsrApi,
    workspace::{Frame, Page, Placement},
};
use url::form_urlencoded;

macro_rules! markup {
    ($($html:tt)*) => {{
        use ::topcoat::{context::Cx, view::{ViewExt, view}};
        let cx = &Cx::new();
        let fragment = view! { $($html)* };
        fragment.single().await.ok()?.render(cx)
    }}
}

mod alerts;
pub(crate) use alerts::actions::{
    adopt as adopt_alert, badge as alert_badge, subscribe as subscribe_push, update as edit_alerts,
};
mod analysis;
pub(crate) use analysis::defaults::redirect as restore_view;
mod basket;
mod catalog;
pub(crate) use catalog::sets::save as save_set;
mod column_controls;
use column_controls::{column_picker, table_pager, table_tools};
mod community;
pub(crate) use community::actions::update as edit_access;
mod crafting;
mod discovery;
use discovery::world_options;
mod exchange;
mod explorer;
mod fields;
use fields::rule_form;
mod home;
pub(crate) use home::refresh as live_sales;
mod inventory;
pub(crate) use inventory::estimate as inventory_quote;
mod lists;
pub(crate) use lists::device::recipes::{catalog as device_recipes, stacks as device_stacks};
pub(crate) use lists::device::{configure as configure_device_lists, items as device_items};
pub(crate) use lists::directory::change as manage_list;
pub(crate) use lists::import::matches as import_matches;
pub(crate) use lists::project::actions::update as edit_project;
pub(crate) use lists::stream as live_list;
mod maps;
use maps::map_view;
mod market;
pub(crate) mod navigation;
mod planning;
pub(crate) use planning::{adjust as plan_adjust, save as plan_save, update as plan_update};
mod plugin;
mod preferences;
pub(crate) use preferences::save::update as save_preferences;
mod profile;
mod reference;
pub(crate) use profile::update as save_profile;
mod report;
mod retainers;
pub(crate) mod rollout;
mod sources;
mod traces;
mod verdicts;
mod wallet;

pub(crate) use analysis::export::download;
pub(crate) use market::stream as live_market;
pub(crate) use retainers::dashboard::refresh as retainer_report;
pub(crate) use retainers::editor::update as edit_retainers;

/// Fixed groups for comparing the two renderers during the rollout. Never
/// record the requested URL, a character's world, a list ID or search terms.
pub(crate) fn screen(path: &str) -> &'static str {
    match path.trim_start_matches('/').split('/').next().unwrap_or("") {
        "" => "home",
        "item" => "item",
        "items" => "explorer",
        "list" => "lists",
        "groups" | "group" => "groups",
        "retainers" => "retainers",
        tool if analysis::TOOLS.iter().any(|(key, _)| *key == tool) => "analyzer",
        _ => "other",
    }
}

/// The host controls availability. A preference can only choose a renderer,
/// never an identity, permission, database or backend.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Rollout {
    Off,
    Cookie,
    /// Internal selection after validating the current tool's study ticket.
    /// Never constructed from a deployment setting.
    Assigned,
}

impl Rollout {
    pub fn configured() -> Self {
        Self::from_setting(std::env::var("ULTROS_TOPCOAT").ok().as_deref())
    }

    fn from_setting(setting: Option<&str>) -> Self {
        match setting {
            // A stale deployment setting must not become a 100% release
            // even when a future build removes the parity lock.
            Some("cookie" | "1" | "true" | "yes" | "on") => Self::Cookie,
            _ => Self::Off,
        }
    }

    pub fn selected(self, headers: &HeaderMap) -> bool {
        self != Self::Off && rollout::preference(headers).unwrap_or(self == Self::Assigned)
    }
}

pub(crate) fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(cookie::Cookie::split_parse_encoded)
        .flatten()
        .find(|c| c.name() == name)
        .map(|c| c.value().to_owned())
}

#[derive(Default, Clone)]
struct Query(BTreeMap<String, String>);

impl Query {
    fn parse(uri: &Uri) -> Self {
        let mut pairs = BTreeMap::<String, String>::new();
        for (key, value) in form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes()) {
            // Native checkboxes submit repeated names in DOM order. Keep that
            // order when paging, saving a view, or downloading a single URL.
            if matches!(
                key.as_ref(),
                "metrics"
                    | "exclude-worlds"
                    | "retainer-job"
                    | "excluded-worlds"
                    | "excluded-datacenters"
            ) && let Some(cols) = pairs.get_mut(key.as_ref())
            {
                cols.push(',');
                cols.push_str(&value);
            } else {
                pairs.insert(key.into_owned(), value.into_owned());
            }
        }
        Self(pairs)
    }
    fn get(&self, key: &str) -> &str {
        self.0.get(key).map(String::as_str).unwrap_or_default()
    }
    fn supports(&self, fields: &[&str]) -> bool {
        self.supports_with(&[], fields)
    }
    fn supports_with(&self, extra: &[&str], fields: &[&str]) -> bool {
        self.0.keys().all(|k| {
            matches!(k.as_str(), "lang" | "full")
                || fields.contains(&k.as_str())
                || extra.contains(&k.as_str())
        })
    }
    fn url(&self, changes: &[(&str, &str)]) -> String {
        let mut query = form_urlencoded::Serializer::for_suffix(String::from("?"), 1);
        for (k, v) in &self.0 {
            if !changes.iter().any(|(key, _)| key == k) {
                query.append_pair(k, v);
            }
        }
        for (k, v) in changes {
            if !v.is_empty() {
                query.append_pair(k, v);
            }
        }
        query.finish()
    }
    fn page(&self, count: usize, per_page: usize) -> usize {
        self.page_for("page", count, per_page)
    }
    fn page_for(&self, key: &str, count: usize, per_page: usize) -> usize {
        self.get(key)
            .parse::<usize>()
            .unwrap_or(1)
            .max(1)
            .min(count.div_ceil(per_page).max(1))
    }
}

struct Site<'a> {
    state: &'a WebState,
    api: &'a SsrApi,
    query: Query,
    home: Option<&'a str>,
    headers: &'a HeaderMap,
    path: &'a str,
}

impl Site<'_> {
    /// Private, typed GET against the same in-process account router. Only
    /// explicitly constructed API paths may be used, never the page URL.
    async fn account_get<T: DeserializeOwned>(&self, path: &str) -> Option<T> {
        if !path.starts_with("/api/") {
            return None;
        }
        let mut headers = HeaderMap::new();
        for value in self.headers.get_all(header::COOKIE) {
            headers.append(header::COOKIE, value.clone());
        }
        let (status, body) = self
            .api
            .request(Method::GET, path, headers, None)
            .await
            .ok()?;
        if !status.is_success() {
            return None;
        }
        serde_json::from_slice(&body).ok()
    }
    fn page(&self, title: String, description: String, content: String) -> Page {
        Page {
            title: format!("{title} • Ultros"),
            description,
            content: content.into(),
            secondary: Default::default(),
            section_id: None,
            deferred: None,
            placement: Placement::None,
            styles: match self.path.trim_end_matches('/') {
                "/api-docs" => &["account", "reference"],
                "/list" => &["local"],
                path if path.starts_with("/list/device/") => &["local"],
                "/profile" | "/profile/gil" | "/settings" | "/welcome" | "/alerts" | "/groups"
                | "/retainers" => &["account"],
                path if path.starts_with("/retainers/")
                    || path.starts_with("/groups/")
                    || path.starts_with("/group/invite/")
                    || path.starts_with("/list/invite/")
                    || (path.starts_with("/list/") && self.query.get("share") == "1") =>
                {
                    &["account"]
                }
                _ => &[],
            },
            canonical: format!("https://ultros.app{}", self.path),
            classic_href: self.query.url(&[("full", "1")]),
            noindex: matches!(
                self.path.trim_end_matches('/'),
                "/history"
                    | "/list"
                    | "/groups"
                    | "/alerts"
                    | "/profile"
                    | "/profile/gil"
                    | "/settings"
                    | "/welcome"
                    | "/retainers"
                    | "/retainers/edit"
                    | "/retainers/listings"
                    | "/retainers/undercuts"
            ) || self.path.starts_with("/list/")
                || self.path.starts_with("/retainers/listings/")
                || self.path.starts_with("/groups/")
                || self.path.starts_with("/group/invite/"),
        }
    }
    fn worlds(&self) -> impl Iterator<Item = &str> {
        self.state
            .world_helper
            .world_data()
            .regions
            .iter()
            .flat_map(|r| &r.datacenters)
            .flat_map(|d| &d.worlds)
            .map(|w| w.name.as_str())
    }
    fn world(&self, id: i32) -> String {
        world_name_by_id(&self.state.world_helper, id)
    }
}

async fn public_get<T: DeserializeOwned>(api: &SsrApi, path: &str) -> Option<T> {
    // These reads only call public endpoints. Never forward credentials.
    let (status, bytes) = api
        .request(Method::GET, path, HeaderMap::new(), None)
        .await
        .ok()?;
    if !status.is_success() {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

fn gil(n: impl Into<i128>) -> String {
    let n = n.into();
    let digits = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(24);
    if n < 0 {
        out.push('−');
    }
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn icon(id: i32) -> String {
    format!("/static/itemicon/{id}?size=Small")
}
fn quality(hq: bool) -> &'static str {
    if hq { "HQ" } else { "NQ" }
}

// The quick picker never needs a copy of the item database in the browser.
fn list_quality(item: i32, selected: Option<bool>) -> &'static str {
    match (
        xiv_gen_db::data()
            .items
            .get(&xiv_gen::ItemId(item))
            .is_some_and(|entry| entry.can_be_hq),
        selected,
    ) {
        (true, Some(true)) => "hq",
        (true, Some(false)) => "nq",
        (true, None) => "",
        (false, Some(false)) => "nq-only",
        (false, _) => "plain",
    }
}

fn eligible_language(query: &Query, headers: &HeaderMap, region: &str) -> bool {
    let saved_locale = cookie(headers, "i18n_pref_locale");
    if matches!(region, "Japan" | "中国" | "한국")
        && query.get("lang").is_empty()
        && saved_locale.is_none()
    {
        return false;
    }
    let lang = if query.get("lang").is_empty() {
        saved_locale
            .as_deref()
            .or_else(|| {
                headers
                    .get(header::ACCEPT_LANGUAGE)?
                    .to_str()
                    .ok()?
                    .split([',', ';'])
                    .next()
            })
            .unwrap_or("en")
    } else {
        query.get("lang")
    };
    lang == "*"
        || lang
            .split(['-', '_'])
            .next()
            .is_some_and(|base| base.eq_ignore_ascii_case("en"))
}

pub async fn render(
    uri: &Uri,
    headers: &HeaderMap,
    state: &WebState,
    api: &SsrApi,
    user: Option<&UserData>,
    region: &str,
) -> Option<Frame> {
    let query = Query::parse(uri);
    if !eligible_language(&query, headers, region) {
        return None;
    }
    let worlds = &state.world_helper;
    let home = cookie(headers, "HOME_WORLD").and_then(|name| {
        worlds
            .lookup_world_by_name(&name)?
            .as_world()
            .map(|w| w.name.as_str())
    });
    let zone = cookie(headers, "PRICE_ZONE")
        .and_then(|name| worlds.lookup_world_by_name(&name))
        .map(|scope| scope.get_name().to_owned())
        .unwrap_or_else(|| region.to_owned());
    let path = uri.path();
    let site = Site {
        state,
        api,
        home,
        headers,
        query,
        path,
    };
    let q = &site.query;
    let parts = path.trim_matches('/').split('/').collect::<Vec<_>>();
    let page = if q.get("full") == "1" {
        None
    } else {
        match parts.as_slice() {
            [""] if q.supports(&["world", "direction", "panel"]) => home::home(&site, &zone).await,
            ["retainers"] | ["retainers", "listings" | "undercuts"]
                if retainers::dashboard::supports(q) =>
            {
                retainers::dashboard::dashboard(&site, user, parts.last() == Some(&"undercuts"))
                    .await
            }
            ["retainers", "edit"] if q.supports(&["q", "world", "status"]) => {
                retainers::editor::render(&site, user).await
            }
            ["retainers", "listings", id] if q.supports(&["page"]) => {
                retainers::detail(&site, user, id).await
            }
            ["history"] if q.supports(&["page"]) => discovery::history(&site).await,
            ["welcome"] if q.supports(&[]) => preferences::render(&site, true, &zone).await,
            ["settings"] if q.supports(&["saved"]) => {
                preferences::render(&site, false, &zone).await
            }
            ["api-docs"] => reference::render(&site).await,
            ["alerts"] => alerts::render(&site, user, &zone).await,
            ["profile"] if q.supports(&["find", "status"]) => profile::render(&site, user).await,
            ["profile", "gil"] => wallet::dashboard(&site, user).await,
            ["items"] if !q.get("search").trim().is_empty() && q.supports(&["search", "page"]) => {
                discovery::search(&site).await
            }
            ["items"] => explorer::browse(&site, None, &zone).await,
            ["items", "category", param] => explorer::browse(&site, Some(param), &zone).await,
            ["items", "jobset", job] if q.supports(&["market", "world", "page"]) => {
                catalog::gear(&site, user, job, None, &zone).await
            }
            ["items", "jobset", job, "set", level]
                if q.supports(&["market", "world", "save", "status"]) =>
            {
                catalog::gear(&site, user, job, Some(level), &zone).await
            }
            ["currency-exchange"] if q.supports(&["currency"]) => exchange::landing(&site).await,
            ["currency-exchange", id] => exchange::render(&site, id).await,
            ["help"] => discovery::guide(&site, None).await,
            ["help", slug] => discovery::guide(&site, Some(slug)).await,
            ["recipe", id] if crafting::is_estimate(q) => crafting::recipe(&site, id, &zone).await,
            ["recipe", id] => planning::render(&site, id, user, &zone).await,
            ["npc", id] if q.supports(&[]) => crafting::vendor(&site, id).await,
            ["list"] if q.supports(&["page", "find", "manage", "status"]) => {
                lists::directory::index(&site, user).await
            }
            ["groups"] if q.supports(&["page", "filter", "discord", "status"]) => {
                community::index(&site, user).await
            }
            ["groups", id]
                if q.supports(&["page", "filter", "tab", "role", "find", "discord", "status"]) =>
            {
                community::group(&site, user, id).await
            }
            [kind @ ("group" | "list"), "invite", token] if q.supports(&["status"]) => {
                community::invite(&site, user, token, *kind == "list").await
            }
            ["list", id] if q.get("share") == "1" && q.supports(&["share", "group", "status"]) => {
                community::share(&site, user, id).await
            }
            ["list", "device", id]
                if q.supports(&["make_online"]) && matches!(q.get("make_online"), "" | "1") =>
            {
                lists::device::render(&site, id).await
            }
            ["list", id]
                if q.supports(&[
                    "page",
                    "q",
                    "remaining",
                    "find",
                    "travel",
                    "excluded-worlds",
                    "excluded-datacenters",
                    "review",
                    "mode",
                    "buy",
                    "status",
                    "filter",
                    "before",
                ]) && user.is_some() =>
            {
                lists::detail(&site, user?, id).await
            }
            ["item", id] => market::item(&site, &zone, id).await,
            ["item", scope, id] => market::item(&site, scope, id).await,
            ["plugin", ..] if crate::web::plugin::browser::is_page(path) => {
                plugin::render(&site, user).await
            }
            [tool] => analysis::render(&site, tool, home, &zone).await,
            [tool, world] => analysis::render(&site, tool, Some(world), &zone).await,
            _ => None,
        }
    };
    // Fragment requests keep the user's toolbar and dialogs in place. Skip
    // generating any of their HTML or checking for a browser editor bundle.
    if live_list::requested(path, headers)
        || live_market::requested(path, headers)
        || navigation::requested(path, headers)
    {
        return Some(Frame {
            toolbar: Default::default(),
            page,
            static_document: false,
        });
    }
    let plugin_page = crate::web::plugin::browser::is_page(path);
    if plugin_page && page.is_none() {
        return None;
    }
    let static_document = q.get("full") != "1"
        && matches!(
            path,
            "/about" | "/privacy" | "/cookie-policy" | "/bot" | "/changelog"
        );
    let server = page.is_some() || static_document;
    let search = if path == "/items" {
        q.get("search")
    } else {
        ""
    };
    let editor_bundle = lists::device::bundle();
    let show_picker = server
        && (user.is_some() || editor_bundle.is_some())
        && !ultros_server_core::lists_readonly::lists_readonly()
        && ((parts[0] == "list" && !q.get("q").is_empty())
            || matches!(
                parts[0],
                "item" | "recipe" | "items" | "currency-exchange" | "npc" | "retainers"
            )
            || analysis::TOOLS.iter().any(|(tool, _)| *tool == parts[0]));
    let renderer_href = match parts.as_slice() {
        ["list", id] if id.parse::<i32>().is_ok_and(|id| id > 0) => {
            Some(lists::view_url(q, server))
        }
        _ if !server => Some(q.url(&[("full", "")])),
        _ => page.as_ref().map(|page| page.classic_href.clone()),
    }
    .unwrap_or_else(|| q.url(&[("full", "1")]));
    let toolbar = markup! {
        <div class="tc-tools" data-viewer=(user.map(|u|u.id.to_string()).unwrap_or_default())
            data-device=(editor_bundle.unwrap_or_default())
            data-readonly=(ultros_server_core::lists_readonly::lists_readonly().to_string())
            data-changelog=(if server && path=="/changelog"{ultros_changelog::LATEST_CHANGELOG_DATE}else{""})>
            <form action="/items" method="get" role="search" class="tc-search">
                <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><circle cx="10" cy="10" r="7"></circle><path d="m15 15 6 6"></path></svg>
                <input id="tc-find" type="search" name="search" placeholder="Find items, recipes and tools" aria-label="Search Ultros" autocomplete="off" maxlength="160" value=(search)>
                <button type="submit" aria-label="Run search">"Search"</button>
            </form>
            if server { <a href="#tc-site-nav" class="tc-menu-jump">"Menu"</a> }
            <a href="/settings" class="tc-world" title="Home world and market defaults" aria-label=(home.map(|w|format!("Home world {w}, change market defaults")).unwrap_or_else(||"Set world and market defaults".into()))><span class="tc-dot"></span>(home.unwrap_or("Set world"))</a>
            if server && !plugin_page {
                <dialog id="tc-worlds" aria-labelledby="tc-world-heading">
                    <div class="tc-title"><h2 id="tc-world-heading">"Market defaults"</h2>
                        <form method="dialog"><button>"Close"</button></form>
                    </div>
                    <p role="status">"Loading worlds…"</p>
                    <form id="tc-world-form" class="tc-controls" hidden="hidden">
                        <label>"Home world"<select name="home" data-place="true" data-value=(home.unwrap_or(""))><option value="">"No home world"</option></select></label>
                        <label>"Price zone"<select name="zone" data-place="true" data-value=(cookie(headers,"PRICE_ZONE").unwrap_or_default())><option value="">"Automatic"</option></select></label>
                        <button>"Save defaults"</button>
                    </form>
                    <a href="/settings">"All settings →"</a>
                </dialog>
            }
            if show_picker {
                <dialog id="tc-add" aria-labelledby="tc-add-title">
                    <div class="tc-title">
                        <h2 id="tc-add-title">"Add to list"</h2>
                        <form method="dialog"><button>"Close"</button></form>
                    </div>
                    <form id="tc-add-form" class="tc-controls" hidden="hidden">
                        <label>"Shopping list"<select name="destination" required="required"></select></label>
                        <fieldset id="tc-batch" hidden="hidden">
                            <legend>"Items to add"</legend>
                            <div class="tc-batch-items"></div>
                        </fieldset>
                        <label>"Quantity"<input name="quantity" type="number" required="required" min="1" max="999999" value="1"></label>
                        <label>"Quality"<select name="quality">
                            <option value="">"Any"</option><option value="nq">"NQ"</option>
                            <option value="hq">"HQ"</option>
                        </select></label>
                        <button type="submit">"Add to list"</button>
                    </form>
                    <p role="status" id="tc-add-status"></p>
                    <a id="tc-editor" href="/list">"Create a list or use the full editor →"</a>
                </dialog>
            }
            if plugin_page {
                <a href="/list">"Lists"</a>
            } else {
                <details class="tc-dock">
                    <summary>"Lists"<span id="tc-count"></span></summary>
                    <div class="tc-dock-body"><h2>"Shopping lists"</h2><div id="tc-lists"></div><a href="/list">"Manage lists →"</a>
                        if server {<button type="button" data-stock-open="true" hidden="hidden">"On-hand materials"</button>}
                    </div>
                </details>
            }
            if server && !plugin_page { <a class="tc-mode" href=(&renderer_href) title="Open this page in Classic and stay in the beta for other pages" aria-label="Classic view for this page">"Classic"<span>" view"</span></a> }
            else if q.get("full")=="1" { <a class="tc-mode" href=(&renderer_href)>"Beta view"</a> }
            if server {
                <details id="tc-appearance" class="tc-dock" hidden="hidden">
                    <summary aria-label="Change appearance" title="Appearance">
                        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
                            <circle cx="12" cy="12" r="9"></circle><path d="M12 3a9 9 0 0 1 0 18Z" fill="currentColor"></path>
                        </svg>
                    </summary>
                    <div class="tc-dock-body">
                        <h2>"Appearance"</h2>
                        <div class="tc-controls">
                            <label>"Mode"<select id="tc-theme-mode">
                                <option value="dark">"Dark"</option><option value="light">"Light"</option><option value="system">"System"</option>
                            </select></label>
                            <label>"Palette"<select id="tc-theme-palette">
                                for palette in ultros_app::workspace::ThemePalette::ALL {
                                    <option value=(palette.as_str())>(palette.label())</option>
                                }
                            </select></label>
                        </div>
                        <a href="/settings">"All settings →"</a>
                    </div>
                </details>
                <a href="/alerts" class="tc-account">"Alerts" if !plugin_page {<span class="tc-unread" data-badge="true"></span>}</a>
                if let Some(account)=user { <a href="/profile" class="tc-account">(&account.username)</a> }
            }
        </div>
    };
    Some(Frame {
        toolbar: toolbar.into(),
        page,
        static_document,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn host_gate_precedes_the_exact_cookie_and_ambiguous_preferences_use_classic() {
        for (value, beta, assigned) in [
            ("theme_mode=dark", false, true),
            ("theme_mode=dark; TOPCOAT=1; HOME_WORLD=Ultros", true, true),
            ("TOPCOAT=0", false, false),
            ("TOPCOAT=10", false, false),
            ("OTHER_TOPCOAT=1", false, true),
            ("TOPCOAT=%31", false, false),
            ("TOPCOAT=1; TOPCOAT=0", false, false),
        ] {
            let mut headers = HeaderMap::new();
            headers.append(header::COOKIE, "unrelated=1".parse().unwrap());
            headers.append(header::COOKIE, value.parse().unwrap());
            assert!(!Rollout::Off.selected(&headers));
            assert_eq!(Rollout::Cookie.selected(&headers), beta, "{value}");
            assert_eq!(Rollout::Assigned.selected(&headers), assigned, "{value}");
            headers.append(header::COOKIE, "TOPCOAT=0".parse().unwrap());
            assert!(!Rollout::Cookie.selected(&headers));
        }
    }
    #[test]
    fn safe_query_links_and_pagination() {
        let q = Query::parse(&"/items?search=iron%26hq%3D1&page=999".parse().unwrap());
        assert_eq!(q.page(0, 30), 1);
        assert_eq!(q.page(91, 30), 4);
        assert_eq!(q.url(&[("page", "2")]), "?search=iron%26hq%3D1&page=2");
        assert!(!q.supports(&["page"]));
        assert_eq!(gil(-1234567), "−1,234,567");
    }
}
