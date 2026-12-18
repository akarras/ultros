//! Whole-stack planning is opt-in. The same bounded solver as the live
//! item page chooses offers. Only the selected plan's visible page is sent.
use super::*;
use crate::web::agent::shared_heavy_semaphore;
use std::collections::HashMap;
use ultros_api_types::{ActiveListing, retainer::Retainer};
use ultros_calc::bulk_basket::{BulkBaskets, bulk_baskets};

const PER_PAGE: usize = 32;

pub(super) async fn render(
    site: &Site<'_>,
    path: &str,
    market: &str,
    item_id: i32,
    need: Option<i32>,
    listings: &[(ActiveListing, Retainer)],
) -> Option<String> {
    let q = &site.query;
    let head = markup! {
        <section id="bulk-basket" aria-label="Whole-stack planner">
            <div class="tc-title">
                <div><small>(market)" · "(match q.get("quality"){"hq"=>"HQ only","nq"=>"NQ only",_=>"Any quality"})</small>
                    <h2 class="tc-basket-title"><img src=(icon(item_id)) width="28" height="28" alt="">(item_name(item_id))" · Bulk purchase"</h2>
                </div>
                <form method="get" data-tc-browse="true" action=(format!("{path}#bulk-basket")) class="tc-controls tc-basket-form">
                    <input type="hidden" name="view" value="basket">
                    <input type="hidden" name="quality" value=(q.get("quality"))>
                    <input type="hidden" name="period" value=(q.get("period"))>
                    for key in ["against","exclude-worlds","compare-buy-from"] {
                        if !q.get(key).is_empty() {<input type="hidden" name=(key) value=(q.get(key))>}
                    }
                    <label>"Units needed"<input type="number" name="need" min="1" max="9999" required="required" placeholder="1–9,999" value=(need.map(|n|n.to_string()).unwrap_or_default())></label>
                    <button>"Find stacks"</button>
                </form>
            </div>
            <p class="tc-dim">"Buy whole stacks, including any extra units. Choose a data center or region above to compare worlds. Totals exclude tax and travel."</p>
            if let Some(goal)=need {
                <div id="tc-basket-stock" hidden="hidden" data-item=(item_id) data-zone=(market) data-goal=(goal)>
                    <div class="tc-stock-line">
                        <strong></strong>
                        <form class="tc-controls">
                            <label>"Use from stock"<input type="number" inputmode="numeric" min="1" required="required" aria-describedby="tc-basket-hint"></label>
                            <button type="submit"></button>
                        </form>
                        <button class="tc-view-button" type="button" data-stock-open=(item_id) hidden="hidden">"Edit stock"</button>
                        <button class="tc-view-button" type="button" data-restore="true" hidden="hidden">"Show full order"</button>
                    </div>
                    <small id="tc-basket-hint">
                        if matches!(q.get("quality"),"hq"|"nq"){
                            (if q.get("quality")=="hq"{"Count only your HQ units. "}else{"Count only your NQ units. "})
                        }
                        "Saved counts combine qualities. Only the quantity you apply for this item is sent. Your stock stays unchanged."
                    </small>
                    <p role="status" aria-atomic="true"></p>
                </div>
            }
        </section>
    };
    let Some(need) = need else { return Some(head) };
    let body = plan(site.state, q, need, listings).await?;
    Some(format!("{head}<div id=\"tc-basket-results\">{body}</div>"))
}

