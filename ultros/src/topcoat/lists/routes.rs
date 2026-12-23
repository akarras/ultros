//! Optional market-board trips. Stream the travel controls first and solve
//! only on request. The ordinary Shop page never computes a route frontier.
use super::*;
use crate::web::agent::shared_heavy_semaphore;
use std::collections::BTreeSet;
use ultros_app::i18n::{Locale, td_string};
use ultros_calc::{
    list_routes::{self, CartTrips, MAX_PENDING, TripTotals, fits},
    recipe_planner::{self, ShoppingPlan},
};

fn quality_in(locale: Locale, hq: bool) -> &'static str {
    if hq {
        td_string!(locale, lists_workspace_hq)
    } else {
        td_string!(locale, lists_workspace_nq)
    }
}

pub(super) async fn render(
    site: &Site<'_>,
    entry: &ListWithPermission,
    items: Vec<ListItem>,
    trip: Travel,
    worlds: Vec<i32>,
    market: &str,
    project: bool,
) -> Option<Page> {
    let id = entry.list.id;
    let locale = site.locale;
    let header = header(site, entry, &trip, market, &items, project).await?;
    let title = if locale == Locale::en {
        format!("{} · Compare trips", entry.list.name)
    } else {
        format!(
            "{} · {}",
            entry.list.name,
            td_string!(locale, list_shop_route)
        )
    };
    let desc = if locale == Locale::en {
        "Compare whole stacks, surplus units and travel for this list.".into()
    } else {
        td_string!(locale, list_shop_whole_stacks).into()
    };
    let mut page = site.page(title, desc, header);
    page.styles = &["project"];
    // The shopper keeps the chosen itinerary in this tab. List and access
    // invalidations need fresh counts, never another solve or price book.
    if counts_only(site) {
        return Some(page);
    }
    let state = site.state.clone();
    page.deferred = Some(
        async move {
            quote(&state, id, items, trip, worlds, BTreeSet::new(), locale)
                .await
                .unwrap_or_else(|| {
                    if locale == Locale::en {
                        "<p role=\"alert\">Couldn’t load whole-stack prices. <a href=\"\">Retry</a></p>"
                            .to_owned()
                    } else {
                        format!(
                            "<p role=\"alert\">{} <a href=\"\">{}</a></p>",
                            td_string!(locale, guest_workspace_prices_failed),
                            td_string!(locale, connected_regions_retry)
                        )
                    }
                })
        }
        .boxed()
        .shared(),
    );
    Some(page)
}

fn counts_only(site: &Site<'_>) -> bool {
    stream::requested(site.path, site.headers)
        && site
            .headers
            .get("x-ultros-trip")
            .is_some_and(|h| h == "counts")
}

fn classic_trip_url(id: i32, carry: &str) -> String {
    // Classic still reads the buy flag to distinguish its trip planner
    // from the item editor. Keep the same travel limits in both views.
    format!("/list/{id}?full=1&mode=shop&buy=true{carry}")
}

