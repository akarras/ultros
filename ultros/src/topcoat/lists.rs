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
use ultros_app::i18n::{Locale, td_string};
use ultros_calc::list_estimate::{
    CartEstimate, LineEstimate, LineRequest, estimate_cart_with_shops,
};

pub(super) fn request_locale(uri: &Uri, headers: &HeaderMap) -> Locale {
    let q = Query::parse(uri);
    if !q.get("lang").is_empty() {
        return i18n::resolve_locale(&q, headers, "");
    }
    let referer_q = headers
        .get(header::REFERER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<Uri>().ok())
        .map(|u| Query::parse(&u));
    i18n::resolve_locale(referer_q.as_ref().unwrap_or(&q), headers, "")
}

fn target_gap_in(locale: Locale, unit: i64, target: i64) -> String {
    let gap = unit.abs_diff(target);
    if locale == Locale::en {
        return match unit.cmp(&target) {
            std::cmp::Ordering::Less => format!("{} under target", i18n::gil_in(locale, gap)),
            std::cmp::Ordering::Greater => format!("{} over target", i18n::gil_in(locale, gap)),
            std::cmp::Ordering::Equal => "At target".into(),
        };
    }
    match unit.cmp(&target) {
        std::cmp::Ordering::Less => {
            td_string!(
                locale,
                craft_summary_save_gil,
                gil = i18n::gil_in(locale, gap)
            )
        }
        std::cmp::Ordering::Greater => {
            td_string!(
                locale,
                craft_summary_more_gil,
                gil = i18n::gil_in(locale, gap)
            )
        }
        std::cmp::Ordering::Equal => td_string!(locale, related_recipe_target_chip).into(),
    }
}

/// Worlds with a cell of their own in the summary. The rest share one.
const STOPS: usize = 7;

