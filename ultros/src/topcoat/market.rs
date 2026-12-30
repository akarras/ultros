use super::*;
mod answer;
pub(super) use answer::ago_in;
mod history;
mod overview;
mod plot;
pub(crate) mod stream;
use super::moment::moment_in;
use stream::Refresh;
mod trade;
use crate::web::agent::vendor_price_map;
use ultros_app::i18n::{Locale, td_string};
use xiv_gen::ItemId;

const PAGE: usize = 32;

#[derive(Debug, PartialEq, Clone)]
struct Tier {
    price: i32,
    units: i64,
    cumulative: i64,
    cost: i64,
}

// Stack quantities and money are different units. Keep both axes in integer
// space and coalesce all offers at one price before drawing a single step.
fn depth(rows: impl Iterator<Item = (i32, i32)>) -> Vec<Tier> {
    let mut book = BTreeMap::new();
    for (price, qty) in rows.filter(|(p, n)| *p > 0 && *n > 0) {
        *book.entry(price).or_insert(0i64) += i64::from(qty);
    }
    let (mut cumulative, mut cost) = (0, 0i64);
    book.into_iter()
        .map(|(price, units)| {
            cumulative += units;
            cost = cost.saturating_add(units.saturating_mul(i64::from(price)));
            Tier {
                price,
                units,
                cumulative,
                cost,
            }
        })
        .collect()
}

fn amount_in(locale: Locale, value: Option<i32>) -> String {
    value
        .map(|v| i18n::gil_in(locale, v))
        .unwrap_or_else(|| "—".to_owned())
}

fn quality_in(locale: Locale, hq: bool) -> &'static str {
    if hq {
        td_string!(locale, lists_workspace_hq)
    } else {
        td_string!(locale, lists_workspace_nq)
    }
}

#[derive(Default)]
struct WorldStock {
    lowest: [Option<i32>; 2],
    offers: usize,
    units: i64,
    // Total paid, quantity and quality of the cheapest qualifying whole stack.
    stack: Option<(i64, i32, bool)>,
}

fn world_stock(
    rows: impl Iterator<Item = (i32, bool, i32, i32)>,
    need: Option<i32>,
) -> Vec<(i32, WorldStock)> {
    let mut markets = BTreeMap::<i32, WorldStock>::new();
    for (world, hq, price, quantity) in rows.filter(|(_, _, p, n)| *p > 0 && *n > 0) {
        let stock = markets.entry(world).or_default();
        let unit = &mut stock.lowest[usize::from(hq)];
        *unit = Some(unit.map_or(price, |p| p.min(price)));
        let cost = i64::from(price) * i64::from(quantity);
        if quantity >= need.unwrap_or(1) {
            let offer = (cost, quantity, hq);
            stock.stack = Some(stock.stack.map_or(offer, |s| s.min(offer)));
        }
        stock.units += i64::from(quantity);
        stock.offers += 1;
    }
    let mut rows = markets.into_iter().collect::<Vec<_>>();
    if need.is_some() {
        rows.sort_by_key(|(world, stock)| (stock.stack.is_none(), stock.stack, *world));
    } else {
        rows.sort_by_key(|(world, stock)| (stock.lowest.into_iter().flatten().min(), *world));
    }
    rows
}

struct Sample {
    timestamp: i64,
    // Individual sales have a quality. Aggregated buckets have already
    // been filtered on the market service and may contain both.
    hq: Option<bool>,
    quartiles: Option<(i32, i32)>,
    price: i32,
    quantity: i64,
    label: String,
}

#[derive(Clone, Copy)]
struct RecentSale {
    sold_date: chrono::NaiveDateTime,
    world_id: i32,
    price_per_item: i32,
    quantity: i32,
    hq: bool,
}

fn format_recent_samples(
    locale: Locale,
    sales: Vec<RecentSale>,
    worlds: &ultros_api_types::world_helper::WorldHelper,
) -> Vec<Sample> {
    let gil_unit = td_string!(locale, grid_unit_gil);
    sales
        .into_iter()
        .map(|s| Sample {
            timestamp: s.sold_date.and_utc().timestamp(),
            hq: Some(s.hq),
            price: s.price_per_item,
            quartiles: None,
            quantity: i64::from(s.quantity),
            label: format!(
                "{} UTC · {} · {} {gil_unit} × {} · {}",
                i18n::format_date_short_naive(locale, s.sold_date),
                world_name_by_id(worlds, s.world_id),
                i18n::gil_in(locale, s.price_per_item),
                s.quantity,
                quality_in(locale, s.hq)
            ),
        })
        .collect()
}

fn default_sort_asc(order: &str) -> bool {
    !matches!(order, "quantity" | "recent")
}

fn sort_ascending(order: &str, dir: &str) -> bool {
    match dir {
        "asc" => true,
        "desc" => false,
        _ => default_sort_asc(order),
    }
}

fn listings_sort_cmp(
    a: &ultros_api_types::ActiveListing,
    b: &ultros_api_types::ActiveListing,
    order: &str,
    ascending: bool,
) -> std::cmp::Ordering {
    let metric = |l: &ultros_api_types::ActiveListing| match order {
        "quantity" => i64::from(l.quantity),
        "total" => i64::from(l.quantity) * i64::from(l.price_per_unit),
        "recent" => l.timestamp.and_utc().timestamp(),
        _ => i64::from(l.price_per_unit),
    };
    let primary = if ascending {
        metric(a).cmp(&metric(b))
    } else {
        metric(b).cmp(&metric(a))
    };
    primary.then_with(|| {
        (a.price_per_unit, a.quantity, a.world_id, a.hq, a.id).cmp(&(
            b.price_per_unit,
            b.quantity,
            b.world_id,
            b.hq,
            b.id,
        ))
    })
}

fn listing_sort_href(q: &Query, active_order: &str, active_asc: bool, key: &str) -> String {
    let next_dir = if active_order == key {
        if active_asc { "desc" } else { "asc" }
    } else {
        ""
    };
    format!(
        "{}#listings",
        q.url(&[("order", key), ("dir", next_dir), ("page", "")])
    )
}

fn datacenter_name(worlds: &ultros_api_types::world_helper::WorldHelper, world_id: i32) -> &str {
    worlds
        .lookup_selector(ultros_api_types::world_helper::AnySelector::World(world_id))
        .and_then(|world| worlds.get_datacenters(&world).into_iter().next())
        .map(|dc| dc.name.as_str())
        .unwrap_or("—")
}

#[cfg_attr(not(test), allow(dead_code))]
fn section_skip_link(view: &str) -> Option<(&'static str, &'static str)> {
    section_skip_link_in(Locale::en, view)
}

fn section_skip_link_in(locale: Locale, view: &str) -> Option<(&'static str, &'static str)> {
    let is_en = locale == Locale::en;
    match view {
        "basket" => Some((
            "#bulk-basket",
            if is_en {
                "Skip to bulk basket"
            } else {
                td_string!(locale, bulk_basket_title)
            },
        )),
        "sources" => Some((
            "#sources",
            if is_en {
                "Skip to item sources"
            } else {
                td_string!(locale, item_view_nav_sources)
            },
        )),
        "verdicts" => Some((
            "#item-verdicts",
            if is_en {
                "Skip to price verdicts"
            } else {
                td_string!(locale, item_verdict_summary_aria)
            },
        )),
        _ => None,
    }
}

#[::topcoat::view::component]
async fn worlds_table(
    cx: &::topcoat::context::Cx,
    locale: Locale,
    worlds: &ultros_api_types::world_helper::WorldHelper,
    q: &Query,
    id: i32,
    name: &str,
    quality_filter: Option<bool>,
    need: Option<i32>,
    show_datacenter: bool,
    stock_columns: [Option<(&str, usize)>; 2],
    most_units: i64,
    rows: &[(i32, WorldStock)],
) -> ::topcoat::Result<impl ::topcoat::view::View> {
    use ::topcoat::view::view;
    let is_en = locale == Locale::en;
    let col_world = td_string!(locale, world);
    let col_dc = td_string!(locale, datacenter);
    let col_stack = if is_en {
        "Cheapest stack"
    } else {
        td_string!(locale, list_shop_lowest_label)
    };
    let col_listings = td_string!(locale, item_view_nav_listings);
    let col_units = if is_en {
        "Units available"
    } else {
        td_string!(locale, market_alive_units)
    };
    let meter_aria = if is_en {
        "Units listed"
    } else {
        td_string!(locale, market_alive_units)
    };
    Ok(view! {
        <caption>"Available " if let Some(high)=quality_filter {(quality_in(locale, high))" "} "stock on "(name.replace('-', " "))(if need.is_some(){" · lowest qualifying stack total first, before taxes. A dash means no single stack covers the target."}else{" · cheapest unit first, before taxes"})</caption>
        <thead role="rowgroup"><tr role="row"><th role="columnheader">(col_world)</th>
            if show_datacenter {<th role="columnheader">(col_dc)</th>}
            for (label,_) in stock_columns.into_iter().flatten() {<th role="columnheader">(label)</th>}
            <th role="columnheader">(col_stack)</th><th role="columnheader">(col_listings)</th><th role="columnheader">(col_units)</th></tr></thead>
        <tbody role="rowgroup">
        for (world,s) in rows {
            let world_name = world_name_by_id(worlds, *world);
            <tr role="row"><th role="rowheader"><a (crate::topcoat::intent(cx, overview::world_href(q,&world_name,id)))>(world_name)</a></th>
                if show_datacenter {<td role="cell" data-column="Datacenter">(datacenter_name(worlds, *world))</td>}
                for (label,i) in stock_columns.into_iter().flatten() {
                    <td role="cell" data-column=(label) class=(if s.lowest[i].is_some(){"tc-gil"}else{""})>(amount_in(locale, s.lowest[i]))</td>
                }
                <td role="cell" data-column="Cheapest stack">if let Some((cost,qty,is_hq))=s.stack {<span class="tc-gil tc-price">(i18n::gil_in(locale, cost))</span>" · "(qty)" "(quality_in(locale, is_hq))}else{"—"}</td>
                <td role="cell" data-column="Listings">(s.offers)</td>
                <td role="cell" data-column="Units"><meter class="tc-stock" min="0" max=(most_units) value=(s.units) aria-label=(meter_aria)></meter>(i18n::gil_in(locale, s.units))</td>
            </tr>
        }
        </tbody>
    })
}

#[::topcoat::view::component]
async fn listings_table(
    cx: &::topcoat::context::Cx,
    locale: Locale,
    worlds: &ultros_api_types::world_helper::WorldHelper,
    q: &Query,
    id: i32,
    order: &str,
    ascending: bool,
    show_datacenter: bool,
    rows: &[(
        ultros_api_types::ActiveListing,
        ultros_api_types::retainer::Retainer,
    )],
) -> ::topcoat::Result<impl ::topcoat::view::View> {
    use ::topcoat::view::view;
    let is_en = locale == Locale::en;
    let col_world = td_string!(locale, world);
    let col_quality = td_string!(locale, lists_workspace_quality);
    let col_retainer = if is_en {
        "Retainer"
    } else {
        td_string!(locale, listings_col_retainer)
    };
    let col_dc = td_string!(locale, datacenter);
    let listed_utc = if is_en {
        "Listed · UTC".to_owned()
    } else {
        format!("{} · UTC", td_string!(locale, listings_col_first_seen))
    };
    let sort_cols = [
        ("", td_string!(locale, cart_listing_unit_price).to_owned()),
        ("quantity", td_string!(locale, cart_qty).to_owned()),
        (
            "total",
            if is_en {
                "Total gil"
            } else {
                td_string!(locale, bulk_basket_col_total)
            }
            .to_owned(),
        ),
        ("recent", listed_utc),
    ];
    Ok(view! {
        <thead><tr><th>(col_world)</th><th>(col_quality)</th>
        for (key,label) in sort_cols{
            let active = order == key;
            let aria_sort = if active {
                if ascending { "ascending" } else { "descending" }
            } else {
                "none"
            };
            let next_label = if active {
                if ascending { "descending" } else { "ascending" }
            } else if default_sort_asc(key) {
                "ascending"
            } else {
                "descending"
            };
            let sort_title = if is_en {
                format!("Sort by {label}, {next_label}")
            } else {
                td_string!(locale, cart_sort_column, column = &label)
            };
            if key=="recent"{<th>(col_retainer)</th>}
            <th scope="col" aria-sort=(aria_sort)>
                <a aria-current=(active.to_string()) (crate::topcoat::intent(cx, listing_sort_href(q, order, ascending, key)))
                    title=(sort_title)>(label)
                    if active {<span aria-hidden="true">(if ascending{" ↑"}else{" ↓"})</span>}
                </a>
            </th>
        }
        if show_datacenter {<th scope="col">(col_dc)</th>}
        </tr></thead>
        <tbody>
            for (l,r) in rows {
                let listing_world = world_name_by_id(worlds, l.world_id);
                <tr><th><a (crate::topcoat::intent(cx, overview::world_href(q,&listing_world,id)))>(listing_world)</a></th>
                <td><span class="tc-grade" data-hq=(if l.hq{"true"}else{"false"})>(quality_in(locale, l.hq))</span></td><td class="tc-price tc-gil">(i18n::gil_in(locale, l.price_per_unit))</td><td>(l.quantity)</td>
                <td class="tc-gil">(i18n::gil_in(locale, i64::from(l.price_per_unit)*i64::from(l.quantity)))</td>
                <td><a href=(q.nav(format!("/retainers/listings/{}",l.retainer_id)))>(&r.name)</a></td>
                <td>(i18n::format_date_short_naive(locale, l.timestamp))</td>
                if show_datacenter {<td data-column="Datacenter">(datacenter_name(worlds, l.world_id))</td>}
                </tr>
            }
        </tbody>
    })
}