async fn header(
    site: &Site<'_>,
    entry: &ListWithPermission,
    trip: &Travel,
    market: &str,
    items: &[ListItem],
    project: bool,
) -> Option<String> {
    let id = entry.list.id;
    let locale = site.locale;
    let carry = &trip.suffix;
    // Keep the row identity, original request and count together. An order
    // for either quality can be filled with HQ and NQ in the very same trip.
    // Oversized comparisons fall back to the full editor. A trip already
    // in progress must still see row changes if the list has since grown.
    let available = if counts_only(site) || fits(items) {
        items
    } else {
        &[]
    };
    let rows = available
        .iter()
        .map(LineRequest::from)
        .map(|r| (r.row_id, r.item_id, r.hq, r.requested, r.acquired))
        .collect::<Vec<_>>();
    let rows = serde_json::to_string(&rows).ok()?;
    let back_label = if locale == Locale::en {
        "← Back to shopping".to_owned()
    } else {
        format!("← {}", td_string!(locale, lists_workspace_shop))
    };
    let heading = if locale == Locale::en {
        "Compare trips"
    } else {
        td_string!(locale, list_shop_route)
    };
    let trip_tools = if locale == Locale::en {
        "Trip tools"
    } else {
        td_string!(locale, list_shop_trip)
    };
    let refresh_label = if locale == Locale::en {
        "Refresh prices"
    } else {
        td_string!(locale, guest_workspace_refresh_prices)
    };
    let classic_label = if locale == Locale::en {
        "Classic trip editor"
    } else {
        td_string!(locale, list_shop_compare)
    };
    let drift_msg = if locale == Locale::en {
        "Market activity since this quote. "
    } else {
        td_string!(locale, list_shop_drift_intro)
    };
    let scope_note = if locale == Locale::en {
        "Market board only · Before tax and travel costs"
    } else {
        td_string!(locale, list_shop_whole_stacks)
    };
    let cx = &Cx::new();
    Some(view!{
        <section id="tc-shopping" class="tc-project tc-trip-head" data-list=(id) data-trip=(carry)>
            <span id="tc-trip-data" hidden="hidden" data-rows=(rows) data-project=(project.to_string())
                data-name=(&entry.list.name) data-market=(market) data-home=(site.home.unwrap_or(""))></span>
            <div class="tc-title">
                <div><a class="tc-back-shop" href=(format!("?mode=shop{carry}"))>(back_label)</a>
                    <h1>(heading)</h1>
                    <span class="tc-dim">(&entry.list.name)" · "(market)" · "(access_in(locale, entry))</span>
                </div>
                <nav aria-label=(trip_tools) class="tc-controls">
                    <a class="tc-button" data-refresh-trip="" href=(format!("?mode=routes{carry}"))>(refresh_label)</a>
                    <a class="tc-view-button" href=(classic_trip_url(id,carry))>(classic_label)</a>
                </nav>
            </div>
            travel_controls(site:site,trip:trip,market:market)
            <p id="tc-quote-change" role="status" class="tc-note" hidden="hidden">
                (drift_msg)(if locale != Locale::en { " " } else { "" })<a href=(format!("?mode=routes{carry}"))>(refresh_label)</a>
            </p>
            <p class="tc-dim">(scope_note)</p>
        </section>
    }.single().await.ok()?.render(cx))
}

struct Stop {
    name: String,
    cost: i64,
    stacks: Vec<Stack>,
}

struct Stack {
    row_id: i32,
    item_id: i32,
    hq: bool,
    quality: &'static str,
    order: &'static str,
    listings: Vec<i64>,
    quantity: i64,
    price: i64,
    target: Option<i64>,
}

struct TripOption {
    stops: Vec<Stop>,
    short: Vec<(i32, String, i64)>,
    totals: TripTotals,
    label: String,
    home: bool,
    fewest: bool,
    saving: Option<i64>,
    approximate: bool,
}

struct Comparison {
    units: i64,
    estimate: i64,
    missing: i64,
    routes: Vec<TripOption>,
}

pub(super) use ultros_calc::list_routes::MAX_REFERENCES;

pub(super) async fn quote(
    state: &WebState,
    id: i32,
    items: Vec<ListItem>,
    trip: Travel,
    worlds: Vec<i32>,
    skip: BTreeSet<i64>,
    locale: Locale,
) -> Option<String> {
    if !fits(&items) {
        return Some(if locale == Locale::en {
            markup! {
                <p class="tc-note" role="status">"For more than "(MAX_PENDING)" outstanding rows, "
                    <a href=(classic_trip_url(id,&trip.suffix))>"compare trips in the full editor"</a>"."</p>
            }
        } else {
            let link_label = td_string!(locale, list_shop_compare);
            markup! {
                <p class="tc-note" role="status">(i18n::gil_in(locale, MAX_PENDING as i64))" · "
                    <a href=(classic_trip_url(id,&trip.suffix))>(link_label)</a></p>
            }
        });
    }
    let permit = shared_heavy_semaphore()
        .clone()
        .acquire_owned()
        .await
        .ok()?;
    let mut book = offers(state, &items, &worlds).await?;
    // Remove physical listings before *both* the unit estimate and the
    // whole-stack comparison. A spent HQ stack cannot fill an Any row.
    if !skip.is_empty() {
        for offers in book.values_mut() {
            offers.retain(|listing| !skip.contains(&listing.id));
        }
    }
    let data = state.world_helper.clone();
    let home = trip.policy.home_world.unwrap_or_default();
    let centers = trip.policy.datacenters;
    let comparison = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        compare_in(locale, &items, &book, home, &centers, |world| {
            world_name_by_id(&data, world)
        })
    })
    .await
    .ok()?;
    let Some(comparison) = comparison else {
        return Some(if locale == Locale::en {
            markup! {
                <p class="tc-note" role="status">"This market is too large for a server comparison. Narrow your travel settings or "
                    <a href=(classic_trip_url(id,&trip.suffix))>"plan in the full editor"</a>"."</p>
            }
        } else {
            let failed = td_string!(locale, recipe_planner_update_failed);
            let link_label = td_string!(locale, list_shop_compare);
            markup! {
                <p class="tc-note" role="status">(failed)" "<a href=(classic_trip_url(id,&trip.suffix))>(link_label)</a></p>
            }
        });
    };
    body_in(locale, &comparison, &trip.suffix).await
}