fn units_in(locale: Locale, count: i64) -> String {
    if locale == Locale::en {
        return format!(
            "{} {}",
            i18n::gil_in(locale, count),
            if count == 1 { "unit" } else { "units" }
        );
    }
    format!(
        "{} {}",
        i18n::gil_in(locale, count),
        td_string!(locale, a11y_units)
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
    item.quantity.unwrap_or(1) > 0 && item.target_price.is_none_or(|price| price >= 0)
}

type Book = BTreeMap<i32, Vec<ActiveListing>>;

fn pending_item_ids(items: &[ListItem]) -> Vec<i32> {
    let mut pending = items
        .iter()
        .map(LineRequest::from)
        .filter(|row| row.remaining() > 0)
        .map(|row| row.item_id)
        .collect::<Vec<_>>();
    pending.sort_unstable();
    pending.dedup();
    pending
}

async fn offers(state: &WebState, items: &[ListItem], world_ids: &[i32]) -> Option<Book> {
    let pending = pending_item_ids(items);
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

fn access_in(locale: Locale, entry: &ListWithPermission) -> &'static str {
    if locale == Locale::en {
        return access(entry);
    }
    match entry.permission {
        ListPermission::Owner => td_string!(locale, groups_owner),
        ListPermission::Write => td_string!(locale, permission_write),
        ListPermission::Read => td_string!(locale, permission_read),
        ListPermission::None => td_string!(locale, none),
    }
}

/// Classic's Shop plans whole stacks. Old Topcoat cart links also used
/// buy=true with a cart-only filter, which must still open the editable rows.
fn trip_requested(q: &Query) -> bool {
    q.get("mode") == "routes"
        || (q.get("buy") == "true"
            && ["remaining", "find", "q", "review"]
                .iter()
                .all(|key| q.get(key).is_empty()))
}

fn remaining_only(q: &Query) -> bool {
    if !q.get("review").is_empty() {
        return false;
    }
    match q.get("remaining") {
        "" => matches!(q.get("hide-acquired"), "true" | "1"),
        value => value == "1",
    }
}

/// Once an old buy link resolves to the cart, clearing its last filter
/// must not turn the same link into a request for trip planning.
fn cart_query(q: &Query) -> Query {
    let mut cart = q.clone();
    if matches!(q.get("buy"), "true" | "1") {
        cart.0.remove("buy");
        cart.0.remove("mode");
    }
    if !q.get("review").is_empty() {
        cart.0.remove("hide-acquired");
    }
    cart
}

fn cart_filter_url(q: &Query, remaining: bool) -> String {
    q.url(&[
        ("page", ""),
        ("buy", ""),
        ("hide-acquired", ""),
        ("remaining", if remaining { "1" } else { "" }),
    ])
}

/// Keep the same task and travel limits when the toolbar switches renderers.
pub(super) fn view_url(q: &Query, classic: bool) -> String {
    let trip = trip_requested(q);
    let mode = match (classic, trip, q.get("mode")) {
        (_, false, _) if matches!(q.get("buy"), "true" | "1") => "shop",
        (true, false, "optimize") => "craft",
        (false, true, _) => "routes",
        (_, _, mode) => mode,
    };
    let remaining = remaining_only(q);
    q.url(&[
        ("full", if classic { "1" } else { "" }),
        ("buy", if classic && trip { "true" } else { "" }),
        ("mode", mode),
        (
            "hide-acquired",
            if classic && remaining { "true" } else { "" },
        ),
        ("remaining", if !classic && remaining { "1" } else { "" }),
    ])
}

fn cart_sort(raw: &str) -> &str {
    match raw {
        "remaining" => "need",
        "need" | "total" | "world" => raw,
        _ if raw.parse::<ultros_app::CartSort>().is_ok() => raw,
        _ => "",
    }
}

fn order_rows(
    rows: &mut [(ListItem, LineEstimate)],
    sort: &str,
    manual: Option<&[ultros_list_doc::RowSnapshot]>,
    name: impl Fn(i32) -> &'static str,
    world: impl Fn(i32) -> String,
) {
    // Hydrated Classic breaks ties by the document's item and quality key.
    // The projected database id is still needed for every write and link.
    let editor_id = |item: &ListItem| {
        ultros_list_doc::editor::row_id(&ultros_list_doc::RowKey::new(item.item_id, item.hq))
            .unwrap_or(item.id)
    };
    // A craft project can combine a manual order with recipe demand. Match
    // the quantity editor and leave solely derived ingredients at the end.
    if let Some(orders) = manual
        && matches!(sort, "acquired" | "acquired-desc")
    {
        let quantities: BTreeMap<_, _> = orders
            .iter()
            .filter(|r| r.need > 0)
            .map(|r| (r.key, r.need))
            .collect();
        rows.sort_by_key(|(item, _)| {
            let key = ultros_list_doc::RowKey::new(item.item_id, item.hq);
            let quantity = quantities
                .get(&key)
                .map(|&n| if sort == "acquired-desc" { -n } else { n });
            (quantity.is_none(), quantity, editor_id(item))
        });
        return;
    }
    if let Ok(spec) = sort.parse::<ultros_app::CartSort>() {
        let editor_row = |item: &ListItem| ListItem {
            id: editor_id(item),
            ..*item
        };
        rows.sort_by(|(a, first), (b, second)| {
            ultros_app::compare_cart_rows(
                spec,
                (&editor_row(a), Some(first)),
                (&editor_row(b), Some(second)),
                |id| Some(name(id)),
            )
        });
        return;
    }
    match sort {
        "total" => rows.sort_by_key(|(item, line)| {
            (
                line.remaining == 0,
                std::cmp::Reverse(line.total),
                name(item.item_id),
            )
        }),
        "need" => rows.sort_by_key(|(item, line)| {
            (
                line.remaining == 0,
                std::cmp::Reverse(line.remaining),
                name(item.item_id),
            )
        }),
        "world" => rows.sort_by_key(|(item, line)| {
            let place = line
                .allocations
                .first()
                .map(|a| world(a.world_id))
                .unwrap_or_default();
            (line.remaining == 0, place, name(item.item_id))
        }),
        _ => rows.sort_by_key(|(item, line)| (line.remaining == 0, name(item.item_id), item.hq)),
    }
}

#[component]
async fn list_tools(
    cx: &Cx,
    id: i32,
    trip: &Travel,
    owner: bool,
    offline: bool,
    locale: Locale,
) -> ::topcoat::Result<impl View> {
    let nav_aria = if locale == Locale::en {
        "List tools"
    } else {
        td_string!(locale, list_view_list_options)
    };
    let alerts_aria = if locale == Locale::en {
        "List alerts"
    } else {
        td_string!(locale, alerts)
    };
    let alerts_label = if locale == Locale::en {
        "Alerts"
    } else {
        td_string!(locale, alerts)
    };
    let share_label = if locale == Locale::en {
        "Share"
    } else {
        td_string!(locale, lists_share_list)
    };
    let offline_label = if locale == Locale::en {
        "Offline"
    } else {
        td_string!(locale, list_view_live_status_offline)
    };
    let settings_aria = if locale == Locale::en {
        "Settings for list name and market"
    } else {
        td_string!(locale, list_view_settings_tooltip)
    };
    let settings_label = if locale == Locale::en {
        "Settings"
    } else {
        td_string!(locale, list_view_settings)
    };
    Ok(view! {
        <nav class="tc-controls tc-shop-tools" aria-label=(nav_aria)>
            <a href=(trip.nav(format!("/alerts?tab=new&kind=list&list={id}"))) aria-label=(alerts_aria)>(alerts_label)</a>
            if owner {
                <a class="tc-view-button" href=(trip.nav(format!("/list/{id}?share=1")))>(share_label)if locale == Locale::en {<span class="tc-sr">" list"</span>}</a>
                if offline {
                    <button id="tc-copy-start" type="button" class="tc-view-button" aria-haspopup="dialog" hidden="hidden" aria-label=(if locale == Locale::en { "Offline options" } else { offline_label })>(offline_label)</button>
                }
                <a class="tc-view-button" href=(format!("/list/{id}?mode=build{}#tc-list-settings",trip.link_suffix()))
                    aria-label=(settings_aria)>(settings_label)</a>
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
    let locale = site.locale;
    let nav_aria = if locale == Locale::en {
        "List workspace"
    } else {
        td_string!(locale, lists_workspace_mode)
    };
    let tab_shop = if locale == Locale::en {
        "Shop"
    } else {
        td_string!(locale, lists_workspace_shop)
    };
    let tab_recipes = if locale == Locale::en {
        "Recipes"
    } else {
        td_string!(locale, lists_workspace_composer_recipes)
    };
    let tab_craft = if locale == Locale::en {
        "Craft"
    } else {
        td_string!(locale, lists_workspace_craft)
    };
    let tab_activity = if locale == Locale::en {
        "Activity"
    } else {
        td_string!(locale, list_view_activity_heading)
    };
    let sr_targets = if locale == Locale::en {
        " recipe targets"
    } else {
        td_string!(locale, craft_targets_heading)
    };
    Ok(view! {
        <div class="tc-list-sections">
            <nav class="tc-tabs" aria-label=(nav_aria)>
                for (key,label) in [("shop",tab_shop),("build",tab_recipes),("craft",tab_craft),("activity",tab_activity)]{
                    <a href=(format!("?mode={key}{}",trip.link_suffix())) aria-current=((key==mode).to_string())>
                        (label)
                        if key=="craft" && targets>0 {<span class="tc-goal-count">(targets)<span class="tc-sr">(if locale != Locale::en { " " } else { "" })(sr_targets)</span></span>}
                    </a>
                }
            </nav>
            if mode!="activity"{travel_controls(site:site,trip:trip,market:market)}
        </div>
    })
}

#[component]
async fn cart_view_fields(
    cx: &Cx,
    sort: &str,
    find: &str,
    page: usize,
    term: &str,
    review: &str,
) -> ::topcoat::Result<impl View> {
    Ok(view! {
        if !sort.is_empty() {<input type="hidden" name="sort" value=(sort)>}
        if !find.is_empty() {<input type="hidden" name="find" value=(find)>}
        if page>1 {<input type="hidden" name="page" value=(page)>}
        if !term.is_empty() {<input type="hidden" name="q" value=(term)>}
        if !review.is_empty() {<input type="hidden" name="review" value=(review)>}
    })
}

// Keep recipe and manual counts visually identical. Their forms still
// submit through separate, version-checked paths.
#[component]
async fn progress_fields(
    cx: &Cx,
    site: &Site<'_>,
    item: &ListItem,
    requested: i32,
) -> ::topcoat::Result<impl View> {
    let locale = site.locale;
    let name = site.item_name(item.item_id);
    let grade = item
        .hq
        .map(|hq| site.quality(hq))
        .unwrap_or_else(|| td_string!(locale, lists_workspace_any));
    let total = site.gil(requested);
    let acquired_aria = if locale == Locale::en {
        format!("Acquired {name}")
    } else {
        td_string!(
            locale,
            lists_workspace_field_named,
            label = td_string!(locale, list_view_acquired),
            name = name
        )
    };
    let desc_aria = if locale == Locale::en {
        format!("{grade} quality, {total} requested")
    } else {
        format!("{grade} · {total}")
    };
    let save_aria = if locale == Locale::en {
        format!("Save progress for {name}")
    } else {
        td_string!(
            locale,
            lists_workspace_field_named,
            label = td_string!(locale, save),
            name = name
        )
    };
    let save_label = if locale == Locale::en {
        "Save"
    } else {
        td_string!(locale, save)
    };
    Ok(view! {
        <input type="number" inputmode="numeric" name="complete"
            aria-label=(acquired_aria) aria-description=(desc_aria)
            value=(item.acquired.unwrap_or_default()) data-requested=(requested)
            min="0" max="2147483647" required="required">
        <span>" / "(total)</span>
        <button type="submit" aria-label=(save_aria)>(save_label)</button>
        <output></output>
    })
}

#[component]
async fn adjust_item(cx: &Cx, carry: &str, locale: Locale) -> ::topcoat::Result<impl View> {
    let mode = signal(cx, || "edit".to_owned());
    let can_hq = signal(cx, || false);
    let dialog_title = if locale == Locale::en {
        "Edit list item"
    } else {
        td_string!(locale, list_item_row_edit_item_aria)
    };
    let close_label = if locale == Locale::en {
        "Close"
    } else {
        td_string!(locale, close)
    };
    let qty_label = if locale == Locale::en {
        "Quantity"
    } else {
        td_string!(locale, list_view_quantity)
    };
    let acquired_label = if locale == Locale::en {
        "Acquired"
    } else {
        td_string!(locale, list_view_acquired)
    };
    let quality_label = if locale == Locale::en {
        "Quality"
    } else {
        td_string!(locale, lists_workspace_quality)
    };
    let any_label = if locale == Locale::en {
        "Any"
    } else {
        td_string!(locale, lists_workspace_any)
    };
    let nq_label = td_string!(locale, lists_workspace_nq);
    let hq_label = td_string!(locale, lists_workspace_hq);
    let target_label = if locale == Locale::en {
        "Target price (gil)"
    } else {
        td_string!(locale, list_item_row_target_price_label)
    };
    let no_target_placeholder = if locale == Locale::en {
        "No target"
    } else {
        td_string!(locale, none)
    };
    let save_changes = if locale == Locale::en {
        "Save changes"
    } else {
        td_string!(locale, save)
    };
    let remove_item = if locale == Locale::en {
        "Remove item"
    } else {
        td_string!(locale, list_item_row_delete_aria)
    };
    let confirm_remove_msg = if locale == Locale::en {
        "Remove this row and its progress from the list?"
    } else {
        td_string!(locale, list_item_row_delete_aria)
    };
    let keep_item = if locale == Locale::en {
        "Keep item"
    } else {
        td_string!(locale, cancel)
    };
    let yes_remove = if locale == Locale::en {
        "Yes, remove"
    } else {
        td_string!(locale, lists_workspace_remove)
    };
    let manage_projects = if locale == Locale::en {
        "Manage crafting projects →"
    } else {
        td_string!(locale, craft_targets_open_plan)
    };
    Ok(view! {
        <dialog id="tc-adjust" aria-labelledby="tc-adjust-title"
            @edit=$(|_e| mode.set("edit".to_owned()))
            @quality=$(|e: Event| can_hq.set(e.data=="true"))
            @saving=$(|_e| mode.set("saving".to_owned()))>
            <div class="tc-title">
                <h2 id="tc-adjust-title">(dialog_title)</h2>
                <form method="dialog"><button class="tc-view-button">(close_label)</button></form>
            </div>
            <form class="tc-controls" id="tc-adjust-form" :hidden=$(mode.get()!="edit")>
                <label>(qty_label)<input type="number" name="quantity" min="1" max="2147483647" required="required"></label>
                <label>(acquired_label)<input type="number" name="acquired" min="0" max="2147483647" required="required"></label>
                <label>(quality_label)<select name="quality"><option value="">(any_label)</option><option value="nq">(nq_label)</option><option value="hq" :disabled=$(!can_hq.get()) :hidden=$(!can_hq.get())>(hq_label)</option></select></label>
                <label>(target_label)<input type="number" name="target" min="0" max=(i64::MAX) placeholder=(no_target_placeholder) data-invalid=(td_string!(locale, cart_price_invalid))></label>
                <button type="submit">(save_changes)</button>
                <button type="button" id="tc-remove-row" @click=$(|_e| mode.set("confirm".to_owned()))>(remove_item)</button>
            </form>
            <div id="tc-confirm-remove" :hidden=$(mode.get()!="confirm")>
                <p>(confirm_remove_msg)</p>
                <button type="button" class="tc-view-button" @click=$(|_e| mode.set("edit".to_owned()))>(keep_item)</button>
                <button type="button" class="tc-view-button tc-loss">(yes_remove)</button>
            </div>
            <p role="status" id="tc-adjust-status"></p>
            <a href=(format!("?mode=build{carry}"))>(manage_projects)</a>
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
        // The item search can also submit its query to the recipe search.
        || (!find.is_empty() && !matches!(mode, "shop" | "build"))
        || (mode != "shop" && review.is_some())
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
    )?
    .for_view(q);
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
    let remaining_only = remaining_only(q);
    let sort = cart_sort(q.get("sort"));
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
    let q = &cart_query(q);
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
    let locale = site.locale;
    let trip = &trip;
    let carry = trip.link_suffix();
    let carry = carry.as_ref();
    let craft = project.as_ref().filter(|p| !p.targets.is_empty());
    let batch = project.as_ref().filter(|_| editable);
    let response = project::status_in(locale, q.get("status"));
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
    let matches = if !editable || term.is_empty() {
        Vec::new()
    } else {
        site.state
            .search_service
            .search_in_locale_blocking(
                ultros_app::social_card::game_language(locale),
                term.to_owned(),
                16,
            )
            .await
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
                || site
                    .item_name(item.item_id)
                    .to_lowercase()
                    .contains(&needle)
                || item_name(item.item_id).to_lowercase().contains(&needle)
        });
    }
    let matched = rows.len();
    // Explicit sorts can interleave completed and outstanding rows.
    let outstanding = rows.iter().filter(|(_, line)| line.remaining > 0).count();
    if remaining_only {
        rows.retain(|(_, line)| line.remaining > 0);
    }
    order_rows(
        &mut rows,
        sort,
        craft.map(|p| p.rows.as_slice()),
        |id| site.item_name(id),
        |id| site.world(id),
    );
    let count = rows.len();
    let page = q.page(count, 50);
    // Static labels captured by reactive `expr!` and `$(...)` blocks.
    let lbl_remove_items: &'static str = if locale == Locale::en {
        "Remove items"
    } else {
        td_string!(locale, cart_delete_selected)
    };
    let lbl_reset_acquired: &'static str = if locale == Locale::en {
        "Reset acquired"
    } else {
        td_string!(locale, cart_bulk_reset_owned)
    };
    let lbl_require_hq: &'static str = if locale == Locale::en {
        "Require HQ"
    } else {
        td_string!(locale, lists_workspace_hq)
    };
    let lbl_require_nq: &'static str = if locale == Locale::en {
        "Require NQ"
    } else {
        td_string!(locale, lists_workspace_nq)
    };
    let lbl_allow_either: &'static str = if locale == Locale::en {
        "Allow either quality"
    } else {
        td_string!(locale, lists_workspace_any_quality)
    };
    let lbl_mark_acquired: &'static str = if locale == Locale::en {
        "Mark acquired"
    } else {
        td_string!(locale, cart_bulk_mark_acquired)
    };
    let lbl_stop_selecting: &'static str = if locale == Locale::en {
        "Stop selecting"
    } else {
        td_string!(locale, cart_clear_selection)
    };
    let lbl_select_items: &'static str = if locale == Locale::en {
        "Select items"
    } else {
        td_string!(locale, lists_workspace_select)
    };
    let lbl_select: &'static str = if locale == Locale::en {
        "Select"
    } else {
        td_string!(locale, lists_workspace_select)
    };
    let lbl_selected_suffix: &'static str = if locale == Locale::en {
        " selected"
    } else {
        " ·"
    };
    let lbl_no_hq_note: &'static str = if locale == Locale::en {
        " · Some items cannot be HQ."
    } else {
        " · NQ"
    };
    let lbl_item_one: &'static str = if locale == Locale::en {
        " item"
    } else {
        td_string!(locale, items)
    };
    let lbl_item_many: &'static str = if locale == Locale::en {
        " items"
    } else {
        td_string!(locale, items)
    };
    let lbl_confirm_done: &'static str = if locale == Locale::en {
        "Set each selected row to the requested amount. Extra purchases are kept."
    } else {
        td_string!(locale, cart_bulk_mark_acquired)
    };
    let lbl_confirm_clear: &'static str = if locale == Locale::en {
        "Reset the purchased amount to zero on each selected row. This affects everyone on the list."
    } else {
        td_string!(locale, cart_reset_progress_confirm)
    };
    let lbl_confirm_remove: &'static str = if locale == Locale::en {
        "Remove these items, including their targets and purchase progress, for everyone on this list."
    } else {
        td_string!(locale, list_view_bulk_delete_confirm_title)
    };
    let lbl_confirm_quality: &'static str = if locale == Locale::en {
        "Update the quality of these items. Matching entries will merge their quantities and purchases."
    } else {
        td_string!(locale, lists_workspace_item_quality)
    };
    let back_lists = if locale == Locale::en {
        "← Lists".to_owned()
    } else {
        format!("← {}", td_string!(locale, lists))
    };
    let account_list = if locale == Locale::en {
        "Account list"
    } else {
        td_string!(locale, online_connected)
    };
    let npc_shops_label = if locale == Locale::en {
        "NPC shops"
    } else {
        td_string!(locale, recipe_breakdown_source_vendor)
    };
    let how_estimated = if locale == Locale::en {
        "How this is estimated"
    } else {
        td_string!(locale, lists_estimate_label)
    };
    let compare_trips = if locale == Locale::en {
        "Compare trips →"
    } else {
        td_string!(locale, craft_shop_footer_open)
    };
    let where_to_buy = if locale == Locale::en {
        "Where to buy"
    } else {
        td_string!(locale, lists_estimate_breakdown)
    };
    let add_item_aria = if locale == Locale::en {
        "Add a shopping list item"
    } else {
        td_string!(locale, lists_workspace_add_items_label)
    };
    let add_item_label = if locale == Locale::en {
        "Add an item"
    } else {
        td_string!(locale, lists_workspace_add_item)
    };
    let add_item_placeholder = if locale == Locale::en {
        "Item name"
    } else {
        td_string!(locale, lists_workspace_add_placeholder)
    };
    let find_btn = if locale == Locale::en {
        "Find"
    } else {
        td_string!(locale, search)
    };
    let import_btn = if locale == Locale::en {
        "Import"
    } else {
        td_string!(locale, list_view_tooltip_import_item)
    };
    let filter_list_label = if locale == Locale::en {
        "Filter this list"
    } else {
        td_string!(locale, lists_workspace_filter_label)
    };
    let filter_placeholder = if locale == Locale::en {
        "Name or ID"
    } else {
        td_string!(locale, lists_workspace_filter_placeholder)
    };
    let filter_btn = if locale == Locale::en {
        "Filter"
    } else {
        td_string!(locale, analyzer_add_filter)
    };
    let tab_all_prefix = if locale == Locale::en {
        "All"
    } else {
        td_string!(locale, item_view_quality_all)
    };
    let tab_needed_prefix = if locale == Locale::en {
        "Still needed"
    } else {
        td_string!(locale, list_view_remaining)
    };
    let sort_options = [
        ("", td_string!(locale, list_view_sort_default)),
        ("name", td_string!(locale, cart_sort_name_asc)),
        ("name-desc", td_string!(locale, cart_sort_name_desc)),
        ("acquired", td_string!(locale, cart_sort_qty_asc)),
        ("acquired-desc", td_string!(locale, cart_sort_qty_desc)),
        ("price", td_string!(locale, cart_sort_cost_asc)),
        ("price-desc", td_string!(locale, cart_sort_cost_desc)),
        ("need", tab_needed_prefix),
        ("world", td_string!(locale, world)),
        ("total", td_string!(locale, list_view_sort_price_desc)),
    ];
    let find_recipes_btn = if locale == Locale::en {
        "Find recipes"
    } else {
        td_string!(locale, lists_workspace_search_recipes)
    };
    let clear_search = if locale == Locale::en {
        "Clear search"
    } else {
        td_string!(locale, search_box_clear_tooltip)
    };
    let no_matching_items = if locale == Locale::en {
        "No matching items."
    } else {
        td_string!(locale, lists_workspace_no_items)
    };
    let this_page_label = if locale == Locale::en {
        "This page"
    } else {
        td_string!(locale, cart_select_all_visible)
    };
    let batch_action_aria = if locale == Locale::en {
        "Action for selected items"
    } else {
        td_string!(locale, lists_workspace_actions)
    };
    let review_btn = if locale == Locale::en {
        "Review"
    } else {
        td_string!(locale, lists_shop_confirm_route)
    };
    let cancel_btn = if locale == Locale::en {
        "Cancel"
    } else {
        td_string!(locale, cancel)
    };
    let go_back_btn = if locale == Locale::en {
        "Go back"
    } else {
        td_string!(locale, cancel)
    };
    let col_item = if locale == Locale::en {
        "Item"
    } else {
        td_string!(locale, lists_workspace_item)
    };
    let col_acquired = if locale == Locale::en {
        "Acquired"
    } else {
        td_string!(locale, list_view_acquired)
    };
    let col_to_buy = if locale == Locale::en {
        "To buy"
    } else {
        td_string!(locale, list_view_remaining)
    };
    let col_buy_on = if locale == Locale::en {
        "Buy on"
    } else {
        td_string!(locale, cart_listing_world)
    };
    let col_each = if locale == Locale::en {
        "Each"
    } else {
        td_string!(locale, cart_listing_unit_price)
    };
    let col_estimate = if locale == Locale::en {
        "Estimate"
    } else {
        td_string!(locale, cart_est_cost)
    };
    let col_more = if locale == Locale::en {
        "More"
    } else {
        td_string!(locale, online_more)
    };
    let done_label = if locale == Locale::en {
        "Done"
    } else {
        td_string!(locale, list_view_done)
    };
    let no_supply = if locale == Locale::en {
        "No supply"
    } else {
        td_string!(locale, cart_line_no_listings)
    };
    let shop_locations = if locale == Locale::en {
        "Shop locations"
    } else {
        td_string!(locale, related_vendor_sources_title)
    };
    let plan_stacks = if locale == Locale::en {
        "Plan stacks"
    } else {
        td_string!(locale, bulk_basket_title)
    };
    let edit_item_btn = if locale == Locale::en {
        "Edit item"
    } else {
        td_string!(locale, list_item_row_edit_item_aria)
    };
    let target_word = if locale == Locale::en {
        "Target"
    } else {
        td_string!(locale, related_recipe_target_chip)
    };
    let any_quality_word = td_string!(locale, lists_workspace_any);
    let page_title = if locale == Locale::en {
        "Shopping list"
    } else {
        td_string!(locale, list_shop_shopping_list)
    };
    let page_desc = if locale == Locale::en {
        "Review shopping progress and market prices."
    } else {
        td_string!(locale, list_view_meta_desc)
    };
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
            lbl_remove_items
        } else if operation.get() == "clear" {
            lbl_reset_acquired
        } else if operation.get() == "hq" {
            lbl_require_hq
        } else if operation.get() == "nq" {
            lbl_require_nq
        } else if operation.get() == "either" {
            lbl_allow_either
        } else {
            lbl_mark_acquired
        });
        <section id="tc-shopping" :class=$(if selecting.get() { "tc-selecting" } else { "" }) data-list=(id) data-review=(q.get("review")) data-trip=(&trip.suffix)>
            <div class="tc-title">
                <div class="tc-shop-name">
                    <div><a href=(q.nav("/list"))>(back_lists)</a><h1>(&entry.list.name)</h1><span class="tc-dim">(name)" · "(access_in(locale, &entry))" · "(account_list)</span></div>
                    if count>0 {
                        <a class="tc-to-items" href="#tc-shopping-rows">
                            if locale == Locale::en {
                                <span class="tc-sr">"Jump to "</span>(site.gil(count as u64))(if count==1 {" item"} else {" items"})<span aria-hidden="true">"↓"</span>
                            } else {
                                (site.gil(count as u64))" "(td_string!(locale, items))<span aria-hidden="true">"↓"</span>
                            }
                        </a>
                    }
                </div>
                list_tools(id:id,trip:trip,owner:entry.permission==ListPermission::Owner && editable,offline:total>0,locale:locale)
            </div>
            if total>0 && entry.permission==ListPermission::Owner && editable {
                <dialog id="tc-copy" aria-labelledby="tc-copy-title" data-count=(total)>
                    <h2 id="tc-copy-title">(if locale == Locale::en { "Shop offline" } else { td_string!(locale, list_view_live_status_offline) })</h2>
                    if locale == Locale::en {
                        <p><strong>"Keep this tab open"</strong>" to save counts offline and sync them when you reconnect."</p>
                        <p><strong>"Save a device copy"</strong>" to reopen it offline. It includes "(if total==1 {"one shopping row".to_owned()} else {format!("all {} shopping rows",site.gil(total as u64))})" with confirmed counts and price targets."</p>
                        if craft.is_some() {
                            <p>"Recipe materials become shopping rows. The crafting plan stays online."</p>
                        }
                        if !trip.suffix.is_empty(){<p>"The copy uses the list’s full market. Travel settings stay in this link."</p>}
                        <p class="tc-note">"Anyone using this browser can open the copy. Changes stay on this device. Alerts and sharing stay with the original."</p>
                    } else {
                        <p>(td_string!(locale, guest_workspace_shop_intro))</p>
                        <p class="tc-note">(td_string!(locale, guest_workspace_backup_warning))</p>
                    }
                    <p role="status"></p>
                    <div class="tc-controls">
                        <button type="button" class="tc-view-button" data-cancel="" autofocus="autofocus">(if locale == Locale::en { "Keep this tab" } else { cancel_btn })</button>
                        <button type="button" data-create="">(if locale == Locale::en { "Save device copy" } else { td_string!(locale, guest_workspace_saved) })</button>
                    </div>
                </dialog>
            }
            list_sections(site:site,trip:trip,market:name,mode:"shop",targets:craft.map_or(0,|p|p.targets.len()))
            if !response.is_empty(){<p role="status" class="tc-note">(response)</p>}
            if craft.is_some(){
                <p class="tc-dim">
                    if locale == Locale::en {
                        "Shopping quantities include recipe materials and manual orders. "<a href=(format!("?mode=build{carry}"))>"Edit recipe targets"</a>
                    } else {
                        (td_string!(locale, craft_targets_manual_only_note))" "<a href=(format!("?mode=build{carry}"))>(td_string!(locale, craft_targets_heading))</a>
                    }
                </p>
            }
            if total>0 {
                <div class="tc-verdict tc-cart">
                    <p>
                        if locale == Locale::en {
                            <strong>
                                if remaining==0 {"Everything here is bought"}
                                else if missing==remaining {<span class="tc-cart-left">(site.gil(remaining))</span>" left to buy, none on sale"}
                                else {
                                    <span class="tc-cart-left">(site.gil(remaining))</span>(if cart.saturated {" left to buy for at least "} else {" left to buy for about "})
                                    <span class="tc-gil">(site.gil(cart.total))</span>
                                }
                            </strong>
                            <span class="tc-cart-done">(site.gil(required-remaining))" of "(site.gil(required))</span>" acquired."
                            if missing>0 && missing<remaining {
                                " "<span class="tc-cart-short">(site.gil(missing))</span>(if missing==1 {" has no seller, so the estimate covers the rest."} else {" have no seller, so the estimate covers the rest."})
                            }
                            if stops==1 {
                                " Everything on sale is cheapest "
                                if let Some(world)=worlds.first() {"on "<b class="tc-stop">(site.world(world.world_id))</b>} else {"from "<b class="tc-stop">"NPC shops"</b>}
                                "."
                            }
                        } else {
                            <strong>
                                if remaining==0 {(td_string!(locale, list_summary_all_acquired))}
                                else if missing==remaining {<span class="tc-cart-left">(site.gil(remaining))</span>" · "(td_string!(locale, lists_estimate_none))}
                                else {
                                    <span class="tc-cart-left">(td_string!(locale, list_view_count_remaining, count = site.gil(remaining)))</span>" · "
                                    <span class="tc-gil">(site.gil(cart.total))</span>
                                }
                            </strong>
                            " "<span class="tc-cart-done">(td_string!(locale, craft_shop_footer_summary, acquired = site.gil(required - remaining), needed = site.gil(required)))</span>
                            if missing>0 && missing<remaining {
                                " · "<span class="tc-cart-short">(td_string!(locale, bulk_basket_short_by, count = site.gil(missing)))</span>
                            }
                            if stops==1 {
                                " · "
                                if let Some(world)=worlds.first() {<b class="tc-stop">(site.world(world.world_id))</b>} else {<b class="tc-stop">(npc_shops_label)</b>}
                            }
                        }
                    </p>
                    <details class="tc-jobs tc-itinerary">
                        <summary>(how_estimated)</summary>
                        <p class="tc-dim">
                            if locale == Locale::en {
                                "The cheapest units on sale, before tax. Whole stacks can cost more. "
                                if vendors{<a href=(format!("?mode=build{carry}#tc-project-options"))>"NPC shops included"</a>" for normal quality when cheaper or tied."}
                                else{"Compare trips prices the stacks you would really buy."}
                            } else {
                                (td_string!(locale, lists_estimate_basis))
                                if vendors{" · "<a href=(format!("?mode=build{carry}#tc-project-options"))>(td_string!(locale, craft_summary_include_vendors))</a>}
                            }
                        </p>
                    </details>
                    if remaining>0 {
                        <div class="tc-actions tc-route-link">
                            <a class="tc-view-button" href=(format!("?mode=routes{carry}"))>(compare_trips)</a>
                        </div>
                    }
                    <progress aria-hidden="true" value=(required-remaining) max=(required.max(1))></progress>
                </div>
                if stops>1 {
                    <dl class="tc-stats tc-stops" aria-label=(where_to_buy)>
                        if shop_units>0 {
                            <div><dt>(npc_shops_label)</dt><dd class="tc-gil">(site.gil(shop_total))</dd><dd class="tc-delta">(units_in(locale, shop_units))</dd></div>
                        }
                        for world in worlds.iter().take(STOPS) {
                            <div><dt>(site.world(world.world_id))</dt><dd class="tc-gil">(site.gil(world.total))</dd><dd class="tc-delta">(units_in(locale, world.units))</dd></div>
                        }
                        if worlds.len()>STOPS {
                            <div><dt>(if locale == Locale::en {
                                format!("{} more worlds", site.gil((worlds.len()-STOPS) as u64))
                            } else {
                                td_string!(locale, recipe_planner_route_more_worlds, count = site.gil((worlds.len()-STOPS) as u64))
                            })</dt>
                                <dd class="tc-gil">(site.gil(worlds[STOPS..].iter().map(|w|w.total).sum::<i64>()))</dd>
                                <dd class="tc-delta">(units_in(locale, worlds[STOPS..].iter().map(|w|w.units).sum::<i64>()))</dd></div>
                        }
                    </dl>
                }
            }
            <div class="tc-title tc-shopping-bar">
                if editable {
                    <form class="tc-controls" id="tc-add-search" method="get" action="#tc-item-matches" role="search" aria-label=(add_item_aria)>
                        travel_fields(trip:trip)
                        if remaining_only {<input type="hidden" name="remaining" value="1">}
                        cart_view_fields(sort:sort,find:find,page:page,term:"",review:"")
                        <label>(add_item_label)<input type="search" id="tc-find-item" value=(term) name="q" maxlength="160" placeholder=(add_item_placeholder) required="required"></label>
                        <button aria-label=(if locale == Locale::en { "Find items" } else { find_btn })>(find_btn)</button>
                    </form>
                    <button type="button" id="tc-import-start" class="tc-view-button" hidden="hidden" aria-haspopup="dialog" aria-label=(if locale == Locale::en { "Import items" } else { import_btn })>(import_btn)</button>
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
                        :aria-label=$(if selecting.get() { lbl_stop_selecting } else { lbl_select_items })>
                        $(if selecting.get() { lbl_stop_selecting } else { lbl_select })
                    </button>
                }
                if (total>0 || !find.is_empty()) && review.is_none() {
                    <form class="tc-controls" id="tc-shop-find" method="get" action="#tc-shop-find" role="search" aria-label=(filter_list_label)>
                        travel_fields(trip:trip)
                        if remaining_only {<input type="hidden" name="remaining" value="1">}
                        <label>(filter_list_label)<input type="search" value=(find) name="find" maxlength="160" placeholder=(filter_placeholder)></label>
                        <label>(td_string!(locale, cart_sort_by))<select name="sort">
                            for (value,label) in sort_options {
                                <option value=(value) selected=(sort==value)>(label)</option>
                            }
                        </select></label>
                        <button>(filter_btn)</button>
                    </form>
                }
                if total>0 && review.is_none() {
                    <nav class="tc-tabs" id="tc-row-filter" aria-label=(page_title)>
                        <a href=(format!("{}#tc-row-filter",cart_filter_url(q, false))) aria-current=((!remaining_only).to_string())>(tab_all_prefix)" · "(site.gil(matched as u64))</a>
                        <a href=(format!("{}#tc-row-filter",cart_filter_url(q, true))) aria-current=(remaining_only.to_string())>(tab_needed_prefix)" · "(site.gil(outstanding as u64))</a>
                    </nav>
                }
            </div>
            if editable && !term.is_empty() {
                <section id="tc-item-matches" aria-label=(if locale == Locale::en { "Item matches" } else { td_string!(locale, lists_workspace_catalog_results) })>
                    <div class="tc-title"><h2>(if locale == Locale::en {
                        format!("Items matching “{term}”")
                    } else {
                        format!("{}: “{term}”", td_string!(locale, lists_workspace_catalog_results))
                    })</h2>
                        <div class="tc-controls">
                            <button class="tc-cross-search" type="submit" name="mode" value="build" form="tc-add-search" formaction="#tc-find-recipe">(find_recipes_btn)</button>
                            <a id="tc-clear-item-search" href=(format!("{}#tc-find-item",q.url(&[("q","")])))>(clear_search)</a>
                        </div>
                    </div>
                    if matches.is_empty() {<p class="tc-note">(no_matching_items)</p>}
                    else {
                        <div class="tc-scroll"><table><tbody>
                            for found in matches {
                                <tr>
                                    <th scope="row" data-list-item=(found) data-list-quality=(list_quality(found,None))>
                                        <div class="tc-list-choice"><a href=(q.nav(market_link(found,None)))><img src=(icon(found)) width="28" height="28" alt="" loading="lazy">(site.item_name(found))</a><button (site.add_action(cx, found))></button></div>
                                    </th>
                                </tr>
                            }
                        </tbody></table></div>
                    }
                </section>
            }
            if review.is_some() {
                <p class="tc-note tc-shop-filter" role="status">
                    (if locale == Locale::en {
                        if count == 0 { "This row is no longer on this list." } else { "Reviewing one row. Totals cover the whole list." }
                    } else if count == 0 {
                        td_string!(locale, cart_no_matches)
                    } else {
                        td_string!(locale, lists_estimate_heading)
                    })
                    (if locale != Locale::en { " " } else { "" })<a href=(q.url(&[("review",""),("page","")]))>(if locale == Locale::en { "Show all items" } else { td_string!(locale, cart_clear_filters) })</a>
                </p>
            } else if !find.is_empty() {
                <p class="tc-note tc-shop-filter" role="status">
                    (if locale == Locale::en {
                        if count==0 && matched>0 {"No matching items left to buy. Select All to see acquired items.".to_owned()} else if count==0 {"No matching items.".to_owned()} else {format!("{} of {} rows. Totals cover the whole list.",site.gil(count as u64),site.gil(total as u64))}
                    } else if count == 0 {
                        td_string!(locale, cart_no_matches).to_owned()
                    } else {
                        format!("{} / {}", site.gil(count as u64), site.gil(total as u64))
                    })
                    (if locale != Locale::en { " " } else { "" })<a href=(format!("{}#tc-row-filter",q.url(&[("find",""),("page","")])))>(if locale == Locale::en { "Clear filter" } else { td_string!(locale, grid_filter_clear) })</a>
                </p>
            } else if count==0 {
                <p class="tc-note">
                    if total>0 {(if locale == Locale::en { "Everything on the list is acquired." } else { td_string!(locale, list_summary_all_acquired) })}
                    else if editable {
                        if locale == Locale::en {
                            "Find an item above, import a list or "<a href=(format!("?mode=build{carry}#tc-find-recipe"))>"add a recipe"</a>" to shop for its ingredients."
                        } else {
                            (td_string!(locale, cart_empty))" "<a href=(format!("?mode=build{carry}#tc-find-recipe"))>(td_string!(locale, lists_workspace_add_recipe))</a>
                        }
                    }
                    else {(if locale == Locale::en { "No items saved online." } else { td_string!(locale, list_view_no_items_yet) })}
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
                        cart_view_fields(sort:sort,find:find,page:page,term:term,review:q.get("review"))
                        <input type="hidden" name="action" value="batch">
                        <input type="hidden" name="selected" value="">
                        if remaining_only { <input type="hidden" name="filter" value="remaining"> }
                        <label><input type="checkbox" id="tc-select-page">(this_page_label)</label>
                        <output aria-live="polite">$(selected.get())(lbl_selected_suffix)$(if unavailable { lbl_no_hq_note } else { "" })</output>
                        <select name="operation" aria-label=(batch_action_aria)
                            @change=$(|e: Event| operation.set(e.target.value))>
                            <option value="done">(lbl_mark_acquired)</option>
                            <option value="clear">(lbl_reset_acquired)</option>
                            if craft.is_none(){
                                <option value="hq" :disabled=$(blocked.get())>(lbl_require_hq)</option>
                                <option value="nq">(lbl_require_nq)</option>
                                <option value="either">(lbl_allow_either)</option>
                                <option value="remove">(lbl_remove_items)</option>
                            }
                        </select>
                        <button type="button" id="tc-multi-review" :disabled=$(if unavailable { true } else { selected.get()=="0" })>(review_btn)</button>
                        <button type="button" class="tc-view-button" id="tc-multi-cancel">(cancel_btn)</button>
                        <dialog id="tc-multi-confirm" aria-labelledby="tc-multi-title">
                            <h2 id="tc-multi-title">$(action)" · "$(selected.get())(if locale != Locale::en { " " } else { "" })$(if selected.get()=="1" { lbl_item_one } else { lbl_item_many })</h2>
                            <p>$(if operation.get()=="done" { lbl_confirm_done }
                                else if operation.get()=="clear" { lbl_confirm_clear }
                                else if operation.get()=="remove" { lbl_confirm_remove }
                                else { lbl_confirm_quality })</p><ul></ul>
                            <div class="tc-actions">
                                <button type="button" id="tc-multi-back" autofocus="autofocus">(go_back_btn)</button>
                                <button type="submit" :class=$(if operation.get()=="remove" { "tc-loss" } else { "" })>$(action)</button>
                            </div>
                        </dialog>
                    </form>
                }
                <div class="tc-scroll" id="tc-shopping-rows" tabindex="-1" role="region" aria-label=(page_title)><table class="tc-compact tc-shopping-items"><thead>
                    <tr><th>(col_item)</th><th>(col_acquired)</th><th>(col_to_buy)</th><th>(col_buy_on)</th><th>(col_each)</th><th>(col_estimate)</th><th><span class="tc-sr">(col_more)</span></th></tr>
                </thead><tbody>
                    for (item,line) in rows.into_iter().skip((page-1)*50).take(50) {
                        <tr id=(format!("tc-line-{}",item.id)) class=(if line.remaining==0 {"tc-done"}else{""}) data-can-hq=((list_quality(item.item_id,None)!="plain").to_string())><th scope="row">
                            if batch.is_some() {
                                <label class="tc-line-check"><input type="checkbox" value=(item.id)>
                                    <span class="tc-sr">(lbl_select)" "<span>(site.item_name(item.item_id))" · "(item.hq.map(|hq| site.quality(hq)).unwrap_or(any_quality_word))</span></span>
                                </label>
                            }
                            <div class="tc-list-choice"><a href=(q.nav(market_link(item.item_id,item.hq)))><img src=(icon(item.item_id)) width="28" height="28" alt="" loading="lazy">(site.item_name(item.item_id))</a>if let Some(hq)=item.hq {<span class="tc-grade" data-hq=(if hq{"true"}else{"false"})>(site.quality(hq))</span>}<button (site.copy_action(cx, item.item_id))></button></div>
                            if let Some(target)=item.target_price {
                                <small class="tc-target">
                                    if (1..=i64::from(i32::MAX)).contains(&target) {
                                        <a class="tc-target-chart"
                                            href=(q.nav(format!("/item/{name}/{}?view=overlay&goal={target}{}{item_exclusions}#market-history",item.item_id,match item.hq{Some(true)=>"&quality=hq",Some(false)=>"&quality=nq",None=>""})))>
                                            (target_word)" "<span class="tc-gil">(site.gil(target))</span><span class="tc-sr">(if locale == Locale::en { format!(" gil, price history for {}", site.item_name(item.item_id)) } else { format!(" {} · {}", td_string!(locale, grid_unit_gil), site.item_name(item.item_id)) })</span>
                                        </a>
                                    } else {
                                        (target_word)" "<span class="tc-gil">(site.gil(target))</span>
                                    }
                                </small>
                            }
                            if let Some((p,manual))=craft.and_then(|p|p.rows.iter().find(|r|r.key==ultros_list_doc::RowKey::new(item.item_id,item.hq) && r.need>0).map(|r|(p,r))){
                                <small class="tc-dim">(if locale == Locale::en {
                                    format!("{} manual · {} for crafting", site.gil(manual.need), site.gil((i64::from(line.requested)-manual.need).max(0)))
                                } else {
                                    format!("{} · {} {}", site.gil(manual.need), td_string!(locale, craft_choice_craft), site.gil((i64::from(line.requested)-manual.need).max(0)))
                                })</small>
                                if editable{
                                    <details class="tc-manual">
                                        <summary>(if locale == Locale::en { "Edit manual order" } else { edit_item_btn })</summary>
                                        <form class="tc-controls" action=(format!("/market-beta/list/{id}/project")) method="post">
                                            <input type="hidden" name="viewer" value=(user.id)>
                                            travel_fields(trip:trip)
                                            <input type="hidden" name="version" value=(&p.version)>
                                            <input type="hidden" name="mode" value="shop">
                                            cart_view_fields(sort:sort,find:find,page:page,term:term,review:q.get("review"))
                                            <input type="hidden" name="action" value="manual">
                                            <input type="hidden" name="row" value=(item.id)>
                                            if remaining_only {<input type="hidden" name="filter" value="remaining">}
                                            <label>(if locale == Locale::en { "Manual units" } else { td_string!(locale, list_view_quantity) })<input name="count" type="number" required="required" min="0" max="2147483647" value=(manual.need)></label>
                                            <label>(if locale == Locale::en { "Target price" } else { td_string!(locale, lists_workspace_target_price) })<input name="price" type="number" min="0" max=(i64::MAX) value=(manual.target.map(|n|n.to_string()).unwrap_or_default())></label>
                                            <small>(if locale == Locale::en { "Set manual units to zero to remove this order. Recipe needs and purchases stay intact." } else { td_string!(locale, craft_targets_manual_only_note) })</small>
                                            <button type="submit">(if locale == Locale::en { "Save order" } else { td_string!(locale, save) })</button>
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
                                    cart_view_fields(sort:sort,find:find,page:page,term:term,review:q.get("review"))
                                    if remaining_only {<input type="hidden" name="filter" value="remaining">}
                                    progress_fields(site:site,item:&item,requested:line.requested)
                                </form>
                            }else{
                                <span>(site.gil(item.acquired.unwrap_or_default()))" / "(site.gil(line.requested))</span>
                                if editable && item.acquired.unwrap_or_default()>=0 && line.requested>0 && line.requested==item.quantity.unwrap_or(1) {
                                    <form class="tc-controls tc-write tc-progress" hidden="hidden" data-row=(item.id) data-quality=(item.hq.map(quality).unwrap_or("")) data-item=(item.item_id)>
                                        progress_fields(site:site,item:&item,requested:line.requested)
                                    </form>
                                }
                            }
                        </td><td data-column="To buy">(site.gil(line.remaining))</td>
                        <td data-column="Buy on">
                            if let Some(first)=line.allocations.first() {
                                (site.world(first.world_id))
                                if line.allocations.iter().any(|a|a.world_id!=first.world_id) {
                                    (if locale == Locale::en { " + more" } else { " +" })
                                }
                            } else if line.shop.is_none(){"—"}
                            if let Some(shop)=line.shop{
                                <div class="tc-shop-line">(if locale == Locale::en { "NPC" } else { npc_shops_label })" · "(site.gil(shop.units))" × "<span class="tc-gil">(site.gil(shop.price_per_unit))</span></div>
                            }
                        </td>
                        <td data-column="Each">
                            if let Some(unit)=line.unit_price {
                                <span class="tc-gil">(site.gil(unit))</span>
                                if let Some(goal)=item.target_price.filter(|t|*t>0) {
                                    <small class=(if i64::from(unit)<=goal{"tc-gain"}else{"tc-loss"})>
                                        (target_gap_in(locale, i64::from(unit), goal))
                                    </small>
                                }
                            } else { "—" }
                        </td>
                        <td data-column="Estimate">
                            if line.remaining==0 { <span class="tc-gain">(done_label)</span> }
                            else if line.priced_units==0 { (no_supply) }
                            else {
                                <span class="tc-gil">(site.gil(line.total))</span>
                                if line.unpriced_units>0 {
                                    <small class="tc-dim">(if locale == Locale::en {
                                        format!("{} short", site.gil(line.unpriced_units))
                                    } else {
                                        td_string!(locale, bulk_basket_short_by, count = site.gil(line.unpriced_units))
                                    })</small>
                                }
                            }
                        </td>
                        <td class="tc-row-more">
                            if line.shop.is_some() || plannable(&line).is_some() || (editable && craft.is_none() && can_edit(&item)) {
                                <details class="tc-menu" name="row-menu"><summary aria-label=(if locale == Locale::en {
                                    format!("More for {}", site.item_name(item.item_id))
                                } else {
                                    format!("{} · {}", col_more, site.item_name(item.item_id))
                                })></summary><div>
                                    if line.shop.is_some(){
                                        <a class="tc-plan" href=(q.nav(format!("/item/{name}/{}?view=sources#tc-vendors",item.item_id)))>(shop_locations)</a>
                                    }
                                    if let Some(need)=plannable(&line) {
                                        <a class="tc-plan" href=(q.nav(format!("/item/{name}/{}?view=basket&need={}&quality={}{item_exclusions}#bulk-basket",item.item_id,need,match item.hq {Some(true)=>"hq",Some(false)=>"nq",None=>""})))>(plan_stacks)</a>
                                    }
                                    if editable && craft.is_none() && can_edit(&item) {
                                        <button type="button" class="tc-view-button tc-edit-row" hidden="hidden" aria-haspopup="dialog"
                                            aria-label=(if locale == Locale::en {
                                                format!("Edit {}", site.item_name(item.item_id))
                                            } else {
                                                format!("{edit_item_btn} · {}", site.item_name(item.item_id))
                                            }) data-row=(item.id)
                                            data-version=(crate::web::list_row::version(&item))
                                            data-item=(item.item_id) data-quality=(list_quality(item.item_id,item.hq))
                                            data-need=(item.quantity.unwrap_or(1)) data-have=(item.acquired.unwrap_or_default())
                                            data-target=(item.target_price.map(|p|p.to_string()).unwrap_or_default())>(edit_item_btn)</button>
                                    }
                                </div></details>
                            }
                        </td></tr>
                    }
                </tbody></table></div>
                <nav class="tc-pager" aria-label=(page_title)>
                    if page>1 {<a href=(q.url(&[("page",&(page-1).to_string())]))>(if locale == Locale::en { "← Previous" } else { "←" })</a>}
                    <span>(if locale == Locale::en {
                        format!("Page {page} of {}", count.div_ceil(50))
                    } else {
                        format!("{} / {}", site.gil(page as u64), site.gil(count.div_ceil(50) as u64))
                    })</span>
                    if page*50<count {<a href=(q.url(&[("page",&(page+1).to_string())]))>(if locale == Locale::en { "Next →" } else { "→" })</a>}
                </nav>
            }
            if editable && craft.is_none() && count>0 {
                adjust_item(carry:carry,locale:locale)
            }
        </section>
    }).single().await.ok()?.render(cx);
    let mut page = site.page(page_title.into(), page_desc.into(), content);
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
    fn cart_bookmarks_match_classic_in_both_directions() {
        let items =
            [(3, 8, 0), (1, 1, 1), (2, 3, 0), (4, 3, 2)].map(|(id, qty, acquired)| ListItem {
                id,
                item_id: id,
                quantity: Some(qty),
                acquired: Some(acquired),
                ..Default::default()
            });
        let allocation = estimate_cart_with_shops(
            items
                .iter()
                .map(|item| (LineRequest::from(item), &[] as &[ActiveListing])),
            |id| match id {
                2 => Some(10),
                4 => Some(50),
                _ => None,
            },
        );
        let mut rows = items.into_iter().zip(allocation.lines).collect::<Vec<_>>();
        let name = |id: i32| ["", "B", "D", "A", "C"][id as usize];
        for (token, expected) in [
            ("name", [3, 1, 4, 2]),
            ("name-desc", [2, 4, 1, 3]),
            ("price", [1, 2, 4, 3]),
            ("price-desc", [4, 2, 1, 3]),
            ("acquired", [1, 2, 4, 3]),
            ("acquired-desc", [3, 2, 4, 1]),
        ] {
            assert_eq!(cart_sort(token), token);
            order_rows(&mut rows, token, None, name, |_| unreachable!());
            assert_eq!(
                rows.iter().map(|(item, _)| item.id).collect::<Vec<_>>(),
                expected,
                "{token}"
            );
        }
        assert_eq!(cart_sort("price&full=1"), "");
        let manual = [(3, 2), (2, 3)].map(|(id, need)| ultros_list_doc::RowSnapshot {
            key: ultros_list_doc::RowKey::new(id, None),
            need,
            acquired: 0,
            target: None,
        });
        for (token, expected) in [("acquired", [3, 2, 1, 4]), ("acquired-desc", [2, 3, 1, 4])] {
            order_rows(&mut rows, token, Some(&manual), name, |_| unreachable!());
            assert_eq!(
                rows.iter().map(|(item, _)| item.id).collect::<Vec<_>>(),
                expected
            );
        }
    }

    #[test]
    fn tied_cart_rows_use_classic_keys_without_replacing_write_ids() {
        let items = [
            (1, 5058, None),
            (2, 5057, Some(true)),
            (3, 5057, Some(false)),
            (4, 5057, None),
        ]
        .map(|(id, item_id, hq)| ListItem {
            id,
            item_id,
            hq,
            quantity: Some(5),
            acquired: Some(6),
            ..Default::default()
        });
        let manual = items.each_ref().map(|item| ultros_list_doc::RowSnapshot {
            key: ultros_list_doc::RowKey::new(item.item_id, item.hq),
            need: 2,
            acquired: 6,
            target: None,
        });
        let cart = estimates(&items, &Book::new(), false);
        let mut rows = items.into_iter().zip(cart.lines).collect::<Vec<_>>();
        for orders in [None, Some(manual.as_slice())] {
            for sort in [
                "name",
                "name-desc",
                "acquired",
                "acquired-desc",
                "price",
                "price-desc",
            ] {
                rows.sort_by_key(|(item, _)| item.id);
                order_rows(&mut rows, sort, orders, |_| "Same", |_| unreachable!());
                assert_eq!(
                    rows.iter().map(|(item, _)| item.id).collect::<Vec<_>>(),
                    [4, 3, 2, 1],
                    "{sort}"
                );
            }
        }
    }

    #[test]
    fn classic_targets_allow_cart_edits() {
        for price in [0, i64::from(i32::MAX) + 1, i64::MAX] {
            assert!(can_edit(&ListItem {
                quantity: Some(1),
                target_price: Some(price),
                ..Default::default()
            }));
        }
    }

    #[test]
    fn classic_bookmarks_open_trips_and_cart_filters_can_be_cleared() {
        let trip = query("?buy=true&travel=dc&excluded-worlds=73");
        assert_eq!(project::mode(&trip), Some("routes"));
        let beta = query(&view_url(&trip, false));
        assert_eq!(project::mode(&beta), Some("routes"));
        assert_eq!(beta.get("travel"), "dc");
        assert_eq!(beta.get("excluded-worlds"), "73");

        for link in [
            "?hide-acquired=true",
            "?buy=true&remaining=1",
            "?buy=true&remaining=1&mode=craft",
        ] {
            let cart = query(&format!("{link}&sort=price-desc&page=3&travel=dc"));
            assert_eq!(project::mode(&cart), Some("shop"));
            assert!(remaining_only(&cart));
            let all = query(&cart_filter_url(&cart_query(&cart), false));
            assert!(!remaining_only(&all));
            assert_eq!(project::mode(&all), Some("shop"));
            assert_eq!(all.get("page"), "");
            assert_eq!(all.get("sort"), "price-desc");
            assert_eq!(all.get("travel"), "dc");
        }
        for (field, value) in [("q", "Iron"), ("find", "Ore"), ("review", "7")] {
            let cart = query(&format!(
                "?buy=true&mode=craft&{field}={value}&sort=name-desc&travel=dc"
            ));
            assert_eq!(project::mode(&cart), Some("shop"));
            let cleared = query(&cart_query(&cart).url(&[(field, "")]));
            assert_eq!(project::mode(&cleared), Some("shop"));
            assert_eq!(cleared.get("sort"), "name-desc");
            assert_eq!(cleared.get("travel"), "dc");
            assert_eq!(project::mode(&query(&view_url(&cart, false))), Some("shop"));
        }
        let review = query("?review=7&hide-acquired=true");
        assert!(!remaining_only(&review));
        assert_eq!(cart_query(&review).get("hide-acquired"), "");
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
