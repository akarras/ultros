//! Both tabs use the same account read, pricing rules and paged table.
//! Only the report is replaced when a price changes. Keep the search
//! form, focus, alert links, list dialog and ad placements in place.
use super::*;
use crate::web::{error::ApiError, oauth::AuthDiscordUser, retainer_prices::RetainerPrices};
use ::topcoat::view::Unescaped;
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use std::cmp::Reverse;
use ultros_api_types::{
    Retainer,
    user::{RetainerCharacter, RetainerListing},
    websocket::{ClientMessage, SocketMessageType},
};

const PAGE_SIZE: usize = 40;

/// The game lets a retainer hold this many listings.
const SLOTS: usize = 20;

pub(in crate::topcoat) fn supports(q: &Query) -> bool {
    q.supports(&["page", "q", "sort", "retainer"])
        && matches!(q.get("sort"), "" | "value" | "gap" | "game")
        && (q.get("retainer").is_empty() || q.get("retainer").parse::<i32>().is_ok_and(|id| id > 0))
}

pub(in crate::topcoat) async fn dashboard(
    site: &Site<'_>,
    user: Option<&UserData>,
    undercuts: bool,
) -> Option<Page> {
    let q = &site.query;
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let title = if undercuts {
        if is_en {
            "Undercuts"
        } else {
            td_string!(locale, retainers_undercuts_title)
        }
    } else if is_en {
        "Retainer listings"
    } else {
        td_string!(locale, retainers_all_listings_title)
    };
    let description = if is_en {
        "Compare your retainer prices with the lowest listings on each world."
    } else if undercuts {
        td_string!(locale, retainers_undercuts_description)
    } else {
        td_string!(locale, retainers_all_listings_desc)
    };
    let active = if undercuts { "undercuts" } else { "listings" };
    let target = format!("/retainers/{active}");
    let filters = q.url(&[("page", "")]);
    let prices = match user {
        Some(user) => Some(
            RetainerPrices::read(&site.state.db, user.id as i64)
                .await
                .ok()?,
        ),
        None => None,
    };
    let tracked = prices
        .as_ref()
        .is_some_and(|p| !p.owned.retainers.is_empty());
    let tabs_aria = if is_en {
        "My retainers"
    } else {
        td_string!(locale, retainers_title)
    };
    let listings_tab = if is_en {
        "My listings"
    } else {
        td_string!(locale, retainers_all_listings_tab)
    };
    let undercuts_tab = td_string!(locale, retainers_undercuts_tab);
    let manage_tab = if is_en {
        "Manage"
    } else {
        td_string!(locale, retainers_edit_tab)
    };
    let search_label = if is_en {
        "Search listings"
    } else {
        td_string!(locale, search)
    };
    let sort_label = if is_en {
        "Order"
    } else {
        td_string!(locale, item_explorer_sort_by)
    };
    let apply_label = if is_en {
        "Apply"
    } else {
        td_string!(locale, grid_filter_apply)
    };
    let pause_label = td_string!(locale, gil_action_pause);
    let refresh_label = td_string!(locale, refresh);
    let alert_label = if undercuts {
        if is_en {
            "Add undercut alert"
        } else {
            td_string!(locale, undercut_alert_submit)
        }
    } else if is_en {
        "Add sale alert"
    } else {
        td_string!(locale, sold_alert_submit)
    };
    let blank_title = if is_en {
        "Know when you’ve been undercut"
    } else {
        td_string!(locale, retainers_empty_title)
    };
    let blank_body = if is_en {
        "Follow your retainers to see every listing beside the cheapest price on its world."
    } else {
        td_string!(locale, retainers_empty_body)
    };
    let sign_in_label = td_string!(locale, sign_in_discord);
    let mut content = markup! {
        <header id="tc-retainers">
            <div class="tc-title">
                <h1>(title)</h1>
                <nav class="tc-tabs" aria-label=(tabs_aria)>
                    <a aria-current=((!undercuts).to_string()) href=(q.nav(format!("/retainers/listings{filters}")))>(listings_tab)</a>
                    <a aria-current=(undercuts.to_string()) href=(q.nav(format!("/retainers/undercuts{filters}")))>(undercuts_tab)</a>
                    <a href=(q.nav("/retainers/edit"))>(manage_tab)</a>
                </nav>
            </div>
            if user.is_some() {
                <div class="tc-title" id="tc-retainer-controls" hidden=(!tracked)>
                    <form method="get" action=(&target) class="tc-controls" aria-label="Filter listings">
                        (q.lang_field())
                        if !q.get("retainer").is_empty() {
                            <input type="hidden" name="retainer" value=(q.get("retainer"))>
                        }
                        <label>(search_label)
                            <input name="q" type="search" value=(q.get("q")) maxlength="120" placeholder=(if is_en { "Item, seller" } else { td_string!(locale, create_alert_search_placeholder) }) aria-label="Search listings by item, retainer, world or character">
                        </label>
                        <label>(sort_label)
                            <select name="sort">
                                <option value="game">"In game"</option>
                                if q.get("sort") == "gap" {
                                    <option value="gap" selected="selected">"Largest gap"</option>
                                } else {
                                    <option value="gap">"Largest gap"</option>
                                }
                                if q.get("sort") == "value" {
                                    <option value="value" selected="selected">"Stack value"</option>
                                } else {
                                    <option value="value">"Stack value"</option>
                                }
                            </select>
                        </label>
                        <button type="submit">(apply_label)</button>
                    </form>
                    <div class="tc-actions tc-live" data-report=(format!("/market-beta/retainers/{active}/report"))>
                        <span class="tc-dim" id="tc-live-status" role="status">"Market snapshot"</span>
                        <button type="button" class="tc-view-button" id="tc-live-toggle" hidden="hidden">(pause_label)</button>
                        <a href=(format!("{target}{}",q.url(&[])))>(refresh_label)</a>
                        <a href=(q.nav(if undercuts{"/alerts?tab=new&kind=undercut"}else{"/alerts?tab=new&kind=sale"}))>
                            (alert_label)
                        </a>
                    </div>
                </div>
                <output id="tc-copy-status" class="tc-sr" aria-live="polite"></output>
            }
        </header>
        if user.is_none() {
            (blank(
                "FaUserTieSolid",
                blank_title,
                blank_body,
                &q.login_to(&target),
                sign_in_label,
            ))
        }
    };
    if let Some(prices) = prices {
        content.push_str(&report(site.state, prices, q, undercuts, locale).await?);
    }
    Some(site.page(title.into(), description.into(), content))
}

