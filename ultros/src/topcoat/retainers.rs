//! A retainer link and its live refresh share the same scoped database read.
//! The browser subscribes by public world and retainer name. It never puts
//! private prices or the owner's unconfirmed item ids on the event stream.
pub(super) mod dashboard;
pub(super) mod editor;

use super::*;
use ultros_api_types::{
    user::RetainerListingId,
    websocket::{ClientMessage, FilterPredicate, SocketMessageType},
    world_helper::AnySelector,
};

// Match the markets used by RetainerPrices. A cheaper HQ listing can
// undercut NQ, so an NQ-only book can hide the very offer we're comparing.
fn market_link(world: &str, id: i32, hq: bool) -> String {
    let quality = if hq { "?quality=hq" } else { "" };
    format!("/item/{world}/{id}{quality}#listings")
}

pub(super) async fn detail(site: &Site<'_>, user: Option<&UserData>, raw: &str) -> Option<Page> {
    let id = raw.parse::<i32>().ok().filter(|id| *id > 0)?;
    let q = &site.query;
    let (name, world, report) = offers(site.state, user.map(|u| u.id as i64), id, q).await?;
    let title = format!("{name} · {world}");
    let description = format!("Listings for {name} on {world}");
    let mut content = markup! {
        <section id=(format!("retainer-{id}"))>
            <header id="tc-retainers">
                <div class="tc-title">
                    <div><span class="tc-dim">"Retainer · "(&world)</span><h1>(&name)</h1></div>
                    <nav class="tc-tabs" aria-label="My retainers">
                        <a href="/retainers/listings">"My listings"</a>
                        <a href="/retainers/undercuts">"Undercuts"</a>
                        <a href="/retainers/edit">"Manage"</a>
                    </nav>
                </div>
                <div class="tc-actions tc-live" data-report=(format!("/market-beta/retainers/{id}/report"))>
                    <span class="tc-dim" id="tc-live-status" role="status">"Market snapshot"</span>
                    <button type="button" class="tc-view-button" id="tc-live-toggle" hidden="hidden">"Pause"</button>
                    <a href=(format!("/retainers/listings/{id}{}",q.url(&[])))>"Refresh"</a>
                    <output id="tc-copy-status" aria-live="polite"></output>
                </div>
            </header>
        </section>
    };
    content.push_str(&report);
    Some(site.page(title, description, content))
}

async fn offers(
    state: &WebState,
    viewer: Option<i64>,
    id: i32,
    q: &Query,
) -> Option<(String, String, String)> {
    let (retainer, mut offers) = state.db.website_retainer_detail(viewer, id).await.ok()?;
    ultros_app::sort_retainer_offers(xiv_gen_db::data(), &mut offers);
    let world = world_name_by_id(&state.world_helper, retainer.world_id);
    let subscription = serde_json::to_string(&ClientMessage::AddSubscribe {
        subscription_id: Some(1),
        filter: FilterPredicate::World(AnySelector::World(retainer.world_id))
            .and(FilterPredicate::Retainer(retainer.name.clone())),
        msg_type: SocketMessageType::Listings,
    })
    .ok()?;
    let mut units = 0_i64;
    let mut total = 0_i128;
    let mut pending = 0;
    for offer in &offers {
        units += i64::from(offer.quantity);
        total += i128::from(offer.quantity) * i128::from(offer.price_per_unit);
        pending += i32::from(matches!(offer.id, RetainerListingId::InGame { .. }));
    }
    // A normal retainer fits on one page. Large or stale aggregated snapshots
    // still get accurate totals without rendering unbounded HTML and images.
    const PAGE_SIZE: usize = 40;
    let count = offers.len();
    let page = q.page(count, PAGE_SIZE);
    let pages = count.div_ceil(PAGE_SIZE);
    let start = (page - 1) * PAGE_SIZE;
    let visible = &offers[start..offers.len().min(start + PAGE_SIZE)];
    let name = retainer.name;
    let retainer_label = format!("{name} listings on {world}");
    let world_link = world.as_str();
    let report = markup! {cx;
        <section id="tc-retainer-report" data-seller=(id) data-subscription=(&subscription)>
            <dl class="tc-stats">
                <div><dt>"Listings"</dt><dd>(count)</dd></div>
                <div><dt>"Units for sale"</dt><dd>(gil(units))</dd></div>
                <div><dt>"Value before tax"</dt><dd class="tc-gil">(gil(total))</dd></div>
            </dl>
            if pending > 0 {
                <p class="tc-shop-note">(pending)" private "(if pending==1 {"listing is"} else {"listings are"})" included while awaiting confirmation by Universalis."</p>
            }
            if count == 0 {
                <p class="tc-note">"No listings found for this retainer."</p>
            } else {
                <div class="tc-scroll">
                    <table class="tc-offers tc-compact" aria-label=(&retainer_label)>
                        <thead><tr><th>"Item"</th><th>"Quality"</th><th>"Quantity"</th><th>"Unit price"</th><th>"Total"</th><th>"Source"</th></tr></thead>
                        <tbody>
                            for offer in visible {
                                <tr data-item=(offer.item_id) data-hq=(offer.hq.to_string()) data-retainer=(id)>
                                    <th scope="row" data-list-item=(offer.item_id) data-list-quality=(list_quality(offer.item_id,Some(offer.hq)))>
                                        <div class="tc-list-choice"><a href=(market_link(world_link,offer.item_id,offer.hq))>
                                            <img loading="lazy" width="32" height="32" alt="" src=(icon(offer.item_id))>
                                            (item_name(offer.item_id))
                                        </a><button (crate::topcoat::add_action(cx,offer.item_id))></button></div>
                                        <button hidden="hidden" class="tc-copy" data-copy=(item_name(offer.item_id)) aria-label=(format!("Copy {}",item_name(offer.item_id)))>"Copy"</button>
                                    </th>
                                    <td data-column="Quality"><span class="tc-grade">(quality(offer.hq))</span></td>
                                    <td data-column="Quantity">(gil(offer.quantity))</td>
                                    <td data-column="Unit price">
                                        <span class="tc-target tc-gil">(gil(offer.price_per_unit))</span>
                                        <button type="button" class="tc-copy" hidden="hidden" data-copy=(offer.price_per_unit)
                                            aria-label=(format!("Copy unit price of {} gil for {}",offer.price_per_unit,item_name(offer.item_id)))>"Copy"</button>
                                    </td>
                                    <td class="tc-gil" data-column="Total">(gil(i64::from(offer.price_per_unit)*i64::from(offer.quantity)))</td>
                                    if matches!(offer.id,RetainerListingId::InGame{..}) {
                                        <td data-listing-source="in-game" title="Private in-game listing"><span class="tc-sr">"Private · "</span>"Awaiting confirmation"
                                            <small>(offer.timestamp.format("%Y-%m-%d %H:%M UTC").to_string())</small>
                                        </td>
                                    } else {
                                        <td data-listing-source="universalis">"Universalis"
                                            <small>(offer.timestamp.format("%Y-%m-%d %H:%M UTC").to_string())</small>
                                        </td>
                                    }
                                </tr>
                            }
                        </tbody>
                    </table>
                </div>
                if pages > 1 {
                    <nav class="tc-pager" aria-label="Retainer listings pages">
                        if page > 1 {<a href=(q.url(&[("page",&(page-1).to_string())]))>"← Previous"</a>}
                        <span>"Page "(page)" of "(pages)</span>
                        if page < pages {<a href=(q.url(&[("page",&(page+1).to_string())]))>"Next →"</a>}
                    </nav>
                }
            }
        </section>
    };
    Some((name, world, report))
}
