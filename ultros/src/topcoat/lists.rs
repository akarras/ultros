//! Account rows and permissions come from the same authorized read as the API.
//! Keep live offers typed on the server. The page needs only the estimates.
use super::*;
pub(super) mod device;
pub(super) mod directory;
pub(super) mod import;
pub(super) mod project;
mod routes;
pub(crate) mod stream;
mod travel;
use ::topcoat::{
    context::Cx,
    runtime::{Event, expr, signal},
    view::{HoistView, View, ViewExt, component, view},
};
use travel::{Travel, travel_controls, travel_fields};
use ultros_api_types::{
    ActiveListing,
    list::{ListItem, ListPermission, ListWithPermission},
};
use ultros_app::craft_project::{CraftDataSource, XivCraftDataSource};
use ultros_calc::list_estimate::{
    CartEstimate, LineEstimate, LineRequest, estimate_cart_with_shops,
};

fn target_gap(unit: i64, target: i64) -> String {
    let gap = unit.abs_diff(target);
    match unit.cmp(&target) {
        std::cmp::Ordering::Less => format!("{} under target", gil(gap)),
        std::cmp::Ordering::Greater => format!("{} over target", gil(gap)),
        std::cmp::Ordering::Equal => "At target".into(),
    }
}

/// Worlds with a cell of their own in the summary. The rest share one.
const STOPS: usize = 7;

fn units(count: i64) -> String {
    format!(
        "{} {}",
        gil(count),
        if count == 1 { "unit" } else { "units" }
    )
}

/// Units left for the market board, when that is a number the stack planner
/// can take.
fn plannable(line: &LineEstimate) -> Option<i32> {
    let units = line.remaining - line.shop.map_or(0, |shop| shop.units);
    (1..=9999).contains(&units).then_some(units)
}

/// Older rows can hold counts and targets the editor would refuse.
fn can_edit(item: &ListItem) -> bool {
    item.quantity.unwrap_or(1) > 0
        && item
            .target_price
            .is_none_or(|price| (1..=i64::from(i32::MAX)).contains(&price))
}

type Book = BTreeMap<i32, Vec<ActiveListing>>;

async fn offers(state: &WebState, items: &[ListItem], world_ids: &[i32]) -> Option<Book> {
    let mut pending = items
        .iter()
        .map(LineRequest::from)
        .filter(|row| row.remaining() > 0)
        .map(|row| row.item_id)
        .collect::<Vec<_>>();
    pending.sort_unstable();
    pending.dedup();
    let mut offers = Book::new();
    if !pending.is_empty() && !world_ids.is_empty() {
        for listing in state
            .db
            .get_listings_for_items_in_worlds(world_ids, &pending)
            .await
            .ok()?
        {
            offers
                .entry(listing.item_id)
                .or_default()
                .push(listing.into());
        }
    }
    Some(offers)
}

fn estimates(items: &[ListItem], offers: &Book, include_vendors: bool) -> CartEstimate {
    // The same item can appear as Any, HQ and NQ. All three borrow one
    // offer book and the estimator accounts for shared capacity by listing ID.
    estimate_cart_with_shops(
        items.iter().map(|item| {
            (
                LineRequest::from(item),
                offers.get(&item.item_id).map_or(&[][..], Vec::as_slice),
            )
        }),
        |id| {
            if !include_vendors {
                return None;
            }
            XivCraftDataSource
                .vendor_price(id)
                .and_then(|p| i32::try_from(p).ok())
        },
    )
}

fn access(entry: &ListWithPermission) -> &'static str {
    match entry.permission {
        ListPermission::Owner => "Owner",
        ListPermission::Write => "Editor",
        ListPermission::Read => "Viewer",
        ListPermission::None => "Unavailable",
    }
}

/// Keep the same task when the toolbar switches renderers. Classic calls
/// the editable cart Build, and reserves Shop (`buy=true`) for planning a
/// trip. Its activity disclosure and sharing dialog also live in Build.
pub(super) fn view_url(q: &Query, classic: bool) -> String {
    let routes = q.get("mode") == "routes";
    let buying = matches!(q.get("buy"), "true" | "1");
    if classic {
        if routes || buying {
            return q.url(&[("full", "1"), ("buy", "true")]);
        }
        if q.get("mode") == "optimize" {
            return q.url(&[("full", "1"), ("mode", "craft")]);
        }
        if q.get("remaining") == "1" {
            return q.url(&[("full", "1"), ("remaining", ""), ("hide-acquired", "true")]);
        }
        return q.url(&[("full", "1")]);
    }
    // Topcoat gives buy precedence over mode. Remove the Classic flag
    // when switching back to the same trip, or we'd reopen the cart.
    let trip = routes || (buying && q.get("mode") == "shop");
    let remaining = match q.get("hide-acquired") {
        "true" => "1",
        "false" => "",
        _ => q.get("remaining"),
    };
    q.url(&[
        ("full", ""),
        ("buy", if trip { "" } else { q.get("buy") }),
        ("mode", if trip { "routes" } else { q.get("mode") }),
        ("hide-acquired", ""),
        ("remaining", remaining),
    ])
}

