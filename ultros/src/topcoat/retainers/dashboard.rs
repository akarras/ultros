//! Both tabs use the same account read, pricing rules and paged table.
//! Only the report is replaced when a price changes. Keep the search
//! form, focus, alert links, list dialog and ad placements in place.
use super::*;
use crate::web::{error::ApiError, oauth::AuthDiscordUser, retainer_prices::RetainerPrices};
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
    let title = if undercuts {
        "Undercuts"
    } else {
        "Retainer listings"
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
    let mut content = markup! {
        <header id="tc-retainers">
            <div class="tc-title">
                <h1>(title)</h1>
                <nav class="tc-tabs" aria-label="My retainers">
                    <a aria-current=((!undercuts).to_string()) href=(format!("/retainers/listings{filters}"))>"My listings"</a>
                    <a aria-current=(undercuts.to_string()) href=(format!("/retainers/undercuts{filters}"))>"Undercuts"</a>
                    <a href="/retainers/edit">"Manage"</a>
                </nav>
            </div>
            if tracked {
                <div class="tc-title">
                    <form method="get" action=(&target) class="tc-controls" aria-label="Filter listings">
                        if !q.get("retainer").is_empty() {
                            <input type="hidden" name="retainer" value=(q.get("retainer"))>
                        }
                        <label>"Search listings"
                            <input name="q" type="search" value=(q.get("q")) maxlength="120" placeholder="Item, seller" aria-label="Search listings by item, retainer, world or character">
                        </label>
                        <label>"Order"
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
                        <button type="submit">"Apply"</button>
                    </form>
                    <div class="tc-actions tc-live" data-report=(format!("/market-beta/retainers/{active}/report"))>
                        <span class="tc-dim" id="tc-live-status" role="status">"Market snapshot"</span>
                        <button type="button" class="tc-view-button" id="tc-live-toggle" hidden="hidden">"Pause"</button>
                        <a href=(format!("{target}{}",q.url(&[])))>"Refresh"</a>
                        <a href=(if undercuts{"/alerts?tab=new&kind=undercut"}else{"/alerts?tab=new&kind=sale"})>
                            (if undercuts {"Add undercut alert"}else{"Add sale alert"})
                        </a>
                    </div>
                </div>
                <output id="tc-copy-status" aria-live="polite"></output>
            }
        </header>
        if user.is_none() {
            (blank(
                "FaUserTieSolid",
                "Know when you’ve been undercut",
                "Follow your retainers to see every listing beside the cheapest price on its world.",
                &format!("/login?next={target}"),
                "Sign in with Discord",
            ))
        }
    };
    if let Some(prices) = prices {
        content.push_str(&report(site.state, prices, q, undercuts).await?);
    }
    Some(site.page(
        title.into(),
        "Compare your retainer prices with the lowest listings on each world.".into(),
        content,
    ))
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
        let html = refreshed(&state, user.ok().map(|u| u.id), &tab, &q).await;
        match html {
            Some(html) => html.into_response(),
            None => StatusCode::SERVICE_UNAVAILABLE.into_response(),
        }
    };
    (
        [
            (header::CACHE_CONTROL, "private, no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::VARY, "Cookie, X-Ultros-Viewer"),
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
) -> Option<String> {
    if let Some(id) = tab.parse::<i32>().ok().filter(|id| *id > 0) {
        if !q.supports(&["page"]) {
            return None;
        }
        return super::offers(state, viewer.map(|v| v as i64), id, q)
            .await
            .map(|(_, _, html)| html);
    }
    if !matches!(tab, "listings" | "undercuts") || !supports(q) {
        return None;
    }
    let prices = RetainerPrices::read(&state.db, viewer? as i64).await.ok()?;
    report(state, prices, q, tab == "undercuts").await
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
    listings: usize,
    undercut: usize,
}

impl Row<'_> {
    fn gap(&self) -> i32 {
        self.best
            .map_or(0, |p| self.offer.price_per_unit.saturating_sub(p).max(0))
    }
    fn total(&self) -> i64 {
        i64::from(self.offer.quantity) * i64::from(self.offer.price_per_unit)
    }
    fn matches(&self, needle: &str) -> bool {
        needle.is_empty()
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
    // unexpectedly large imports. A manual refresh still works in that case.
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

async fn report(
    state: &WebState,
    mut data: RetainerPrices,
    q: &Query,
    undercuts: bool,
) -> Option<String> {
    // Never look up an arbitrary public shop on this private route. Keep
    // watching the full account so the other sellers' counts stay live.
    let selected = q.get("retainer").parse::<i32>().ok();
    let subscription = subscription(&data.listed).unwrap_or_default();
    let pairs = if !subscription.is_empty() && data.listed.first()?.0 != data.listed.last()?.0 {
        serde_json::to_string(&data.listed).ok()?
    } else {
        String::new()
    };
    let needle = q.get("q").trim().to_lowercase();
    let mut worlds = BTreeMap::new();
    for (_, group) in &mut data.owned.retainers {
        for (retainer, offers) in group {
            worlds
                .entry(retainer.world_id)
                .or_insert_with(|| world_name_by_id(&state.world_helper, retainer.world_id));
            ultros_app::sort_retainer_offers(xiv_gen_db::data(), offers);
        }
    }
    let mut rows = Vec::new();
    let mut shops = Vec::new();
    let mut cheaper = 0;
    let mut matched = 0;
    let mut pending = 0;
    let mut unknown = 0;
    let mut units = 0i64;
    let mut value = 0i128;
    for (character, group) in &data.owned.retainers {
        for (retainer, offers) in group {
            let world = worlds.get(&retainer.world_id)?.as_str();
            let mut shop = Shop {
                retainer,
                character: character.as_ref(),
                world,
                listings: 0,
                undercut: 0,
            };
            for offer in offers {
                let row = Row {
                    character: character.as_ref(),
                    retainer,
                    world,
                    offer,
                    best: data.cheapest(offer),
                };
                if !row.matches(&needle) {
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
                units += i64::from(row.offer.quantity);
                value += i128::from(row.total());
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
    let shops = shops.as_slice();
    let all_listings = shops.iter().map(|s| s.listings).sum::<usize>();
    let all_undercut = shops.iter().map(|s| s.undercut).sum::<usize>();
    let active = shops.iter().find(|shop| Some(shop.retainer.id) == selected);
    let reset = q.url(&[("q", ""), ("page", "")]);
    Some(markup! {cx;
        <section id="tc-retainer-report" aria-label="Current retainer prices" data-subscription=(&subscription) data-pairs=(&pairs)>
            if shops.is_empty() {
                <div class="tc-shop-start">
                    <h2>"Track a retainer"</h2>
                    <p>"Find a retainer by name and world to compare your listings with the market and spot undercuts."</p>
                    <div class="tc-actions">
                        <a class="tc-button" href="/retainers/edit#tc-track">"Add a retainer"</a>
                        <a href="/plugin">"Import from the game"</a>
                    </div>
                </div>
            } else if selected.is_some() && active.is_none() {
                <p class="tc-note">"This retainer isn’t in your tracked listings. "<a href=(&all)>"Show all retainers"</a>" or "<a href="/retainers/edit">"manage retainers"</a>"."</p>
            } else {
                <dl class="tc-stats">
                    <div><dt>"Listings"</dt><dd><a href=(format!("/retainers/listings{filters}")) aria-label=(format!("Show {matched} listings"))>(gil(matched as i64))</a></dd></div>
                    <div><dt>"Undercut"</dt><dd><a href=(format!("/retainers/undercuts{filters}")) aria-label=(format!("Show {cheaper} undercut listings"))>(gil(cheaper as i64))</a></dd></div>
                    <div><dt>(if undercuts {"Units undercut"} else {"Units for sale"})</dt><dd>(gil(units))</dd></div>
                    <div><dt>(if undercuts {"Asking value"} else {"Value before tax"})</dt><dd class="tc-gil">(gil(value))</dd></div>
                </dl>
                if !needle.is_empty() {
                    <p class="tc-shop-note">
                        "Results for “"(q.get("q"))"” · "
                        <a href=(&reset)>"Clear search"</a>
                    </p>
                }
                <div class="tc-shop-tools">
                    <details id="tc-shop-picker">
                        <summary>
                            if let Some(shop)=active {(&shop.retainer.name)" · "(shop.world)}
                            else {"All retainers ("(shops.len())")"}
                        </summary>
                        <nav aria-label="Filter by retainer">
                            <a href=(&all) aria-current=(selected.is_none().to_string())>
                                <strong>"All retainers"</strong>
                                <small>(all_listings)" listed · "(all_undercut)" undercut"</small>
                            </a>
                            for shop in shops {
                                <a href=(q.url(&[("retainer",&shop.retainer.id.to_string()),("page","")]))
                                    data-shop=(shop.retainer.id) aria-current=((selected==Some(shop.retainer.id)).to_string())>
                                    <strong>(&shop.retainer.name)</strong>" · "(shop.world)
                                    if let Some(c)=shop.character { <small>(c.name()) if c.is_unverified() {" (unverified)"}</small> }
                                    <small>(shop.listings)" listed · "(shop.undercut)" undercut"</small>
                                </a>
                            }
                        </nav>
                    </details>
                    if active.is_some() { <a href=(&all)>"Show all"</a> }
                    <a href="/profile/gil?category=retainer_sale#tc-ledger">"Recorded sales"</a>
                    <details id="tc-shop-pricing" class="tc-pricing-info">
                        <summary aria-label="Pricing rules">"Pricing"</summary>
                        <p>"Prices are per unit. HQ listings compete with HQ only. NQ competes with either quality. The target is 1 gil below the world low. Stack values use your asking price before tax."</p>
                        if pending>0 {<p>(pending)" private "(if pending==1 {"listing is"} else {"listings are"})" included while awaiting confirmation by Universalis."</p>}
                        if unknown>0 {<p>(unknown)" without a comparable price. These are excluded from undercuts."</p>}
                    </details>
                </div>
                if count==0 {
                    <p class="tc-note">
                        if matched>0 && unknown==matched && undercuts {
                            "There are no comparable prices yet. "<a href=(format!("/retainers/listings{filters}"))>"Show listings"</a>
                        } else if matched>0 && undercuts {
                            "No cheaper offers found. "<a href=(format!("/retainers/listings{filters}"))>"Show listings"</a>
                        } else if !needle.is_empty() {
                            "No listings match this search."
                        } else {
                            "No items for sale. If you use the plug-in, open a retainer’s selling list in game with uploads enabled."
                        }
                    </p>
                } else {
                    <div class="tc-scroll">
                        <table class="tc-offers tc-compact" aria-label="Your listings and competing prices">
                            <thead><tr>
                                <th>"Item"</th><th>"Retainer"</th><th>"Quantity"</th><th>"Your price"</th>
                                <th>"World low"</th><th>"Target price"</th><th>"Stack value"</th><th>"Source"</th>
                            </tr></thead>
                            <tbody>
                                for row in visible {
                                    <tr data-retainer=(row.retainer.id) data-item=(row.offer.item_id) data-hq=(row.offer.hq.to_string())>
                                        <th scope="row" data-list-item=(row.offer.item_id) data-list-quality=(list_quality(row.offer.item_id,Some(row.offer.hq)))>
                                            <div class="tc-list-choice"><a href=(market_link(row.world,row.offer.item_id,row.offer.hq))>
                                                <img loading="lazy" width="32" height="32" alt="" src=(icon(row.offer.item_id))>
                                                (item_name(row.offer.item_id))
                                            </a><button (crate::topcoat::add_action(cx,row.offer.item_id))></button></div>
                                            <span class="tc-grade">(quality(row.offer.hq))</span>
                                            <button hidden="hidden" class="tc-copy" data-copy=(item_name(row.offer.item_id)) aria-label=(format!("Copy {}",item_name(row.offer.item_id)))>"Copy"</button>
                                        </th>
                                        <td data-column="Retainer">
                                            <a href=(format!("/retainers/listings/{}",row.retainer.id))>(&row.retainer.name)</a>
                                            <small>(row.world)
                                            if let Some(character) = row.character {
                                                " · "(character.name())
                                                if character.is_unverified() {" (unverified)"}
                                            }
                                            </small>
                                        </td>
                                        <td data-column="Quantity">(gil(row.offer.quantity))</td>
                                        <td data-column="Your price"><span class="tc-gil">(gil(row.offer.price_per_unit))</span>
                                            if row.gap()>0 { <small class="tc-loss">"Over by "(gil(row.gap()))</small> }
                                        </td>
                                        <td data-column="World low">
                                            if let Some(best) = row.best {
                                                <span class="tc-gil">(gil(best))</span>
                                            } else {"No quote"}
                                        </td>
                                        <td data-column="Target">
                                            if row.gap()>0 {
                                                if let Some(target)=row.best.and_then(|b|b.checked_sub(1)).filter(|t|*t>0) {
                                                    <span class="tc-gil tc-target">(gil(target))</span>
                                                    <button type="button" hidden="hidden" class="tc-copy" data-copy=(target) aria-label=(format!("Copy target of {target} gil for {}",item_name(row.offer.item_id)))>"Copy"</button>
                                                } else { "1 gil floor" }
                                            } else if row.best.is_some() {
                                                <span class="tc-gain">(if row.best==Some(row.offer.price_per_unit) {"At low"} else {"Leading"})</span>
                                            } else { "—" }
                                        </td>
                                        <td data-column="Stack value"><span class="tc-gil">(gil(row.total()))</span></td>
                                        if matches!(row.offer.id,RetainerListingId::InGame{..}) {
                                            <td data-listing-source="in-game" title="Private in-game listing"><span class="tc-sr">"Private · "</span>"Awaiting confirmation"
                                                <small>(row.offer.timestamp.format("%Y-%m-%d %H:%M UTC").to_string())</small>
                                            </td>
                                        } else {
                                            <td data-listing-source="universalis">"Universalis"
                                                <small>(row.offer.timestamp.format("%Y-%m-%d %H:%M UTC").to_string())</small>
                                            </td>
                                        }
                                    </tr>
                                }
                            </tbody>
                        </table>
                    </div>
                    if pages>1 {
                        <nav class="tc-pager" aria-label="Retainer listing results">
                            if page>1 {<a href=(q.url(&[("page",&(page-1).to_string())]))>"← Previous"</a>}
                            <span>"Page "(page)" of "(pages)</span>
                            if page<pages {<a href=(q.url(&[("page",&(page+1).to_string())]))>"Next →"</a>}
                        </nav>
                    }
                }
            }
        </section>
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
}