// A small, private HTML fragment. A page left open from another account
// must never pull the new player's listings into the old page.
pub(crate) async fn refresh(
    State(state): State<WebState>,
    Path(tab): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    user: Result<AuthDiscordUser, ApiError>,
) -> Response {
    let q = Query::parse(&uri);
    let mut lang_q = q.clone();
    if lang_q.get("lang").is_empty()
        && let Some(referer) = headers
            .get(header::REFERER)
            .and_then(|v| v.to_str().ok())
            .and_then(|raw| raw.parse::<Uri>().ok())
    {
        let ref_q = Query::parse(&referer);
        if !ref_q.get("lang").is_empty() {
            lang_q = ref_q;
        }
    }
    let locale = i18n::resolve_locale(&lang_q, &headers, "");
    let mut values = headers.get_all("x-ultros-viewer").iter();
    let viewer = values.next().and_then(|v| v.to_str().ok());
    let detail = tab.parse::<i32>().ok().filter(|id| *id > 0);
    let viewer_matches = match &user {
        Ok(owner) => viewer == Some(owner.id.to_string().as_str()),
        Err(_) => detail.is_some() && viewer == Some("guest"),
    };
    let valid = if detail.is_some() {
        q.supports(&["page"])
    } else {
        supports(&q)
    };
    let result = if !Rollout::configured().selected(&headers)
        || (detail.is_none() && !matches!(tab.as_str(), "listings" | "undercuts"))
    {
        StatusCode::NOT_FOUND.into_response()
    } else if !valid || q.get("full") == "1" {
        StatusCode::BAD_REQUEST.into_response()
    } else if !viewer_matches || values.next().is_some() {
        StatusCode::CONFLICT.into_response()
    } else {
        let html = refreshed(&state, user.ok().map(|u| u.id), &tab, &q, locale).await;
        match html {
            Some(html) => html.into_response(),
            None => StatusCode::SERVICE_UNAVAILABLE.into_response(),
        }
    };
    (
        [
            (header::CACHE_CONTROL, "private, no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::VARY, "Cookie, Accept-Language, X-Ultros-Viewer"),
        ],
        result,
    )
        .into_response()
}

pub(in crate::topcoat) async fn refreshed(
    state: &WebState,
    viewer: Option<u64>,
    tab: &str,
    q: &Query,
    locale: Locale,
) -> Option<String> {
    if let Some(id) = tab.parse::<i32>().ok().filter(|id| *id > 0) {
        if !q.supports(&["page"]) {
            return None;
        }
        return super::offers(state, viewer.map(|v| v as i64), id, q, locale)
            .await
            .map(|(_, _, html)| html);
    }
    if !matches!(tab, "listings" | "undercuts") || !supports(q) {
        return None;
    }
    let prices = RetainerPrices::read(&state.db, viewer? as i64).await.ok()?;
    report(state, prices, q, tab == "undercuts", locale).await
}

struct Row<'a> {
    retainer: &'a Retainer,
    character: Option<&'a RetainerCharacter>,
    world: &'a str,
    offer: &'a RetainerListing,
    best: Option<i32>,
}