#[cfg(test)]
fn compare(
    items: &[ListItem],
    book: &Book,
    home: i32,
    centers: &BTreeMap<i32, i32>,
    world_name: impl Fn(i32) -> String,
) -> Option<Comparison> {
    compare_in(Locale::en, items, book, home, centers, world_name)
}

fn compare_in(
    locale: Locale,
    items: &[ListItem],
    book: &Book,
    home: i32,
    centers: &BTreeMap<i32, i32>,
    world_name: impl Fn(i32) -> String,
) -> Option<Comparison> {
    let data = i18n::data_for_locale(locale);
    let CartTrips {
        units,
        estimate,
        missing,
        qualities,
        plans,
    } = list_routes::compare_cart(items, book, home, centers)?;
    let totals = plans
        .iter()
        .map(list_routes::trip_totals)
        .collect::<Vec<_>>();
    let fewest = totals
        .iter()
        .enumerate()
        .min_by_key(|(_, t)| (t.missing, t.stops, t.cost))
        .map(|(i, _)| i);
    let mut routes = Vec::new();
    for (i, (plan, total)) in plans.iter().zip(totals).enumerate() {
        if total.stops == 0 && plans.len() > 1 {
            continue;
        }
        let stops = stops(locale, plan, home, items, &qualities, &world_name)?;
        let label = stops
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>()
            .join(" → ");
        let short = plan
            .purchases
            .iter()
            .filter(|(_, p)| p.missing() > 0)
            .map(|(n, p)| {
                let item = &items[*n as usize];
                let name = format!(
                    "{} · {}",
                    i18n::item_name_in(data, item.item_id),
                    item.hq
                        .map(|hq| quality_in(locale, hq))
                        .unwrap_or_else(|| td_string!(locale, lists_workspace_any))
                );
                (item.id, name, p.missing())
            })
            .collect();
        let saving = match recipe_planner::marginal_saving_line(&plans, i) {
            Some(recipe_planner::SavingLine::Saved(amount)) if amount > 0 => Some(amount),
            _ => None,
        };
        routes.push(TripOption {
            stops,
            short,
            label,
            home: plan.worlds.is_empty() && total.stops > 0,
            totals: total,
            fewest: fewest == Some(i)
                && plans
                    .iter()
                    .any(|other| other.missing == plan.missing && other.worlds != plan.worlds),
            saving,
            approximate: plan.approximate,
        });
    }
    Some(Comparison {
        units,
        estimate,
        missing,
        routes,
    })
}