#[derive(Default)]
struct PlotData {
    samples: Vec<Sample>,
    interval: Option<i64>,
    /// The same history for the interactive plot, which chooses its own
    /// buckets: individual sales when there are few enough, else buckets.
    wire: serde_json::Value,
}

/// `[time, price, units, hq, world]` for one sale.
fn wire_sales(rows: impl Iterator<Item = (i64, i32, i32, bool, i32)>) -> serde_json::Value {
    rows.map(|(at, price, units, hq, world)| {
        serde_json::json!([at, price, units, u8::from(hq), world])
    })
    .collect()
}

fn history_path(name: &str, id: i32, days: i64, quality: Option<bool>, now: i64) -> String {
    // A new explicit 'to' every second turns live reads into distinct,
    // immutable chart entries. Keep the end open (including the most recent
    // partial bucket) and share the starting minute across visitors.
    let from = now.div_euclid(60) * 60 - days * 86400;
    let bucket = match days {
        7 => 3600,
        30 => 21600,
        365 => 7 * 86400,
        _ => 86400,
    };
    format!(
        "{}&from={from}&bucket={bucket}",
        series_path(name, id, quality)
    )
}

/// Any window of this market's history. The plot adds its own dates.
fn series_path(name: &str, id: i32, quality: Option<bool>) -> String {
    let hq = match quality {
        Some(true) => "hq",
        Some(false) => "nq",
        None => "any",
    };
    format!("/api/v1/price_series/{name}/{id}?group=region&hq={hq}")
}

#[cfg_attr(not(test), allow(dead_code))]
fn plot_data(result: ultros_api_types::PriceSeries) -> PlotData {
    plot_data_in(Locale::en, result)
}

fn plot_data_in(locale: Locale, result: ultros_api_types::PriceSeries) -> PlotData {
    let gil_unit = td_string!(locale, grid_unit_gil);
    let wire = match &result.raw {
        Some(sales) => serde_json::json!({"sales": wire_sales(sales.iter().map(|s| (
            s.sold_date.and_utc().timestamp(), s.price_per_item, s.quantity, s.hq, s.world_id
        )))}),
        // `[time, sales, units, p25, p50, p75]` for one bucket.
        None => serde_json::json!({
            "bucket": result.bucket_seconds,
            "buckets": result.series.first().map(|s| s.buckets.iter().map(|p| {
                serde_json::json!([p.ts.and_utc().timestamp(), p.sales, p.units, p.p25, p.p50, p.p75])
            }).collect::<Vec<_>>()).unwrap_or_default(),
        }),
    };
    // All supported scopes are contained in one region. Use the quantiles
    // computed for the entire selection, never medians of world medians.
    let mut samples = result
        .series
        .into_iter()
        .next()
        .into_iter()
        .flat_map(|series| series.buckets)
        .filter(|p| p.sales > 0 && p.p50 > 0)
        .map(|p| {
            let quartiles =
                (p.p25 > 0 && p.p25 <= p.p50 && p.p50 <= p.p75).then_some((p.p25, p.p75));
            let range = quartiles
                .filter(|(low, high)| low != high)
                .map(|(low, high)| {
                    format!(
                        " · middle 50% {}–{}",
                        i18n::gil_in(locale, low),
                        i18n::gil_in(locale, high)
                    )
                })
                .unwrap_or_default();
            Sample {
                timestamp: p.ts.and_utc().timestamp(),
                hq: None,
                price: p.p50,
                quartiles,
                quantity: p.units,
                label: format!(
                    "{} UTC · {} {} {gil_unit}{range} · {} {} · {} {}",
                    i18n::format_date_short_naive(locale, p.ts),
                    td_string!(locale, chart_stat_median),
                    i18n::gil_in(locale, p.p50),
                    i18n::gil_in(locale, p.units),
                    td_string!(locale, market_movers_units_suffix),
                    p.sales,
                    if p.sales == 1 { "sale" } else { "sales" }
                ),
            }
        })
        .collect::<Vec<_>>();
    samples.sort_by_key(|p| p.timestamp);
    PlotData {
        samples,
        interval: Some(result.bucket_seconds),
        wire,
    }
}

fn sample_label(interval: Option<i64>) -> String {
    match interval {
        None => "sales".into(),
        Some(3600) => "hourly medians".into(),
        Some(86400) => "daily medians".into(),
        Some(n) if n > 0 && n % 86400 == 0 => format!("{}-day medians", n / 86400),
        Some(n) if n > 0 && n % 3600 == 0 => format!("{}-hour medians", n / 3600),
        Some(n) if n > 0 && n % 60 == 0 => format!("{}-minute medians", n / 60),
        Some(n) if n > 0 => format!("{n}-second medians"),
        _ => "medians".into(),
    }
}

/// The ordinary item lookup uses its existing sales. Analytics is requested
/// only for an explicit history window.
async fn historical(
    api: &SsrApi,
    locale: Locale,
    name: &str,
    id: i32,
    days: i64,
    quality: Option<bool>,
    now: i64,
) -> Option<PlotData> {
    let path = history_path(name, id, days, quality, now);
    public_get(api, &path)
        .await
        .map(|series| plot_data_in(locale, series))
}

pub(super) fn excluded_worlds(q: &Query) -> std::collections::BTreeSet<i32> {
    q.get("exclude-worlds")
        .split(',')
        .filter_map(|raw| raw.trim().parse::<i32>().ok())
        .collect()
}

// Classic expands the basket above one unit. Only infer that section for
// a plain quantity link. A chart, a sorted book or an explicit section wins.
fn normalize_quantity(q: &mut Query) -> Option<i32> {
    let quantity =
        q.0.remove("quantity")
            .and_then(|raw| raw.parse::<i64>().ok())
            .map(|n| n.clamp(1, 9999) as i32);
    let need =
        q.0.remove("need")
            .and_then(|raw| raw.parse::<i32>().ok())
            .filter(|n| (1..=9999).contains(n));
    if need.is_none()
        && quantity.is_some_and(|n| n > 1)
        && q.supports(&["market", "quality", "exclude-worlds"])
    {
        q.0.insert("view".into(), "basket".into());
    }
    let target = need.or(quantity)?;
    q.0.insert("need".into(), target.to_string());
    Some(target)
}

fn classic_item_href(path: &str, q: &Query, now: i64) -> String {
    let query = history::classic_compact_query(q, now);
    let anchor = if q.get("view") == "basket" {
        "#bulk-basket"
    } else {
        ""
    };
    format!("{path}{query}{anchor}")
}

// The picker can override the market in the path. Both the toolbar and
// the streamed book must use the resolved scope.
fn selected_market<'a>(
    worlds: &'a ultros_api_types::world_helper::WorldHelper,
    q: &Query,
    scope: &str,
) -> Option<ultros_api_types::world_helper::AnyResult<'a>> {
    let market = match q.get("market") {
        "" => scope,
        other => other,
    };
    let selected = worlds.lookup_world_by_name(market)?;
    if q.get("view") == "worlds" && q.get("market").is_empty() && selected.as_world().is_some() {
        Some(ultros_api_types::world_helper::AnyResult::Region(
            worlds.get_region(selected),
        ))
    } else {
        Some(selected)
    }
}