struct Shop<'a> {
    retainer: &'a Retainer,
    character: Option<&'a RetainerCharacter>,
    world: &'a str,
    /// Matching the search.
    listings: usize,
    undercut: usize,
    /// On sale, whatever the search says.
    held: usize,
    behind: usize,
}

impl Shop<'_> {
    fn place(&self) -> String {
        match self.character {
            Some(c) if c.is_unverified() => format!("{} · {} (unverified)", self.world, c.name()),
            Some(c) => format!("{} · {}", self.world, c.name()),
            None => self.world.to_owned(),
        }
    }
    /// The one thing that tells two retainers apart in a narrow card.
    fn tag(&self, one_world: bool) -> String {
        self.character
            .filter(|_| one_world)
            .map_or_else(|| self.world.to_owned(), |c| c.name())
    }
}

/// Short enough for a card on the shelf.
fn standing(listings: usize, undercut: usize) -> String {
    match undercut {
        0 => format!("{listings} listed"),
        n => format!("{n} of {listings} undercut"),
    }
}

impl Row<'_> {
    fn gap(&self) -> i32 {
        self.best
            .map_or(0, |p| self.offer.price_per_unit.saturating_sub(p).max(0))
    }
    fn total(&self) -> i64 {
        i64::from(self.offer.quantity) * i64::from(self.offer.price_per_unit)
    }
    /// One gil below the lowest competing price. Nothing sells for zero.
    fn target(&self) -> Option<i32> {
        self.best
            .filter(|_| self.gap() > 0)
            .map(|best| (best - 1).max(1))
    }
    /// What the whole stack gives up by moving to that price.
    fn cut(&self) -> i64 {
        self.target().map_or(0, |target| {
            i64::from(self.offer.price_per_unit - target) * i64::from(self.offer.quantity)
        })
    }
    fn matches(&self, needle: &str, data: &'static xiv_gen::Data) -> bool {
        needle.is_empty()
            || i18n::item_name_in(data, self.offer.item_id)
                .to_lowercase()
                .contains(needle)
            || item_name(self.offer.item_id)
                .to_ascii_lowercase()
                .contains(needle)
            || self.retainer.name.to_lowercase().contains(needle)
            || self.world.to_ascii_lowercase().contains(needle)
            || self
                .character
                .is_some_and(|c| c.name().to_lowercase().contains(needle))
    }
}

fn subscription(pairs: &[(i32, i32)]) -> Option<String> {
    // Bound both the document size and the depth of the world's OR tree on
    // unexpectedly large imports. Private uploads are watched independently.
    if pairs.len() > 2048 || pairs.chunk_by(|a, b| a.0 == b.0).count() > 32 {
        return None;
    }
    serde_json::to_string(&ClientMessage::AddSubscribe {
        subscription_id: Some(1),
        filter: ultros_app::retainer_market_filter(pairs)?,
        msg_type: SocketMessageType::Listings,
    })
    .ok()
}

// An item subscription cannot see a seller's first listing, or a new item
// they have never listed. Watch the same public name/world pairs as the
// individual shop page, in one bounded, balanced subscription.
fn seller_subscription(shops: &[Shop<'_>]) -> Option<String> {
    fn filter(sellers: &[&Retainer]) -> Option<FilterPredicate> {
        match sellers {
            [] => None,
            [seller] => Some(
                FilterPredicate::Retainer(seller.name.clone())
                    .and(FilterPredicate::World(AnySelector::World(seller.world_id))),
            ),
            _ => {
                let (left, right) = sellers.split_at(sellers.len() / 2);
                Some(filter(left)?.or(filter(right)?))
            }
        }
    }
    if shops.len() > 128 {
        return None;
    }
    // Reordering or assigning shops should not restart the same live feed.
    let mut sellers = shops.iter().map(|shop| shop.retainer).collect::<Vec<_>>();
    sellers.sort_unstable_by_key(|seller| seller.id);
    serde_json::to_string(&ClientMessage::AddSubscribe {
        subscription_id: Some(3),
        filter: filter(&sellers)?,
        msg_type: SocketMessageType::Listings,
    })
    .ok()
}

/// The answer, before any table: does anything need repricing, and what
/// would it cost?
struct Verdict<'a> {
    seller: Option<&'a str>,
    listed: usize,
    undercut: usize,
    unknown: usize,
    sellers: usize,
    cut: i128,
}