fn stops(
    locale: Locale,
    plan: &ShoppingPlan,
    home: i32,
    items: &[ListItem],
    qualities: &BTreeMap<i64, bool>,
    world_name: &impl Fn(i32) -> String,
) -> Option<Vec<Stop>> {
    let any_quality = if locale == Locale::en {
        "any quality"
    } else {
        td_string!(locale, lists_workspace_any_quality)
    };
    let mut result = Vec::new();
    for (world, offers) in list_routes::stops(plan, home) {
        let mut stacks = Vec::<Stack>::new();
        let mut cost = 0;
        for (index, offer) in offers {
            let row = items.get(index as usize)?;
            let is_hq = *qualities.get(&offer.id)?;
            let grade = quality_in(locale, is_hq);
            cost += offer.quantity * offer.price;
            if let Some(last) = stacks.last_mut()
                && last.row_id == row.id
                && last.hq == is_hq
                && last.price == offer.price
                && last.quantity == offer.quantity
            {
                last.listings.push(offer.id);
            } else {
                stacks.push(Stack {
                    row_id: row.id,
                    item_id: row.item_id,
                    hq: is_hq,
                    quality: grade,
                    order: row
                        .hq
                        .map(|hq| quality_in(locale, hq))
                        .unwrap_or(any_quality),
                    listings: vec![offer.id],
                    quantity: offer.quantity,
                    price: offer.price,
                    target: row.target_price.filter(|t| *t > 0),
                });
            }
        }
        result.push(Stop {
            name: world_name(world),
            cost,
            stacks,
        });
    }
    Some(result)
}

#[cfg(test)]
async fn body(c: &Comparison, carry: &str) -> Option<String> {
    body_in(Locale::en, c, carry).await
}