pub(super) async fn item(site: &Site<'_>, scope: &str, id: &str) -> Option<Page> {
    let q = &site.query;
    if !q.supports_with(
        history::KEYS,
        &[
            "quality",
            "page",
            "order",
            "dir",
            "market",
            "view",
            "period",
            "against",
            "compare-buy-from",
            "exclude-worlds",
            "need",
            "quantity",
            "exclude-shards",
            "pick",
            "uses-page",
            "vendor-page",
            "exchange-page",
            "leve-page",
            "related-page",
        ],
    ) {
        return None;
    }
    let quality_filter = match q.get("quality") {
        "hq" => Some(true),
        "nq" => Some(false),
        "" => None,
        _ => return None,
    };
    if !matches!(q.get("period"), "" | "7" | "30" | "90" | "365") {
        return None;
    }
    let mut normalized = q.clone();
    let need = normalize_quantity(&mut normalized);
    let detailed = history::open(&normalized);
    let now = chrono::Utc::now().timestamp();
    history::sync_period(&mut normalized, now);
    use ultros_api_types::price_series::HqFilter;
    let chart_filter = match ultros_app::chart_query::chart_quality(q.get("hq"), q.get("quality"))?
    {
        HqFilter::Any => None,
        HqFilter::Hq => Some(true),
        HqFilter::Nq => Some(false),
    };
    let view = match normalized.get("view") {
        "sales" => "sales",
        "depth" => "depth",
        "worlds" => "worlds",
        "sources" => "sources",
        "verdicts" => "verdicts",
        "basket" => "basket",
        "" | "listings" | "overlay" | "grid" => "listings",
        _ => return None,
    };
    let order = q.get("order");
    if !matches!(order, "" | "quantity" | "total" | "recent") {
        return None;
    }
    let dir = q.get("dir");
    if !matches!(dir, "" | "asc" | "desc") {
        return None;
    }
    let ascending = sort_ascending(order, dir);
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let id = id.parse::<i32>().ok()?;
    let en = xiv_gen_db::data();
    let en_entry = en.items.get(&ItemId(id))?;
    if en_entry.name.trim().is_empty() {
        return None;
    }
    let entry = site
        .data
        .items
        .get(&ItemId(id))
        .filter(|item| !item.name.trim().is_empty())
        .unwrap_or(en_entry);
    let worlds = &site.state.world_helper;
    let selected = selected_market(worlds, q, scope)?;
    let name = selected.get_name();
    if view == "worlds" {
        normalized.0.insert("market".into(), name.to_owned());
    }
    let origin = if view == "worlds" {
        worlds.lookup_world_by_name(scope).unwrap_or(selected)
    } else {
        selected
    };
    let destination = origin.as_world();
    let origin = origin.get_name();
    let origin_path = format!("/item/{origin}/{id}");
    let origin_path = origin_path.as_str();
    // Match classic deep links. Exclusions apply to live offers, including
    // floor prices, tiers and stack plans. Historical sales stay market-wide.
    let exclusions = excluded_worlds(q);
    let mut options = selected.all_worlds().collect::<Vec<_>>();
    options.sort_by_key(|world| &world.name);
    let hidden = options
        .iter()
        .filter(|w| exclusions.contains(&w.id))
        .count();
    let restore = normalized.url(&[("exclude-worlds", ""), ("page", "")]);
    let restore = restore.as_str();
    let source = worlds
        .lookup_world_by_name(q.get("compare-buy-from"))
        .and_then(|w| w.as_world());
    // The region comparison can return to the exact Flip Finder check.
    // Never run a cross-world verification against a whole region.
    if let (Some(buy), Some(sell)) = (source, destination)
        && buy.id != sell.id
    {
        normalized
            .0
            .insert("compare-buy-from".into(), buy.name.clone());
    } else {
        normalized.0.remove("compare-buy-from");
    }
    let world_pair = selected.as_world().is_some()
        && worlds
            .lookup_world_by_name(q.get("against"))
            .is_some_and(|w| w.as_world().is_some());
    let other = if q.get("against").is_empty() {
        String::new()
    } else {
        worlds
            .lookup_world_by_name(q.get("against"))?
            .get_name()
            .to_owned()
    };
    if other == name {
        normalized.0.remove("against");
    } else if !other.is_empty() {
        normalized.0.insert("against".into(), other);
        if normalized.get("period").is_empty() {
            normalized.0.insert("period".into(), "30".into());
        }
    }
    // Secondary sections also read site.query for their own paging links.
    let item_site = Site {
        query: normalized,
        zone: site.zone.clone(),
        redraw: site.redraw.clone(),
        ..*site
    };
    let site = &item_site;
    let q = &site.query;
    let period = q.get("period");
    let days = period.parse::<i64>().ok();
    let refresh = Refresh::from(site.headers);
    let partial = refresh != Refresh::Full;
    // Plans, vendor tables and trade verdicts are deliberate snapshots.
    // Never replace an in-progress basket or an interactive comparison.
    let can_watch = !detailed
        && matches!(view, "listings" | "sales" | "worlds" | "depth")
        && q.get("compare-buy-from").is_empty();
    if partial && !can_watch {
        return None;
    }
    let watch = if can_watch && !partial {
        stream::watch((&selected).into(), id)
    } else {
        String::new()
    };
    let path = format!("/item/{name}/{id}");
    let full = format!(
        "{path}{}",
        Query::default().url(&[
            ("full", "1"),
            ("quantity", q.get("need")),
            ("quality", q.get("quality")),
            ("exclude-worlds", q.get("exclude-worlds")),
            ("compare-buy-from", q.get("compare-buy-from")),
        ])
    );
    let region = worlds.get_region(selected);
    // A live refresh replaces the tiles too, so it needs the same prices.
    let areas = overview::wider_areas(worlds, selected, &site.zone);
    let craftable = crate::web::agent::recipes_by_output().contains_key(&ItemId(id));
    let materials = craftable.then(|| verdicts::material_zone(site, selected));
    // Fetch the listing book, the cheapest offers around it, ClickHouse item
    // stats, and the source panel concurrently instead of serially.
    let (market_result, prices, stats_data, sources_html) = tokio::join!(
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            crate::web::read_item_market(&site.state.db, &site.state.world_cache, name, id),
        ),
        area_prices(site.state, id, &areas, materials),
        async {
            // Bounded tightly so slow or unavailable ClickHouse never stalls the item page.
            tokio::time::timeout(
                std::time::Duration::from_millis(350),
                site.state.market_client.item_stats_data(name, id),
            )
            .await
            .ok()
            .and_then(Result::ok)
        },
        async {
            if view == "sources" {
                sources::render(site, entry, name, &full).await
            } else {
                None
            }
        },
    );
    let mut data = market_result.ok()?.ok()?;
    if view == "sources" && sources_html.is_none() {
        return None;
    }
    if hidden != 0 {
        data.listings
            .retain(|(listing, _)| !exclusions.contains(&listing.world_id));
    }
    let latest = data
        .sales
        .iter()
        .map(|s| s.sold_date.and_utc().timestamp())
        .max();
    let (freshness, updated, checked) = overview::freshness(locale, &data, options.len());
    let offers =
        overview::Offers::from_listings(data.listings.iter().map(|(l, _)| l), quality_filter);
    // The catalog describes what can be produced today. A legacy HQ offer
    // or sale in the book must still have a matching summary and filter.
    let hq_available = entry.can_be_hq
        || quality_filter == Some(true)
        || offers.floors[1].is_some()
        || data.sales.iter().any(|sale| sale.hq);
    let vendor = vendor_price_map().get(&id).copied();
    // Match Classic's Real Price, including its vendor anchor. Estimate each
    // quality separately before narrowing the visible sales and listings.
    let estimates = ultros_calc::analysis::real_price(
        &data
            .sales
            .iter()
            .map(|sale| (sale.price_per_item, sale.quantity, sale.hq))
            .collect::<Vec<_>>(),
        Some(entry.price_mid as i32).filter(|price| *price > 0),
    );
    // The chart can override the listing quality. Snapshot chart inputs
    // after excluding hidden offers and before filtering the table.
    let chart_book = if detailed {
        Vec::new()
    } else {
        data.listings
            .iter()
            .filter(|(l, _)| chart_filter.is_none_or(|hq| l.hq == hq))
            .map(|(l, _)| (l.price_per_unit, l.quantity, l.hq, l.world_id))
            .filter(|(price, units, ..)| *price > 0 && *units > 0)
            .collect()
    };
    data.sales
        .sort_unstable_by_key(|sale| std::cmp::Reverse((sale.sold_date, sale.id)));
    let recent_sales = if !detailed && days.is_none() && refresh != Refresh::Book {
        data.sales
            .iter()
            .rev()
            .filter(|s| chart_filter.is_none_or(|hq| s.hq == hq))
            .map(|s| RecentSale {
                sold_date: s.sold_date,
                world_id: s.world_id,
                price_per_item: s.price_per_item,
                quantity: s.quantity,
                hq: s.hq,
            })
            .collect()
    } else {
        Vec::new()
    };
    data.listings
        .retain(|(l, _)| quality_filter.is_none_or(|hq| l.hq == hq));
    data.sales
        .retain(|s| quality_filter.is_none_or(|hq| s.hq == hq));
    let book = depth(
        data.listings
            .iter()
            .map(|(l, _)| (l.price_per_unit, l.quantity)),
    );
    let book = book.as_slice();
    let units = book.last().map_or(0, |tier| tier.cumulative);

    let (average, median) =
        ultros_calc::analysis::recent_sale_summary(data.sales.iter().map(|s| s.price_per_item))
            .unzip();
    let sales = data.sales.len();
    use ultros_calc::analysis::{SalesCadence, get_sales_cadence};
    let rate = ultros_api_types::freshness::sales_per_day(&data.sales).unwrap_or_default();
    let cadence = match get_sales_cadence(rate, sales) {
        SalesCadence::Fast => td_string!(locale, sales_cadence_fast),
        SalesCadence::Steady => td_string!(locale, sales_cadence_steady),
        SalesCadence::Slow => td_string!(locale, sales_cadence_slow),
        SalesCadence::NotEnoughData => td_string!(locale, sales_cadence_not_enough_data),
    };
    // A world comparison is a regular scoped item query. Only selecting the
    // tab widens it to the region, so the initial lookup stays world-sized.
    let stock = if view == "worlds" {
        world_stock(
            data.listings
                .iter()
                .map(|(l, _)| (l.world_id, l.hq, l.price_per_unit, l.quantity)),
            need,
        )
    } else {
        Vec::new()
    };
    let most_units = stock.iter().map(|(_, s)| s.units).max().unwrap_or(1);
    // A quality filter removes offers from the book. A dash in the other
    // column would incorrectly imply that world has none for sale.
    let stock_columns = [
        (quality_filter != Some(true)).then_some(("NQ from", 0_usize)),
        (hq_available && quality_filter != Some(false)).then_some(("HQ from", 1_usize)),
    ];
    let listing_count = data.listings.len();
    let count = match view {
        "sales" => sales,
        "depth" => book.len(),
        "worlds" => stock.len(),
        "sources" | "basket" => 0,
        _ => listing_count,
    };
    let page = q.page(count, PAGE);
    let offset = (page - 1) * PAGE;
    let path = path.as_str();
    let full = full.as_str();
    let category = site
        .item_category_name(entry)
        .unwrap_or_else(|| td_string!(locale, item));
    let counts = overview::Counts {
        listings: listing_count,
        sales,
        tiers: book.len(),
    };
    let sections = overview::Sections {
        id,
        market: name,
        origin,
        region: &region.name,
        view: if detailed { "charts" } else { view },
        counts,
    };
    let solds = |high: bool| {
        data.sales
            .iter()
            .filter(|s| s.hq == high)
            .map(|s| answer::Sold {
                at: s.sold_date.and_utc().timestamp(),
                price: s.price_per_item,
            })
            .collect::<Vec<_>>()
    };
    // Judge one quality at a time: the one people actually trade.
    let sold = [solds(false), solds(true)];
    let judged = quality_filter.unwrap_or_else(|| {
        let recent =
            |rows: &[answer::Sold]| rows.iter().filter(|s| s.at >= now - 30 * 86_400).count();
        (recent(&sold[1]), sold[1].len()) > (recent(&sold[0]), sold[0].len())
    });
    // Each quality has its own best world. The one that saves most gil is
    // often the one no one wants.
    let around = [false, true].map(|high| overview::nearby(&prices.areas, id, high, &exclusions));
    let elsewhere = [false, true].map(|high| {
        let world = selected.as_world()?;
        let floor = offers.floors[usize::from(high)]?;
        let deal = overview::better_deal(&around[usize::from(high)], world.id, floor.price)?;
        let dc = datacenter_name(worlds, deal.world);
        Some(Elsewhere {
            price: deal.price,
            world: site.world(deal.world),
            far: (dc != datacenter_name(worlds, world.id)).then(|| dc.to_owned()),
        })
    });
    let own_world = site
        .home
        .filter(|_| selected.as_world().is_none())
        .and_then(|home| worlds.lookup_world_by_name(home))
        .and_then(|w| w.as_world())
        .and_then(|world| {
            let price = data
                .listings
                .iter()
                .filter(|(l, _)| {
                    l.world_id == world.id
                        && l.hq == judged
                        && l.quantity > 0
                        && l.price_per_unit > 0
                })
                .map(|(l, _)| l.price_per_unit)
                .min()?;
            Some((world.name.as_str(), price))
        });
    let craft = prices.materials.as_ref().and_then(|prices| {
        verdicts::craft_cost(prices, id, judged, verdicts::excludes_shards(site))
    });
    let pace = overview::pace(
        data.sales
            .iter()
            .map(|s| (s.sold_date.and_utc().timestamp(), s.quantity)),
        now,
    );
    let [around_nq, around_hq] = around;
    let snapshot = overview::Snapshot {
        offers,
        estimates,
        hq_available,
        filter: quality_filter,
        median,
        counts,
        units,
        vendor,
        market: name,
        item: id,
        judged,
        nearby: if judged { around_hq } else { around_nq },
        home: own_world,
        craft,
        pace,
    };
    // Keep a short route out to the local data center and region, plus
    // a way home. The native market picker still exposes every world.
    let home = site
        .home
        .and_then(|home| worlds.lookup_world_by_name(home))
        .and_then(|w| w.as_world());
    let dc = if let Some(world) = home.filter(|_| selected.as_region().is_some()) {
        region
            .datacenters
            .iter()
            .find(|dc| dc.id == world.datacenter_id)
    } else if selected.as_world().is_some() {
        worlds.get_datacenters(&selected).first().copied()
    } else {
        None
    };
    let scopes = [
        home.or(selected.as_world()).map(|world| {
            (
                world.name.as_str(),
                if home.is_none() {
                    td_string!(locale, world)
                } else if is_en {
                    "Home world"
                } else {
                    td_string!(locale, home_world)
                },
            )
        }),
        dc.map(|dc| {
            (
                dc.name.as_str(),
                if is_en {
                    "Data center"
                } else {
                    td_string!(locale, datacenter)
                },
            )
        }),
        Some((region.name.as_str(), td_string!(locale, region))),
    ];
    let confidence = overview::ConfidenceDisplay::resolve_in(
        locale,
        stats_data.as_ref(),
        quality_filter,
        freshness,
        sales,
    );
    use overview::{item_prices, item_sections};
    let controls = [
        ("", td_string!(locale, item_view_quality_all)),
        ("nq", site.quality(false)),
        ("hq", site.quality(true)),
    ];
    use ::topcoat::{
        context::Cx,
        view::{ViewExt, view},
    };
    use sources::item_stats;
    // The first chunk can reserve the right layout while the analytics
    // query runs. The default recent chart doesn't need a loading slot.
    let comparing = !q.get("against").is_empty();
    let chart_layout = if detailed {
        match (q.get("view"), comparing) {
            ("grid", true) => "study-grid-compare",
            ("grid", false) => "study-grid",
            (_, true) => "study-compare",
            _ => "study",
        }
    } else if comparing {
        "compare"
    } else if days.is_some() && sales < 2 {
        // Expect the shorter no-data message. The history query still
        // runs and can replace it with a plot from older sales.
        "sparse"
    } else if days.is_some() {
        "window"
    } else {
        "recent"
    };
    let confidence_flagged = confidence.suspicious;
    let worth = {
        let high = judged;
        Worth {
            locale,
            high,
            fair: answer::fair(&sold[usize::from(high)], now),
            last: sold[usize::from(high)].iter().max_by_key(|s| s.at).copied(),
            sales: sold[usize::from(high)].len(),
            flagged: confidence_flagged,
            floor: snapshot.offers.floors[usize::from(high)]
                .map(|o| (o.price, site.world(o.world))),
            elsewhere: elsewhere[usize::from(high)].clone(),
            vendor: vendor.filter(|_| !high),
            single: selected.as_world().is_some(),
            split: hq_available,
            checked: data
                .last_updated
                .iter()
                .map(|w| w.updated_at.and_utc().timestamp())
                .max(),
            now,
        }
    };
    let facts = if detailed {
        String::new()
    } else {
        market_facts(
            site,
            selected,
            id,
            chart_book,
            &elsewhere,
            hq_available,
            now,
        )
    };
    let verification = selected
        .as_world()
        .and_then(|_| trade::prepare(site, &data, q, name, id, quality_filter, vendor));
    let has_trade = verification.is_some();
    let ilvl_prefix = if is_en {
        " · Item level ".to_owned()
    } else {
        format!(" · {} ", td_string!(locale, item_level))
    };
    let copy_label = td_string!(locale, api_docs_copy);
    let details_label = td_string!(locale, gil_col_details);
    let add_list_label = td_string!(locale, add_to_list_tooltip);
    let alert_label = td_string!(locale, item_view_price_alert_button);
    let on_hand_label = td_string!(locale, craft_step_on_hand);
    let market_label = td_string!(locale, recipe_breakdown_source_market);
    let filter_worlds_label = if is_en {
        "Filter worlds"
    } else {
        td_string!(locale, list_view_exclude_worlds)
    };
    let apply_exclusions_label = if is_en {
        "Apply exclusions"
    } else {
        td_string!(locale, grid_filter_apply)
    };
    let show_all_worlds_label = if is_en {
        "Show all worlds"
    } else {
        td_string!(locale, item_view_reset_exclusions)
    };
    let go_live_label = if is_en {
        "Go live"
    } else {
        td_string!(locale, list_view_live_status_live)
    };
    let quality_filter_aria = if is_en {
        "Filter by quality"
    } else {
        td_string!(locale, item_view_quality_filter_aria)
    };
    let cx = &Cx::new();
    let content = view! {
        <section id="overview" data-item=(id) data-name=(&entry.name) data-scope=(name)
            data-chart=(chart_layout) data-tiers=(book.len().min(6)) data-trade=(has_trade.to_string())>
            if !partial {
            <div class="tc-title">
                <div class="tc-identity" data-long-name=((entry.name.chars().count()>16).to_string())>
                    <img src=(format!("/static/itemicon/{id}?size=Large")) width="56" height="56" alt="" fetchpriority="high">
                    <div><small>
                        if entry.item_search_category > 0 {
                            <a (crate::topcoat::intent(cx, q.nav(format!("/items/category/{}?world={name}", entry.item_search_category))))>(category)</a>
                        } else {
                            (category)
                        }
                        (&ilvl_prefix)(entry.level_item)
                    </small>
                    <div class="tc-item-heading">
                        <h1>(&entry.name)</h1>
                        <button class="tc-copy" hidden="hidden" type="button" data-copy=(&entry.name) aria-label=(if is_en{"Copy item name"}else{td_string!(locale, item_explorer_copy_name)})>(copy_label)</button>
                        <span class="tc-sr" id="tc-copy-status" role="status"></span>
                        <button class="tc-detail-toggle" type="button" popovertarget="tc-item-details">(details_label)</button>
                    </div></div>
                </div>
                <div class="tc-actions"><a href=(format!("{full}#item-add-to-list")) class="tc-button tc-add-link" data-list-quality=(list_quality(id,quality_filter))>(add_list_label)</a><a href=(q.nav(format!("/alerts?tab=new&item={id}&market={name}{}",if quality_filter==Some(true){"&hq=1"}else{""})))>(alert_label)</a>
                    <button type="button" data-stock-open=(id) hidden="hidden">(on_hand_label)</button></div>
            </div>
            item_stats(locale:locale,data:site.data,entry:entry)
            <div class="tc-title tc-market-bar">
                <form method="get" data-tc-browse="true" class="tc-controls" action=(origin_path)>
                    (q.lang_field())
                    <label><span class="tc-sr">(market_label)</span><select name="market" data-place="true" autocomplete="off" title="Choose a world, data center or region">
                        <option value=(name)>(name.replace('-', " "))</option>
                        (::topcoat::view::Unescaped::new_unchecked(super::discovery::market_options_html(worlds, "", true)))
                    </select></label>
                    <input type="hidden" name="quality" value=(q.get("quality"))>
                    <input type="hidden" name="view" value=(if detailed {if q.get("view")=="grid"{"grid"}else{"overlay"}}else{view})>
                    if detailed {
                        for &key in history::KEYS{
                            if !q.get(key).is_empty() && !matches!(key,"show"|"values"){
                                <input type="hidden" name=(key) value=(q.get(key))>
                            }
                        }
                    } else if !q.get("hq").is_empty() {
                        <input type="hidden" name="hq" value=(q.get("hq"))>
                    }
                    <input type="hidden" name="period" value=(period)>
                    if !q.get("against").is_empty() {<input type="hidden" name="against" value=(q.get("against"))>}
                    if !exclusions.is_empty() {<input type="hidden" name="exclude-worlds" value=(q.get("exclude-worlds"))>}
                    if !q.get("compare-buy-from").is_empty() {<input type="hidden" name="compare-buy-from" value=(q.get("compare-buy-from"))>}
                    if let Some(target)=need {<input type="hidden" name="need" value=(target)>}
                    if !order.is_empty() {<input type="hidden" name="order" value=(order)>}
                    if !dir.is_empty() {<input type="hidden" name="dir" value=(dir)>}
                    <button aria-label="Go to selected market">"Go"</button>
                </form>
                <nav class="tc-tabs tc-scopes" aria-label=(td_string!(locale, topcoat_price_scope))>
                    for (place,kind) in scopes.into_iter().flatten() {
                        <a (crate::topcoat::intent(cx, q.url(&[("market",place),("page",""),("pick","")])))
                            aria-label=(format!("{kind} · {}", place.replace('-', " "))) title=(place.replace('-', " ")) aria-current=((place==name).to_string())>(kind)</a>
                    }
                </nav>
                <nav class="tc-tabs tc-quality" aria-label=(quality_filter_aria)>
                    for (key,label) in controls {
                        <a data-filter-quality=(key) (crate::topcoat::intent(cx, q.url(&[("quality",key),("page","")]))) aria-current=((key==q.get("quality")).to_string())>(label)</a>
                    }
                </nav>
                <div class="tc-nearby">
                    if options.len()>1 || hidden>0 {
                        <div class="tc-omit">
                            <details>
                                <summary>(if hidden==0 {filter_worlds_label.to_owned()}else{format!("Hiding {hidden} of {} listing worlds",options.len())})</summary>
                                <form method="get" data-tc-browse="true" action="#overview">
                                    for (key,value) in &q.0 {
                                        if !matches!(key.as_str(),"exclude-worlds"|"page"|"pick"|"full") && !value.is_empty() {
                                            <input type="hidden" name=(key) value=(value)>
                                        }
                                    }
                                    <fieldset>
                                        <legend>"Hide these worlds from listings, depth and stack planning. Sales history is unchanged."</legend>
                                        <div>
                                            for w in &options {
                                                <label><input type="checkbox" name="exclude-worlds" value=(w.id) checked=(exclusions.contains(&w.id))>(&w.name)</label>
                                            }
                                        </div>
                                    </fieldset>
                                    <button type="submit" class="tc-view-button">(apply_exclusions_label)</button>
                                </form>
                            </details>
                            if hidden>0 {<a (crate::topcoat::intent(cx, restore))>(show_all_worlds_label)</a>}
                        </div>
                    }
                </div>
                <span class="tc-dim" id="tc-updated" data-freshness=(freshness)>(cadence)" · " if confidence.suspicious {<span class="tc-confidence tc-loss" data-level=(confidence.level) data-suspicious="true" title=(&confidence.detail)>(&confidence.label)</span>" · "}(updated) if let Some(at)=checked {(if is_en && freshness=="fresh" {" "} else {" · "})(moment_in(locale, at))}</span>
                if !watch.is_empty() {
                    <div class="tc-live" id="tc-watch" hidden="hidden" data-filter=(&watch) data-recent=(days.is_none().to_string())>
                        <span id="tc-live-status" role="status"></span>
                        <button type="button" id="tc-live-toggle" class="tc-view-button" title="Follow new listings and sales for this item">(go_live_label)</button>
                    </div>
                }
            </div>
            <a class="tc-skip-source" href="#listings">(if is_en{"Skip to listings"}else{td_string!(locale, item_view_nav_listings)})</a>
            } else {
                <span class="tc-dim" id="tc-updated" data-freshness=(freshness)>(cadence)" · " if confidence.suspicious {<span class="tc-confidence tc-loss" data-level=(confidence.level) data-suspicious="true" title=(&confidence.detail)>(&confidence.label)</span>" · "}(updated) if let Some(at)=checked {(if is_en && freshness=="fresh" {" "} else {" · "})(moment_in(locale, at))}</span>
            }
            answer_card(worth:&worth,q:q,id:id)
            item_prices(snapshot:&snapshot,site:site,q:q)
            if detailed {
                item_sections(locale:locale,sections:&sections,q:q)
            }
        </section>
    };
    let (content_res, extra_res) = tokio::join!(content.single(), async {
        match view {
            "verdicts" => {
                Some(verdicts::render(site, entry, name, &data, quality_filter, full).await)
            }
            "basket" => Some(basket::render(site, path, name, id, need, &data.listings).await),
            "sources" => Some(sources_html),
            _ => None,
        }
    });
    let content = content_res.ok()?.render(cx);
    let extra = match extra_res {
        Some(Some(html)) => Some(html),
        Some(None) => return None,
        None => None,
    };
    // Statistics and the other tabs need the entire book, but none needs
    // the order of listings outside the visible page.
    let visible_listings = if view == "listings" {
        crate::web::agent::analyzers::ranked_page(data.listings, offset, PAGE, |(a, _), (b, _)| {
            listings_sort_cmp(a, b, order, ascending)
        })
        .0
    } else {
        Vec::new()
    };
    // A wrapped gil value reads as two prices. Give the whole page of rows
    // the same numeric columns, including the sortable table headers.
    let large_amounts = match view {
        "listings" => visible_listings
            .iter()
            .any(|(l, _)| large_price(l.price_per_unit, l.quantity)),
        "sales" => data
            .sales
            .iter()
            .skip(offset)
            .take(PAGE)
            .any(|s| large_price(s.price_per_item, s.quantity)),
        _ => false,
    };
    let show_datacenter = selected.as_region().is_some();
    let all_qualities_label = td_string!(locale, all_qualities);
    let listings_heading = td_string!(locale, item_view_nav_listings);
    let sources_link_label = if is_en {
        "Sources & uses"
    } else {
        td_string!(locale, item_view_nav_sources)
    };
    let prev_label = if is_en { "← Previous" } else { "←" };
    let next_label = if is_en { "Next →" } else { "→" };
    let sold_utc = if is_en {
        "Sold · UTC".to_owned()
    } else {
        format!("{} · UTC", td_string!(locale, sale_history_col_time_sold))
    };
    let mut secondary = view! {
        <section id="listings">
            if !detailed {
                <div class="tc-book-heading">
                    <a href="#overview" title="Back to item overview">(&entry.name)</a>
                    <span>(name.replace('-', " "))" · "(match quality_filter {Some(hq)=>site.quality(hq),None=>all_qualities_label})</span>
                </div>
                item_sections(locale:locale,sections:&sections,q:q)
            } else {
                <div class="tc-title"><h2>(listings_heading)" · "(name)</h2><a href="#market-history">"Back to chart ↑"</a></div>
            }
            if view=="worlds" {
                <form method="get" data-tc-browse="true" action=(format!("{origin_path}#listings")) class="tc-controls tc-stack-search">
                    if origin!=name {<a class="tc-return-market" (crate::topcoat::intent(cx, sections.back(q)))>"← "(origin)</a>}
                    <input type="hidden" name="view" value="worlds">
                    <input type="hidden" name="market" value=(name)>
                    for (key,value) in &q.0 {
                        if !matches!(key.as_str(),"market"|"view"|"need"|"page"|"full"|"pick") && !value.is_empty(){
                            <input type="hidden" name=(key) value=(value)>
                        }
                    }
                    <label>(if is_en{"Minimum units"}else{td_string!(locale, bulk_basket_quantity_aria)})<input type="number" name="need" min="1" max="9999" required="required" value=(need.map(|n|n.to_string()).unwrap_or_default()) placeholder=(td_string!(locale, a11y_units))></label>
                    <button>(if is_en{"Find cheapest stack"}else{td_string!(locale, search)})</button>
                    if need.is_some(){<a class="tc-clear-target" (crate::topcoat::intent(cx, format!("{}#listings",q.url(&[("need",""),("quantity",""),("page","")]))))>(if is_en{"Clear target"}else{td_string!(locale, inbox_clear_all)})</a>}
                </form>
            }
            if let Some((skip_href, skip_label)) = section_skip_link_in(locale, view) {
                <a href=(skip_href) class="tc-skip-source">(skip_label)</a>
            } else if count==0 {
                <div class="tc-no-offers">
                    if is_en {
                        <p>"No matching records for "(name)" · "(if view=="sales"{"no recent sales"}else{"no available listings"})
                            if let Some(high)=quality_filter {" in "(site.quality(high))}"."</p>
                    } else {
                        <p>(name)" · "(if view=="sales"{td_string!(locale, item_verdict_no_recent_sales)}else{td_string!(locale, no_listings)})
                            if let Some(high)=quality_filter {" · "(site.quality(high))}</p>
                    }
                    <nav class="tc-links" aria-label="Try another market or source">
                        if quality_filter.is_some() {<a (crate::topcoat::intent(cx, q.url(&[("quality",""),("page","")])))>(all_qualities_label)</a>}
                        if hidden>0 && view!="sales" {<a (crate::topcoat::intent(cx, restore))>(show_all_worlds_label)</a>}
                        if name!=region.name {<a (crate::topcoat::intent(cx, q.url(&[("market",&region.name),("page","")])))>(if is_en{"Check "}else{""})(&region.name)</a>}
                        <a (crate::topcoat::intent(cx, format!("{}#sources",q.url(&[("view","sources"),("page","")]))))>(sources_link_label)</a>
                    </nav>
                </div>
            } else {
                if view=="sales" {
                    <p class="tc-dim" data-testid="sales-summary">
                        (td_string!(locale, median_label))" "<span class="tc-gil">(amount_in(locale, median))</span>
                        " · "(td_string!(locale, recent_average))" "<span class="tc-gil">(amount_in(locale, average))</span>
                    </p>
                }
                <div class="tc-scroll"><table data-view=(view) data-large-prices=(large_amounts) role="table">
                    if view=="worlds" {
                        let visible_stock = &stock[offset.min(stock.len())..(offset + PAGE).min(stock.len())];
                        worlds_table(
                            locale:locale,
                            worlds:worlds,
                            q:q,
                            id:id,
                            name:name,
                            quality_filter:quality_filter,
                            need:need,
                            show_datacenter:show_datacenter,
                            stock_columns:stock_columns,
                            most_units:most_units,
                            rows:visible_stock,
                        )
                    } else if view=="sales" {
                        <thead><tr>
                            <th>(td_string!(locale, world))</th>
                            <th>(td_string!(locale, lists_workspace_quality))</th>
                            <th>(td_string!(locale, cart_listing_unit_price))</th>
                            <th>(td_string!(locale, cart_qty))</th>
                            <th>(if is_en{"Total gil"}else{td_string!(locale, bulk_basket_col_total)})</th>
                            <th>(if is_en{"Buyer"}else{td_string!(locale, sale_history_col_purchaser)})</th>
                            <th>(&sold_utc)</th>
                        </tr></thead>
                        <tbody>
                            for s in data.sales.iter().skip(offset).take(PAGE){
                                <tr><th>(site.world(s.world_id))</th><td><span class="tc-grade" data-hq=(if s.hq{"true"}else{"false"})>(site.quality(s.hq))</span></td><td class="tc-gil">(site.gil(s.price_per_item))</td><td>(s.quantity)</td>
                                    <td class="tc-gil">(site.gil(i64::from(s.price_per_item)*i64::from(s.quantity)))</td><td>(s.buyer_name.as_deref().unwrap_or("—"))</td><td>(site.date_short_naive(s.sold_date))</td></tr>
                            }
                        </tbody>
                    } else if view=="depth" {
                        <thead><tr><th>"Up to (gil)"</th><th>"Units at price"</th><th>"Cumulative units"</th><th>"Total cost before tax"</th></tr></thead>
                        <tbody>
                            for tier in book.iter().skip(offset).take(PAGE) {
                                <tr><th class="tc-gil">(site.gil(tier.price))</th><td>(site.gil(tier.units))</td><td>(site.gil(tier.cumulative))</td><td class="tc-gil">(site.gil(tier.cost))</td></tr>
                            }
                        </tbody>
                    } else {
                        listings_table(
                            locale:locale,
                            worlds:worlds,
                            q:q,
                            id:id,
                            order:order,
                            ascending:ascending,
                            show_datacenter:show_datacenter,
                            rows:&visible_listings,
                        )
                    }
                </table></div>
                <nav aria-label="Market pages" class="tc-pager">
                    if page>1 {<a (crate::topcoat::intent(cx, format!("{}#listings",q.url(&[("page",&(page-1).to_string())]))))>(prev_label)</a>}
                    <span>(offset+1)"–"((offset+PAGE).min(count))(if is_en{" of "}else{" / "})(count)</span>
                    if page*PAGE<count {<a (crate::topcoat::intent(cx, format!("{}#listings",q.url(&[("page",&(page+1).to_string())]))))>(next_label)</a>}
                </nav>
            }
            if !matches!(view,"basket"|"sources"|"verdicts") {
            <nav class="tc-links" aria-label="More item tools">
                    <a id="sources" (crate::topcoat::intent(cx, format!("{}#sources",q.url(&[("view","sources"),("page","")]))))>(if is_en{"Recipes & vendors"}else{td_string!(locale, item_view_nav_sources)})</a>
                    <a id="related" (crate::topcoat::intent(cx, format!("{}#related",q.url(&[("view","sources"),("page","")]))))>(if is_en{"Related items"}else{td_string!(locale, related_items_title)})</a>
                <a data-topcoat-link="never" href=(format!("{}#item-verdicts",q.url(&[("view","verdicts"),("page","")])))>(td_string!(locale, item_view_nav_sell_craft))" →"</a>
                <a data-topcoat-link="never" href=(format!("{}#bulk-basket",q.url(&[("view","basket"),("page","")])))>(if is_en{"Plan a bulk purchase"}else{td_string!(locale, bulk_basket_title)})" →"</a>
                <a href=(format!("/itemcard/{name}/{id}")) download=(format!("ultros-{name}-{id}.png")) rel="nofollow">"Download PNG ↓"</a>
            </nav>
            }
        </section>
    }.single().await.ok()?.render(cx);
    let page_title = if is_en {
        format!("{} prices on {name}", entry.name)
    } else {
        format!("{} · {name}", entry.name)
    };
    let page_desc = if is_en {
        format!(
            "Check current listings, market depth and recent sales for {} on {name}.",
            entry.name
        )
    } else {
        td_string!(
            locale,
            item_view_meta_description,
            name = entry.name.as_str(),
            world = name
        )
    };
    let mut page = site.page(page_title, page_desc, content);
    page.placement = if detailed || days.is_some() || has_trade {
        Placement::ItemHistory
    } else {
        Placement::Item
    };
    if let Some(plan) = extra {
        secondary.push_str(&plan);
    }
    page.styles = if view == "sources" {
        &["item", "map", "sources"]
    } else {
        &["item"]
    };
    page.secondary = secondary.into();
    if detailed {
        page.styles = &["item", "study"];
        let (classic_href, chart) = history::prepare(site, q, name, id, latest)?;
        page.classic_href = classic_href;
        page.deferred = Some(
            async move {
                if let Some(verification) = verification {
                    let (mut trade, chart) = futures::join!(verification, chart);
                    trade.push_str(&chart);
                    trade
                } else {
                    chart.await
                }
            }
            .boxed()
            .shared(),
        );
        return Some(page);
    }
    // Classic reads the market from the path, including after a change
    // made from the scope picker or the world comparison.
    page.classic_href = classic_item_href(path, q, now);
    // Publish prices and navigation before a slow optional history query.
    // Hold six small tiers across the stream, never the entire listing book.
    let tiers = book.iter().take(6).cloned().collect::<Vec<_>>();
    let mut markets = Markets {
        locale,
        primary: name.to_owned(),
        series: Some(series_path(name, id, chart_filter)),
        facts,
        refresh: if partial && days.is_some() {
            Refresh::Book
        } else {
            refresh
        },
        world_pair,
        ..Default::default()
    };
    // Reuse the existing scope picker for the main market. The optional
    // selector in the deferred fragment never delays the listing book.
    if !partial {
        markets.choices = super::discovery::sorted_market_choices(worlds, name);
    }
    let api = site.api.clone();
    let deferred_worlds = site.state.world_helper.clone();
    let query = item_site.query;
    let chart_fallback = if is_en {
        "<p>Chart unavailable.</p>".to_owned()
    } else {
        format!("<p>{}</p>", td_string!(locale, market_history_unavailable))
    };
    page.deferred = Some(
        async move {
            let summary = async {
                let samples = match days {
                    _ if markets.refresh == Refresh::Book => None,
                    Some(days) => {
                        let peer = query.get("against");
                        let (main, other) = futures::join!(
                            historical(
                                &api,
                                locale,
                                &markets.primary,
                                id,
                                days,
                                chart_filter,
                                now
                            ),
                            async {
                                if peer.is_empty() {
                                    None
                                } else {
                                    historical(&api, locale, peer, id, days, chart_filter, now)
                                        .await
                                }
                            }
                        );
                        markets.other = other;
                        main
                    }
                    None => Some(PlotData {
                        wire: serde_json::json!({"sales": wire_sales(recent_sales.iter().map(|s| (
                            s.sold_date.and_utc().timestamp(), s.price_per_item, s.quantity, s.hq, s.world_id
                        )))}),
                        samples: format_recent_samples(locale, recent_sales, &deferred_worlds),
                        interval: None,
                    }),
                };
                charts(samples, &query, &tiers, markets)
                    .await
                    .unwrap_or(chart_fallback)
            };
            if let Some(verification) = verification {
                let (mut trade, chart) = futures::join!(verification, summary);
                trade.push_str(&chart);
                trade
            } else {
                summary.await
            }
        }
        .boxed()
        .shared(),
    );
    Some(page)
}