impl Verdict<'_> {
    #[allow(dead_code)]
    fn headline(&self) -> String {
        self.headline_in(Locale::en)
    }

    fn headline_in(&self, locale: Locale) -> String {
        let who = self
            .seller
            .map(|name| format!("{name}: "))
            .unwrap_or_default();
        if locale != Locale::en {
            if self.undercut == 0 {
                return format!("{who}{}", td_string!(locale, retainers_undercuts_empty));
            }
            return format!(
                "{who}{}: {} / {}",
                td_string!(locale, retainers_undercuts_tab),
                i18n::gil_in(locale, self.undercut as i64),
                i18n::gil_in(locale, self.listed as i64),
            );
        }
        let listings = if self.listed == 1 {
            "listing"
        } else {
            "listings"
        };
        if self.listed == self.unknown {
            format!("{who}No other sellers to compare with.")
        } else if self.undercut == 0 {
            format!("{who}Nothing is undercut.")
        } else {
            format!(
                "{who}{} of {} {listings} {} undercut.",
                i18n::gil_in(locale, self.undercut as i64),
                i18n::gil_in(locale, self.listed as i64),
                if self.undercut == 1 { "is" } else { "are" },
            )
        }
    }

    #[allow(dead_code)]
    fn detail(&self) -> String {
        self.detail_in(Locale::en)
    }

    fn detail_in(&self, locale: Locale) -> String {
        if locale != Locale::en {
            if self.undercut == 0 {
                return String::new();
            }
            return format!(
                "−{} {}",
                i18n::gil_in(locale, self.cut),
                td_string!(locale, grid_unit_gil)
            );
        }
        if self.listed == self.unknown {
            return "Nobody else has these items for sale on the same world.".into();
        }
        if self.undercut == 0 {
            return "Every listing with competition matches or beats the lowest price on its world."
                .into();
        }
        let price = if self.undercut == 1 {
            "price"
        } else {
            "prices"
        };
        let mut text = format!(
            "Going 1 gil under the lowest {price} takes {} gil off what you’re asking",
            i18n::gil_in(locale, self.cut)
        );
        if self.seller.is_none() && self.sellers > 1 {
            text.push_str(&format!(", over {} retainers", self.sellers));
        }
        text.push('.');
        text
    }
}