async fn body_in(locale: Locale, c: &Comparison, carry: &str) -> Option<String> {
    let best = c.routes.last()?;
    let data = i18n::data_for_locale(locale);
    let region_label = if locale == Locale::en {
        "Whole-stack comparison"
    } else {
        td_string!(locale, list_shop_route)
    };
    let empty_msg = if locale == Locale::en {
        "Nothing left to buy. All shopping counts are complete."
    } else {
        td_string!(locale, lists_estimate_empty)
    };
    let units_needed_label = if locale == Locale::en {
        "Units needed"
    } else {
        td_string!(locale, lists_workspace_needed)
    };
    let unit_estimate_label = if locale == Locale::en {
        "Unit estimate"
    } else {
        td_string!(locale, lists_estimate_heading)
    };
    let no_supply = if locale == Locale::en {
        "No supply"
    } else {
        td_string!(locale, cart_line_no_listings)
    };
    let stacks_label = if best.totals.missing > 0 {
        if locale == Locale::en {
            "Available stacks"
        } else {
            td_string!(locale, lists_estimate_incomplete)
        }
    } else if locale == Locale::en {
        "Whole stacks"
    } else {
        td_string!(locale, list_shop_trip)
    };
    let extra_units_label = if locale == Locale::en {
        "Extra units"
    } else {
        td_string!(locale, bulk_basket_col_receive)
    };
    let no_stacks_msg = if locale == Locale::en {
        "No matching stacks for the remaining items. Check travel, quality and quantities."
    } else {
        td_string!(locale, list_shop_no_stacks)
    };
    let routes_heading = if locale == Locale::en {
        "Shopping routes"
    } else {
        td_string!(locale, list_shop_route)
    };
    let routes_sub = if locale == Locale::en {
        "Most complete first, then lowest cost"
    } else {
        td_string!(locale, list_travel_comparison_note)
    };
    let how_prices_work = if locale == Locale::en {
        "How prices work"
    } else {
        td_string!(locale, list_shop_estimate_summary)
    };
    let help_p1 = if locale == Locale::en {
        "The unit estimate can split stacks. Each trip buys whole stacks, including extra units, and uses each listing once. Orders that require HQ or NQ get first pick. These are the best routes found for the list’s remaining items."
    } else {
        td_string!(locale, list_shop_estimate_explainer)
    };
    let help_p2 = if locale == Locale::en {
        "Lock a trip to keep the same stops and prices in this tab while you shop. Purchases update the list. A trip doesn’t reserve listings on the market board."
    } else {
        td_string!(locale, list_shop_stable_trip)
    };
    let home_only = if locale == Locale::en {
        "Home only"
    } else {
        td_string!(locale, recipe_planner_route_stay_home)
    };
    let fewest_stops = if locale == Locale::en {
        "Fewest stops at this coverage"
    } else {
        td_string!(locale, recipe_planner_route_best_value)
    };
    let approx_label = if locale == Locale::en {
        "Large order · approximate"
    } else {
        td_string!(locale, bulk_basket_approximate)
    };
    let complete_label = if locale == Locale::en {
        "Complete"
    } else {
        td_string!(locale, list_view_done)
    };
    let lock_trip_label = if locale == Locale::en {
        "Lock trip"
    } else {
        td_string!(locale, lists_shop_confirm_route)
    };
    let check_off_hint = if locale == Locale::en {
        "Check off stacks by world"
    } else {
        td_string!(locale, lists_shop_current_route)
    };
    let col_item = if locale == Locale::en {
        "Item"
    } else {
        td_string!(locale, lists_workspace_item)
    };
    let col_quality = if locale == Locale::en {
        "Quality"
    } else {
        td_string!(locale, lists_workspace_quality)
    };
    let col_stacks = if locale == Locale::en {
        "Stacks × units"
    } else {
        td_string!(locale, bulk_basket_col_listings)
    };
    let col_per_unit = if locale == Locale::en {
        "Per unit"
    } else {
        td_string!(locale, cart_listing_unit_price)
    };
    let col_total = if locale == Locale::en {
        "Total"
    } else {
        td_string!(locale, bulk_basket_col_total)
    };
    let missing_heading = if locale == Locale::en {
        "Still missing"
    } else {
        td_string!(locale, list_view_remaining)
    };
    Some(markup! {
        <section id="tc-route-results" class="tc-project" aria-label=(region_label)>
            if c.units == 0 {
                <p class="tc-note" role="status">(empty_msg)</p>
            } else {
                <dl class="tc-stats">
                    <div><dt>(units_needed_label)</dt><dd>(i18n::gil_in(locale, c.units))</dd></div>
                    <div><dt>(unit_estimate_label)</dt>
                        if c.missing == c.units {<dd>(no_supply)</dd>}
                        else {<dd class="tc-gil">(i18n::gil_in(locale, c.estimate))</dd>}
                        if c.missing>0{
                            <dd class="tc-delta">(if locale == Locale::en {
                                format!("{} short", i18n::gil_in(locale, c.missing))
                            } else {
                                td_string!(locale, bulk_basket_short_by, count = i18n::gil_in(locale, c.missing))
                            })</dd>
                        }
                    </div>
                    <div><dt>(stacks_label)</dt>
                        if best.stops.is_empty() {<dd>(no_supply)</dd>} else {<dd class="tc-gil">(i18n::gil_in(locale, best.totals.cost))</dd>}
                        if best.totals.missing>0 {
                            <dd class="tc-delta">(if locale == Locale::en {
                                format!("{} short", i18n::gil_in(locale, best.totals.missing))
                            } else {
                                td_string!(locale, bulk_basket_short_by, count = i18n::gil_in(locale, best.totals.missing))
                            })</dd>
                        }
                        else if c.missing==0 && best.totals.cost>c.estimate {
                            <dd class="tc-delta">
                                if locale == Locale::en {
                                    <span class="tc-gil">(i18n::gil_in(locale, best.totals.cost-c.estimate))</span>" over unit estimate"
                                } else {
                                    (td_string!(locale, craft_summary_more_gil, gil = i18n::gil_in(locale, best.totals.cost - c.estimate)))
                                }
                            </dd>
                        }
                    </div>
                    <div><dt>(extra_units_label)</dt><dd>(i18n::gil_in(locale, best.totals.surplus))</dd></div>
                </dl>
                if best.stops.is_empty(){
                    <p class="tc-note" role="status">(no_stacks_msg)</p>
                }else{
                    <div class="tc-title"><h2>(routes_heading)</h2>
                        <span class="tc-dim">(routes_sub)</span>
                    </div>
                    <details class="tc-route-help">
                        <summary>(how_prices_work)</summary>
                        <p>(help_p1)</p>
                        <p>(help_p2)</p>
                    </details>
                    for (i,route) in c.routes.iter().rev().enumerate() {
                        <details class="tc-route" open=(i==0)>
                            <summary>
                                <span class="tc-trip-label">
                                    <strong>(&route.label)</strong>
                                    if route.home{<span>(home_only)</span>}
                                    if route.fewest && c.routes.len()>1 {<span>(fewest_stops)</span>}
                                    if route.approximate{<span>(approx_label)</span>}
                                </span>
                                <span class="tc-route-totals">
                                    <strong class="tc-gil">(i18n::gil_in(locale, route.totals.cost))</strong>
                                    <span>(if locale == Locale::en {
                                        format!("{}{}", route.totals.stops, if route.totals.stops == 1 { " stop" } else { " stops" })
                                    } else {
                                        td_string!(locale, list_shop_route_stops, count = route.totals.stops)
                                    })</span>
                                    <span>(if locale == Locale::en {
                                        format!("{} extra", i18n::gil_in(locale, route.totals.surplus))
                                    } else {
                                        td_string!(locale, craft_step_surplus, surplus = i18n::gil_in(locale, route.totals.surplus))
                                    })</span>
                                    if route.totals.missing>0{
                                        <span class="tc-loss">(if locale == Locale::en {
                                            format!("{} short", i18n::gil_in(locale, route.totals.missing))
                                        } else {
                                            td_string!(locale, bulk_basket_short_by, count = i18n::gil_in(locale, route.totals.missing))
                                        })</span>
                                    }
                                    else{<span class="tc-gain">(complete_label)</span>}
                                </span>
                            </summary>
                            <div class="tc-lock-controls" hidden="hidden">
                                <button type="button" class="tc-button" data-lock-trip=""
                                    aria-label=(if locale == Locale::en {
                                        format!("Lock trip via {}", route.label)
                                    } else {
                                        format!("{lock_trip_label}: {}", route.label)
                                    })>(lock_trip_label)</button>
                                <span class="tc-dim">(check_off_hint)</span>
                            </div>
                            if let Some(saving)=route.saving{
                                if locale == Locale::en {
                                    <p class="tc-dim"><span class="tc-gil">(i18n::gil_in(locale, saving))</span>" less than the next shorter complete trip."</p>
                                } else {
                                    <p class="tc-dim">(td_string!(locale, list_travel_saved_previous, amount = i18n::gil_in(locale, saving)))</p>
                                }
                            }
                            for stop in &route.stops{
                                <div class="tc-title"><h3>(&stop.name)</h3>
                                    <strong class="tc-gil">(i18n::gil_in(locale, stop.cost))</strong>
                                </div>
                                <div class="tc-scroll"><table class="tc-compact tc-stack-orders" data-world=(&stop.name)>
                                    <thead><tr><th scope="col">(col_item)</th><th scope="col">(col_quality)</th>
                                        <th scope="col">(col_stacks)</th><th scope="col">(col_per_unit)</th><th scope="col">(col_total)</th>
                                    </tr></thead>
                                    <tbody>
                                        for stack in &stop.stacks{
                                            <tr data-row=(stack.row_id) data-quantity=(stack.quantity) data-price=(stack.price)
                                                data-stacks=(stack.listings.iter().map(i64::to_string).collect::<Vec<_>>().join(","))>
                                                <th scope="row">
                                                    <a class="tc-identity" href=(format!("/item/{}/{}?quality={}",stop.name,stack.item_id,if stack.hq{"hq"}else{"nq"}))>
                                                        <img src=(icon(stack.item_id)) width="24" height="24" alt="" loading="lazy">(i18n::item_name_in(data, stack.item_id))
                                                    </a>
                                                    <a class="tc-check-row" href=(format!("?review={}{carry}#tc-line-{}",stack.row_id,stack.row_id))>
                                                        if locale == Locale::en {
                                                            "Review count · "(stack.order)<span class="tc-sr">" for "(i18n::item_name_in(data, stack.item_id))</span>
                                                        } else {
                                                            (td_string!(locale, list_view_acquired))" · "(stack.order)<span class="tc-sr">" · "(i18n::item_name_in(data, stack.item_id))</span>
                                                        }
                                                    </a>
                                                </th>
                                                <td data-column="Quality">(stack.quality)</td>
                                                <td data-column="Stacks × units">(i18n::gil_in(locale, stack.listings.len() as i64))" × "(i18n::gil_in(locale, stack.quantity))</td>
                                                <td data-column="Per unit"><span class="tc-gil">(i18n::gil_in(locale, stack.price))</span>
                                                    if let Some(target)=stack.target{
                                                        <small class=(if stack.price>target {"tc-loss"}else{"tc-gain"})>(target_gap_in(locale, stack.price, target))</small>
                                                    }
                                                </td>
                                                <td data-column="Total"><span class="tc-gil">(i18n::gil_in(locale, stack.price*stack.quantity*stack.listings.len() as i64))</span></td>
                                            </tr>
                                        }
                                    </tbody>
                                </table></div>
                            }
                            if !route.short.is_empty(){
                                <h3>(missing_heading)</h3>
                                <ul>
                                    for (row,name,n) in &route.short{
                                        <li><a href=(format!("?review={row}{carry}#tc-line-{row}"))>(name)</a>" · "(if locale == Locale::en {
                                            format!("{} short", i18n::gil_in(locale, *n))
                                        } else {
                                            td_string!(locale, bulk_basket_short_by, count = i18n::gil_in(locale, *n))
                                        })</li>
                                    }
                                </ul>
                            }
                        </details>
                    }
                }
            }
        </section>
    })
}
#[cfg(test)]
mod tests {
    use super::*;