#[component]
async fn list_tools(
    cx: &Cx,
    id: i32,
    trip: &Travel,
    owner: bool,
    offline: bool,
) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <nav class="tc-controls tc-shop-tools" aria-label="List tools">
            <a href=(format!("/alerts?tab=new&kind=list&list={id}")) aria-label="List alerts">"Alerts"</a>
            if owner {
                <a class="tc-view-button" href=(format!("/list/{id}?share=1"))>"Share"<span class="tc-sr">" list"</span></a>
                if offline {
                    <button id="tc-copy-start" type="button" class="tc-view-button" aria-haspopup="dialog" hidden="hidden" aria-label="Offline options">"Offline"</button>
                }
                <a class="tc-view-button" href=(format!("/list/{id}?mode=build{}#tc-list-settings",trip.suffix))
                    aria-label="Settings for list name and market">"Settings"</a>
            }
        </nav>
    })
}

#[component]
async fn list_sections(
    cx: &Cx,
    site: &Site<'_>,
    trip: &Travel,
    market: &str,
    mode: &str,
    targets: usize,
) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <div class="tc-list-sections">
            <nav class="tc-tabs" aria-label="List workspace">
                for (key,label) in [("shop","Shop"),("build","Recipes"),("craft","Craft"),("activity","Activity")]{
                    <a href=(format!("?mode={key}{}",trip.suffix)) aria-current=((key==mode).to_string())>
                        (label)
                        if key=="craft" && targets>0 {<span class="tc-goal-count">(targets)<span class="tc-sr">" recipe targets"</span></span>}
                    </a>
                }
            </nav>
            if mode!="activity"{travel_controls(site:site,trip:trip,market:market)}
        </div>
    })
}

// Keep recipe and manual counts visually identical. Their forms still
// submit through separate, version-checked paths.
#[component]
async fn progress_fields(
    cx: &Cx,
    item: &ListItem,
    requested: i32,
    acquired: i32,
) -> ::topcoat::Result<impl View> {
    let name = item_name(item.item_id);
    let grade = item.hq.map(quality).unwrap_or("Any");
    let total = gil(requested);
    Ok(view! {
        <input type="number" inputmode="numeric" name="complete"
            aria-label=(format!("Acquired {name}")) aria-description=(format!("{grade} quality, {total} requested"))
            value=(acquired) min="0" max=(requested) required="required">
        <span>" / "(total)</span>
        <button type="submit" aria-label=(format!("Save progress for {name}"))>"Save"</button>
        <output></output>
    })
}

#[component]
async fn adjust_item(cx: &Cx, carry: &str) -> ::topcoat::Result<impl View> {
    let mode = signal(cx, || "edit".to_owned());
    let quantity = signal(cx, String::new);
    let can_hq = signal(cx, || false);
    Ok(view! {
        <dialog id="tc-adjust" aria-labelledby="tc-adjust-title"
            @edit=$(|e: Event| {
                quantity.set(e.data);
                mode.set("edit".to_owned());
            })
            @quality=$(|e: Event| can_hq.set(e.data=="true"))
            @saving=$(|_e| mode.set("saving".to_owned()))>
            <div class="tc-title">
                <h2 id="tc-adjust-title">"Edit list item"</h2>
                <form method="dialog"><button class="tc-view-button">"Close"</button></form>
            </div>
            <form class="tc-controls" id="tc-adjust-form" :hidden=$(mode.get()!="edit")>
                <label>"Quantity"<input type="number" name="quantity" @input=$(|e: Event| quantity.set(e.target.value)) min="1" max="2147483647" required="required"></label>
                <label>"Acquired"<input type="number" name="acquired" :max=$(quantity.get()) min="0" required="required"></label>
                <label>"Quality"<select name="quality"><option value="">"Any"</option><option value="nq">"NQ"</option><option value="hq" :disabled=$(!can_hq.get()) :hidden=$(!can_hq.get())>"HQ"</option></select></label>
                <label>"Target price (gil)"<input type="number" name="target" min="1" max="2147483647" placeholder="No target"></label>
                <button type="submit">"Save changes"</button>
                <button type="button" id="tc-remove-row" @click=$(|_e| mode.set("confirm".to_owned()))>"Remove item"</button>
            </form>
            <div id="tc-confirm-remove" :hidden=$(mode.get()!="confirm")>
                <p>"Remove this row and its progress from the list?"</p>
                <button type="button" class="tc-view-button" @click=$(|_e| mode.set("edit".to_owned()))>"Keep item"</button>
                <button type="button" class="tc-view-button tc-loss">"Yes, remove"</button>
            </div>
            <p role="status" id="tc-adjust-status"></p>
            <a href=(format!("?mode=build{carry}"))>"Manage crafting projects →"</a>
        </dialog>
    })
}

