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
    view::{ViewExt, view},
};
use travel::{Travel, travel_controls, travel_fields};
use ultros_api_types::{
    ActiveListing,
    list::{ListItem, ListPermission, ListWithPermission},
};
use ultros_app::craft_project::{CraftDataSource, XivCraftDataSource};
use ultros_calc::list_estimate::{CartEstimate, LineRequest, estimate_cart_with_shops};

fn target_gap(unit: i64, target: i64) -> String {
    let gap = unit.abs_diff(target);
    match unit.cmp(&target) {
        std::cmp::Ordering::Less => format!("{} under target", gil(gap)),
        std::cmp::Ordering::Greater => format!("{} over target", gil(gap)),
        std::cmp::Ordering::Equal => "At target".into(),
    }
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
    if term.len() > 320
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
    let remaining_only = q.get("remaining") == "1";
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
    let item_query = item_exclusions.replacen('&', "?", 1);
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
    let mut rows = items.into_iter().zip(cart.lines).collect::<Vec<_>>();
    rows.sort_by_key(|(item, line)| (line.remaining == 0, item_name(item.item_id), item.hq));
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
    } else {
        if remaining_only {
            rows.retain(|(_, line)| line.remaining > 0);
        }
        if !find.is_empty() {
            let needle = find.to_lowercase();
            rows.retain(|(item, _)| {
                item.item_id.to_string().contains(&needle)
                    || item_name(item.item_id).to_lowercase().contains(&needle)
            });
        }
    }
    let count = rows.len();
    let page = q.page(count, 50);
    let cx = &Cx::new();
    let content = view! {
        <section id="tc-shopping" data-list=(id) data-review=(q.get("review")) data-trip=(carry)>
            <div class="tc-title">
                <div class="tc-shop-name">
                    <div><a href="/list">"← Lists"</a><h1>(&entry.list.name)</h1><span class="tc-dim">(name)" · "(access(&entry))" · Account list"</span></div>
                    if count>0 {
                        <a class="tc-to-items" href="#tc-shopping-rows"><span class="tc-sr">"Jump to "</span>(gil(count as u64))(if count==1 {" item"} else {" items"})<span aria-hidden="true">"↓"</span></a>
                    }
                </div>
                <nav class="tc-controls tc-shop-tools" aria-label="List tools">
                    <a href=(format!("/alerts?tab=new&kind=list&list={id}")) aria-label="List alerts">"Alerts"</a>
                    if entry.permission==ListPermission::Owner && editable {
                        <a class="tc-view-button" href=(format!("/list/{id}?share=1"))>"Share"<span class="tc-sr">" list"</span></a>
                        if total>0 {
                            <button id="tc-copy-start" type="button" class="tc-view-button" aria-haspopup="dialog" hidden="hidden" aria-label="Offline options">"Offline"</button>
                        }
                    }
                    <a class="tc-view-button" href=(format!("/list/{id}?full=1{carry}")) aria-label="Full editor ↗">"Editor ↗"</a>
                </nav>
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
            <nav class="tc-tabs" aria-label="List workspace">
                <a href=(format!("?mode=build{carry}"))>"Build"</a>
                <a href=(format!("?mode=craft{carry}"))>"Craft" if let Some(p)=craft{" · "(p.targets.len())}</a>
                <a href=(format!("?mode=shop{carry}")) aria-current="true">"Shop"</a>
                <a href=(format!("?mode=activity{carry}"))>"Activity"</a>
            </nav>
            travel_controls(site:site,trip:trip,market:name)
            if !response.is_empty(){<p role="status" class="tc-note">(response)</p>}
            if craft.is_some(){<p class="tc-dim">"Shopping quantities include recipe materials and manual orders. "<a href=(format!("?mode=build{carry}"))>"Edit recipe targets"</a></p>}
            if total>0 {
                <dl class="tc-stats">
                    <div><dt>"Acquired"</dt><dd>(gil(required-remaining))" / "(gil(required))</dd></div>
                    <div><dt>"To buy"<span class="tc-sr">" (units)"</span></dt><dd>(gil(remaining))</dd></div>
                    <div><dt>(if missing>0 {"Partial estimate"}else{"Estimate"})<span class="tc-sr">" (gil)"</span></dt>
                        if missing>0 && missing==remaining { <dd>"No supply"</dd> }
                        else { <dd class="tc-gil">(if cart.saturated{"≥ "}else{""})(gil(cart.total))</dd> }
                    </div>
                    <div><dt>"Unpriced"<span class="tc-sr">" units"</span></dt><dd>(gil(missing))</dd></div>
                </dl>
                <div class="tc-estimate-tools">
                    if remaining>0 {
                        <div class="tc-route-link">
                            <a class="tc-view-button" href=(format!("?mode=routes{carry}"))>"Compare trips →"<span>"Whole stacks"</span></a>
                        </div>
                    }
                    <details class="tc-jobs tc-itinerary">
                        <summary>
                            if !worlds.is_empty() || shop_units>0 {
                                if !worlds.is_empty() {
                                    "By world · "(worlds.len()) if shop_units>0{" + NPC"}
                                }else{"NPC shops"}
                                <span>"Before tax"</span>
                            }else{"How estimates work"}
                        </summary>
                        <p class="tc-dim">"Estimate covers available units before tax. Whole stacks can cost more. "
                            if vendors{<a href=(format!("?mode=build{carry}#tc-project-options"))>"NPC shops included"</a>" for normal quality when cheaper or tied."}
                            else{"Use Plan stacks to check a purchase."}
                        </p>
                        if !worlds.is_empty() || shop_units>0 {
                            <div class="tc-scroll"><table>
                                <thead><tr><th>"World"</th><th>"Units"</th><th>"Estimate"</th></tr></thead>
                                <tbody>
                                    if shop_units>0{<tr><th>"NPC shops"</th><td>(gil(shop_units))</td><td class="tc-gil">(gil(shop_total))</td></tr>}
                                    for world in &worlds {
                                        <tr><th>(site.world(world.world_id))</th><td>(gil(world.units))</td><td class="tc-gil">(gil(world.total))</td></tr>
                                    }
                                </tbody>
                            </table></div>
                        }
                    </details>
                </div>
            }
            <div class="tc-title tc-shopping-bar">
                if editable {
                    <form class="tc-controls" method="get" action="#tc-item-matches" role="search" aria-label="Add a shopping list item">
                        travel_fields(trip:trip)
                        if remaining_only {<input type="hidden" name="remaining" value="1">}
                        <label>"Add an item"<input type="search" value=(term) name="q" maxlength="160" placeholder="Item name"></label>
                        <button aria-label="Find items">"Find"</button>
                    </form>
                    <button type="button" id="tc-import-start" class="tc-view-button" hidden="hidden" aria-haspopup="dialog" aria-label="Import items">"Import"</button>
                }
                if count>0 && batch.is_some(){
                    <button type="button" id="tc-select-rows" class="tc-view-button" hidden="hidden" aria-expanded="false" aria-controls="tc-multi" aria-label="Select items">"Select"</button>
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
                    <nav class="tc-tabs" aria-label="Shopping list rows">
                        <a href=(q.url(&[("page",""),("remaining","")])) aria-current=((!remaining_only).to_string())>"All · "(total)</a>
                        <a href=(q.url(&[("page",""),("remaining","1")])) aria-current=(remaining_only.to_string())>"Still needed"</a>
                    </nav>
                }
            </div>
            if editable && !term.is_empty() {
                <section id="tc-item-matches" aria-label="Item matches">
                    <div class="tc-title"><h2>"Matches for “"(term)"”"</h2><a href=(q.url(&[("q","")]))>"Clear search"</a></div>
                    if matches.is_empty() {<p class="tc-note">"No matching items."</p>}
                    else {
                        <div class="tc-scroll"><table><tbody>
                            for found in matches {
                                <tr>
                                    <th scope="row" data-list-item=(found) data-list-quality=(list_quality(found,None))>
                                        <a href=(format!("/item/{name}/{found}{item_query}"))><img src=(icon(found)) alt="" loading="lazy">(item_name(found))</a>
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
                    (if count==0 {"No matching items.".to_owned()} else {format!("{} of {} rows. Totals cover the whole list.",gil(count as u64),gil(total as u64))})
                    <a href=(q.url(&[("find",""),("page","")]))>"Clear filter"</a>
                </p>
            } else if count==0 {
                <p class="tc-note">(if total>0 {"Everything on the list is acquired."} else if editable {"Search for items, import a shopping list or add a recipe in Build."} else {"No items saved online."})</p>
            }
            if count>0 {
                if let Some(p) = batch {
                    <form class="tc-controls" id="tc-multi" method="post" action=(format!("/market-beta/list/{id}/project")) hidden="hidden">
                        <input type="hidden" name="viewer" value=(user.id)>
                            travel_fields(trip:trip)
                        <input type="hidden" name="version" value=(&p.version)>
                        <input type="hidden" name="mode" value="shop">
                        <input type="hidden" name="action" value="batch">
                        <input type="hidden" name="selected" value="">
                        if remaining_only { <input type="hidden" name="filter" value="remaining"> }
                        <label><input type="checkbox" id="tc-select-page">"This page"</label>
                        <output aria-live="polite">"0 selected"</output>
                        <select name="operation" aria-label="Action for selected items">
                            <option value="done">"Mark acquired"</option>
                            <option value="clear">"Reset acquired"</option>
                            if craft.is_none(){
                                <option value="hq">"Require HQ"</option>
                                <option value="nq">"Require NQ"</option>
                                <option value="either">"Allow either quality"</option>
                                <option value="remove">"Remove items"</option>
                            }
                        </select>
                        <button type="button" id="tc-multi-review" disabled="disabled">"Review"</button>
                        <button type="button" class="tc-view-button" id="tc-multi-cancel">"Cancel"</button>
                        <dialog id="tc-multi-confirm" aria-labelledby="tc-multi-title">
                            <h2 id="tc-multi-title">"Review selection"</h2>
                            <p></p><ul></ul>
                            <div class="tc-actions">
                                <button type="button" id="tc-multi-back" autofocus="autofocus">"Go back"</button>
                                <button type="submit">"Apply"</button>
                            </div>
                        </dialog>
                    </form>
                }
                <div class="tc-scroll" id="tc-shopping-rows" tabindex="-1" role="region" aria-label="Shopping items"><table class="tc-compact tc-shopping-items"><thead>
                    <tr><th>"Item"</th><th>"Quality"</th><th>"Acquired"</th><th>"Need"</th><th>"Buy on"</th><th>"From"</th><th>"Estimate"</th></tr>
                </thead><tbody>
                    for (item,line) in rows.into_iter().skip((page-1)*50).take(50) {
                        <tr id=(format!("tc-line-{}",item.id)) data-can-hq=((list_quality(item.item_id,None)!="plain").to_string())><th><a href=(format!("/item/{name}/{}{item_query}",item.item_id))><img src=(icon(item.item_id)) alt="" loading="lazy">(item_name(item.item_id))</a>
                            if let Some(target)=item.target_price {
                                <small class="tc-target">
                                    if (1..=i64::from(i32::MAX)).contains(&target) {
                                        <a class="tc-target-chart"
                                            href=(format!("/item/{name}/{}?view=overlay&goal={target}{}{item_exclusions}#market-history",item.item_id,match item.hq{Some(true)=>"&quality=hq",Some(false)=>"&quality=nq",None=>""}))>
                                            "Target "<span class="tc-gil">(gil(target))</span><span class="tc-sr">" gil · "</span><span>"History →"<span class="tc-sr">" for "(item_name(item.item_id))</span></span>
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
                                            <label>"Manual units"<input name="count" type="number" required="required" min="0" max="2147483647" value=(manual.need)></label>
                                            <label>"Target price"<input name="price" type="number" min="1" max="2147483647" value=(manual.target.map(|n|n.to_string()).unwrap_or_default())></label>
                                            <small>"Set manual units to zero to remove this order. Recipe needs and purchases stay intact."</small>
                                            <button type="submit">"Save order"</button>
                                        </form>
                                    </details>
                                }
                            }
                            <div class="tc-row-actions">
                            if line.shop.is_some(){
                                <a class="tc-plan" href=(format!("/item/{name}/{}?view=sources#tc-vendors",item.item_id))>"Shop locations →"</a>
                            }
                            if (1..=9999).contains(&(line.remaining-line.shop.map_or(0,|s|s.units))) {
                                <a class="tc-plan" href=(format!("/item/{name}/{}?view=basket&need={}&quality={}{item_exclusions}#bulk-basket",item.item_id,line.remaining-line.shop.map_or(0,|s|s.units), match item.hq {Some(true)=>"hq",Some(false)=>"nq",None=>""}))>"Plan stacks →"</a>
                            }
                            if editable && craft.is_none() && item.quantity.unwrap_or(1)>0 && item.target_price.is_none_or(|p|(1..=i64::from(i32::MAX)).contains(&p)) {
                                <button type="button" class="tc-view-button tc-edit-row" hidden="hidden" aria-haspopup="dialog"
                                    aria-label=(format!("Edit {}",item_name(item.item_id))) data-row=(item.id)
                                    data-version=(crate::web::list_row::version(&item))
                                    data-item=(item.item_id) data-quality=(list_quality(item.item_id,item.hq))
                                    data-need=(item.quantity.unwrap_or(1)) data-have=(item.acquired.unwrap_or_default())
                                    data-target=(item.target_price.map(|p|p.to_string()).unwrap_or_default())>"Edit"</button>
                            }
                            </div>
                        </th>
                        <td data-column="Quality">(item.hq.map(quality).unwrap_or("Any"))</td><td data-column="Acquired">
                            <span>(line.requested-line.remaining)" / "(line.requested)</span>
                            if let Some(p)=craft.filter(|_|editable){
                                <form class="tc-controls tc-doc-progress" method="post" action=(format!("/market-beta/list/{id}/project"))
                                    data-row=(item.id) data-quality=(item.hq.map(quality).unwrap_or("")) data-item=(item.item_id)>
                                    <input type="hidden" name="viewer" value=(user.id)>
                                        travel_fields(trip:trip)
                                    <input type="hidden" name="version" value=(&p.version)>
                                    <input type="hidden" name="action" value="progress">
                                    <input type="hidden" name="row" value=(item.id)>
                                    <input type="hidden" name="mode" value="shop">
                                    <input type="number" name="complete" aria-label=(format!("Acquired {}",item_name(item.item_id))) value=(line.requested-line.remaining) min="0" max=(line.requested) required="required">
                                    <button type="submit" aria-label=(format!("Save progress for {}",item_name(item.item_id)))>"Save"</button><output></output>
                                </form>
                            }else if editable && item.acquired.unwrap_or(0)==line.requested-line.remaining && line.requested==item.quantity.unwrap_or(1) {
                                <form class="tc-controls tc-write tc-progress" hidden="hidden" data-row=(item.id) data-quality=(item.hq.map(quality).unwrap_or("")) data-item=(item.item_id)>
                                    <input aria-label=(format!("Acquired {}",item_name(item.item_id))) type="number" required="required" min="0" max=(line.requested) value=(line.requested-line.remaining)>
                                    <span>" / "(line.requested)</span>
                                    <button aria-label=(format!("Save progress for {}",item_name(item.item_id)))>"Save"</button><output></output>
                                </form>
                            }
                        </td><td data-column="Need">(line.remaining)</td>
                        <td data-column="Buy on">
                            if let Some(first)=line.allocations.first() {
                                (site.world(first.world_id))
                                if line.allocations.iter().any(|a|a.world_id!=first.world_id) {" + more"}
                            } else if line.shop.is_none(){"—"}
                            if let Some(shop)=line.shop{
                                <div class="tc-shop-line">"NPC · "(gil(shop.units))" × "<span class="tc-gil">(gil(shop.price_per_unit))</span></div>
                            }
                        </td>
                        <td data-column="From">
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
                            if line.remaining==0 { "Done" }
                            else if line.priced_units==0 { "No supply" }
                            else {
                                <span class="tc-gil">(gil(line.total))</span>
                                if line.unpriced_units>0 { <small class="tc-dim">" · "(line.unpriced_units)" short"</small> }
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
                <dialog id="tc-adjust" aria-labelledby="tc-adjust-title">
                    <div class="tc-title">
                        <h2 id="tc-adjust-title">"Edit list item"</h2>
                        <form method="dialog"><button class="tc-view-button">"Close"</button></form>
                    </div>
                    <form class="tc-controls" id="tc-adjust-form">
                        <label>"Quantity"<input type="number" name="quantity" min="1" max="2147483647" required="required"></label>
                        <label>"Acquired"<input type="number" name="acquired" min="0" required="required"></label>
                        <label>"Quality"<select name="quality"><option value="">"Any"</option><option value="nq">"NQ"</option><option value="hq">"HQ"</option></select></label>
                        <label>"Target price (gil)"<input type="number" name="target" min="1" max="2147483647" placeholder="No target"></label>
                        <button type="submit">"Save changes"</button>
                        <button type="button" id="tc-remove-row">"Remove item"</button>
                    </form>
                    <div id="tc-confirm-remove" hidden="hidden">
                        <p>"Remove this row and its progress from the list?"</p>
                        <button type="button" class="tc-view-button">"Keep item"</button>
                        <button type="button" class="tc-view-button tc-loss">"Yes, remove"</button>
                    </div>
                    <p role="status" id="tc-adjust-status"></p>
                    <a href=(format!("?mode=build{carry}"))>"Manage crafting projects →"</a>
                </dialog>
            }
        </section>
    }.single().await.ok()?.render(cx);
    let mut page = site.page(
        "Shopping list".into(),
        "Review shopping progress and market prices.".into(),
        content,
    );
    page.styles = &["project"];
    room.wrap(page).await
}
