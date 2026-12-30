//! Server views for the opt-in Ultros beta. Each request is independent. A
//! missing route, custom legacy filter or failed read delegates to the existing
//! page, including its resource/error handling. Both sites share one session.
use crate::web::{
    WebState,
    agent::{item_name, world_name_by_id},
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
    (@render [$($name:ident)?] $($html:tt)*) => {{
        use ::topcoat::{context::Cx, view::{ViewExt, view}};
        let cx = &Cx::new();
        $(let $name = cx;)?
        let fragment = view! { $($html)* };
        fragment.single().await.ok()?.render(cx)
    }};
    ($name:ident; $($html:tt)*) => { markup!(@render [$name] $($html)*) };
    ($($html:tt)*) => { markup!(@render [] $($html)*) };
}

mod alerts;
pub(crate) use alerts::actions::{subscribe as subscribe_push, update as edit_alerts};
mod analysis;
pub(crate) use analysis::defaults::redirect as restore_view;
mod basket;
mod blanks;
use blanks::blank;
mod catalog;
pub(crate) use catalog::sets::save as save_set;
mod column_controls;
mod community;
pub(crate) use community::actions::update as edit_access;
pub(crate) mod controls;
pub(crate) use controls::item_card_preview;
use controls::{account_panel, search_panel};
mod crafting;
mod discovery;
use discovery::world_options;
mod exchange;
mod explorer;
mod fields;
mod grid;
mod home;
pub(crate) mod i18n;
mod shopping_controls;
mod updates;
use shopping_controls::shopping_templates_in;
use updates::update_panel_in;
mod inventory;
pub(crate) use inventory::estimate as inventory_quote;
mod list_picker;
pub(crate) use list_picker::{import_template_for_locale, list_picker_template_for_locale};
mod lists;
pub(crate) use lists::device::recipes::{catalog as device_recipes, stacks as device_stacks};
pub(crate) use lists::device::{configure as configure_device_lists, items as device_items};
pub(crate) use lists::directory::change as manage_list;
pub(crate) use lists::import::matches as import_matches;
pub(crate) use lists::project::actions::update as edit_project;
pub(crate) use lists::stream as live_list;
mod maps;
use maps::{map_view, npc_maps};
mod market;
mod moment;
use moment::moment;
mod pages;
mod planning;
pub(crate) mod routes;
pub(crate) use planning::{adjust as plan_adjust, save as plan_save};
mod plugin;
mod preferences;
use preferences::defaults_in;
pub(crate) use preferences::save::update as save_preferences;
mod profile;
mod reference;
pub(crate) use profile::update as save_profile;
mod report;
mod retainers;
pub(crate) mod rollout;
mod saved_views;
pub(crate) use saved_views::saved_views_template_for_locale;
mod search_index;
pub(crate) use search_index::serve_search_index;
mod shelf;
pub(crate) mod shell;
mod sources;
mod stock_picker;
pub(crate) use stock_picker::stock_template_for_locale;
mod traces;
mod verdicts;
mod wallet;
mod world_picker;
pub(crate) use world_picker::picker_template_for_locale;

pub(crate) use analysis::board::download as whole_board;
pub(crate) use analysis::export::download;
pub(crate) use analysis::visible::visible as visible_flips;
pub(crate) use market::stream as live_market;
pub(crate) use retainers::dashboard::refresh as retainer_report;
pub(crate) use retainers::editor::update as edit_retainers;