pub(super) async fn detail(site: &Site<'_>, user: &UserData, id: &str) -> Option<Page> {
    let id = id.parse::<i32>().ok().filter(|id| *id > 0)?;
    let db = &site.state.db;
    let (authorized, stored) = db
        .get_authorized_list_for_editor(id, user.id as i64)
        .await
        .ok()?;
    let (entry, items) = crate::web::list_view(authorized).ok()?;
    let q = &site.query;
    let mode = project::mode(q)?;
    let editable = entry.permission >= ListPermission::Write
        && !ultros_server_core::lists_readonly::lists_readonly();
    let term = q.get("q").trim();
    let find = q.get("find").trim();
    let review = match q.get("review") {
        "" => None,
        value => Some(value.parse::<i32>().ok().filter(|id| *id > 0)?),
    };
    if term.chars().count() > 160
        || find.chars().count() > 160
        || !matches!(q.get("remaining"), "" | "1")
        || (mode != "shop" && (!find.is_empty() || review.is_some()))
        || (review.is_some() && (!find.is_empty() || !q.get("remaining").is_empty()))
    {
        return None;
    }
    let trip = Travel::read(
        &site.state.world_helper,
        site.home,
        q.get("travel"),
        q.get("excluded-worlds"),
        q.get("excluded-datacenters"),
    )?;
    let scope = site
        .state
        .world_helper
        .lookup_selector(entry.list.wdr_filter)?;
    let name = scope.get_name();
    let world_ids = trip.worlds(scope);
    let room = stream::Room::new(
        &entry,
        &items,
        stored.as_ref().map(|doc| doc.version.as_slice()),
        editable,
        mode,
        &trip.live_markets(entry.list.wdr_filter, &world_ids),
    )?
    .with_trip(&trip.suffix, site.home);
    if let Some(unchanged) = room.unchanged(site) {
        return Some(unchanged);
    }
    let remaining_only =
        q.get("remaining") == "1" || matches!(q.get("hide-acquired"), "1" | "true");
    let project = if let Some(snapshot) = stored {
        Some(project::Project::read(snapshot, id, user.id, trip.clone()).await?)
    } else if !matches!(mode, "shop" | "routes") {
        let stored = db.list_doc_snapshot(id, user.id as i64).await.ok()?;
        Some(project::Project::read(stored, id, user.id, trip.clone()).await?)
    } else {
        None
    };
    if mode == "routes" {
        let craft = project.is_some_and(|p| !p.targets.is_empty());
        let page = routes::render(site, &entry, items, trip, world_ids, name, craft).await?;
        return room.wrap(page).await;
    }
    if mode != "shop" {
        let page = project::render(site, entry, project?, world_ids, name, editable, mode).await?;
        return room.wrap(page).await;
    }
    let item_exclusions = trip.item_query(scope);
    let item_exclusions = item_exclusions.as_str();
    let item_query = item_exclusions.replacen('&', "?", 1);
    let market_link = move |item_id, quality: Option<bool>| match quality {
        Some(hq) => format!(
            "/item/{name}/{item_id}?quality={}{item_exclusions}",
            if hq { "hq" } else { "nq" }
        ),
        None => format!("/item/{name}/{item_id}{item_query}"),
    };
    let trip = &trip;
    let carry = &trip.suffix;
    let craft = project.as_ref().filter(|p| !p.targets.is_empty());
    let batch = project.as_ref().filter(|_| editable);
    let response = project::status(q.get("status"));
    let vendors = craft.is_some_and(|p| p.options.include_vendors);
    let book = offers(site.state, &items, &world_ids).await?;
    let cart = estimates(&items, &book, vendors);
    drop(book);
    let (shop_units, shop_total) =
        cart.lines
            .iter()
            .filter_map(|line| line.shop)
            .fold((0i64, 0i64), |(n, t), a| {
                let count = i64::from(a.units);
                (
                    n.saturating_add(count),
                    t.saturating_add(i64::from(a.price_per_unit) * count),
                )
            });
    let worlds = cart.world_totals();
    let required = cart
        .lines
        .iter()
        .map(|l| i64::from(l.requested))
        .sum::<i64>();
    let remaining = cart
        .lines
        .iter()
        .map(|l| i64::from(l.remaining))
        .sum::<i64>();
    let missing = cart.unpriced_units;
    let stops = worlds.len() + usize::from(shop_units > 0);
    let mut rows = items.into_iter().zip(cart.lines).collect::<Vec<_>>();
    match q.get("sort") {
        "price" | "total" => rows.sort_by_key(|(item, line)| {
            (
                line.remaining == 0,
                std::cmp::Reverse(line.total),
                item_name(item.item_id),
            )
        }),
        "need" | "remaining" => rows.sort_by_key(|(item, line)| {
            (
                line.remaining == 0,
                std::cmp::Reverse(line.remaining),
                item_name(item.item_id),
            )
        }),
        "world" => rows.sort_by_key(|(item, line)| {
            let world = line
                .allocations
                .first()
                .map(|a| site.world(a.world_id))
                .unwrap_or_default();
            (line.remaining == 0, world, item_name(item.item_id))
        }),
        _ => {
            rows.sort_by_key(|(item, line)| (line.remaining == 0, item_name(item.item_id), item.hq))
        }
    }
    let matches = if !editable || term.is_empty() {
        Vec::new()
    } else {
        site.state
            .search_service
            .search(term)
            .into_iter()
            .filter_map(|hit| hit.url.strip_prefix("/item/")?.parse::<i32>().ok())
            .take(8)
            .collect()
    };
    let total = rows.len();
    // Prices and allocations are for the whole list. Filtering must never
    // assign the same offer to another row or change the totals above it.
    if let Some(row) = review {
        rows.retain(|(item, _)| item.id == row);
    } else if !find.is_empty() {
        let needle = find.to_lowercase();
        rows.retain(|(item, _)| {
            item.item_id.to_string().contains(&needle)
                || item_name(item.item_id).to_lowercase().contains(&needle)
        });
    }
    let matched = rows.len();
    // Completed rows sort last. Keep both tab counts relative to the
    // current name filter, even when showing just one page of matches.
    let outstanding = rows.partition_point(|(_, line)| line.remaining > 0);
    if remaining_only {
        rows.truncate(outstanding);
    }
    let count = rows.len();
    let page = q.page(count, 50);
    let cx = &Cx::new();
    let content = HoistView::new(view! {
        let selecting = signal(cx, || false);
        let selected = signal(cx, || "0".to_owned());
        let blocked = signal(cx, || false);
        let operation = signal(cx, || "done".to_owned());
        let unavailable = expr!(if operation.get() == "hq" {
            blocked.get()
        } else {
            false
        });
        let action = expr!(if operation.get() == "remove" {
            "Remove items"
        } else if operation.get() == "clear" {
            "Reset acquired"
        } else if operation.get() == "hq" {
            "Require HQ"
        } else if operation.get() == "nq" {
            "Require NQ"
        } else if operation.get() == "either" {
            "Allow either quality"
        } else {
            "Mark acquired"
        });
        <section id="tc-shopping" :class=$(if selecting.get() { "tc-selecting" } else { "" }) data-list=(id) data-review=(q.get("review")) data-trip=(carry)>
            <div class="tc-title">
                <div class="tc-shop-name">
                    <div><a href="/list">"← Lists"</a><h1>(&entry.list.name)</h1><span class="tc-dim">(name)" · "(access(&entry))" · Account list"</span></div>
                    if count>0 {
                        <a class="tc-to-items" href="#tc-shopping-rows"><span class="tc-sr">"Jump to "</span>(gil(count as u64))(if count==1 {" item"} else {" items"})<span aria-hidden="true">"↓"</span></a>
                    }
                </div>
                list_tools(id:id,trip:trip,owner:entry.permission==ListPermission::Owner && editable,offline:total>0)
            </div>
            if total>0 && entry.permission==ListPermission::Owner && editable {
                <dialog id="tc-copy" aria-labelledby="tc-copy-title" data-count=(total)>
                    <h2 id="tc-copy-title">"Shop offline"</h2>
                    <p><strong>"Keep this tab open"</strong>" to save counts offline and sync them when you reconnect."</p>
                    <p><strong>"Save a device copy"</strong>" to reopen it offline. It includes "(if total==1 {"one shopping row".to_owned()} else {format!("all {} shopping rows",gil(total as u64))})" with confirmed counts and price targets."</p>
                    if craft.is_some() {
                        <p>"Recipe materials become shopping rows. The crafting plan stays online."</p>
                    }
                    if !carry.is_empty(){<p>"The copy uses the list’s full market. Travel settings stay in this link."</p>}
                    <p class="tc-note">"Anyone using this browser can open the copy. Changes stay on this device. Alerts and sharing stay with the original."</p>
                    <p role="status"></p>
                    <div class="tc-controls">
                        <button type="button" class="tc-view-button" data-cancel="" autofocus="autofocus">"Keep this tab"</button>
                        <button type="button" data-create="">"Save device copy"</button>
                    </div>
                </dialog>
            }
            list_sections(site:site,trip:trip,market:name,mode:"shop",targets:craft.map_or(0,|p|p.targets.len()))
            if !response.is_empty(){<p role="status" class="tc-note">(response)</p>}
            if craft.is_some(){<p class="tc-dim">"Shopping quantities include recipe materials and manual orders. "<a href=(format!("?mode=build{carry}"))>"Edit recipe targets"</a></p>}
            if total>0 {
                <div class="tc-verdict tc-cart">
                    <p>
                        <strong>
                            if remaining==0 {"Everything here is bought"}
                            else if missing==remaining {<span class="tc-cart-left">(gil(remaining))</span>" left to buy, none on sale"}
                            else {
                                <span class="tc-cart-left">(gil(remaining))</span>(if cart.saturated {" left to buy for at least "} else {" left to buy for about "})
                                <span class="tc-gil">(gil(cart.total))</span>
                            }
                        </strong>
                        <span class="tc-cart-done">(gil(required-remaining))" of "(gil(required))</span>" acquired."
                        if missing>0 && missing<remaining {
                            " "<span class="tc-cart-short">(gil(missing))</span>(if missing==1 {" has no seller, so the estimate covers the rest."} else {" have no seller, so the estimate covers the rest."})
                        }
                        if stops==1 {
                            " Everything on sale is cheapest "
                            if let Some(world)=worlds.first() {"on "<b class="tc-stop">(site.world(world.world_id))</b>} else {"from "<b class="tc-stop">"NPC shops"</b>}
                            "."
                        }
                    </p>
                    <details class="tc-jobs tc-itinerary">
                        <summary>"How this is estimated"</summary>
                        <p class="tc-dim">"The cheapest units on sale, before tax. Whole stacks can cost more. "
                            if vendors{<a href=(format!("?mode=build{carry}#tc-project-options"))>"NPC shops included"</a>" for normal quality when cheaper or tied."}
                            else{"Compare trips prices the stacks you would really buy."}
                        </p>
                    </details>
                    if remaining>0 {
                        <div class="tc-actions tc-route-link">
                            <a class="tc-view-button" href=(format!("?mode=routes{carry}"))>"Compare trips →"</a>
                        </div>
                    }
                    <progress aria-hidden="true" value=(required-remaining) max=(required.max(1))></progress>
                </div>
                if stops>1 {
                    <dl class="tc-stats tc-stops" aria-label="Where to buy">
                        if shop_units>0 {
                            <div><dt>"NPC shops"</dt><dd class="tc-gil">(gil(shop_total))</dd><dd class="tc-delta">(units(shop_units))</dd></div>
                        }
                        for world in worlds.iter().take(STOPS) {
                            <div><dt>(site.world(world.world_id))</dt><dd class="tc-gil">(gil(world.total))</dd><dd class="tc-delta">(units(world.units))</dd></div>
                        }
                        if worlds.len()>STOPS {
                            <div><dt>(gil((worlds.len()-STOPS) as u64))" more worlds"</dt>
                                <dd class="tc-gil">(gil(worlds[STOPS..].iter().map(|w|w.total).sum::<i64>()))</dd>
                                <dd class="tc-delta">(units(worlds[STOPS..].iter().map(|w|w.units).sum::<i64>()))</dd></div>
                        }
                    </dl>
                }
            }
            <div class="tc-title tc-shopping-bar">
                if editable {
                    <form class="tc-controls" id="tc-add-search" method="get" action="#tc-item-matches" role="search" aria-label="Add a shopping list item">
                        travel_fields(trip:trip)
                        if remaining_only {<input type="hidden" name="remaining" value="1">}
                        <label>"Add an item"<input type="search" id="tc-find-item" value=(term) name="q" maxlength="160" placeholder="Item name" required="required"></label>
                        <button aria-label="Find items">"Find"</button>
                    </form>
                    <button type="button" id="tc-import-start" class="tc-view-button" hidden="hidden" aria-haspopup="dialog" aria-label="Import items">"Import"</button>
                }
                if count>0 && batch.is_some(){
                    <button type="button" id="tc-select-rows" class="tc-view-button" hidden="hidden" aria-controls="tc-multi"
                        @selecting=$(|_e| {
                            selecting.toggle();
                            selected.set("0".to_owned());
                            blocked.set(false);
                            operation.set("done".to_owned());
                        })
                        :aria-expanded=$(if selecting.get() { "true" } else { "false" })
                        :aria-label=$(if selecting.get() { "Stop selecting" } else { "Select items" })>
                        $(if selecting.get() { "Stop selecting" } else { "Select" })
                    </button>
                }
                if (total>10 || !find.is_empty()) && review.is_none() {
                    <form class="tc-controls" id="tc-shop-find" method="get" action="#tc-shop-find" role="search" aria-label="Filter this list">
                        travel_fields(trip:trip)
                        if remaining_only {<input type="hidden" name="remaining" value="1">}
                        <label>"Filter this list"<input type="search" value=(find) name="find" maxlength="160" placeholder="Name or ID"></label>
                        <button>"Filter"</button>
                    </form>
                }
                if total>0 && review.is_none() {
                    <nav class="tc-tabs" id="tc-row-filter" aria-label="Shopping list rows">
                        <a href=(format!("{}#tc-row-filter",q.url(&[("page",""),("remaining","")]))) aria-current=((!remaining_only).to_string())>"All · "(gil(matched as u64))</a>
                        <a href=(format!("{}#tc-row-filter",q.url(&[("page",""),("remaining","1")]))) aria-current=(remaining_only.to_string())>"Still needed · "(gil(outstanding as u64))</a>
                    </nav>
                }
            </div>
            if editable && !term.is_empty() {
                <section id="tc-item-matches" aria-label="Item matches">
                    <div class="tc-title"><h2>"Items matching “"(term)"”"</h2>
                        <div class="tc-controls">
                            <button class="tc-cross-search" type="submit" name="mode" value="build" form="tc-add-search" formaction="#tc-find-recipe">"Find recipes"</button>
                            <a href=(format!("{}#tc-find-item",q.url(&[("q","")])))>"Clear search"</a>
                        </div>
                    </div>
                    if matches.is_empty() {<p class="tc-note">"No matching items."</p>}
                    else {
                        <div class="tc-scroll"><table><tbody>
                            for found in matches {
                                <tr>
                                    <th scope="row" data-list-item=(found) data-list-quality=(list_quality(found,None))>
                                        <div class="tc-list-choice"><a href=(market_link(found,None))><img src=(icon(found)) width="28" height="28" alt="" loading="lazy">(item_name(found))</a><button (crate::topcoat::add_action(cx,found))></button></div>
                                    </th>
                                </tr>
                            }
                        </tbody></table></div>
                    }
                </section>
            }
            if review.is_some() {
                <p class="tc-note tc-shop-filter" role="status">
                    (if count==0 {"This row is no longer on this list."} else {"Reviewing one row. Totals cover the whole list."})
                    <a href=(q.url(&[("review",""),("page","")]))>"Show all items"</a>
                </p>
            } else if !find.is_empty() {
                <p class="tc-note tc-shop-filter" role="status">
                    (if count==0 && matched>0 {"No matching items left to buy. Select All to see acquired items.".to_owned()} else if count==0 {"No matching items.".to_owned()} else {format!("{} of {} rows. Totals cover the whole list.",gil(count as u64),gil(total as u64))})
                    <a href=(format!("{}#tc-row-filter",q.url(&[("find",""),("page","")])))>"Clear filter"</a>
                </p>
            } else if count==0 {
                <p class="tc-note">
                    if total>0 {"Everything on the list is acquired."}
                    else if editable {"Find an item above, import a list or "<a href=(format!("?mode=build{carry}#tc-find-recipe"))>"add a recipe"</a>" to shop for its ingredients."}
                    else {"No items saved online."}
                </p>
            }
            if count>0 {
                if let Some(p) = batch {
                    <form class="tc-controls" id="tc-multi" method="post" action=(format!("/market-beta/list/{id}/project"))
                        :hidden=$(!selecting.get()) @selection=$(|e: Event| selected.set(e.data))
                        @blocked=$(|e: Event| blocked.set(e.data=="true"))>
                        <input type="hidden" name="viewer" value=(user.id)>
                            travel_fields(trip:trip)
                        <input type="hidden" name="version" value=(&p.version)>
                        <input type="hidden" name="mode" value="shop">
                        <input type="hidden" name="action" value="batch">
                        <input type="hidden" name="selected" value="">
                        if remaining_only { <input type="hidden" name="filter" value="remaining"> }
                        <label><input type="checkbox" id="tc-select-page">"This page"</label>
                        <output aria-live="polite">$(selected.get())" selected"$(if unavailable { " · Some items cannot be HQ." } else { "" })</output>
                        <select name="operation" aria-label="Action for selected items"
                            @change=$(|e: Event| operation.set(e.target.value))>
                            <option value="done">"Mark acquired"</option>
                            <option value="clear">"Reset acquired"</option>
                            if craft.is_none(){
                                <option value="hq" :disabled=$(blocked.get())>"Require HQ"</option>
                                <option value="nq">"Require NQ"</option>
                                <option value="either">"Allow either quality"</option>
                                <option value="remove">"Remove items"</option>
                            }
                        </select>
                        <button type="button" id="tc-multi-review" :disabled=$(if unavailable { true } else { selected.get()=="0" })>"Review"</button>
                        <button type="button" class="tc-view-button" id="tc-multi-cancel">"Cancel"</button>
                        <dialog id="tc-multi-confirm" aria-labelledby="tc-multi-title">
                            <h2 id="tc-multi-title">$(action)" · "$(selected.get())$(if selected.get()=="1" { " item" } else { " items" })</h2>
                            <p>$(if operation.get()=="done" { "Set each selected row to the requested amount. Extra purchases are kept." }
                                else if operation.get()=="clear" { "Reset the purchased amount to zero on each selected row. This affects everyone on the list." }
                                else if operation.get()=="remove" { "Remove these items, including their targets and purchase progress, for everyone on this list." }
                                else { "Update the quality of these items. Matching entries will merge their quantities and purchases." })</p><ul></ul>
                            <div class="tc-actions">
                                <button type="button" id="tc-multi-back" autofocus="autofocus">"Go back"</button>
                                <button type="submit" :class=$(if operation.get()=="remove" { "tc-loss" } else { "" })>$(action)</button>
                            </div>
                        </dialog>
                    </form>
                }
                <div class="tc-scroll" id="tc-shopping-rows" tabindex="-1" role="region" aria-label="Shopping items"><table class="tc-compact tc-shopping-items"><thead>
                    <tr><th>"Item"</th><th>"Acquired"</th><th>"To buy"</th><th>"Buy on"</th><th>"Each"</th><th>"Estimate"</th><th><span class="tc-sr">"More"</span></th></tr>
                </thead><tbody>
                    for (item,line) in rows.into_iter().skip((page-1)*50).take(50) {
                        <tr id=(format!("tc-line-{}",item.id)) class=(if line.remaining==0 {"tc-done"}else{""}) data-can-hq=((list_quality(item.item_id,None)!="plain").to_string())><th scope="row">
                            if batch.is_some() {
                                <label class="tc-line-check"><input type="checkbox" value=(item.id)>
                                    <span class="tc-sr">"Select "<span>(item_name(item.item_id))" · "(item.hq.map(quality).unwrap_or("Any"))</span></span>
                                </label>
                            }
                            <div class="tc-list-choice"><a href=(market_link(item.item_id,item.hq))><img src=(icon(item.item_id)) width="28" height="28" alt="" loading="lazy">(item_name(item.item_id))</a>if let Some(hq)=item.hq {<span class="tc-grade" data-hq=(if hq{"true"}else{"false"})>(quality(hq))</span>}<button (crate::topcoat::copy_action(cx,item.item_id))></button></div>
                            if let Some(target)=item.target_price {
                                <small class="tc-target">
                                    if (1..=i64::from(i32::MAX)).contains(&target) {
                                        <a class="tc-target-chart"
                                            href=(format!("/item/{name}/{}?view=overlay&goal={target}{}{item_exclusions}#market-history",item.item_id,match item.hq{Some(true)=>"&quality=hq",Some(false)=>"&quality=nq",None=>""}))>
                                            "Target "<span class="tc-gil">(gil(target))</span><span class="tc-sr">" gil, price history for "(item_name(item.item_id))</span>
                                        </a>
                                    } else {
                                        "Target "<span class="tc-gil">(gil(target))</span>
                                    }
                                </small>
                            }
                            if let Some((p,manual))=craft.and_then(|p|p.rows.iter().find(|r|r.key==ultros_list_doc::RowKey::new(item.item_id,item.hq) && r.need>0).map(|r|(p,r))){
                                <small class="tc-dim">(gil(manual.need))" manual · "(gil((i64::from(line.requested)-manual.need).max(0)))" for crafting"</small>
                                if editable{
                                    <details class="tc-manual">
                                        <summary>"Edit manual order"</summary>
                                        <form class="tc-controls" action=(format!("/market-beta/list/{id}/project")) method="post">
                                            <input type="hidden" name="viewer" value=(user.id)>
                                                travel_fields(trip:trip)
                                            <input type="hidden" name="version" value=(&p.version)>
                                            <input type="hidden" name="mode" value="shop">
                                            <input type="hidden" name="action" value="manual">
                                            <input type="hidden" name="row" value=(item.id)>
                                            if remaining_only {<input type="hidden" name="filter" value="remaining">}
                                            <label>"Manual units"<input name="count" type="number" required="required" min="0" max="2147483647" value=(manual.need)></label>
                                            <label>"Target price"<input name="price" type="number" min="1" max="2147483647" value=(manual.target.map(|n|n.to_string()).unwrap_or_default())></label>
                                            <small>"Set manual units to zero to remove this order. Recipe needs and purchases stay intact."</small>
                                            <button type="submit">"Save order"</button>
                                        </form>
                                    </details>
                                }
                            }
                        </th>
                        <td data-column="Acquired">
                            if let Some(p)=craft.filter(|_|editable){
                                <form class="tc-controls tc-doc-progress" method="post" action=(format!("/market-beta/list/{id}/project"))
                                    data-row=(item.id) data-quality=(item.hq.map(quality).unwrap_or("")) data-item=(item.item_id)>
                                    <input type="hidden" name="viewer" value=(user.id)>
                                        travel_fields(trip:trip)
                                    <input type="hidden" name="version" value=(&p.version)>
                                    <input type="hidden" name="action" value="progress">
                                    <input type="hidden" name="row" value=(item.id)>
                                    <input type="hidden" name="mode" value="shop">
                                    if remaining_only {<input type="hidden" name="filter" value="remaining">}
                                    progress_fields(item:&item,requested:line.requested,acquired:line.requested-line.remaining)
                                </form>
                            }else{
                                <span>(gil(line.requested-line.remaining))" / "(gil(line.requested))</span>
                                if editable && item.acquired.unwrap_or(0)==line.requested-line.remaining && line.requested==item.quantity.unwrap_or(1) {
                                    <form class="tc-controls tc-write tc-progress" hidden="hidden" data-row=(item.id) data-quality=(item.hq.map(quality).unwrap_or("")) data-item=(item.item_id)>
                                        progress_fields(item:&item,requested:line.requested,acquired:line.requested-line.remaining)
                                    </form>
                                }
                            }
                        </td><td data-column="To buy">(gil(line.remaining))</td>
                        <td data-column="Buy on">
                            if let Some(first)=line.allocations.first() {
                                (site.world(first.world_id))
                                if line.allocations.iter().any(|a|a.world_id!=first.world_id) {" + more"}
                            } else if line.shop.is_none(){"—"}
                            if let Some(shop)=line.shop{
                                <div class="tc-shop-line">"NPC · "(gil(shop.units))" × "<span class="tc-gil">(gil(shop.price_per_unit))</span></div>
                            }
                        </td>
                        <td data-column="Each">
                            if let Some(unit)=line.unit_price {
                                <span class="tc-gil">(gil(unit))</span>
                                if let Some(goal)=item.target_price.filter(|t|*t>0) {
                                    <small class=(if i64::from(unit)<=goal{"tc-gain"}else{"tc-loss"})>
                                        (target_gap(i64::from(unit),goal))
                                    </small>
                                }
                            } else { "—" }
                        </td>
                        <td data-column="Estimate">
                            if line.remaining==0 { <span class="tc-gain">"Done"</span> }
                            else if line.priced_units==0 { "No supply" }
                            else {
                                <span class="tc-gil">(gil(line.total))</span>
                                if line.unpriced_units>0 { <small class="tc-dim">(gil(line.unpriced_units))" short"</small> }
                            }
                        </td>
                        <td class="tc-row-more">
                            if line.shop.is_some() || plannable(&line).is_some() || (editable && craft.is_none() && can_edit(&item)) {
                                <details class="tc-menu" name="row-menu"><summary aria-label=(format!("More for {}",item_name(item.item_id)))></summary><div>
                                    if line.shop.is_some(){
                                        <a class="tc-plan" href=(format!("/item/{name}/{}?view=sources#tc-vendors",item.item_id))>"Shop locations"</a>
                                    }
                                    if let Some(need)=plannable(&line) {
                                        <a class="tc-plan" href=(format!("/item/{name}/{}?view=basket&need={}&quality={}{item_exclusions}#bulk-basket",item.item_id,need,match item.hq {Some(true)=>"hq",Some(false)=>"nq",None=>""}))>"Plan stacks"</a>
                                    }
                                    if editable && craft.is_none() && can_edit(&item) {
                                        <button type="button" class="tc-view-button tc-edit-row" hidden="hidden" aria-haspopup="dialog"
                                            aria-label=(format!("Edit {}",item_name(item.item_id))) data-row=(item.id)
                                            data-version=(crate::web::list_row::version(&item))
                                            data-item=(item.item_id) data-quality=(list_quality(item.item_id,item.hq))
                                            data-need=(item.quantity.unwrap_or(1)) data-have=(item.acquired.unwrap_or_default())
                                            data-target=(item.target_price.map(|p|p.to_string()).unwrap_or_default())>"Edit item"</button>
                                    }
                                </div></details>
                            }
                        </td></tr>
                    }
                </tbody></table></div>
                <nav class="tc-pager" aria-label="List pages">
                    if page>1 {<a href=(q.url(&[("page",&(page-1).to_string())]))>"← Previous"</a>}
                    <span>"Page "(page)" of "(count.div_ceil(50))</span>
                    if page*50<count {<a href=(q.url(&[("page",&(page+1).to_string())]))>"Next →"</a>}
                </nav>
            }
            if editable && craft.is_none() && count>0 {
                adjust_item(carry:carry)
            }
        </section>
    }).single().await.ok()?.render(cx);
    let mut page = site.page(
        "Shopping list".into(),
        "Review shopping progress and market prices.".into(),
        content,
    );
    page.styles = &["project"];
    room.wrap(page).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(suffix: &str) -> Query {
        Query::parse(&format!("/list/17{suffix}").parse().unwrap())
    }

    #[test]
    fn switching_renderers_preserves_cart_filter_and_trip() {
        let cart = query("?mode=shop&remaining=1&travel=dc&excluded-worlds=1%2C2");
        let classic = query(&view_url(&cart, true));
        assert_eq!(classic.get("full"), "1");
        assert_eq!(classic.get("hide-acquired"), "true");
        assert_eq!(classic.get("buy"), "");
        assert_eq!(query(&view_url(&classic, false)).0, cart.0);

        let trip = query("?mode=routes&travel=dc");
        let planner = query(&view_url(&trip, true));
        assert_eq!(planner.get("buy"), "true");
        let back = query(&view_url(&planner, false));
        assert_eq!(project::mode(&back), Some("routes"));
        assert_eq!(back.0, trip.0);
        assert_eq!(
            query(&view_url(&query("?mode=optimize"), true)).get("mode"),
            "craft"
        );
    }
}