    fn sample(quantity: i32) -> ListItem {
        ListItem {
            id: 9,
            item_id: 5056,
            quantity: Some(quantity),
            target_price: Some(12),
            ..Default::default()
        }
    }

    fn stack(id: i64, count: i32, price: i32) -> ActiveListing {
        ActiveListing {
            id,
            item_id: 5056,
            world_id: 1,
            retainer_id: 1,
            hq: true,
            quantity: count,
            price_per_unit: price,
            timestamp: "2026-12-15T10:00:00".parse().unwrap(),
        }
    }

    #[test]
    fn classic_trip_preserves_shopping_mode_and_travel_limits() {
        let link: Uri = classic_trip_url(17, "&travel=dc&excluded-worlds=1%2C2")
            .parse()
            .unwrap();
        let query = Query::parse(&link);
        assert_eq!(link.path(), "/list/17");
        assert_eq!(query.get("full"), "1");
        assert_eq!(query.get("buy"), "true");
        assert_eq!(query.get("travel"), "dc");
        assert_eq!(query.get("excluded-worlds"), "1,2");
        let back: Uri = format!("/list/17{}", view_url(&query, false))
            .parse()
            .unwrap();
        assert_eq!(project::mode(&Query::parse(&back)), Some("routes"));
    }

    #[test]
    fn completed_rows_do_not_force_large_list_fallback() {
        let mut pending = vec![sample(1); MAX_PENDING];
        assert!(fits(&pending));
        pending.push(sample(1));
        assert!(!fits(&pending));
        pending[0].acquired = Some(1);
        assert!(fits(&pending));
    }

