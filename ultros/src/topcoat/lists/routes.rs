//! Optional market-board trips. Stream the travel controls first and solve
//! only on request. The ordinary Shop page never computes a route frontier.
use super::*;
use crate::web::agent::shared_heavy_semaphore;
use std::collections::BTreeSet;
use ultros_calc::{
    list_routes::{self, CartTrips, MAX_PENDING, TripTotals, fits},
    recipe_planner::{self, ShoppingPlan},
};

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
    let header = header(site, entry, &trip, market, &items, project).await?;
    let mut page = site.page(
        format!("{} · Compare trips", entry.list.name),
        "Compare whole stacks, surplus units and travel for this list.".into(),
        header,
    );
    page.styles = &["project"];
    // The shopper keeps the chosen itinerary in this tab. List and access
    // invalidations need fresh counts, never another solve or price book.
    if counts_only(site) {
        return Some(page);
    }
    let state = site.state.clone();
    page.deferred = Some(
        async move {
            quote(&state, id, items, trip, worlds, BTreeSet::new())
                .await
                .unwrap_or_else(|| {
                    "<p role=\"alert\">Couldn’t load whole-stack prices. <a href=\"\">Retry</a></p>"
                        .to_owned()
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
    let cx = &Cx::new();
    Some(view!{
        <section id="tc-shopping" class="tc-project tc-trip-head" data-list=(id) data-trip=(carry)>
            <span id="tc-trip-data" hidden="hidden" data-rows=(rows) data-project=(project.to_string())
                data-name=(&entry.list.name) data-market=(market) data-home=(site.home.unwrap_or(""))></span>
            <div class="tc-title">
                <div><a class="tc-back-shop" href=(format!("?mode=shop{carry}"))>"← Back to shopping"</a>
                    <h1>"Compare trips"</h1>
                    <span class="tc-dim">(&entry.list.name)" · "(market)" · "(access(entry))</span>
                </div>
                <nav aria-label="Trip tools" class="tc-controls">
                    <a class="tc-button" data-refresh-trip="" href=(format!("?mode=routes{carry}"))>"Refresh prices"</a>
                    <a class="tc-view-button" href=(classic_trip_url(id,carry))>"Classic trip editor"</a>
                </nav>
            </div>
            travel_controls(site:site,trip:trip,market:market)
            <p id="tc-quote-change" role="status" class="tc-note" hidden="hidden">
                "Market activity since this quote. "<a href=(format!("?mode=routes{carry}"))>"Refresh prices"</a>
            </p>
            <p class="tc-dim">"Market board only · Before tax and travel costs"</p>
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
) -> Option<String> {
    if !fits(&items) {
        return Some(markup! {
            <p class="tc-note" role="status">"For more than "(MAX_PENDING)" outstanding rows, "
                <a href=(classic_trip_url(id,&trip.suffix))>"compare trips in the full editor"</a>"."</p>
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
        compare(&items, &book, home, &centers, |world| {
            world_name_by_id(&data, world)
        })
    })
    .await
    .ok()?;
    let Some(comparison) = comparison else {
        return Some(markup! {
            <p class="tc-note" role="status">"This market is too large for a server comparison. Narrow your travel settings or "
                <a href=(classic_trip_url(id,&trip.suffix))>"plan in the full editor"</a>"."</p>
        });
    };
    body(&comparison, &trip.suffix).await
}

fn compare(
    items: &[ListItem],
    book: &Book,
    home: i32,
    centers: &BTreeMap<i32, i32>,
    world_name: impl Fn(i32) -> String,
) -> Option<Comparison> {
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
        let stops = stops(plan, home, items, &qualities, &world_name)?;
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
                    item_name(item.item_id),
                    item.hq.map(quality).unwrap_or("Any")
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
    plan: &ShoppingPlan,
    home: i32,
    items: &[ListItem],
    qualities: &BTreeMap<i64, bool>,
    world_name: &impl Fn(i32) -> String,
) -> Option<Vec<Stop>> {
    let mut result = Vec::new();
    for (world, offers) in list_routes::stops(plan, home) {
        let mut stacks = Vec::<Stack>::new();
        let mut cost = 0;
        for (index, offer) in offers {
            let row = items.get(index as usize)?;
            let grade = quality(*qualities.get(&offer.id)?);
            cost += offer.quantity * offer.price;
            if let Some(last) = stacks.last_mut()
                && last.row_id == row.id
                && last.quality == grade
                && last.price == offer.price
                && last.quantity == offer.quantity
            {
                last.listings.push(offer.id);
            } else {
                stacks.push(Stack {
                    row_id: row.id,
                    item_id: row.item_id,
                    quality: grade,
                    order: row.hq.map(quality).unwrap_or("any quality"),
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

async fn body(c: &Comparison, carry: &str) -> Option<String> {
    let best = c.routes.last()?;
    Some(markup! {
        <section id="tc-route-results" class="tc-project" aria-label="Whole-stack comparison">
            if c.units == 0 {
                <p class="tc-note" role="status">"Nothing left to buy. All shopping counts are complete."</p>
            } else {
                <dl class="tc-stats">
                    <div><dt>"Units needed"</dt><dd>(gil(c.units))</dd></div>
                    <div><dt>"Unit estimate"</dt>
                        if c.missing == c.units {<dd>"No supply"</dd>}
                        else {<dd class="tc-gil">(gil(c.estimate))</dd>}
                        if c.missing>0{<dd class="tc-delta">(gil(c.missing))" short"</dd>}
                    </div>
                    <div><dt>(if best.totals.missing>0 {"Available stacks"} else {"Whole stacks"})</dt>
                        if best.stops.is_empty() {<dd>"No supply"</dd>} else {<dd class="tc-gil">(gil(best.totals.cost))</dd>}
                        if best.totals.missing>0 {<dd class="tc-delta">(gil(best.totals.missing))" short"</dd>}
                        else if c.missing==0 && best.totals.cost>c.estimate {
                            <dd class="tc-delta"><span class="tc-gil">(gil(best.totals.cost-c.estimate))</span>" over unit estimate"</dd>
                        }
                    </div>
                    <div><dt>"Extra units"</dt><dd>(gil(best.totals.surplus))</dd></div>
                </dl>
                if best.stops.is_empty(){
                    <p class="tc-note" role="status">"No matching stacks for the remaining items. Check travel, quality and quantities."</p>
                }else{
                    <div class="tc-title"><h2>"Shopping routes"</h2>
                        <span class="tc-dim">"Most complete first, then lowest cost"</span>
                    </div>
                    <details class="tc-route-help">
                        <summary>"How prices work"</summary>
                        <p>"The unit estimate can split stacks. Each trip buys whole stacks, including extra units, and uses each listing once. "
                            "Orders that require HQ or NQ get first pick. These are the best routes found for the list’s remaining items."</p>
                        <p>"Lock a trip to keep the same stops and prices in this tab while you shop. Purchases update the list. A trip doesn’t reserve listings on the market board."</p>
                    </details>
                    for (i,route) in c.routes.iter().rev().enumerate() {
                        <details class="tc-route" open=(i==0)>
                            <summary>
                                <span class="tc-trip-label">
                                    <strong>(&route.label)</strong>
                                    if route.home{<span>"Home only"</span>}
                                    if route.fewest && c.routes.len()>1 {<span>"Fewest stops at this coverage"</span>}
                                    if route.approximate{<span>"Large order · approximate"</span>}
                                </span>
                                <span class="tc-route-totals">
                                    <strong class="tc-gil">(gil(route.totals.cost))</strong>
                                    <span>(route.totals.stops)(if route.totals.stops==1 {" stop"}else{" stops"})</span>
                                    <span>(gil(route.totals.surplus))" extra"</span>
                                    if route.totals.missing>0{<span class="tc-loss">(gil(route.totals.missing))" short"</span>}
                                    else{<span class="tc-gain">"Complete"</span>}
                                </span>
                            </summary>
                            <div class="tc-lock-controls" hidden="hidden">
                                <button type="button" class="tc-button" data-lock-trip=""
                                    aria-label=(format!("Lock trip via {}",route.label))>"Lock trip"</button>
                                <span class="tc-dim">"Check off stacks by world"</span>
                            </div>
                            if let Some(saving)=route.saving{
                                <p class="tc-dim"><span class="tc-gil">(gil(saving))</span>" less than the next shorter complete trip."</p>
                            }
                            for stop in &route.stops{
                                <div class="tc-title"><h3>(&stop.name)</h3>
                                    <strong class="tc-gil">(gil(stop.cost))</strong>
                                </div>
                                <div class="tc-scroll"><table class="tc-compact tc-stack-orders" data-world=(&stop.name)>
                                    <thead><tr><th scope="col">"Item"</th><th scope="col">"Quality"</th>
                                        <th scope="col">"Stacks × units"</th><th scope="col">"Per unit"</th><th scope="col">"Total"</th>
                                    </tr></thead>
                                    <tbody>
                                        for stack in &stop.stacks{
                                            <tr data-row=(stack.row_id) data-quantity=(stack.quantity) data-price=(stack.price)
                                                data-stacks=(stack.listings.iter().map(i64::to_string).collect::<Vec<_>>().join(","))>
                                                <th scope="row">
                                                    <a class="tc-identity" href=(format!("/item/{}/{}?quality={}",stop.name,stack.item_id,stack.quality.to_ascii_lowercase()))>
                                                        <img src=(icon(stack.item_id)) width="24" height="24" alt="" loading="lazy">(item_name(stack.item_id))
                                                    </a>
                                                    <a class="tc-check-row" href=(format!("?review={}{carry}#tc-line-{}",stack.row_id,stack.row_id))>
                                                        "Review count · "(stack.order)<span class="tc-sr">" for "(item_name(stack.item_id))</span>
                                                    </a>
                                                </th>
                                                <td data-column="Quality">(stack.quality)</td>
                                                <td data-column="Stacks × units">(gil(stack.listings.len() as i64))" × "(gil(stack.quantity))</td>
                                                <td data-column="Per unit"><span class="tc-gil">(gil(stack.price))</span>
                                                    if let Some(target)=stack.target{
                                                        <small class=(if stack.price>target {"tc-loss"}else{"tc-gain"})>(target_gap(stack.price,target))</small>
                                                    }
                                                </td>
                                                <td data-column="Total"><span class="tc-gil">(gil(stack.price*stack.quantity*stack.listings.len() as i64))</span></td>
                                            </tr>
                                        }
                                    </tbody>
                                </table></div>
                            }
                            if !route.short.is_empty(){
                                <h3>"Still missing"</h3>
                                <ul>
                                    for (row,name,n) in &route.short{
                                        <li><a href=(format!("?review={row}{carry}#tc-line-{row}"))>(name)</a>" · "(gil(*n))" short"</li>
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