fn large_price(unit: i32, quantity: i32) -> bool {
    unit >= 1_000_000 || i64::from(unit) * i64::from(quantity) >= 10_000_000
}

/// Keep the readings in the accessible list, and the geometry in one price
/// line and one bar path. The client reads SVGPointList for the cursor.
struct Markets {
    locale: Locale,
    refresh: Refresh,
    primary: String,
    world_pair: bool,
    choices: Vec<String>,
    other: Option<PlotData>,
    series: Option<String>,
    facts: String,
}

impl Default for Markets {
    fn default() -> Self {
        Self {
            locale: Locale::en,
            refresh: Refresh::default(),
            primary: String::new(),
            world_pair: false,
            choices: Vec::new(),
            other: None,
            series: None,
            facts: String::new(),
        }
    }
}

/// A better price on another world. `far` names its data center when the
/// reader would have to change that too.
#[derive(Clone, Debug, PartialEq)]
struct Elsewhere {
    price: i32,
    world: String,
    far: Option<String>,
}

impl Elsewhere {
    fn place(&self) -> String {
        match &self.far {
            Some(dc) => format!("{} ({dc})", self.world),
            None => self.world.clone(),
        }
    }
}

#[derive(Default)]
struct AreaPrices<'a> {
    /// Narrowest first.
    areas: Vec<(&'a str, overview::Floors)>,
    /// The item, its ingredients and theirs, where the reader buys materials.
    materials: Option<overview::Floors>,
}

