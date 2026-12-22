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
                <output id="tc-copy-status" class="tc-sr" aria-live="polite"></output>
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
    fn headline(&self) -> String {
        let who = self
            .seller
            .map(|name| format!("{name}: "))
            .unwrap_or_default();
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
                gil(self.undercut as i64),
                gil(self.listed as i64),
                if self.undercut == 1 { "is" } else { "are" },
            )
        }
    }

    fn detail(&self) -> String {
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
            gil(self.cut)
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
            ultros_app::sort_retainer_offers(xiv_gen_db::data(), offers);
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
    Some(markup! {cx;
        <section id="tc-retainer-report" aria-label="Current retainer prices" data-subscription=(&subscription) data-pairs=(&pairs)>
            if shops.is_empty() {
                (blank(
                    "FaUserTieSolid",
                    "Follow your retainers",
                    "Find one by name and world. Its listings then sit beside the lowest price on that world.",
                    "/retainers/edit#tc-track",
                    "Add a retainer",
                ))
                <p class="tc-note tc-center">"Playing with Dalamud? "<a href="/plugin">"Import them from the game"</a>"."</p>
            } else if selected.is_some() && active.is_none() {
                <p class="tc-note">"This retainer isn’t in your tracked listings. "<a href=(&all)>"Show all retainers"</a>" or "<a href="/retainers/edit">"manage retainers"</a>"."</p>
            } else {
                <div class="tc-verdict" data-state=(if cheaper>0 {"behind"} else {"clear"})>
                    if matched > 0 {
                        <p><strong>(verdict.headline())</strong>(verdict.detail())</p>
                    } else if needle.is_empty() {
                        <p><strong>"Nothing is on sale."</strong>"If you use the plug-in, open a retainer’s selling list in game with uploads enabled."</p>
                    } else {
                        <p><strong>"Nothing matches."</strong>"No listings match this search."</p>
                    }
                    if !needle.is_empty() {
                        <span>"Results for “"(q.get("q"))"” · "<a href=(&reset)>"Clear search"</a></span>
                    }
                </div>
                <dl class="tc-stats">
                    <div><dt>"Listings"</dt><dd><a href=(format!("/retainers/listings{filters}")) aria-label=(format!("Show {matched} listings"))>(gil(matched as i64))</a></dd></div>
                    <div><dt>"Undercut"</dt><dd class=(if cheaper>0 {"tc-loss"} else {"tc-gain"})><a href=(format!("/retainers/undercuts{filters}")) aria-label=(format!("Show {cheaper} undercut listings"))>(gil(cheaper as i64))</a></dd></div>
                    if needle.is_empty() {
                        <div><dt>"Free selling slots"</dt><dd>(gil(free as i64))</dd></div>
                    }
                    <div><dt>(if undercuts {"Asking for these"} else {"Asking in total"})</dt><dd class="tc-gil">(gil(value))</dd></div>
                </dl>
                if shops.len() > 1 {
                    <nav id="tc-shop-picker" aria-label="Filter by retainer">
                        <a href=(&all) aria-current=(selected.is_none().to_string())>
                            <strong>"All retainers"</strong>
                            <span>(shops.len())" followed"</span>
                            <small>(standing(all_listings,all_undercut))</small>
                        </a>
                        for shop in shops {
                            <a href=(q.url(&[("retainer",&shop.retainer.id.to_string()),("page","")]))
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
                    <a href="/profile/gil?category=retainer_sale#tc-ledger">"Recorded sales"</a>
                    <details id="tc-shop-pricing" class="tc-pricing-info">
                        <summary>"How prices are compared"</summary>
                        <p>"Prices are per unit. HQ listings compete with HQ only. NQ competes with either quality. The new price is 1 gil below the lowest on that world. Totals use your asking price before tax."</p>
                        if pending>0 {<p>(pending)" private "(if pending==1 {"listing is"} else {"listings are"})" included while awaiting confirmation by Universalis."</p>}
                        if unknown>0 {<p>(unknown)" without a comparable price. These are excluded from undercuts."</p>}
                    </details>
                </div>
                if count==0 {
                    if undercuts && matched>0 {
                        <p class="tc-note"><a href=(format!("/retainers/listings{filters}"))>"Show listings"</a></p>
                    }
                } else {
                    <div class="tc-scroll">
                        <table class="tc-offers tc-compact" aria-label="Your listings and competing prices" data-named=(named.then_some("true"))>
                            <thead><tr>
                                <th>"Item"</th>
                                if named {<th>"Retainer"</th>}
                                <th>"Qty"</th><th>"Your price"</th><th>"Lowest"</th><th>"New price"</th><th>"Stack"</th><th>"Checked"</th>
                            </tr></thead>
                            for rows in groups {
                                <tbody>
                                    if by_shop && active.is_none() {
                                        if let Some(shop)=shops.iter().find(|shop|shop.retainer.id==rows[0].retainer.id) {
                                            <tr class="tc-seller-row"><th colspan=(columns) scope="rowgroup"><div>
                                                <a href=(format!("/retainers/listings/{}",shop.retainer.id))>(&shop.retainer.name)</a>
                                                <span>(shop.place())</span>
                                                if shop.undercut>0 {<b>(shop.undercut)" to reprice"</b>}
                                            </div></th></tr>
                                        }
                                    }
                                    for row in rows {
                                        <tr data-retainer=(row.retainer.id) data-item=(row.offer.item_id) data-hq=(row.offer.hq.to_string()) data-behind=((row.gap()>0).then_some("true"))>
                                            <th scope="row" data-list-item=(row.offer.item_id) data-list-quality=(list_quality(row.offer.item_id,Some(row.offer.hq)))>
                                                <div class="tc-list-choice"><a href=(market_link(row.world,row.offer.item_id,row.offer.hq))>
                                                    <img loading="lazy" width="32" height="32" alt="" src=(icon(row.offer.item_id))>
                                                    <span>(item_name(row.offer.item_id))</span>
                                                    if row.offer.hq {<span class="tc-grade">"HQ"</span>}
                                                </a><span class="tc-row-tools"><button (crate::topcoat::copy_action(cx,row.offer.item_id))></button><button (crate::topcoat::add_action(cx,row.offer.item_id))></button></span></div>
                                            </th>
                                            if named {
                                                <td data-column="Retainer">
                                                    <a href=(format!("/retainers/listings/{}",row.retainer.id))>(&row.retainer.name)</a>
                                                    <small>(row.world)</small>
                                                </td>
                                            }
                                            <td data-column="Quantity"><span class="tc-times" aria-hidden="true">"×"</span>(gil(row.offer.quantity))</td>
                                            <td data-column="Your price"><span class="tc-gil">(gil(row.offer.price_per_unit))</span></td>
                                            <td data-column="World low">
                                                if let Some(best) = row.best {
                                                    <span class="tc-gil">(gil(best))</span>
                                                } else {<span class="tc-dim">"—"</span>}
                                            </td>
                                            <td data-column="Target">
                                                if let Some(target)=row.target() {
                                                    <span class="tc-gil tc-target">(gil(target))</span>
                                                    if row.best.is_some_and(|best|best>1) {
                                                        <button type="button" class="tc-copy-row" data-copy=(target) aria-label=(format!("Copy target of {target} gil for {}",item_name(row.offer.item_id)))></button>
                                                    }
                                                    <small class="tc-loss">"−"(gil(row.offer.price_per_unit-target))</small>
                                                } else if row.best.is_some() {
                                                    <span class="tc-gain">(if row.best==Some(row.offer.price_per_unit) {"Tied lowest"} else {"Lowest"})</span>
                                                } else { <span class="tc-dim">"No rivals"</span> }
                                            </td>
                                            <td data-column="Stack value"><span class="tc-gil">(gil(row.total()))</span></td>
                                            (checked(row.offer))
                                        </tr>
                                    }
                                </tbody>
                            }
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

/// When a price was last seen. Only a listing nobody else can see yet says
/// where it came from; the rest would repeat "Universalis" on every row.
pub(super) fn checked(offer: &RetainerListing) -> Unescaped<String> {
    let when = moment(offer.timestamp.and_utc());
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
}