/// Every Topcoat toolbar needs the immutable index URL. Compute its content
/// hash off the request path while the web server is starting.
pub(crate) fn warm_search_index() {
    if Rollout::configured() != Rollout::Off {
        tokio::task::spawn_blocking(search_index::search_index_url);
    }
}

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
    fn explicit_lang(&self) -> Option<ultros_app::i18n::Locale> {
        ultros_app::social_card::parse_locale(self.get("lang"))
    }
    /// Only a local page path and its language belong in the login cookie.
    /// The query at the source may include a private filter or a draft.
    fn login_to(&self, path: &str) -> String {
        if !path.starts_with('/') || path.starts_with("//") || path.contains(['?', '#', '\\']) {
            return "/login".to_owned();
        }
        let next = shell::nav_href(path, self.explicit_lang());
        format!("/login{}", Self::default().url(&[("next", &next)]))
    }
    fn nav(
        &self,
        href: impl Into<std::borrow::Cow<'static, str>>,
    ) -> std::borrow::Cow<'static, str> {
        shell::nav_href(href, self.explicit_lang())
    }
    /// Native GETs replace the action query. POSTs send only the locale for
    /// their fixed return path, never a caller-controlled return URL.
    fn lang_field(&self) -> ::topcoat::view::Unescaped<String> {
        use leptos_i18n::Locale as _;
        let html = self.explicit_lang().map_or_else(String::new, |locale| {
            format!(
                r#"<input type="hidden" name="lang" value="{}">"#,
                locale.as_str()
            )
        });
        // Only the canonical code of a supported Locale can enter this markup.
        ::topcoat::view::Unescaped::new_unchecked(html)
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
    /// On job pages `page` belongs to the named sets. The job grid always
    /// supplies `items-page`, even on its first page. Other grids reject it.
    fn grid_page_key(&self) -> &'static str {
        if self.0.contains_key("items-page") {
            "items-page"
        } else {
            "page"
        }
    }
    fn grid_action(&self) -> Option<&'static str> {
        self.0
            .contains_key("items-page")
            .then_some("#tc-jobset-other")
    }
    fn grid_url(&self, changes: &[(&str, &str)]) -> String {
        let mut url = self.url(changes);
        if let Some(target) = self.grid_action() {
            url.push_str(target);
        }
        url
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
    user: Option<&'a UserData>,
    zone: String,
    pub(super) locale: ultros_app::i18n::Locale,
    #[allow(dead_code)]
    pub(super) data: &'static xiv_gen::Data,
    /// Set when the browser wants only the table of a page it already shows.
    /// Holds the ID of that page's signals. See `grid.rs`.
    redraw: Option<String>,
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

    #[allow(dead_code)]
    pub(super) fn item_name(&self, id: i32) -> &'static str {
        i18n::item_name_in(self.data, id)
    }

    #[allow(dead_code)]
    pub(super) fn item_category_name(&self, item: &xiv_gen::Item) -> Option<&'static str> {
        i18n::item_category_name_in(self.data, item)
    }

    #[allow(dead_code)]
    pub(super) fn craft_type_info(&self, craft_type: i32) -> (&'static str, &'static str) {
        i18n::craft_type_info_in(self.data, craft_type)
    }

    #[allow(dead_code)]
    pub(super) fn gil(&self, n: impl Into<i128>) -> String {
        i18n::gil_in(self.locale, n)
    }

    #[allow(dead_code)]
    pub(super) fn quality(&self, hq: bool) -> &'static str {
        if hq {
            ultros_app::i18n::td_string!(self.locale, lists_workspace_hq)
        } else {
            ultros_app::i18n::td_string!(self.locale, lists_workspace_nq)
        }
    }

    #[allow(dead_code)]
    pub(super) fn date_short(&self, dt: chrono::DateTime<chrono::Utc>) -> String {
        i18n::format_date_short(self.locale, dt)
    }

    #[allow(dead_code)]
    pub(super) fn date_short_naive(&self, dt: chrono::NaiveDateTime) -> String {
        i18n::format_date_short_naive(self.locale, dt)
    }

    #[allow(dead_code)]
    pub(super) fn date_day(&self, dt: chrono::NaiveDate) -> String {
        i18n::format_date_day(self.locale, dt)
    }

    #[allow(dead_code)]
    pub(super) fn bcp47(&self) -> &'static str {
        i18n::bcp47(self.locale)
    }

    pub(super) fn lang(&self) -> &'static str {
        use leptos_i18n::Locale as _;
        self.locale.as_str()
    }

    #[allow(dead_code)]
    pub(super) fn add_action(
        &self,
        cx: &::topcoat::context::Cx,
        id: i32,
    ) -> ::topcoat::view::Attributes {
        add_action_in(cx, self.locale, self.data, id)
    }

    #[allow(dead_code)]
    pub(super) fn copy_action(
        &self,
        cx: &::topcoat::context::Cx,
        id: i32,
    ) -> ::topcoat::view::Attributes {
        copy_action_in(cx, self.locale, self.data, id)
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
    i18n::gil_in(ultros_app::i18n::Locale::en, n)
}