/// The cheapest offers around this market. These add to the page, so a slow
/// market service leaves the tiles out instead of holding up the listings.
async fn area_prices<'a>(
    state: &WebState,
    id: i32,
    areas: &[&'a str],
    materials: Option<&str>,
) -> AreaPrices<'a> {
    let read = |area: String, ids: Vec<i32>| async move {
        tokio::time::timeout(
            std::time::Duration::from_millis(900),
            crate::web::agent::prices_for_items(state, &area, ids),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .map(std::sync::Arc::new)
    };
    // Materials usually come from one of the same areas. Ask once.
    let wanted = materials;
    let (found, materials) = tokio::join!(
        futures::future::join_all(areas.iter().map(|area| {
            let shared = materials == Some(*area);
            async move {
                if shared {
                    return None;
                }
                read((*area).to_owned(), vec![id]).await
            }
        })),
        async { read(materials?.to_owned(), verdicts::craft_price_items(id)).await }
    );
    AreaPrices {
        areas: areas
            .iter()
            .copied()
            .zip(found)
            .filter_map(|(area, prices)| {
                let shared = wanted == Some(area);
                Some((area, if shared { materials.clone()? } else { prices? }))
            })
            .collect(),
        materials,
    }
}

/// The figures behind the answer at the top of the page.
struct Worth {
    locale: Locale,
    high: bool,
    fair: Option<answer::Fair>,
    last: Option<answer::Sold>,
    sales: usize,
    flagged: bool,
    floor: Option<(i32, String)>,
    elsewhere: Option<Elsewhere>,
    vendor: Option<i32>,
    single: bool,
    split: bool,
    checked: Option<i64>,
    now: i64,
}

impl Worth {
    fn grade(&self) -> String {
        match (self.split, self.high) {
            (false, _) => String::new(),
            (_, high) => format!("{} ", quality_in(self.locale, high)),
        }
    }

    /// One sentence about today's cheapest offer.
    fn asking(&self) -> String {
        let locale = self.locale;
        let Some((price, world)) = &self.floor else {
            return td_string!(locale, topcoat_no_offers_here, grade = self.grade());
        };
        let asked = answer::short_in(locale, *price);
        let text = if self.single {
            td_string!(locale, topcoat_cheapest_here, price = asked)
        } else {
            td_string!(locale, topcoat_cheapest_on, price = asked, world = world)
        };
        match &self.fair {
            Some(fair) => td_string!(
                locale,
                topcoat_sentence_versus,
                text = text,
                versus = answer::against_in(locale, *price, fair)
            ),
            None => td_string!(locale, topcoat_sentence, text = text),
        }
    }

    /// What to do about it. The cheapest source wins, unless all are dear.
    fn advice(&self) -> Option<Advice> {
        let locale = self.locale;
        let floor = self.floor.as_ref().map(|(price, _)| *price);
        let market = [self.elsewhere.as_ref().map(|e| e.price), floor]
            .into_iter()
            .flatten()
            .min();
        let plain = |text: String| Some(Advice { text, away: None });
        if let Some(npc) = self.vendor
            && market.is_none_or(|p| npc <= p)
        {
            return plain(td_string!(
                locale,
                topcoat_advice_npc,
                price = answer::short_in(locale, npc)
            ));
        }
        let dear = |price: i32| {
            self.fair
                .as_ref()
                .is_some_and(|f| i64::from(price) * 4 > i64::from(f.high) * 5)
        };
        if let Some(there) = &self.elsewhere {
            let (world, price) = (there.place(), answer::short_in(locale, there.price));
            return Some(Advice {
                text: if dear(there.price) {
                    td_string!(locale, topcoat_advice_dear, world = world, price = price)
                } else {
                    td_string!(locale, topcoat_advice_buy_on, world = world, price = price)
                },
                away: Some(there.world.clone()),
            });
        }
        let price = floor?;
        let fair = self.fair.as_ref()?;
        if dear(price) {
            plain(td_string!(locale, topcoat_advice_wait).to_owned())
        } else if price < fair.low {
            plain(td_string!(locale, topcoat_advice_good).to_owned())
        } else {
            None
        }
    }