/// A private recalculation reads only the current listing book. Inventory
/// quantities never become links, and this call cannot price other items.
pub(super) async fn with_stock(
    state: &WebState,
    uri: &Uri,
    stock: inventory::Stock,
) -> Option<String> {
    let mut q = Query::parse(uri);
    let market = q.0.remove("zone")?;
    let id = q.0.remove("item")?.parse::<i32>().ok()?;
    if !q.supports(&[
        "view",
        "quality",
        "exclude-worlds",
        "period",
        "against",
        "compare-buy-from",
        "need",
        "pick",
        "page",
    ]) || q.get("view") != "basket"
        || !xiv_gen_db::data().items.contains_key(&xiv_gen::ItemId(id))
    {
        return None;
    }
    let selected = state.world_helper.lookup_world_by_name(&market)?;
    let quality = match q.get("quality") {
        "" => None,
        "hq" => Some(true),
        "nq" => Some(false),
        _ => return None,
    };
    let need = remaining(q.get("need"), id, &stock)?;
    let excluded = market::excluded_worlds(&q);
    let worlds = selected
        .all_worlds()
        .map(|world| world.id)
        .filter(|id| !excluded.contains(id))
        .collect::<Vec<_>>();
    let listings = if worlds.is_empty() {
        Vec::new()
    } else {
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            state
                .db
                .get_all_listings_in_worlds_with_retainers(&worlds, universalis::ItemId(id)),
        )
        .await
        .ok()?
        .ok()?
        .into_iter()
        .filter(|(listing, _)| quality.is_none_or(|high| listing.hq == high))
        .filter_map(|(listing, retainer)| Some((listing.into(), retainer?.into())))
        .collect::<Vec<_>>()
    };
    // The original GET query still names the full order on every fallback
    // link. In this tab the browser asks for the same deduction on each page.
    q.0.insert("market".into(), selected.get_name().to_string());
    let html = plan(state, &q, need, &listings).await?;
    Some(format!("<div id=\"tc-basket-results\">{html}</div>"))
}

fn remaining(raw: &str, item: i32, stock: &inventory::Stock) -> Option<i32> {
    let goal = raw.parse::<i32>().ok()?;
    let count = *stock.get(&item)?;
    (stock.len() == 1 && (1..=9999).contains(&goal) && (1..goal).contains(&count))
        .then(|| goal - count)
}