/// Use Topcoat's normal hover, focus and touch policy on read-only links.
fn intent(
    cx: &::topcoat::context::Cx,
    href: impl ::topcoat::view::AttributeValueViewParts,
) -> ::topcoat::view::Attributes {
    ::topcoat::runtime::link_attrs(cx, href, ::topcoat::runtime::PrefetchMode::Intent)
}

// Render the action once with its row, including when a shard replaces a
// quote. The toolbar enables all actions only if a list picker is available.
fn add_action_in(
    cx: &::topcoat::context::Cx,
    locale: ultros_app::i18n::Locale,
    data: &'static xiv_gen::Data,
    id: i32,
) -> ::topcoat::view::Attributes {
    let name = i18n::item_name_in(data, id);
    let label = if locale == ultros_app::i18n::Locale::en {
        format!("Add {name} to a list")
    } else {
        format!(
            "{}: {name}",
            ultros_app::i18n::td_string!(locale, add_to_list_tooltip)
        )
    };
    ::topcoat::view::attributes! {
        class="tc-list-pick" type="button" aria-haspopup="dialog" title=(&label) aria-label=(label)
    }
}

/// Compact per-row copy button placed beside the list picker in item tables.
fn copy_action_in(
    cx: &::topcoat::context::Cx,
    locale: ultros_app::i18n::Locale,
    data: &'static xiv_gen::Data,
    id: i32,
) -> ::topcoat::view::Attributes {
    let name = i18n::item_name_in(data, id);
    let label = format!(
        "{} {name}",
        ultros_app::i18n::td_string!(locale, api_docs_copy)
    );
    ::topcoat::view::attributes! {
        class="tc-copy-row" type="button" data-copy=(name) title=(&label) aria-label=(label)
    }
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

impl<'a> Site<'a> {
    fn new(doc: &'a crate::leptos::Document, uri: &'a Uri, headers: &'a HeaderMap) -> Self {
        Self::with_query(doc, uri, headers, Query::parse(uri))
    }

    fn with_query(
        doc: &'a crate::leptos::Document,
        uri: &'a Uri,
        headers: &'a HeaderMap,
        mut query: Query,
    ) -> Self {
        // Forms and paging links also reuse entries from the query map.
        if query.explicit_lang().is_none() {
            query.0.remove("lang");
        }
        let worlds = &doc.state.world_helper;
        let home = cookie(headers, "HOME_WORLD").and_then(|name| {
            worlds
                .lookup_world_by_name(&name)?
                .as_world()
                .map(|w| w.name.as_str())
        });
        let zone = cookie(headers, "PRICE_ZONE")
            .and_then(|name| worlds.lookup_world_by_name(&name))
            .map(|scope| scope.get_name().to_owned())
            .unwrap_or_else(|| doc.region.clone());
        let locale = i18n::resolve_locale(&query, headers, &doc.region);
        let data = i18n::data_for_locale(locale);
        Self {
            state: &doc.state,
            api: &doc.api,
            user: doc.user.as_ref(),
            zone,
            home,
            headers,
            query,
            path: uri.path(),
            locale,
            data,
            redraw: None,
        }
    }

    fn from_request(
        state: &'a WebState,
        api: &'a SsrApi,
        user: Option<&'a UserData>,
        region: &str,
        uri: &'a Uri,
        headers: &'a HeaderMap,
    ) -> Self {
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
        let query = Query::parse(uri);
        let locale = i18n::resolve_locale(&query, headers, region);
        let data = i18n::data_for_locale(locale);
        Self {
            state,
            api,
            user,
            zone,
            home,
            headers,
            query,
            path,
            locale,
            data,
            redraw: None,
        }
    }

    async fn frame(&self, page: Option<Page>) -> Option<Frame> {
        let Self {
            path,
            headers,
            home,
            user,
            query: ref q,
            ..
        } = *self;
        let parts = path.trim_matches('/').split('/').collect::<Vec<_>>();
        // Fragment requests keep the user's toolbar and dialogs in place. Skip
        // generating any of their HTML or checking for a browser editor bundle.
        if live_list::requested(path, headers) || live_market::requested(path, headers) {
            return Some(Frame {
                browse_sections: &[],
                toolbar: Default::default(),
                page,
                static_document: false,
            });
        }
        let plugin_page = crate::web::plugin::browser::is_page(path);
        if plugin_page && page.is_none() {
            return None;
        }
        let static_document = false;
        let server = page.is_some();
        let search = if path == "/items" {
            q.get("search")
        } else {
            ""
        };
        // Only an explicit market survives a new search. Unscoped searches
        // must keep following changes to the viewer's price settings.
        let search_market = if path == "/items" && !q.get("world").is_empty() {
            self.state
                .world_helper
                .lookup_world_by_name(q.get("world"))
                .map(|scope| scope.get_name().to_owned())
        } else {
            None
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
        use ::topcoat::{
            context::Cx,
            view::{ViewExt, view},
        };
        let cx = &Cx::new().with(self.locale);
        let mut panels = Vec::new();
        if server {
            if matches!(
                parts[0],
                "item" | "recipe" | "recipe-analyzer" | "fc-crafting-analyzer"
            ) {
                panels.push(("tc-pricing", "pricing"));
            }
            match parts[0] {
                "item" => panels.push(("tc-book-update", "book")),
                "list" if user.is_some() && parts.len() == 2 => {
                    panels.push(("tc-list-update", "shopping"));
                    if lists::project::mode(q) == Some("routes") {
                        panels.push(("tc-reprice", "trip"));
                    }
                }
                "retainers" => panels.push(("tc-seller-update", "sellers")),
                "" if q.get("panel") == "sales" => panels.push(("tc-sales-update", "sales")),
                _ => {}
            }
        }
        let locale = self.locale;
        let is_en = locale == ultros_app::i18n::Locale::en;
        let search_placeholder = if is_en {
            "Find items, recipes and tools"
        } else {
            ultros_app::i18n::td_string!(locale, create_alert_search_placeholder)
        };
        let search_aria = if is_en {
            "Search Ultros"
        } else {
            ultros_app::i18n::td_string!(locale, search)
        };
        let cancel_label = ultros_app::i18n::td_string!(locale, cancel);
        let cancel_aria = if is_en { "Cancel search" } else { cancel_label };
        let search_label = ultros_app::i18n::td_string!(locale, search);
        let search_submit_aria = if is_en { "Run search" } else { search_label };
        let suggestions_aria = if is_en {
            "Search suggestions"
        } else {
            ultros_app::i18n::td_string!(locale, search_results)
        };
        let menu_label = ultros_app::i18n::td_string!(locale, menu);
        let world_title = if is_en {
            "Home world and market defaults"
        } else {
            ultros_app::i18n::td_string!(locale, home_world)
        };
        let world_unset = if is_en {
            "Set world"
        } else {
            ultros_app::i18n::td_string!(locale, a11y_choose_world)
        };
        let world_aria = if is_en {
            home.map(|w| format!("Home world {w}, change market defaults"))
                .unwrap_or_else(|| "Set world and market defaults".into())
        } else {
            home.map(|w| format!("{}: {w}", ultros_app::i18n::td_string!(locale, home_world)))
                .unwrap_or_else(|| world_unset.to_owned())
        };
        let lists_label = ultros_app::i18n::td_string!(locale, lists);
        let shopping_lists_heading = if is_en {
            "Shopping lists"
        } else {
            ultros_app::i18n::td_string!(locale, list_shop_shopping_list)
        };
        let manage_lists_label = if is_en {
            "Manage lists →".to_owned()
        } else {
            format!("{lists_label} →")
        };
        let on_hand_label = if is_en {
            "On-hand materials"
        } else {
            ultros_app::i18n::td_string!(locale, on_hand_heading)
        };
        let classic_title = if is_en {
            "Open this page in Classic and stay in the beta for other pages"
        } else {
            ultros_app::i18n::td_string!(locale, labs_topcoat_return)
        };
        let classic_aria = if is_en {
            "Classic view for this page"
        } else {
            ultros_app::i18n::td_string!(locale, labs_topcoat_return)
        };
        let appearance_label = if is_en {
            "Appearance"
        } else {
            ultros_app::i18n::td_string!(locale, theme_title)
        };
        let appearance_aria = if is_en {
            "Change appearance"
        } else {
            appearance_label
        };
        let mode_label = ultros_app::i18n::td_string!(locale, theme_mode_label);
        let dark_label = ultros_app::i18n::td_string!(locale, theme_mode_dark);
        let light_label = ultros_app::i18n::td_string!(locale, theme_mode_light);
        let system_label = ultros_app::i18n::td_string!(locale, theme_mode_system);
        let palette_label = ultros_app::i18n::td_string!(locale, theme_palette_label);
        let all_settings_label = if is_en {
            "All settings →".to_owned()
        } else {
            format!("{} →", ultros_app::i18n::td_string!(locale, settings))
        };
        let alerts_label = ultros_app::i18n::td_string!(locale, alerts);
        let lang = q.explicit_lang();
        let seed_changelog =
            server && (path == "/changelog" || cookie(headers, "CHANGELOG_SEEN").is_none());
        let account_trips = editor_bundle.is_some() && panels.contains(&("tc-reprice", "trip"));
        let toolbar = view! {
            <div class="tc-tools" data-locale=(self.lang()) data-viewer=(user.map(|u|u.id.to_string()).unwrap_or_default())
                data-device=(editor_bundle.unwrap_or_default())
                data-readonly=(ultros_server_core::lists_readonly::lists_readonly().to_string())
                data-changelog=(if seed_changelog{ultros_changelog::LATEST_CHANGELOG_DATE}else{""})>
                #[key(id)]
                for (id,kind) in panels {
                    <template id=(id)>update_panel_in(kind:kind,locale:locale)</template>
                }
                if server && parts[0]=="list" && parts.len()>1 {
                    shopping_templates_in(account:parts[1]!="device",account_trips:account_trips,locale:locale)
                }
                <form action="/items" method="get" data-tc-browse="true" role="search" class="tc-search">
                    <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><circle cx="10" cy="10" r="7"></circle><path d="m15 15 6 6"></path></svg>
                    (q.lang_field())
                    if let Some(market) = search_market {
                        <input type="hidden" name="world" value=(market)>
                    }
                    <input id="tc-find" type="search" name="search" placeholder=(search_placeholder) aria-label=(search_aria) autocomplete="off" maxlength="160" value=(search) data-search-index=(if !plugin_page { search_index::search_index_url() } else { "" })>
                    <kbd class="tc-kbd" aria-hidden="true">"/"</kbd>
                    <button type="button" class="tc-search-cancel" aria-label=(cancel_aria)>(cancel_label)</button>
                    <button type="submit" aria-label=(search_submit_aria)>(search_label)</button>
                    if !plugin_page {
                        <div id="tc-suggestions" class="tc-suggestions" role="listbox" aria-label=(suggestions_aria) hidden="hidden"></div>
                        <template id="tc-search-panel">search_panel()</template>
                    }
                </form>
                if server { <a href="#tc-site-nav" class="tc-menu-jump">(menu_label)</a> }
                <a href=(shell::nav_href("/settings",lang)) class="tc-world" data-home=(home.unwrap_or("")) title=(world_title) aria-label=(world_aria)><span class="tc-dot"></span>(home.unwrap_or(world_unset))</a>
                if server && !plugin_page {
                    <template id="tc-defaults">defaults_in(locale:locale,viewer:user.map(|u| u.id.to_string()).unwrap_or_default())</template>
                }
                if show_picker { <template id="tc-add-slot"></template> }
                if plugin_page {
                    <a href=(shell::nav_href("/list",lang))>(lists_label)</a>
                } else {
                    <details class="tc-dock">
                        <summary>(lists_label)<span id="tc-count"></span></summary>
                        if let Some(viewer)=user {
                            <template id="tc-account-panel">account_panel(viewer:viewer.id.to_string())</template>
                        }
                        <div class="tc-dock-body"><h2>(shopping_lists_heading)</h2><div id="tc-lists"></div><a href=(shell::nav_href("/list",lang))>(manage_lists_label)</a>
                            if server {<button type="button" data-stock-open="true" hidden="hidden">(on_hand_label)</button>}
                        </div>
                    </details>
                }
                if server && !plugin_page { <a class="tc-mode" href=(&renderer_href) title=(classic_title) aria-label=(classic_aria)>"Classic"<span>" view"</span></a> }
                else if q.get("full")=="1" { <a class="tc-mode" href=(&renderer_href)>"Beta view"</a> }
                if server {
                    <details id="tc-appearance" class="tc-dock" hidden="hidden">
                        <summary aria-label=(appearance_aria) title=(appearance_label)>
                            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
                                <circle cx="12" cy="12" r="9"></circle><path d="M12 3a9 9 0 0 1 0 18Z" fill="currentColor"></path>
                            </svg>
                        </summary>
                        <div class="tc-dock-body">
                            <h2>(appearance_label)</h2>
                            <div class="tc-controls">
                                <label>(mode_label)<select id="tc-theme-mode">
                                    <option value="dark">(dark_label)</option><option value="light">(light_label)</option><option value="system">(system_label)</option>
                                </select></label>
                                <label>(palette_label)<select id="tc-theme-palette">
                                    for palette in ultros_app::workspace::ThemePalette::ALL {
                                        <option value=(palette.as_str())>(palette.label())</option>
                                    }
                                </select></label>
                            </div>
                            <a href=(shell::nav_href("/settings",lang))>(all_settings_label)</a>
                        </div>
                    </details>
                    <a href=(shell::nav_href("/alerts",lang)) class="tc-account">(alerts_label) if !plugin_page {<span class="tc-unread" data-badge="true"></span>}</a>
                    if let Some(account)=user { <a href=(shell::nav_href("/profile",lang)) class="tc-account">(&account.username)</a> }
                }
            </div>
        }.single().await.ok()?.render(cx);
        Some(Frame {
            browse_sections: &[],
            toolbar: toolbar.into(),
            page,
            static_document,
        })
    }
}

/// Render a pre-built Topcoat `Page` inside the streaming workspace shell with
/// an explicit HTTP status (for example `StatusCode::NOT_FOUND` from the Axum
/// fallback).
pub(crate) async fn stream_page_with_status(
    doc: &crate::leptos::Document,
    status: axum::http::StatusCode,
    uri: &Uri,
    headers: &HeaderMap,
    page: Page,
) -> Option<axum::response::Response> {
    let site = Site::new(doc, uri, headers);
    let frame = site.frame(Some(page)).await?;
    Some(shell::stream_status(doc, status, uri, headers, frame).await)
}

/// Render Topcoat's native 404 Not Found document directly for eligible
/// fallback requests without booting Leptos.
pub(crate) async fn not_found_response(
    doc: &crate::leptos::Document,
    uri: &Uri,
    headers: &HeaderMap,
) -> Option<axum::response::Response> {
    let query = Query::parse(uri);
    if query.get("full") == "1" {
        return None;
    }
    let site = Site::with_query(doc, uri, headers, query);
    let page = pages::not_found(&site).await?;
    stream_page_with_status(doc, axum::http::StatusCode::NOT_FOUND, uri, headers, page).await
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
    fn login_encodes_only_the_language_in_a_local_return_path() {
        let q = Query::parse(&"/profile?find=private&lang=en&next=oops".parse().unwrap());
        let link = q.login_to("/profile");
        let params = Query::parse(&link.parse().unwrap());
        assert_eq!(params.0.len(), 1);
        assert_eq!(params.get("next"), "/profile?lang=en");
        for target in [
            "//offsite",
            "https://offsite/",
            "/\\offsite",
            "/profile?secret=1",
        ] {
            assert_eq!(q.login_to(target), "/login");
        }
        let q = Query::parse(&"/list?lang=ja%26token%3D1".parse().unwrap());
        let params = Query::parse(&q.login_to("/list").parse().unwrap());
        assert_eq!(params.get("next"), "/list");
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