    fn reasons(&self) -> Vec<String> {
        let locale = self.locale;
        let mut why = Vec::new();
        if let Some(fair) = &self.fair {
            why.push(td_string!(
                locale,
                topcoat_why_sample,
                count = fair.sales,
                grade = self.grade(),
                days = fair.days,
                low = i18n::gil_in(locale, fair.low),
                high = i18n::gil_in(locale, fair.high),
                mid = i18n::gil_in(locale, fair.mid)
            ));
            if let Some((n, price)) = fair.drift {
                why.push(td_string!(
                    locale,
                    topcoat_why_drift,
                    count = n,
                    price = answer::short_in(locale, price)
                ));
            }
            if fair.ignored > 0 {
                why.push(td_string!(
                    locale,
                    topcoat_why_ignored,
                    count = fair.ignored
                ));
            }
            why.push(td_string!(
                locale,
                topcoat_why_last,
                ago = answer::ago_in(locale, self.now - fair.last)
            ));
        } else {
            why.push(td_string!(
                locale,
                topcoat_why_thin,
                grade = self.grade(),
                count = self.sales
            ));
        }
        if self.flagged {
            why.push(td_string!(locale, topcoat_why_flagged).to_owned());
        }
        if let Some(at) = self.checked {
            why.push(td_string!(
                locale,
                topcoat_why_checked,
                ago = answer::ago_in(locale, self.now - at)
            ));
        }
        if self.elsewhere.is_some() {
            why.push(td_string!(locale, topcoat_why_travel).to_owned());
        }
        why
    }
}

/// `away` is the world the advice sends the reader to.
#[derive(Debug, PartialEq)]
struct Advice {
    text: String,
    away: Option<String>,
}

#[::topcoat::view::component]
async fn answer_card(
    cx: &::topcoat::context::Cx,
    worth: &Worth,
    q: &Query,
    id: i32,
) -> ::topcoat::Result<impl ::topcoat::view::View> {
    use ::topcoat::view::view;
    let locale = worth.locale;
    let is_en = locale == Locale::en;
    let (level, label) = worth.fair.as_ref().map_or(
        (
            "none",
            if is_en {
                "Not enough sales"
            } else {
                td_string!(locale, sales_cadence_not_enough_data)
            },
        ),
        |f| f.confidence_in(locale, worth.flagged),
    );
    let headline = match (&worth.fair, worth.last) {
        (Some(fair), _) => td_string!(
            locale,
            topcoat_fair_price,
            grade = worth.grade(),
            range = fair.range_in(locale)
        ),
        (None, Some(last)) => td_string!(
            locale,
            topcoat_fair_thin,
            grade = worth.grade(),
            price = answer::short_in(locale, last.price),
            ago = answer::ago_in(locale, worth.now - last.at)
        ),
        (None, None) => td_string!(locale, topcoat_fair_none, grade = worth.grade()),
    };
    let worth_high = worth.high;
    let advice = worth.advice();
    let flip_cta = if is_en {
        "Check flip →".to_owned()
    } else {
        format!("{} →", td_string!(locale, item_compare_flip_route))
    };
    Ok(view! {
        <section id="tc-answer" aria-label=(td_string!(locale, topcoat_price_summary)) data-level=(level)>
            <p><strong>(headline)</strong>" "(worth.asking())
                if let Some(advice)=&advice {
                    " "
                    if let Some(world)=&advice.away {<b><a (crate::topcoat::intent(cx, overview::world_href(q, world, id)))>(&advice.text)</a></b>}
                    else {<b>(&advice.text)</b>}
                }
            </p>
            <details>
                <summary><span class="tc-confidence" data-level=(level)>(label)</span>" · "(td_string!(locale, topcoat_why))</summary>
                <ul>for reason in worth.reasons(){<li>(reason)</li>}</ul>
            </details>
            // Without the button when that very trade is already open below.
            if let Some(there)=worth.elsewhere.as_ref().filter(|e|!q.get("compare-buy-from").eq_ignore_ascii_case(&e.world)) {
                <span class="tc-actions">
                    <a class="tc-view-button" (crate::topcoat::intent(cx, overview::flip_check_href(q, &there.world, worth_high)))>(flip_cta)</a>
                </span>
            }
        </section>
    })
}

const FACT_LISTINGS: usize = 400;