async fn plan(
    state: &WebState,
    q: &Query,
    need: i32,
    listings: &[(ActiveListing, Retainer)],
) -> Option<String> {
    let world_name = |id| world_name_by_id(&state.world_helper, id);
    let Ok(permit) = shared_heavy_semaphore().clone().try_acquire_owned() else {
        return Some("<p class=\"tc-note\">The planner is busy. Try again shortly.</p>".to_owned());
    };
    let offers: Vec<_> = listings.iter().map(|(l, _)| l.clone()).collect();
    let BulkBaskets {
        worlds,
        cross_world,
    } = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        bulk_baskets(i64::from(need), &offers)
    })
    .await
    .ok()?;
    let Some(first) = worlds.first() else {
        return Some("<p class=\"tc-note\">No matching listings in this market. Try a wider market or another quality.</p>".to_owned());
    };
    let mut choices = Vec::new();
    if let Some(cross) = &cross_world {
        let label = match cross.versus {
            Some((world, saved)) => format!(
                "{} worlds · save {} gil vs {}",
                cross.basket.worlds.len(),
                gil(saved),
                world_name(world)
            ),
            None => format!("{} worlds · more units", cross.basket.worlds.len()),
        };
        choices.push(("mix".to_owned(), label, &cross.basket));
    }
    for world in &worlds {
        choices.push((
            world.world.to_string(),
            world_name(world.world),
            &world.basket,
        ));
    }
    let choices = choices.as_slice();
    let (selected, title, basket) = choices
        .iter()
        .find(|(key, _, _)| key == q.get("pick"))
        .unwrap_or(&choices[0]);
    let lookup: HashMap<_, _> = listings
        .iter()
        .map(|(listing, retainer)| (listing.id, (listing, retainer)))
        .collect();
    let page = q.page(basket.listings, PER_PAGE);
    let offers = basket
        .purchase
        .offers
        .iter()
        .skip((page - 1) * PER_PAGE)
        .take(PER_PAGE)
        .filter_map(|offer| lookup.get(&offer.id).copied())
        .collect::<Vec<_>>();
    Some(markup! {
        <section id="tc-basket" data-needed=(need) data-cost=(basket.cost()) data-complete=(basket.complete().to_string())>
            <dl class="tc-stats">
                <div><dt>(if basket.approximate(){"Estimated total"}else{"Total cost"})</dt><dd class="tc-gil">(gil(basket.cost()))</dd></div>
                <div><dt>"Units received"</dt><dd>(gil(basket.received()))" / "(gil(need))</dd></div>
                <div><dt>"Stacks"</dt><dd>(gil(basket.listings as u64))</dd></div>
                <div><dt>(if basket.complete(){"Surplus"}else{"Still needed"})</dt>
                    <dd>(gil((basket.received()-i64::from(need)).abs()))</dd>
                </div>
            </dl>
            if basket.approximate() {
                <p class="tc-note">"Large order. This is the best combination found within the calculation limit. A cheaper option may exist."</p>
            }
            if !basket.complete(){
                <p class="tc-note">"Short by "(gil(basket.missing()))" units. The total covers only the stacks shown."</p>
            }
            if choices.len()>1 {
                <nav class="tc-links tc-basket-plans" aria-label="Purchase options">
                    for (key,label,plan) in choices {
                        <a data-topcoat-link="never" href=(format!("{}#bulk-basket",q.url(&[("pick",key),("page","")]))) aria-current=((key==selected).to_string())>
                            <strong>(label)</strong>
                            <span class="tc-gil">(if plan.approximate(){"≈ "}else{""})(gil(plan.cost()))</span>
                            if !plan.complete() { <small>(gil(plan.missing()))" short"</small> }
                        </a>
                    }
                </nav>
            }
            <div class="tc-title"><h2>"Buy these stacks · "(title)</h2>
                if choices.len()>1 && selected!="mix" && first.world.to_string()==*selected && basket.complete() {
                    <span class="tc-dim">"Best single world"</span>
                }
            </div>
            <div class="tc-scroll">
                <table class="tc-compact tc-basket-stacks">
                    <thead><tr><th>"Retainer"</th><th>"World"</th><th>"Quality"</th><th>"Units"</th><th>"Unit price"</th><th>"Stack total"</th></tr></thead>
                    <tbody>
                        for (listing,retainer) in offers {
                            <tr>
                                <th scope="row"><a href=(format!("/retainers/listings/{}",retainer.id))>(&retainer.name)</a></th>
                                <td data-column="World">(world_name(listing.world_id))</td>
                                <td data-column="Quality">(quality(listing.hq))</td>
                                <td data-column="Units">(gil(listing.quantity))</td>
                                <td data-column="Unit price" class="tc-gil">(gil(listing.price_per_unit))</td>
                                <td data-column="Stack total" class="tc-gil tc-price">(gil(i64::from(listing.quantity)*i64::from(listing.price_per_unit)))</td>
                            </tr>
                        }
                    </tbody>
                </table>
            </div>
            if basket.listings>PER_PAGE {
                <nav class="tc-pager" aria-label="Stack pages">
                    if page>1{<a data-topcoat-link="never" href=(format!("{}#tc-basket",q.url(&[("page",&(page-1).to_string())])))>"← Previous"</a>}
                    <span>"Page "(page)" of "(basket.listings.div_ceil(PER_PAGE))</span>
                    if page*PER_PAGE<basket.listings{<a data-topcoat-link="never" href=(format!("{}#tc-basket",q.url(&[("page",&(page+1).to_string())])))>"Next →"</a>}
                </nav>
            }
        </section>
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_positive_deduction_for_the_requested_item_and_no_double_counting() {
        let stock = inventory::Stock::from([(5057, 5)]);
        assert_eq!(remaining("12", 5057, &stock), Some(7));
        assert_eq!(remaining("9999", 5057, &stock), Some(9994));
        for raw in ["0", "-1", "10000", "5", "4", ""] {
            assert_eq!(remaining(raw, 5057, &stock), None);
        }
        for other in [
            vec![(1, 2)],
            vec![(5057, 1), (1, 2)],
            vec![(5057, -1)],
            vec![(5057, 0)],
        ] {
            assert_eq!(remaining("12", 5057, &other.into_iter().collect()), None);
        }
    }
}