async fn report(
    state: &WebState,
    mut data: RetainerPrices,
    q: &Query,
    undercuts: bool,
    locale: Locale,
) -> Option<String> {
    let data_pack = i18n::data_for_locale(locale);
    let is_en = locale == Locale::en;
    // Never look up an arbitrary public shop on this private route. Keep
    // watching the full account so the other sellers' counts stay live.
    let selected = q.get("retainer").parse::<i32>().ok();
    let subscription = subscription(&data.listed).unwrap_or_default();
    let market_overflow = !data.listed.is_empty() && subscription.is_empty();
    let pairs = if !subscription.is_empty() && data.listed.first()?.0 != data.listed.last()?.0 {
        serde_json::to_string(&data.listed).ok()?
    } else {
        String::new()
    };
    let needle = q.get("q").trim().to_lowercase();
    // Retainers nobody has claimed yet come after everybody's own.
    data.owned
        .retainers
        .sort_by_key(|(character, _)| character.is_none());
    let mut worlds = BTreeMap::new();
    for (_, group) in &mut data.owned.retainers {
        for (retainer, offers) in group {
            worlds
                .entry(retainer.world_id)
                .or_insert_with(|| world_name_by_id(&state.world_helper, retainer.world_id));
            ultros_app::sort_retainer_offers(data_pack, offers);
        }
    }
    let mut rows = Vec::new();
    let mut shops = Vec::new();
    let mut cheaper = 0;
    let mut matched = 0;
    let mut pending = 0;
    let mut unknown = 0;
    let mut value = 0i128;
    let mut cut = 0i128;
    for (character, group) in &data.owned.retainers {
        for (retainer, offers) in group {
            let world = worlds.get(&retainer.world_id)?.as_str();
            let mut shop = Shop {
                retainer,
                character: character.as_ref(),
                world,
                listings: 0,
                undercut: 0,
                held: offers.len(),
                behind: 0,
            };
            for offer in offers {
                let row = Row {
                    character: character.as_ref(),
                    retainer,
                    world,
                    offer,
                    best: data.cheapest(offer),
                };
                shop.behind += usize::from(row.gap() > 0);
                if !row.matches(&needle, data_pack) {
                    continue;
                }
                shop.listings += 1;
                shop.undercut += usize::from(row.gap() > 0);
                if selected.is_some_and(|id| id != retainer.id) {
                    continue;
                }
                matched += 1;
                unknown += usize::from(row.best.is_none());
                cheaper += usize::from(row.gap() > 0);
                if undercuts && row.gap() == 0 {
                    continue;
                }
                pending += usize::from(matches!(row.offer.id, RetainerListingId::InGame { .. }));
                value += i128::from(row.total());
                cut += i128::from(row.cut());
                rows.push(row);
            }
            shops.push(shop);
        }
    }
    match q.get("sort") {
        "value" => rows.sort_by_key(|r| Reverse(r.total())),
        "gap" => rows.sort_by_key(|r| Reverse(r.gap())),
        _ => {}
    }
    let count = rows.len();
    let page = q.page(count, PAGE_SIZE);
    let pages = count.div_ceil(PAGE_SIZE);
    let start = (page - 1) * PAGE_SIZE;
    let visible = &rows[start..count.min(start + PAGE_SIZE)];
    let filters = q.url(&[("page", "")]);
    let all = q.url(&[("retainer", ""), ("page", "")]);
    let one_world = worlds.len() == 1;
    let shops = shops.as_slice();
    let sellers = seller_subscription(shops).unwrap_or_default();
    let single_shop = match shops {
        [shop] => Some(format!("retainer-{}", shop.retainer.id)),
        _ => None,
    };
    let all_listings = shops.iter().map(|s| s.listings).sum::<usize>();
    let all_undercut = shops.iter().map(|s| s.undercut).sum::<usize>();
    let active = shops.iter().find(|shop| Some(shop.retainer.id) == selected);
    let reset = q.url(&[("q", ""), ("page", "")]);
    let verdict = Verdict {
        seller: active.map(|shop| shop.retainer.name.as_str()),
        listed: matched,
        undercut: cheaper,
        unknown,
        sellers: shops.iter().filter(|shop| shop.undercut > 0).count(),
        cut,
    };
    let free = shops
        .iter()
        .filter(|shop| selected.is_none_or(|id| id == shop.retainer.id))
        .map(|shop| SLOTS.saturating_sub(shop.held))
        .sum::<usize>();
    // You reprice one retainer at a time in game, so list them that way too.
    // Any other order mixes them, and each row has to name its own.
    let by_shop = !matches!(q.get("sort"), "value" | "gap");
    let named = !by_shop && active.is_none();
    let groups = visible
        .chunk_by(|a, b| !by_shop || a.retainer.id == b.retainer.id)
        .collect::<Vec<_>>();
    let columns = if named { "8" } else { "7" };
    let empty_title = if is_en {
        "Follow your retainers"
    } else {
        td_string!(locale, retainers_empty_title)
    };
    let empty_body = if is_en {
        "Find one by name and world. Its listings then sit beside the lowest price on that world."
    } else {
        td_string!(locale, retainers_add_to_start)
    };
    let add_retainer_cta = if is_en {
        "Add a retainer"
    } else {
        td_string!(locale, retainers_add_title)
    };
    let stat_listings = if is_en {
        "Listings"
    } else {
        td_string!(locale, item_view_nav_listings)
    };
    let stat_undercut = if is_en {
        "Undercut"
    } else {
        td_string!(locale, retainers_undercuts_tab)
    };
    let stat_asking = if undercuts {
        if is_en {
            "Asking for these"
        } else {
            td_string!(locale, retainers_total)
        }
    } else if is_en {
        "Asking in total"
    } else {
        td_string!(locale, retainers_total)
    };
    let col_item = td_string!(locale, retainers_item);
    let col_retainer = td_string!(locale, retainers_title);
    let col_qty = if is_en {
        "Qty"
    } else {
        td_string!(locale, retainers_quantity)
    };
    let col_your_price = if is_en {
        "Your price"
    } else {
        td_string!(locale, retainers_price_per_unit)
    };
    let col_lowest = if is_en {
        "Lowest"
    } else {
        td_string!(locale, cheapest_found)
    };
    let col_new_price = if is_en {
        "New price"
    } else {
        td_string!(locale, retainers_undercut_by_one)
    };
    let col_stack = if is_en {
        "Stack"
    } else {
        td_string!(locale, retainers_total)
    };
    let col_checked = if is_en {
        "Checked"
    } else {
        td_string!(locale, col_time)
    };
    let hq_label = td_string!(locale, lists_workspace_hq);
    let copy_verb = td_string!(locale, api_docs_copy);
    let clear_search = if is_en {
        "Clear search"
    } else {
        td_string!(locale, search_box_clear_tooltip)
    };
    let show_listings = if is_en {
        "Show listings"
    } else {
        td_string!(locale, retainers_all_listings_title)
    };
    Some(markup! {cx;
        <section id="tc-retainer-report" aria-label="Current retainer prices" data-tracked=((!shops.is_empty()).to_string()) data-subscription=(&subscription) data-pairs=(&pairs) data-sellers=(&sellers) data-market-overflow=(market_overflow.then_some("true"))>
            if shops.is_empty() {
                (blank(
                    "FaUserTieSolid",
                    empty_title,
                    empty_body,
                    "/retainers/edit#tc-track",
                    add_retainer_cta,
                ))
                if is_en {
                    <p class="tc-note tc-center">"Playing with Dalamud? "<a href="/plugin">"Import them from the game"</a>"."</p>
                } else {
                    <p class="tc-note tc-center"><a href="/plugin">(td_string!(locale, plugin_heading))</a></p>
                }
            } else if selected.is_some() && active.is_none() {
                <p class="tc-note">"This retainer isn’t in your tracked listings. "<a href=(&all)>(td_string!(locale, retainers_all_listings_tab))</a>" · "<a href=(q.nav("/retainers/edit"))>(td_string!(locale, retainers_edit_title))</a></p>
            } else {
                <div class="tc-verdict" id=(single_shop.as_deref()) data-state=(if cheaper>0 {"behind"} else {"clear"})>
                    if matched > 0 {
                        <p><strong>(verdict.headline_in(locale))</strong>(verdict.detail_in(locale))</p>
                    } else if needle.is_empty() {
                        if is_en {
                            <p><strong>"Nothing is on sale."</strong>"If you use the plug-in, open a retainer’s selling list in game with uploads enabled."</p>
                        } else {
                            <p><strong>(td_string!(locale, retainers_listings_empty))</strong></p>
                        }
                    } else if is_en {
                        <p><strong>"Nothing matches."</strong>"No listings match this search."</p>
                    } else {
                        <p><strong>(td_string!(locale, search_no_results))</strong></p>
                    }
                    if !needle.is_empty() {
                        <span>"“"(q.get("q"))"” · "<a href=(&reset)>(clear_search)</a></span>
                    }
                </div>
                <dl class="tc-stats">
                    <div><dt>(stat_listings)</dt><dd><a href=(q.nav(format!("/retainers/listings{filters}"))) aria-label=(format!("{stat_listings}: {matched}"))>(i18n::gil_in(locale, matched as i64))</a></dd></div>
                    <div><dt>(stat_undercut)</dt><dd class=(if cheaper>0 {"tc-loss"} else {"tc-gain"})><a href=(q.nav(format!("/retainers/undercuts{filters}"))) aria-label=(format!("{stat_undercut}: {cheaper}"))>(i18n::gil_in(locale, cheaper as i64))</a></dd></div>
                    if needle.is_empty() {
                        <div><dt>"Free selling slots"</dt><dd>(i18n::gil_in(locale, free as i64))</dd></div>
                    }
                    <div><dt>(stat_asking)</dt><dd class="tc-gil">(i18n::gil_in(locale, value))</dd></div>
                </dl>
                if shops.len() > 1 {
                    <nav id="tc-shop-picker" aria-label="Filter by retainer">
                        <a href=(&all) aria-current=(selected.is_none().to_string())>
                            <strong>(if is_en { "All retainers" } else { td_string!(locale, retainers_title) })</strong>
                            <span>(shops.len())(if is_en { " followed" } else { "" })</span>
                            <small>(standing(all_listings,all_undercut))</small>
                        </a>
                        for shop in shops {
                            <a id=(format!("retainer-{}",shop.retainer.id)) href=(q.url(&[("retainer",&shop.retainer.id.to_string()),("page","")]))
                                title=(shop.place()) data-shop=(shop.retainer.id) aria-current=((selected==Some(shop.retainer.id)).to_string())>
                                <strong>(&shop.retainer.name)</strong>
                                <span>(shop.tag(one_world))</span>
                                <i aria-hidden="true" style=(format!("--held:{};--behind:{}",shop.held.min(SLOTS),shop.behind.min(SLOTS)))></i>
                                <small>(standing(shop.listings,shop.undercut))</small>
                            </a>
                        }
                    </nav>
                }
                <div class="tc-shop-tools">
                    <a href=(q.nav("/profile/gil?category=retainer_sale#tc-ledger"))>(if is_en { "Recorded sales" } else { td_string!(locale, gil_cat_retainer_sale) })</a>
                    <details id="tc-shop-pricing" class="tc-pricing-info">
                        <summary>"How prices are compared"</summary>
                        <p>"Prices are per unit. HQ listings compete with HQ only. NQ competes with either quality. The new price is 1 gil below the lowest on that world. Totals use your asking price before tax."</p>
                        if pending>0 {<p>(pending)" private "(if pending==1 {"listing is"} else {"listings are"})" included while awaiting confirmation by Universalis."</p>}
                        if unknown>0 {<p>(unknown)" without a comparable price. These are excluded from undercuts."</p>}
                    </details>
                </div>
                if count==0 {
                    if undercuts && matched>0 {
                        <p class="tc-note"><a href=(q.nav(format!("/retainers/listings{filters}")))>(show_listings)</a></p>
                    }
                } else {
                    <div class="tc-scroll">
                        <table class="tc-offers tc-compact" aria-label="Your listings and competing prices" data-named=(named.then_some("true"))>
                            <thead><tr>
                                <th>(col_item)</th>
                                if named {<th>(col_retainer)</th>}
                                <th>(col_qty)</th><th>(col_your_price)</th><th>(col_lowest)</th><th>(col_new_price)</th><th>(col_stack)</th><th>(col_checked)</th>
                            </tr></thead>
                            for rows in groups {
                                <tbody>
                                    if by_shop && active.is_none() {
                                        if let Some(shop)=shops.iter().find(|shop|shop.retainer.id==rows[0].retainer.id) {
                                            <tr class="tc-seller-row"><th colspan=(columns) scope="rowgroup"><div>
                                                <a href=(q.nav(format!("/retainers/listings/{}",shop.retainer.id)))>(&shop.retainer.name)</a>
                                                <span>(shop.place())</span>
                                                if shop.undercut>0 {<b>(shop.undercut)(if is_en { " to reprice" } else { "" })</b>}
                                            </div></th></tr>
                                        }
                                    }
                                    for row in rows {
                                        <tr data-retainer=(row.retainer.id) data-item=(row.offer.item_id) data-hq=(row.offer.hq.to_string()) data-offer=(offer_key(row.retainer.id,row.offer.id)) data-behind=((row.gap()>0).then_some("true"))>
                                            <th scope="row" data-list-item=(row.offer.item_id) data-list-quality=(list_quality(row.offer.item_id,Some(row.offer.hq)))>
                                                <div class="tc-list-choice"><a href=(q.nav(market_link(row.world,row.offer.item_id,row.offer.hq)))>
                                                    <img loading="lazy" width="32" height="32" alt="" src=(icon(row.offer.item_id))>
                                                    <span>(i18n::item_name_in(data_pack, row.offer.item_id))</span>
                                                    if row.offer.hq {<span class="tc-grade">(hq_label)</span>}
                                                </a><span class="tc-row-tools"><button (crate::topcoat::copy_action_in(cx,locale,data_pack,row.offer.item_id))></button><button (crate::topcoat::add_action_in(cx,locale,data_pack,row.offer.item_id))></button></span></div>
                                            </th>
                                            if named {
                                                <td data-column="Retainer">
                                                    <a href=(q.nav(format!("/retainers/listings/{}",row.retainer.id)))>(&row.retainer.name)</a>
                                                    <small>(row.world)</small>
                                                </td>
                                            }
                                            <td data-column="Qty"><span class="tc-times" aria-hidden="true">"×"</span>(i18n::gil_in(locale, row.offer.quantity))</td>
                                            <td data-column="Your price"><span class="tc-gil">(i18n::gil_in(locale, row.offer.price_per_unit))</span></td>
                                            <td data-column="Lowest">
                                                if let Some(best) = row.best {
                                                    <span class="tc-gil">(i18n::gil_in(locale, best))</span>
                                                } else {<span class="tc-dim">"—"</span>}
                                            </td>
                                            <td data-column="New price">
                                                if let Some(target)=row.target() {
                                                    <span class="tc-gil tc-target">(i18n::gil_in(locale, target))</span>
                                                    if row.best.is_some_and(|best|best>1) {
                                                        <button type="button" class="tc-copy-row" data-copy=(target) aria-label=(if is_en { format!("Copy {target} gil, the new price for {}",i18n::item_name_in(data_pack, row.offer.item_id)) } else { format!("{copy_verb} {} ({})",i18n::gil_in(locale, target),i18n::item_name_in(data_pack, row.offer.item_id)) })></button>
                                                    }
                                                    <small class="tc-loss">"−"(i18n::gil_in(locale, row.offer.price_per_unit-target))</small>
                                                } else if row.best.is_some() {
                                                    <span class="tc-gain">(if row.best==Some(row.offer.price_per_unit) {"Tied lowest"} else {"Lowest"})</span>
                                                } else { <span class="tc-dim">"No rivals"</span> }
                                            </td>
                                            <td data-column="Stack"><span class="tc-gil">(i18n::gil_in(locale, row.total()))</span></td>
                                            (checked(locale, row.offer))
                                        </tr>
                                    }
                                </tbody>
                            }
                        </table>
                    </div>
                    if pages>1 {
                        <nav class="tc-pager" aria-label="Retainer listing results">
                            if page>1 {<a href=(q.url(&[("page",&(page-1).to_string())]))>"← Previous"</a>}
                            <span>(if is_en { format!("Page {page} of {pages}") } else { format!("{page} / {pages}") })</span>
                            if page<pages {<a href=(q.url(&[("page",&(page+1).to_string())]))>"Next →"</a>}
                        </nav>
                    }
                }
            }
        </section>
    })
}

