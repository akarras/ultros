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
    q.supports(&["page", "q", "sort"]) && matches!(q.get("sort"), "" | "value" | "gap" | "game")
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
            if user.is_some() {
                <div class="tc-title">
                    <form method="get" action=(&target) class="tc-controls">
                        <label>"Item, retainer or world"
                            <input name="q" type="search" value=(q.get("q")) maxlength="120" placeholder="Search listings">
                        </label>
                        <label>"Order"
                            <select name="sort">
                                <option value="game">"In-game order"</option>
                                if q.get("sort") == "gap" {
                                    <option value="gap" selected="selected">"Biggest undercut"</option>
                                } else {
                                    <option value="gap">"Biggest undercut"</option>
                                }
                                if q.get("sort") == "value" {
                                    <option value="value" selected="selected">"Stack value"</option>
                                } else {
                                    <option value="value">"Stack value"</option>
                                }
                            </select>
                        </label>
                        <button type="submit">"Apply"</button>
                        if !q.get("q").is_empty() {
                            <a href=(&target)>"Reset"</a>
                        }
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
            } else {
                <p class="tc-note"><a href="/login">"Sign in with Discord"</a>" to see your retainers, compare prices and set up alerts."</p>
            }
        </header>
    };
    if let Some(user) = user {
        content.push_str(&report(site.state, user.id as i64, q, undercuts).await?);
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
        let html = if let Some(id) = detail {
            super::offers(&state, user.ok().map(|u| u.id as i64), id, &q)
                .await
                .map(|(_, _, html)| html)
        } else if let Ok(owner) = user {
            report(&state, owner.id as i64, &q, tab == "undercuts").await
        } else {
            None
        };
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

struct Row<'a> {
    retainer: &'a Retainer,
    character: Option<&'a RetainerCharacter>,
    world: &'a str,
    offer: &'a RetainerListing,
    best: Option<i32>,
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

async fn report(state: &WebState, owner: i64, q: &Query, undercuts: bool) -> Option<String> {
    let mut data = RetainerPrices::read(&state.db, owner).await.ok()?;
    let subscription = subscription(&data.listed).unwrap_or_default();
    let pairs = if !subscription.is_empty() && data.listed.first()?.0 != data.listed.last()?.0 {
        serde_json::to_string(&data.listed).ok()?
    } else {
        String::new()
    };
    let needle = q.get("q").trim().to_lowercase();
    let mut worlds = BTreeMap::new();
    let mut sellers = 0;
    for (_, group) in &mut data.owned.retainers {
        for (retainer, offers) in group {
            sellers += 1;
            worlds
                .entry(retainer.world_id)
                .or_insert_with(|| world_name_by_id(&state.world_helper, retainer.world_id));
            ultros_app::sort_retainer_offers(xiv_gen_db::data(), offers);
        }
    }
    let mut rows = Vec::new();
    let mut cheaper = 0;
    let mut matched = 0;
    let mut pending = 0;
    let mut unknown = 0;
    let mut units = 0i64;
    let mut value = 0i128;
    for (character, group) in &data.owned.retainers {
        for (retainer, offers) in group {
            let world = worlds.get(&retainer.world_id)?.as_str();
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
                matched += 1;
                pending += usize::from(matches!(row.offer.id, RetainerListingId::InGame { .. }));
                unknown += usize::from(row.best.is_none());
                cheaper += usize::from(row.gap() > 0);
                if undercuts && row.gap() == 0 {
                    continue;
                }
                units += i64::from(row.offer.quantity);
                value += i128::from(row.total());
                rows.push(row);
            }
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
    Some(markup! {
        <section id="tc-retainer-report" aria-label="Current retainer prices" data-subscription=(&subscription) data-pairs=(&pairs)>
            if sellers == 0 {
                <p class="tc-note"><a href="/retainers/edit">"Add your first retainer"</a>" to follow your listings and see which prices have been undercut."</p>
            } else {
                <dl class="tc-stats">
                    <div><dt>"Listings"</dt><dd><a href=(format!("/retainers/listings{filters}"))>(gil(matched))</a></dd></div>
                    <div><dt>"Undercut"</dt><dd><a href=(format!("/retainers/undercuts{filters}"))>(gil(cheaper as i64))</a></dd></div>
                    <div><dt>(if undercuts {"Units undercut"} else {"Units for sale"})</dt><dd>(gil(units))</dd></div>
                    <div><dt>(if undercuts {"Undercut value"} else {"Value before tax"})</dt><dd class="tc-gil">(gil(value))</dd></div>
                </dl>
                if !needle.is_empty() {
                    <p class="tc-dim">"Totals for “"(q.get("q"))"” · "<a href=(q.url(&[("q",""),("page","")]))>"Show all"</a></p>
                }
                <details class="tc-pricing-info">
                    <summary>"Pricing"
                        if pending>0 { " · "(pending)" unconfirmed" }
                        if unknown>0 { " · "(unknown)" without a price" }
                    </summary>
                    <p>"HQ listings compete with HQ only. NQ competes with either quality. Targets are one gil below the world low. Stack values use your asking price before tax."</p>
                    if pending>0 {<p>"Only you see unconfirmed in-game listings. Your totals include them."</p>}
                    if unknown>0 {<p>"Listings without a comparable price are excluded from undercuts."</p>}
                </details>
                if count==0 {
                    <p class="tc-note">
                        if matched>0 && undercuts {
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
                                <th>"World low"</th><th>"Target"</th><th>"Stack value"</th><th>"Source"</th>
                            </tr></thead>
                            <tbody>
                                for row in visible {
                                    <tr data-retainer=(row.retainer.id) data-item=(row.offer.item_id) data-hq=(row.offer.hq.to_string())>
                                        <th scope="row" data-list-item=(row.offer.item_id) data-list-quality=(list_quality(row.offer.item_id,Some(row.offer.hq)))>
                                            <a href=(format!("/item/{}/{}?quality={}",row.world,row.offer.item_id,if row.offer.hq {"hq"}else{"nq"}))>
                                                <img loading="lazy" width="32" height="32" alt="" src=(icon(row.offer.item_id))>
                                                (item_name(row.offer.item_id))
                                            </a>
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
                                            } else {"—"}
                                        </td>
                                        <td data-column="Target">
                                            if row.gap()>0 {
                                                if let Some(target)=row.best.and_then(|b|b.checked_sub(1)).filter(|t|*t>0) {
                                                    <span class="tc-gil tc-target">(gil(target))</span>
                                                    <button type="button" hidden="hidden" class="tc-copy" data-copy=(target) aria-label=(format!("Copy target of {target} gil for {}",item_name(row.offer.item_id)))>"Copy"</button>
                                                } else { "At floor" }
                                            } else if row.best.is_some() {
                                                <span class="tc-gain">"Best price"</span>
                                            } else { "—" }
                                        </td>
                                        <td data-column="Stack value"><span class="tc-gil">(gil(row.total()))</span></td>
                                        if matches!(row.offer.id,RetainerListingId::InGame{..}) {
                                            <td data-listing-source="in-game">"Awaiting confirmation"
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