/// Everything the interactive panel needs beside the history: today's book,
/// other ways to get the item, and what to call each world.
fn market_facts(
    site: &Site<'_>,
    selected: ultros_api_types::world_helper::AnyResult<'_>,
    id: i32,
    mut book: Vec<(i32, i32, bool, i32)>,
    elsewhere: &[Option<Elsewhere>; 2],
    hq_available: bool,
    now: i64,
) -> String {
    use serde_json::json;
    use ultros_api_types::game_history::{patches_for_track, track_for_region, version_label};
    let worlds = &site.state.world_helper;
    let region = worlds.get_region(selected);
    book.sort_unstable();
    let listings = book.len();
    book.truncate(FACT_LISTINGS);
    let vendors = vendor_price_map();
    let recipes = crate::web::agent::recipes_by_output()
        .get(&ItemId(id))
        .into_iter()
        .flatten()
        .take(4)
        .map(|recipe| {
            json!({
                "id": recipe.key_id.0,
                "yield": recipe.amount_result.max(1),
                "parts": ultros_crafting::cost::IngredientsIter::new(recipe)
                    .filter(|(part, n)| part.0 > 0 && *n > 0)
                    .map(|(part, n)| json!([part.0, site.item_name(part.0), n, vendors.get(&part.0)]))
                    .collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<_>>();
    json!({
        "now": now,
        "item": id,
        "market": selected.get_name(),
        "world": selected.as_world().map(|w| w.id),
        "region": region.name,
        "hq": hq_available,
        "book": book.iter().map(|(price, units, hq, world)| json!([price, units, u8::from(*hq), world])).collect::<Vec<_>>(),
        "listings": listings,
        "vendor": vendors.get(&id),
        "elsewhere": (0..2).filter_map(|hq: usize| elsewhere[hq].as_ref().map(|e| json!([e.world, e.price, hq]))).collect::<Vec<_>>(),
        "recipes": recipes,
        "worlds": region.datacenters.iter().flat_map(|dc| dc.worlds.iter().map(move |w| json!([w.id, w.name, dc.name]))).collect::<Vec<_>>(),
        "patches": patches_for_track(track_for_region(&region.name))
            .filter_map(|p| {
                let at = p.released.and_hms_opt(0, 0, 0)?.and_utc().timestamp();
                (at > now - 400 * 86_400 && at <= now).then(|| json!([at, version_label(p.version)]))
            })
            .collect::<Vec<_>>(),
        "signed": site.user.is_some(),
    })
    .to_string()
}

async fn charts(
    samples: Option<PlotData>,
    q: &Query,
    book: &[Tier],
    markets: Markets,
) -> Option<String> {
    let locale = markets.locale;
    let is_en = locale == Locale::en;
    let unavailable = samples.is_none();
    let samples = samples.unwrap_or_default();
    let interval = samples.interval;
    let label = sample_label(interval);
    let period = q.get("period");
    let period_link = |key: &str| {
        let query = q.url(&[
            ("period", key),
            (
                "against",
                if key.is_empty() { "" } else { q.get("against") },
            ),
            ("range", ""),
            ("from", ""),
            ("to", ""),
        ]);
        format!("{query}#market-history")
    };
    let max_units = book.last().map_or(1, |t| t.cumulative);
    let against = q.get("against");
    // A coarser server-selected window cannot be compared bucket for
    // bucket. Be explicit instead of pairing observations at nearby times.
    let mut note = None;
    let other = match markets.other.as_ref() {
        None if !against.is_empty() => {
            note = Some(format!(
                "History for {against} is unavailable. Showing {} only.",
                markets.primary
            ));
            None
        }
        Some(data) if data.samples.is_empty() => {
            note = Some(format!("No recorded sales on {against} in this window."));
            None
        }
        Some(data) if data.interval != interval => {
            note =
                Some("These markets returned different time intervals. Try another period.".into());
            None
        }
        value => value,
    };
    let comparing = other.is_some();
    let plot::Plot {
        lines,
        readings,
        low,
        high,
        clipped,
        start,
        end,
        width,
        latest_overlap,
        show_band,
        split_quality,
    } = plot::draw_in(locale, &samples, other, [&markets.primary, against]);
    let n = readings.len();
    let fill = if !show_band
        && !comparing
        && !split_quality
        && lines[0].segments.len() == 1
        && samples.samples.len() > 1
    {
        Some(format!("6,145 {} 794,145", lines[0].segments[0]))
    } else {
        None
    };
    let mut parts = vec![serde_json::json!({"name": markets.primary, "history": samples.wire})];
    if let Some(other) = other {
        parts.push(serde_json::json!({"name": against, "history": other.wire}));
    }
    let history = serde_json::Value::from(parts).to_string();
    let extremes = format!(
        "Lowest {}, highest {}{}.",
        i18n::gil_in(locale, low),
        i18n::gil_in(locale, high),
        match clipped {
            0 => String::new(),
            1 => ", with 1 sale above that".to_owned(),
            n => format!(", with {n} above that"),
        }
    );
    let aria = if comparing {
        format!(
            "Median prices and units sold for {} and {against}. See Chart values for each reading.",
            markets.primary
        )
    } else if split_quality {
        "NQ and HQ sales over time, with a line through typical prices. Bars show units. See Chart values for each sale.".into()
    } else {
        "Unit price above transaction volume. See Chart values for each reading.".into()
    };
    let axis_time = |timestamp| {
        chrono::DateTime::from_timestamp(timestamp, 0)
            .map(|time| {
                if start.div_euclid(86_400) == end.div_euclid(86_400) {
                    time.format("%H:%M").to_string()
                } else if end - start < 172_800 {
                    i18n::format_date_short(locale, time)
                } else if is_en {
                    time.format("%b %d").to_string()
                } else {
                    i18n::format_date_day(locale, time.date_naive())
                }
            })
            .unwrap_or_default()
    };
    let chart_heading = if is_en {
        "Price & volume"
    } else {
        td_string!(locale, market_history_aria)
    };
    let period_tabs = [
        (
            "",
            if is_en {
                "Recent"
            } else {
                td_string!(locale, sale_history)
            },
        ),
        (
            "7",
            if is_en {
                "7D"
            } else {
                td_string!(locale, chart_range_7d)
            },
        ),
        (
            "30",
            if is_en {
                "30D"
            } else {
                td_string!(locale, chart_range_30d)
            },
        ),
        (
            "90",
            if is_en {
                "90D"
            } else {
                td_string!(locale, chart_range_90d)
            },
        ),
        (
            "365",
            if is_en {
                "1Y"
            } else {
                td_string!(locale, chart_range_1y)
            },
        ),
    ];
    let compare_btn = if period.is_empty() {
        if is_en {
            "Compare 30D"
        } else {
            td_string!(locale, item_compare_action)
        }
    } else {
        td_string!(locale, item_compare_action)
    };
    let remove_label = td_string!(locale, lists_workspace_remove);
    let chart_values_label = if is_en {
        "Chart values"
    } else {
        td_string!(locale, a11y_chart_data)
    };
    let unit_price_label = td_string!(locale, cart_listing_unit_price);
    Some(markup! {cx;
        <details id="tc-chart-fold" open=(!period.is_empty() || !against.is_empty())>
        <summary>
            <span>(chart_heading)<small>"Sales and listings"</small></span>
            <svg viewBox="0 0 800 150" preserveAspectRatio="none" aria-hidden="true">
                <use href="#tc-thumb-primary"></use>
                <use href="#tc-thumb-peer" class="tc-thumb-alt"></use>
            </svg>
        </summary>
        <div class="tc-charts">
            if markets.refresh != Refresh::Book {
            <section id="market-history">
                if markets.refresh == Refresh::Full {
                <div class="tc-title"><h2>(chart_heading)</h2>
                    <nav class="tc-tabs" aria-label="Price history window">
                        for (key,title) in period_tabs{
                            <a (crate::topcoat::intent(cx, period_link(key))) aria-current=((key==period).to_string())>(title)</a>
                        }
                    </nav>
                </div>
                <form class="tc-compare" action="#market-history" method="get" data-tc-browse="true">
                    for (key,value) in &q.0 {
                        if !matches!(key.as_str(),"against"|"period"|"full") && !value.is_empty() {
                            <input type="hidden" name=(key) value=(value)>
                        }
                    }
                    <input type="hidden" name="period" value=(if period.is_empty(){"30"}else{period})>
                    <label for="tc-against">(&markets.primary)" vs"</label>
                    <select id="tc-against" name="against" data-place="true" required="required">
                        <option value="">(if is_en{"Choose market"}else{td_string!(locale, a11y_choose_world)})</option>
                        for place in &markets.choices {<option selected=(place==against)>(place)</option>}
                    </select>
                    <button class="tc-view-button">(compare_btn)</button>
                    if !against.is_empty() {
                        <a (crate::topcoat::intent(cx, format!("{}#market-history",q.url(&[("market",against),("against",&markets.primary),("page","")])))) aria-label="Swap compared markets">"Swap"</a>
                        <a (crate::topcoat::intent(cx, format!("{}#market-history",q.url(&[("against","")]))))>(remove_label)</a>
                    }
                </form>
                if markets.world_pair && !against.is_empty() && q.get("compare-buy-from")!=against {
                    <a class="tc-verify" (crate::topcoat::intent(cx, format!("{}#tc-trade",q.url(&[("compare-buy-from",against)]))))>"Check a flip from "(against)" → "(&markets.primary)</a>
                }
                }
                <div id="tc-market-series" data-history=(history) data-series=(markets.series.as_deref()) data-period=(period) data-comparing=(comparing.to_string())>
                if unavailable {
                    <p class="tc-note">(if is_en{"This price history is unavailable. "}else{td_string!(locale, market_history_unavailable)}) if !is_en{" "}<a (crate::topcoat::intent(cx, period_link("")))>(if is_en{"See recent sales"}else{td_string!(locale, sale_history)})</a> if is_en{" or try again later."}</p>
                } else if n>1 || (comparing && n>0) {
                    if let Some(message)=&note {<p class="tc-chart-hint" role="status">(message)</p>}
                    if comparing {
                        <p class="tc-spread">
                            if let Some(message)=&latest_overlap {<strong>"Last shared interval"</strong>" "(message)}
                            else {"No intervals with sales in both markets."}
                        </p>
                    }
                    <div class="tc-axis">
                        <span class="tc-key">
                            if comparing {<span>(&markets.primary)</span><span class="tc-alt">(against)</span>}
                            else if split_quality {<span>(quality_in(locale, false))</span><span class="tc-alt">(quality_in(locale, true))</span>}
                            else {<span>(if interval.is_some(){td_string!(locale, median_label)}else{"Typical price"})</span>if show_band {<span class="tc-range">"Middle 50%"</span>}<span>(td_string!(locale, market_movers_units))</span>}
                        </span><span>(n)" "(&label)</span>
                    </div>
                    <svg class="tc-plot" viewBox="0 0 800 195" preserveAspectRatio="none" role="img" aria-label=(&aria)>
                        <defs><linearGradient id="tc-price-fill" x1="0" y1="0" x2="0" y2="1">
                            <stop offset="0%" stop-color="currentColor" stop-opacity=".38"></stop>
                            <stop offset="100%" stop-color="currentColor" stop-opacity=".02"></stop>
                        </linearGradient></defs>
                        <path d="M0 10H800 M0 75H800 M0 140H800" stroke="currentColor" opacity=".16"></path>
                        for band in &lines[0].bands {
                            <polygon class="tc-band" points=(band) fill="currentColor" opacity=".22"></polygon>
                        }
                        if let Some(points)=&fill {<polygon points=(points) fill="url(#tc-price-fill)"></polygon>}
                        for (side,trace) in lines.iter().enumerate() {
                            if !trace.segments.is_empty() {
                                <g class=(if side==0 {"tc-primary"} else {"tc-peer"}) fill="none" stroke="currentColor" stroke-linejoin="round" stroke-linecap="round">
                                    <g id=(if side==0 {"tc-thumb-primary"}else{"tc-thumb-peer"}) fill="none" stroke="currentColor">
                                        for points in &trace.segments {
                                            <polyline points=(points) stroke-width="2" vector-effect="non-scaling-stroke"></polyline>
                                        }
                                    </g>
                                    if !trace.dots.is_empty() {
                                        <path class="tc-dots" d=(&trace.dots) stroke-width="6" vector-effect="non-scaling-stroke"></path>
                                    }
                                    <path d=(&trace.volume) stroke-width=(width) stroke-linecap="butt" class="tc-volume"
                                        transform=(format!("translate({} 0)",if comparing{if side==0{-(width as f32)/2.}else{width as f32/2.}}else{0.}))></path>
                                </g>
                            }
                        }
                    </svg>
                    <div class="tc-axis tc-time"><span>(axis_time(start))</span><span>"UTC"</span><span>(axis_time(end))</span></div>
                    <div class="tc-axis tc-observation"><output id="tc-point" aria-live="off">(readings.last().map(String::as_str).unwrap_or_default())</output></div>
                    <details class="tc-chart-table"><summary>(chart_values_label)</summary>
                        <p class="tc-dim">(extremes)</p>
                        <ol>for reading in &readings {<li>(reading)</li>}</ol>
                    </details>
                } else {
                    // The plot can still show what is listed today.
                    <svg class="tc-plot" role="img" aria-label=(&aria) hidden="hidden"></svg>
                    <p class="tc-note">(if period.is_empty(){"At least two sales are needed to show price movement."}else if is_en{"Insufficient history for this window. Try Recent for individual sales."}else{td_string!(locale, chart_no_sales_in_window)})</p>
                }
                </div>
                if markets.refresh == Refresh::Full {
                    // Filled in once the interactive plot is ready.
                    <section id="tc-ask" aria-label="Try a selling price"></section>
                    <p class="tc-chart-links">
                        <a class="tc-chart-more" data-topcoat-link="never" href=(history::expand(q))>"Candles and price ranges →"</a>
                        <a class="tc-chart-more" (crate::topcoat::intent(cx, q.url(&[("view","depth"),("page","")])))>"All listing prices →"</a>
                    </p>
                }
            </section>
            }
            <section id="tc-market-depth" data-market=(&markets.facts)>
                <div class="tc-title"><h2>"Market depth"</h2><a (crate::topcoat::intent(cx, q.url(&[("view","depth"),("page","")])))>"All tiers →"</a></div>
                if book.is_empty(){<p class="tc-note">(if is_en{"No active offers in this selection."}else{td_string!(locale, no_listings)})</p>}
                else {
                    <div class="tc-axis"><span>(unit_price_label)</span><span>"Cumulative units"</span></div>
                    for tier in book.iter().take(6){
                        <div class="tc-depth"><span class="tc-gil">(i18n::gil_in(locale, tier.price))</span><meter min="0" max=(max_units) value=(tier.cumulative) aria-label="Units available up to this price"></meter><span>(i18n::gil_in(locale, tier.cumulative))</span></div>
                    }
                }
            </section>
        </div>
        if markets.refresh == Refresh::Full {
            <details id="tc-travel" class="tc-explore" hidden="hidden"><summary>"Where to buy"<small>"What each world charges, best first"</small></summary><div></div></details>
            <details id="tc-sources" class="tc-explore" hidden="hidden"><summary>(if is_en{"Buy, craft or vendor"}else{td_string!(locale, item_verdict_craft_heading)})<small>"The cheapest way to get it"</small></summary><div></div></details>
        }
        </details>
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classic_bulk_links_round_trip_the_order_on_the_selected_market() {
        let mut q = Query::parse(
            &"/item/5057?quantity=35&market=Aether&quality=hq&exclude-worlds=73"
                .parse()
                .unwrap(),
        );
        assert_eq!(normalize_quantity(&mut q), Some(35));
        assert_eq!(q.get("view"), "basket");
        assert_eq!(q.get("need"), "35");
        assert!(!q.0.contains_key("quantity"));
        let href = classic_item_href("/item/Aether/5057", &q, 1_780_000_024);
        assert!(href.starts_with("/item/Aether/5057?"));
        assert!(href.ends_with("#bulk-basket"));
        assert!(href.contains("full=1") && href.contains("quantity=35"));
        assert!(href.contains("quality=hq"));
        assert!(href.contains("exclude-worlds=73"));
        assert!(!href.contains("need=") && !href.contains("market="));
    }

    #[test]
    fn quantity_does_not_override_another_item_section_or_native_target() {
        for (params, target, view) in [
            ("quantity=1", Some(1), ""),
            ("quantity=bad", None, ""),
            ("quantity=50000", Some(9999), "basket"),
            ("need=8", Some(8), ""),
            ("quantity=35&need=8&view=worlds", Some(8), "worlds"),
            ("quantity=35&view=sales", Some(35), "sales"),
            ("quantity=35&view=listings", Some(35), "listings"),
            ("quantity=35&view=grid", Some(35), "grid"),
            ("quantity=35&range=7d", Some(35), ""),
            ("quantity=35&order=total", Some(35), ""),
            ("quantity=35&compare-buy-from=Faerie", Some(35), ""),
        ] {
            let mut q = Query::parse(&format!("/item/5057?{params}").parse().unwrap());
            assert_eq!(normalize_quantity(&mut q), target, "{params}");
            assert_eq!(q.get("view"), view, "{params}");
            assert_eq!(q.get("need").parse::<i32>().ok(), target, "{params}");
            assert!(!q.0.contains_key("quantity"), "{params}");
        }
    }

    #[test]
    fn large_stacks_get_full_width_amounts_even_when_the_unit_price_fits() {
        assert!(!large_price(999_999, 10));
        assert!(large_price(1_000_000, 1));
        assert!(large_price(100_000, 100));
        assert!(large_price(999_999_999, 999));
    }

    #[test]
    fn open_history_keeps_the_latest_bucket_and_shares_identical_windows() {
        let url = |t| history_path("Jenova", 5057, 7, Some(false), t);
        assert_eq!(url(600_000), url(600_059));
        assert_ne!(url(600_000), url(600_060));
        assert!(!url(600_001).contains("&to="));
        // Individual sales let the plot choose its own buckets.
        assert!(!url(600_001).contains("buckets_only"));
        assert!(url(600_000).ends_with("hq=nq&from=-4800&bucket=3600"));
    }

    #[tokio::test]
    async fn chart_respects_the_returned_grain_and_exposes_each_quantile_once() {
        use ultros_api_types::{PriceBucket, PriceSeries, PriceSeriesEntry, SeriesGroup};
        let bucket = |timestamp, price| PriceBucket {
            ts: chrono::DateTime::from_timestamp(timestamp, 0)
                .unwrap()
                .naive_utc(),
            open: price,
            high: price + 20,
            low: price - 20,
            close: price,
            units: 3,
            gil: i64::from(price) * 3,
            sales: 3,
            p25: price - 10,
            p50: price,
            p75: price + 10,
        };
        let mut series = PriceSeries {
            bucket_seconds: 1800,
            group: SeriesGroup::Region,
            from: bucket(1800, 60).ts,
            to: bucket(3600, 100).ts,
            series: vec![PriceSeriesEntry {
                id: 1,
                buckets: vec![bucket(3600, 100), bucket(1800, 60)],
            }],
            raw: None,
        };
        let q = Query::parse(&"/item/5057?period=7".parse().unwrap());
        let data = plot_data(series.clone());
        assert_eq!(data.samples[0].timestamp, 1800);
        let rendered = charts(Some(data), &q, &[], Markets::default())
            .await
            .unwrap();
        assert!(rendered.contains("2 30-minute medians"));
        assert!(rendered.contains("class=\"tc-band\""));
        assert_eq!(rendered.matches("middle 50% 50–70").count(), 1);
        // The interactive plot gets the same quantiles as numbers.
        assert!(rendered.contains("[1800,3,3,50,60,70]"));
        series.series.clear();
        let empty = charts(Some(plot_data(series)), &q, &[], Markets::default())
            .await
            .unwrap();
        assert!(empty.contains("Insufficient history"));
        assert!(!empty.contains("unavailable"));
        let unavailable = charts(None, &q, &[], Markets::default()).await.unwrap();
        assert!(unavailable.contains("history is unavailable"));
    }

    #[test]
    fn the_answer_names_the_cheapest_sensible_source() {
        const NOW: i64 = 1_800_000_000;
        let sales = (0..30)
            .map(|n| answer::Sold {
                at: NOW - n * 20_000,
                price: 72_000 + (n % 5) as i32 * 1_000,
            })
            .collect::<Vec<_>>();
        let behemoth = |price| {
            Some(Elsewhere {
                price,
                world: "Behemoth".into(),
                far: None,
            })
        };
        let mut worth = Worth {
            locale: Locale::en,
            high: true,
            fair: answer::fair(&sales, NOW),
            last: sales.first().copied(),
            sales: sales.len(),
            flagged: false,
            floor: Some((289_702, "Gilgamesh".into())),
            elsewhere: behemoth(68_825),
            vendor: None,
            single: true,
            split: true,
            checked: Some(NOW - 7_200),
            now: NOW,
        };
        let text = |worth: &Worth| worth.advice().unwrap().text;
        assert_eq!(
            worth.asking(),
            "The cheapest listing here is 290K, 3.9× the usual 74K."
        );
        assert_eq!(text(&worth), "Buy on Behemoth for 68.8K.");
        assert_eq!(worth.advice().unwrap().away.as_deref(), Some("Behemoth"));
        let why = worth.reasons().join(" ");
        assert!(why.contains("30 HQ sales in the last 14 days"));
        assert!(why.contains("Listings here checked 2 hours ago."));

        // A world in another data center says which one.
        worth.elsewhere = behemoth(68_825).map(|there| Elsewhere {
            far: Some("Primal".into()),
            ..there
        });
        assert_eq!(text(&worth), "Buy on Behemoth (Primal) for 68.8K.");
        assert_eq!(worth.advice().unwrap().away.as_deref(), Some("Behemoth"));
        worth.locale = Locale::de;
        assert_eq!(text(&worth), "Auf Behemoth (Primal) für 68.8K kaufen.");
        worth.locale = Locale::en;

        worth.elsewhere = behemoth(200_000);
        assert!(text(&worth).contains("still more than people usually pay"));
        worth.elsewhere = None;
        assert_eq!(text(&worth), "No cheaper world found. Waiting may pay off.");
        worth.vendor = Some(60_000);
        assert_eq!(text(&worth), "Buy from an NPC for 60K.");

        // Without sales there is no verdict, only facts.
        worth.vendor = None;
        worth.fair = None;
        worth.sales = 3;
        assert_eq!(worth.asking(), "The cheapest listing here is 290K.");
        assert_eq!(worth.advice(), None);
        assert!(worth.reasons()[0].contains("We know of 3."));
    }

    #[test]
    fn cheapest_stack_is_independent_of_quality_floors() {
        let rows = world_stock(
            [
                (3, false, 10, 100),
                (3, true, 30, 2),
                (1, true, 5, 40),
                (4, false, 0, 8),
            ]
            .into_iter(),
            None,
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, 1);
        assert_eq!(rows[1].1.lowest, [Some(10), Some(30)]);
        assert_eq!(rows[1].1.stack, Some((60, 2, true)));
        assert_eq!(rows[1].1.units, 102);
    }
    #[test]
    fn stack_target_ranks_total_cost_and_keeps_worlds_with_no_match_last() {
        let rows = world_stock(
            [
                (3, false, 5, 100),
                (3, true, 10, 10),
                (2, false, 1, 9),
                (1, false, 8, 15),
                (3, false, 5, 20),
            ]
            .into_iter(),
            Some(10),
        );
        assert_eq!(rows[0].0, 3);
        assert_eq!(rows[0].1.stack, Some((100, 10, true)));
        assert_eq!(rows[1].1.stack, Some((120, 15, false)));
        assert_eq!(rows[2].1.stack, None);
        assert_eq!(rows[0].1.units, 130);
    }
    #[test]
    fn depth_groups_ties_and_prices_complete_stacks() {
        let book = depth([(18, 2), (12, 1), (12, 3), (0, 1), (1, -1)].into_iter());
        assert_eq!(
            book,
            vec![
                Tier {
                    price: 12,
                    units: 4,
                    cumulative: 4,
                    cost: 48
                },
                Tier {
                    price: 18,
                    units: 2,
                    cumulative: 6,
                    cost: 84
                }
            ]
        );
    }

    fn sample_worlds() -> ultros_api_types::world_helper::WorldHelper {
        use ultros_api_types::world::{Datacenter, Region, World, WorldData};
        ultros_api_types::world_helper::WorldHelper::new(WorldData {
            regions: vec![Region {
                id: 1,
                name: "North-America".into(),
                datacenters: vec![
                    Datacenter {
                        id: 10,
                        name: "Aether".into(),
                        region_id: 1,
                        worlds: vec![World {
                            id: 63,
                            datacenter_id: 10,
                            name: "Gilgamesh".into(),
                        }],
                    },
                    Datacenter {
                        id: 11,
                        name: "Primal".into(),
                        region_id: 1,
                        worlds: vec![World {
                            id: 78,
                            datacenter_id: 11,
                            name: "Behemoth".into(),
                        }],
                    },
                ],
            }],
        })
    }

    fn sample_listing(
        id: i64,
        world_id: i32,
        price: i32,
        quantity: i32,
        ts: i64,
    ) -> (
        ultros_api_types::ActiveListing,
        ultros_api_types::retainer::Retainer,
    ) {
        (
            ultros_api_types::ActiveListing {
                id,
                world_id,
                item_id: 5057,
                retainer_id: id as i32,
                price_per_unit: price,
                quantity,
                hq: false,
                timestamp: chrono::DateTime::from_timestamp(ts, 0).unwrap().naive_utc(),
            },
            ultros_api_types::retainer::Retainer {
                id: id as i32,
                world_id,
                name: format!("Retainer{id}"),
                retainer_city_id: 1,
            },
        )
    }

    #[tokio::test]
    async fn bidirectional_listings_sort_orders_rows_and_inverts_active_header() {
        let worlds = sample_worlds();
        let rows = [
            sample_listing(1, 63, 200, 10, 1_700_000_100), // total 2000
            sample_listing(2, 78, 100, 50, 1_700_000_300), // total 5000
            sample_listing(3, 63, 300, 2, 1_700_000_200),  // total 600
        ];

        assert!(sort_ascending("", ""));
        assert!(!sort_ascending("", "desc"));
        assert!(!sort_ascending("quantity", ""));
        assert!(sort_ascending("quantity", "asc"));
        assert!(sort_ascending("total", ""));
        assert!(!sort_ascending("total", "desc"));
        assert!(!sort_ascending("recent", ""));
        assert!(sort_ascending("recent", "asc"));

        let ids_sorted = |order: &str, dir: &str| {
            let asc = sort_ascending(order, dir);
            let mut copy = rows.clone();
            copy.sort_by(|(a, _), (b, _)| listings_sort_cmp(a, b, order, asc));
            copy.into_iter().map(|(l, _)| l.id).collect::<Vec<_>>()
        };

        assert_eq!(ids_sorted("", ""), vec![2, 1, 3]);
        assert_eq!(ids_sorted("", "desc"), vec![3, 1, 2]);
        assert_eq!(ids_sorted("quantity", ""), vec![2, 1, 3]);
        assert_eq!(ids_sorted("quantity", "asc"), vec![3, 1, 2]);
        assert_eq!(ids_sorted("total", ""), vec![3, 1, 2]);
        assert_eq!(ids_sorted("total", "desc"), vec![2, 1, 3]);
        assert_eq!(ids_sorted("recent", ""), vec![2, 3, 1]);
        assert_eq!(ids_sorted("recent", "asc"), vec![1, 3, 2]);

        use ::topcoat::{
            context::Cx,
            view::{ViewExt, view},
        };
        let cx = &Cx::new();

        let worlds = &worlds;
        let rows = rows.as_slice();
        let q_default = Query::parse(&"/item/Gilgamesh/5057".parse().unwrap());
        let q_default = &q_default;
        let html_asc = view! {
            listings_table(
                locale:Locale::en,
                worlds:worlds,
                q:q_default,
                id:5057,
                order:"",
                ascending:true,
                show_datacenter:false,
                rows:rows,
            )
        }
        .single()
        .await
        .unwrap()
        .render(cx);
        assert!(html_asc.contains("aria-sort=\"ascending\""), "{html_asc}");
        assert!(html_asc.contains("dir=desc#listings"), "{html_asc}");
        assert!(html_asc.contains(" ↑"), "{html_asc}");

        let q_desc = Query::parse(&"/item/Gilgamesh/5057?dir=desc".parse().unwrap());
        let q_desc = &q_desc;
        let html_desc = view! {
            listings_table(
                locale:Locale::en,
                worlds:worlds,
                q:q_desc,
                id:5057,
                order:"",
                ascending:false,
                show_datacenter:false,
                rows:rows,
            )
        }
        .single()
        .await
        .unwrap()
        .render(cx);
        assert!(
            html_desc.contains("aria-sort=\"descending\""),
            "{html_desc}"
        );
        assert!(html_desc.contains("dir=asc#listings"), "{html_desc}");
        assert!(html_desc.contains(" ↓"), "{html_desc}");

        // Switching to an inactive column clears dir so it starts in its natural direction.
        assert_eq!(
            listing_sort_href(q_desc, "", false, "quantity"),
            "?order=quantity#listings"
        );
        assert_eq!(
            listing_sort_href(q_default, "quantity", false, "quantity"),
            "?order=quantity&dir=asc#listings"
        );
    }

    #[tokio::test]
    async fn region_scope_includes_datacenter_column_and_non_region_omits_it() {
        let worlds = sample_worlds();
        let rows = [
            sample_listing(1, 63, 100, 5, 1_700_000_000),
            sample_listing(2, 78, 120, 3, 1_700_000_000),
        ];
        let stock = world_stock(
            rows.iter()
                .map(|(l, _)| (l.world_id, l.hq, l.price_per_unit, l.quantity)),
            None,
        );
        let q = Query::parse(&"/item/North-America/5057".parse().unwrap());
        let cols = [Some(("NQ from", 0_usize)), None];

        use ::topcoat::{
            context::Cx,
            view::{ViewExt, view},
        };
        let cx = &Cx::new();
        let worlds = &worlds;
        let rows = rows.as_slice();
        let stock = stock.as_slice();
        let q = &q;
        let region_listings = view! {
            listings_table(
                locale:Locale::en,
                worlds:worlds,
                q:q,
                id:5057,
                order:"",
                ascending:true,
                show_datacenter:true,
                rows:rows,
            )
        }
        .single()
        .await
        .unwrap()
        .render(cx);
        assert!(
            region_listings.contains(">Datacenter</th>"),
            "{region_listings}"
        );
        assert!(
            region_listings.contains("data-column=\"Datacenter\">Aether</td>"),
            "{region_listings}"
        );
        assert!(
            region_listings.contains("data-column=\"Datacenter\">Primal</td>"),
            "{region_listings}"
        );

        let dc_listings = view! {
            listings_table(
                locale:Locale::en,
                worlds:worlds,
                q:q,
                id:5057,
                order:"",
                ascending:true,
                show_datacenter:false,
                rows:rows,
            )
        }
        .single()
        .await
        .unwrap()
        .render(cx);
        assert!(!dc_listings.contains("Datacenter"), "{dc_listings}");

        let region_worlds = view! {
            worlds_table(
                locale:Locale::en,
                worlds:worlds,
                q:q,
                id:5057,
                name:"North-America",
                quality_filter:None,
                need:None,
                show_datacenter:true,
                stock_columns:cols,
                most_units:5,
                rows:stock,
            )
        }
        .single()
        .await
        .unwrap()
        .render(cx);
        assert!(
            region_worlds.contains(">Datacenter</th>"),
            "{region_worlds}"
        );
        assert!(
            region_worlds.contains("data-column=\"Datacenter\">Aether</td>"),
            "{region_worlds}"
        );
        assert!(
            region_worlds.contains("data-column=\"Datacenter\">Primal</td>"),
            "{region_worlds}"
        );

        let dc_worlds = view! {
            worlds_table(
                locale:Locale::en,
                worlds:worlds,
                q:q,
                id:5057,
                name:"Aether",
                quality_filter:None,
                need:None,
                show_datacenter:false,
                stock_columns:cols,
                most_units:5,
                rows:&stock[..1],
            )
        }
        .single()
        .await
        .unwrap()
        .render(cx);
        assert!(!dc_worlds.contains("Datacenter"), "{dc_worlds}");
    }

    #[tokio::test]
    async fn listings_table_localizes_headers_and_dates_for_japanese() {
        let worlds = sample_worlds();
        // 2026-12-18 14:30:00 UTC = 1797604200
        let rows = [sample_listing(1, 63, 12_345, 5, 1_797_604_200)];
        let q = Query::parse(&"/item/North-America/5057?lang=ja".parse().unwrap());
        use ::topcoat::{
            context::Cx,
            view::{ViewExt, view},
        };
        let cx = &Cx::new();
        let worlds = &worlds;
        let rows = rows.as_slice();
        let q = &q;
        let html = view! {
            listings_table(
                locale:Locale::ja,
                worlds:worlds,
                q:q,
                id:5057,
                order:"",
                ascending:true,
                show_datacenter:true,
                rows:rows,
            )
        }
        .single()
        .await
        .unwrap()
        .render(cx);
        assert!(html.contains(td_string!(Locale::ja, world)), "{html}");
        assert!(html.contains(td_string!(Locale::ja, datacenter)), "{html}");
        assert!(html.contains("12/18 14:30"), "{html}");
        assert!(!html.contains("Dec 18"), "{html}");
    }

    #[test]
    fn basket_view_uses_in_page_skip_anchor_not_classic_full_link() {
        let (href, label) = section_skip_link("basket").expect("basket skip link");
        assert_eq!(href, "#bulk-basket");
        assert_eq!(label, "Skip to bulk basket");
        assert!(!href.contains("full=1"));
        assert_eq!(
            section_skip_link("sources"),
            Some(("#sources", "Skip to item sources"))
        );
        assert_eq!(
            section_skip_link("verdicts"),
            Some(("#item-verdicts", "Skip to price verdicts"))
        );
        assert_eq!(section_skip_link("listings"), None);
    }
}
