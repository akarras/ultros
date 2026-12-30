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
use ultros_app::i18n::{Locale, td_string};

// Match the markets used by RetainerPrices. A cheaper HQ listing can
// undercut NQ, so an NQ-only book can hide the very offer we're comparing.
fn market_link(world: &str, id: i32, hq: bool) -> String {
    let quality = if hq { "?quality=hq" } else { "" };
    format!("/item/{world}/{id}{quality}#listings")
}

// Slots and revisions are local to a retainer. Keep 64-bit identifiers as
// text so the browser can distinguish adjacent listing IDs during a refresh.
fn offer_key(retainer: i32, listing: RetainerListingId) -> String {
    match listing {
        RetainerListingId::Universalis { id } => format!("{retainer}:u{id}"),
        RetainerListingId::InGame { revision, slot } => format!("{retainer}:g{revision}:{slot}"),
    }
}

pub(super) async fn detail(site: &Site<'_>, user: Option<&UserData>, raw: &str) -> Option<Page> {
    let id = raw.parse::<i32>().ok().filter(|id| *id > 0)?;
    let q = &site.query;
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let (name, world, report) =
        offers(site.state, user.map(|u| u.id as i64), id, q, locale).await?;
    let title = format!("{name} · {world}");
    let description = if is_en {
        format!("Listings for {name} on {world}")
    } else {
        format!("{name} · {world}")
    };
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
    let pause_label = td_string!(locale, gil_action_pause);
    let refresh_label = td_string!(locale, refresh);
    let mut content = markup! {
        <section id=(format!("retainer-{id}"))>
            <header id="tc-retainers">
                <div class="tc-title">
                    <div><h1>(&name)</h1><span class="tc-dim">(if is_en { "Retainer on " } else { "" })(&world)</span></div>
                    <nav class="tc-tabs" aria-label=(tabs_aria)>
                        <a href=(q.nav("/retainers/listings"))>(listings_tab)</a>
                        <a href=(q.nav("/retainers/undercuts"))>(undercuts_tab)</a>
                        <a href=(q.nav("/retainers/edit"))>(manage_tab)</a>
                    </nav>
                </div>
                <div class="tc-actions tc-live" data-report=(format!("/market-beta/retainers/{id}/report"))>
                    <span class="tc-dim" id="tc-live-status" role="status">"Market snapshot"</span>
                    <button type="button" class="tc-view-button" id="tc-live-toggle" hidden="hidden">(pause_label)</button>
                    <a href=(format!("/retainers/listings/{id}{}",q.url(&[])))>(refresh_label)</a>
                    <output id="tc-copy-status" class="tc-sr" aria-live="polite"></output>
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
    locale: Locale,
) -> Option<(String, String, String)> {
    let data = i18n::data_for_locale(locale);
    let is_en = locale == Locale::en;
    let (retainer, mut offers) = state.db.website_retainer_detail(viewer, id).await.ok()?;
    ultros_app::sort_retainer_offers(data, &mut offers);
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
    let retainer_label = if is_en {
        format!("{name} listings on {world}")
    } else {
        format!("{name} · {world}")
    };
    let world_link = world.as_str();
    let stat_listings = if is_en {
        "Listings"
    } else {
        td_string!(locale, item_view_nav_listings)
    };
    let stat_units = if is_en {
        "Units for sale"
    } else {
        td_string!(locale, retainers_quantity)
    };
    let stat_total = if is_en {
        "Asking in total"
    } else {
        td_string!(locale, retainers_total)
    };
    let empty_msg = if is_en {
        "No listings found for this retainer."
    } else {
        td_string!(locale, retainers_listings_empty)
    };
    let col_item = td_string!(locale, retainers_item);
    let col_qty = if is_en {
        "Qty"
    } else {
        td_string!(locale, retainers_quantity)
    };
    let col_unit = if is_en {
        "Unit price"
    } else {
        td_string!(locale, retainers_price_per_unit)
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
    let report = markup! {cx;
        <section id="tc-retainer-report" data-seller=(id) data-subscription=(&subscription)>
            <dl class="tc-stats tc-plain">
                <div><dt>(stat_listings)</dt><dd>(i18n::gil_in(locale, count as i64))</dd></div>
                <div><dt>(stat_units)</dt><dd>(i18n::gil_in(locale, units))</dd></div>
                <div><dt>(stat_total)</dt><dd class="tc-gil">(i18n::gil_in(locale, total))</dd></div>
            </dl>
            if pending > 0 {
                <p class="tc-dim">(pending)" private "(if pending==1 {"listing is"} else {"listings are"})" included while awaiting confirmation by Universalis."</p>
            }
            if count == 0 {
                <p class="tc-note">(empty_msg)</p>
            } else {
                <div class="tc-scroll">
                    <table class="tc-offers tc-compact" aria-label=(&retainer_label)>
                        <thead><tr><th>(col_item)</th><th>(col_qty)</th><th>(col_unit)</th><th>(col_stack)</th><th>(col_checked)</th></tr></thead>
                        <tbody>
                            for offer in visible {
                                <tr data-item=(offer.item_id) data-hq=(offer.hq.to_string()) data-retainer=(id) data-offer=(offer_key(id,offer.id))>
                                    <th scope="row" data-list-item=(offer.item_id) data-list-quality=(list_quality(offer.item_id,Some(offer.hq)))>
                                        <div class="tc-list-choice"><a href=(q.nav(market_link(world_link,offer.item_id,offer.hq)))>
                                            <img loading="lazy" width="32" height="32" alt="" src=(icon(offer.item_id))>
                                            <span>(i18n::item_name_in(data, offer.item_id))</span>
                                            if offer.hq {<span class="tc-grade">(hq_label)</span>}
                                        </a><span class="tc-row-tools"><button (crate::topcoat::copy_action_in(cx,locale,data,offer.item_id))></button><button (crate::topcoat::add_action_in(cx,locale,data,offer.item_id))></button></span></div>
                                    </th>
                                    <td data-column="Qty"><span class="tc-times" aria-hidden="true">"×"</span>(i18n::gil_in(locale, offer.quantity))</td>
                                    <td data-column="Unit price">
                                        <span class="tc-gil">(i18n::gil_in(locale, offer.price_per_unit))</span>
                                        <button type="button" class="tc-copy-row" data-copy=(offer.price_per_unit)
                                            aria-label=(if is_en { format!("Copy unit price of {} gil for {}",offer.price_per_unit,i18n::item_name_in(data, offer.item_id)) } else { format!("{copy_verb} {} ({})",i18n::gil_in(locale, offer.price_per_unit),i18n::item_name_in(data, offer.item_id)) })></button>
                                    </td>
                                    <td data-column="Stack"><span class="tc-gil">(i18n::gil_in(locale, i64::from(offer.price_per_unit)*i64::from(offer.quantity)))</span></td>
                                    (dashboard::checked(locale, offer))
                                </tr>
                            }
                        </tbody>
                    </table>
                </div>
                if pages > 1 {
                    <nav class="tc-pager" aria-label="Retainer listings pages">
                        if page > 1 {<a href=(q.url(&[("page",&(page-1).to_string())]))>"← Previous"</a>}
                        <span>(if is_en { format!("Page {page} of {pages}") } else { format!("{page} / {pages}") })</span>
                        if page < pages {<a href=(q.url(&[("page",&(page+1).to_string())]))>"Next →"</a>}
                    </nav>
                }
            }
        </section>
    };
    Some((name, world, report))
}