/// When a price was last seen. Only a listing nobody else can see yet says
/// where it came from; the rest would repeat "Universalis" on every row.
pub(super) fn checked(locale: Locale, offer: &RetainerListing) -> Unescaped<String> {
    let at = offer.timestamp.and_utc();
    let when = if locale == Locale::en {
        moment(at)
    } else {
        let exact = at.format("%Y-%m-%d %H:%M UTC");
        let stamp = at.format("%Y-%m-%dT%H:%M:%SZ");
        let text = i18n::format_date_short(locale, at);
        Unescaped::new_unchecked(format!(
            r#"<time datetime="{stamp}" title="{exact}">{text}</time>"#
        ))
    };
    let when = when.as_str();
    Unescaped::new_unchecked(if matches!(offer.id, RetainerListingId::InGame { .. }) {
        format!(
            r#"<td data-column="Checked" data-listing-source="in-game">{when} <small title="From your plug-in. Awaiting confirmation by Universalis.">Private</small></td>"#
        )
    } else {
        format!(r#"<td data-column="Checked" data-listing-source="universalis">{when}</td>"#)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accept_only_positive_retainer_ids_in_existing_views() {
        let view = |suffix: &str| {
            supports(&Query::parse(
                &format!("/retainers/undercuts?sort=gap&q=ore{suffix}")
                    .parse()
                    .unwrap(),
            ))
        };
        assert!(view(""));
        assert!(view("&retainer=42&page=2"));
        assert!(!view("&retainer=0"));
        assert!(!view("&retainer=-1"));
        assert!(!view("&retainer=2147483648"));
        assert!(!view("&retainer=Hazelnut"));
    }

    #[test]
    fn verdict_reads_as_a_sentence() {
        let all = Verdict {
            seller: None,
            listed: 74,
            undercut: 12,
            unknown: 3,
            sellers: 4,
            cut: 14_203,
        };
        assert_eq!(all.headline(), "12 of 74 listings are undercut.");
        assert_eq!(
            all.detail(),
            "Going 1 gil under the lowest prices takes 14,203 gil off what you’re asking, over 4 retainers."
        );
        let one = Verdict {
            seller: Some("Thimblewick"),
            listed: 9,
            undercut: 1,
            ..all
        };
        assert_eq!(one.headline(), "Thimblewick: 1 of 9 listings is undercut.");
        assert!(one.detail().ends_with("off what you’re asking."));
        let clear = Verdict { undercut: 0, ..one };
        assert_eq!(clear.headline(), "Thimblewick: Nothing is undercut.");
        let alone = Verdict { listed: 3, ..clear };
        assert_eq!(
            alone.headline(),
            "Thimblewick: No other sellers to compare with."
        );
    }

    #[test]
    fn item_link_shows_all_competing_qualities() {
        assert_eq!(
            market_link("Gilgamesh", 5057, false),
            "/item/Gilgamesh/5057#listings"
        );
        assert_eq!(
            market_link("Gilgamesh", 5057, true),
            "/item/Gilgamesh/5057?quality=hq#listings"
        );
    }

    #[test]
    fn subscribe_only_to_nonempty_bounded_markets() {
        assert!(subscription(&[]).is_none());
        assert!(subscription(&vec![(63, 5057); 2049]).is_none());
        assert!(subscription(&(1..=33).map(|world| (world, 5057)).collect::<Vec<_>>()).is_none());
        let json = subscription(&[(63, 5057), (73, 5057)]).unwrap();
        assert!(matches!(
            serde_json::from_str(&json),
            Ok(ClientMessage::AddSubscribe {
                subscription_id: Some(1),
                msg_type: SocketMessageType::Listings,
                ..
            })
        ));
    }

    #[test]
    fn offer_keys_preserve_large_ids_and_scope_private_slots() {
        let public = RetainerListingId::Universalis {
            id: 9_007_199_254_740_993,
        };
        assert_eq!(offer_key(42, public), "42:u9007199254740993");
        let private = RetainerListingId::InGame {
            revision: 7,
            slot: 2,
        };
        assert_eq!(offer_key(42, private), "42:g7:2");
        assert_ne!(offer_key(42, private), offer_key(43, private));
    }

    #[test]
    fn empty_shops_are_watched_by_public_name_and_world() {
        let retainers = (0..129)
            .map(|i| Retainer {
                id: i + 1,
                name: format!("Seller{i}"),
                world_id: 63 + i,
                ..Default::default()
            })
            .collect::<Vec<_>>();
        let mut shops = retainers
            .iter()
            .map(|retainer| Shop {
                retainer,
                character: None,
                world: "",
                listings: 0,
                undercut: 0,
                held: 0,
                behind: 0,
            })
            .collect::<Vec<_>>();
        assert!(seller_subscription(&[]).is_none());
        assert!(seller_subscription(&shops).is_none());
        let json = seller_subscription(&shops[..128]).unwrap();
        assert!(serde_json::from_str::<ClientMessage>(&json).is_ok());
        let two = seller_subscription(&shops[..2]).unwrap();
        shops[..2].reverse();
        assert_eq!(seller_subscription(&shops[..2]).unwrap(), two);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&two).unwrap(),
            serde_json::json!({"AddSubscribe":{
                "subscription_id":3, "msg_type":"Listings",
                "filter":{"Or":[
                    {"And":[{"Retainer":"Seller0"},{"World":{"World":63}}]},
                    {"And":[{"Retainer":"Seller1"},{"World":{"World":64}}]}
                ]}
            }})
        );
    }
}