    #[test]
    fn oversized_or_overflowing_books_are_never_truncated_or_wrapped() {
        for offers in [
            vec![stack(1, 1, 1); MAX_REFERENCES + 1],
            (1..=3).map(|id| stack(id, i32::MAX, i32::MAX)).collect(),
        ] {
            assert!(
                compare(
                    &[sample(1)],
                    &Book::from([(5056, offers)]),
                    1,
                    &BTreeMap::new(),
                    |_| "Test".into()
                )
                .is_none()
            );
        }
    }

    #[tokio::test]
    async fn identical_stacks_show_multiplicity_and_charge_for_spare_units() {
        let book = Book::from([(5056, vec![stack(1, 3, 10), stack(2, 3, 10)])]);
        let quote = compare(&[sample(4)], &book, 1, &BTreeMap::new(), |_| {
            "Market".into()
        })
        .unwrap();
        let first = &quote.routes[0];
        assert_eq!(quote.estimate, 40);
        assert_eq!(first.totals.cost, 60);
        assert_eq!(first.totals.surplus, 2);
        let stacks = &first.stops[0].stacks;
        assert_eq!(stacks.len(), 1);
        assert_eq!(stacks[0].listings, [1, 2]);
        let html = body(&quote, "&travel=dc").await.unwrap();
        assert!(html.contains("2 × 3") && html.contains("2 under target"));
        assert!(html.contains("review=9&amp;travel=dc#tc-line-9"));
        assert!(html.contains("data-stacks=\"1,2\""));
        assert!(html.contains("data-world=\"Market\""));
    }
}
