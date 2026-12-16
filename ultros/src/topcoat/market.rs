use super::*;
mod history;
mod overview;
mod plot;
pub(crate) mod stream;
use stream::Refresh;
mod trade;
use crate::web::agent::vendor_price_map;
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

fn amount(value: Option<i32>) -> String {
    value.map(gil).unwrap_or_else(|| "—".to_owned())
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

#[derive(Default)]
struct PlotData {
    samples: Vec<Sample>,
    interval: Option<i64>,
}

/// A table-only change can retain the plot and its keyboard cursor. The
/// token covers the input to the current plot, never account information.
/// Window queries use the same starting minute as the history service.
fn series_key(
    item: i32,
    market: &str,
    query: &Query,
    now: i64,
    sales: &[ultros_api_types::SaleHistory],
) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut key = DefaultHasher::new();
    let window = query.get("period");
    (
        item,
        market,
        query.get("quality"),
        window,
        query.get("against"),
    )
        .hash(&mut key);
    if !window.is_empty() {
        now.div_euclid(60).hash(&mut key);
    }
    for s in sales {
        (s.sold_date, s.price_per_item, s.quantity, s.world_id, s.hq).hash(&mut key);
    }
    format!("{:016x}", key.finish())
}

fn history_path(name: &str, id: i32, days: i64, quality: Option<bool>, now: i64) -> String {
    // A new explicit 'to' every second turns live reads into distinct,
    // immutable chart entries. Keep the end open (including the most recent
    // partial bucket) and share the starting minute across visitors.
    let from = now.div_euclid(60) * 60 - days * 86400;
    let bucket = match days {
        7 => 3600,
        30 => 21600,
        _ => 86400,
    };
    let hq = match quality {
        Some(true) => "hq",
        Some(false) => "nq",
        None => "any",
    };
    format!(
        "/api/v1/price_series/{name}/{id}?group=region&buckets_only=true&hq={hq}&from={from}&bucket={bucket}"
    )
}

fn plot_data(result: ultros_api_types::PriceSeries) -> PlotData {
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
                .map(|(low, high)| format!(" · middle 50% {}–{}", gil(low), gil(high)))
                .unwrap_or_default();
            Sample {
                timestamp: p.ts.and_utc().timestamp(),
                hq: None,
                price: p.p50,
                quartiles,
                quantity: p.units,
                label: format!(
                    "{} UTC · median {} gil{range} · {} units · {} {}",
                    p.ts.format("%b %d %H:%M"),
                    gil(p.p50),
                    gil(p.units),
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
    name: &str,
    id: i32,
    days: i64,
    quality: Option<bool>,
    now: i64,
) -> Option<PlotData> {
    let path = history_path(name, id, days, quality, now);
    public_get(api, &path).await.map(plot_data)
}

pub(super) fn excluded_worlds(q: &Query) -> std::collections::BTreeSet<i32> {
    q.get("exclude-worlds")
        .split(',')
        .filter_map(|raw| raw.trim().parse::<i32>().ok())
        .collect()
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
            "market",
            "view",
            "period",
            "against",
            "compare-buy-from",
            "exclude-worlds",
            "need",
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
    if !matches!(q.get("period"), "" | "7" | "30" | "90") {
        return None;
    }
    let detailed = history::open(q);
    let view = match q.get("view") {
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
    let id = id.parse::<i32>().ok()?;
    let db = xiv_gen_db::data();
    let entry = db.items.get(&ItemId(id))?;
    if entry.name.trim().is_empty() {
        return None;
    }
    let worlds = &site.state.world_helper;
    let selected = selected_market(worlds, q, scope)?;
    let name = selected.get_name();
    let mut normalized = q.clone();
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
        if q.get("period").is_empty() {
            normalized.0.insert("period".into(), "30".into());
        }
    }
    let q = &normalized;
    let period = q.get("period");
    let days = period.parse::<i64>().ok();
    let refresh = Refresh::from(site.headers);
    if refresh == Refresh::Chart {
        // An explicit window has no dependency on the listing book or
        // newest sale. Dynamic first loads always use the full document.
        if !detailed || (q.get("range").is_empty() && q.get("from").is_empty()) {
            return None;
        }
        let html = history::prepare(site, q, name, id, None)?.await;
        return Some(site.page(String::new(), String::new(), html));
    }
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
    let mut data = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        crate::web::read_item_market(&site.state.db, &site.state.world_cache, name, id),
    )
    .await
    .ok()?
    .ok()?;
    if hidden != 0 {
        data.listings
            .retain(|(listing, _)| !exclusions.contains(&listing.world_id));
    }
    let latest = data
        .sales
        .iter()
        .map(|s| s.sold_date.and_utc().timestamp())
        .max();
    let (freshness, updated) = overview::freshness(&data, options.len());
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
    data.listings
        .retain(|(l, _)| quality_filter.is_none_or(|hq| l.hq == hq));
    data.sales
        .retain(|s| quality_filter.is_none_or(|hq| s.hq == hq));
    data.sales
        .sort_unstable_by_key(|sale| std::cmp::Reverse((sale.sold_date, sale.id)));
    let book = depth(
        data.listings
            .iter()
            .map(|(l, _)| (l.price_per_unit, l.quantity)),
    );
    let book = book.as_slice();
    let units = book.last().map_or(0, |tier| tier.cumulative);

    let median =
        ultros_calc::analysis::recent_sale_summary(data.sales.iter().map(|s| s.price_per_item))
            .map(|(_, median)| median);
    let sales = data.sales.len();
    use ultros_calc::analysis::{SalesCadence, get_sales_cadence};
    let rate = ultros_api_types::freshness::sales_per_day(&data.sales).unwrap_or_default();
    let cadence = match get_sales_cadence(rate, sales) {
        SalesCadence::Fast => "Fast mover",
        SalesCadence::Steady => "Steady mover",
        SalesCadence::Slow => "Slow mover",
        SalesCadence::NotEnoughData => "Not enough data",
    };
    let now = chrono::Utc::now().timestamp();
    let key = if !detailed && refresh != Refresh::Book {
        series_key(id, name, q, now, &data.sales)
    } else {
        String::new()
    };
    let navigating = navigation::requested(site.path, site.headers);
    let reuse = !key.is_empty()
        && navigating
        && site
            .headers
            .get("x-ultros-series")
            .is_some_and(|value| value == key.as_str());
    let recent = if !reuse && !detailed && days.is_none() && refresh != Refresh::Book {
        data.sales
            .iter()
            .rev()
            .map(|s| Sample {
                timestamp: s.sold_date.and_utc().timestamp(),
                hq: Some(s.hq),
                price: s.price_per_item,
                quartiles: None,
                quantity: i64::from(s.quantity),
                label: format!(
                    "{} UTC · {} · {} gil × {} · {}",
                    s.sold_date.format("%b %d %H:%M"),
                    site.world(s.world_id),
                    gil(s.price_per_item),
                    s.quantity,
                    quality(s.hq)
                ),
            })
            .collect()
    } else {
        Vec::new()
    };
    // A world comparison is a regular scoped item query. Only selecting the
    // tab widens it to the region, so the initial lookup stays world-sized.
    let region = worlds.get_region(selected);
    let need = q
        .get("need")
        .parse::<i32>()
        .ok()
        .filter(|n| (1..=9999).contains(n));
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
    let full = format!(
        "{path}{}",
        Query::default().url(&[
            ("full", "1"),
            ("exclude-worlds", q.get("exclude-worlds")),
            ("compare-buy-from", q.get("compare-buy-from")),
        ])
    );
    let full = full.as_str();
    let category = item_category_name(entry).unwrap_or("Item");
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
        home.map(|world| (world.name.as_str(), "Home world")),
        dc.map(|dc| (dc.name.as_str(), "Data center")),
        Some((region.name.as_str(), "Region")),
    ];
    use overview::{item_prices, item_sections};
    let controls = [("", "All"), ("nq", "NQ"), ("hq", "HQ")];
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
    let verification = selected
        .as_world()
        .and_then(|_| trade::prepare(site, &data, q, name, id, quality_filter, vendor));
    let has_trade = verification.is_some();
    let cx = &Cx::new();
    let content = view! {
        <section id="overview" data-item=(id) data-name=(&entry.name) data-scope=(name)
            data-chart=(chart_layout) data-tiers=(book.len().min(6)) data-trade=(has_trade.to_string())>
            if !partial {
            <div class="tc-title">
                <div class="tc-identity" data-long-name=((entry.name.chars().count()>16).to_string())>
                    <img src=(format!("/static/itemicon/{id}?size=Large")) width="56" height="56" alt="">
                    <div><small>(category)" · Item level "(entry.level_item)</small>
                    <div class="tc-item-heading">
                        <h1>(&entry.name)</h1>
                        <button class="tc-copy" hidden="hidden" type="button" data-copy=(&entry.name) aria-label="Copy item name">"Copy"</button>
                        <span class="tc-sr" id="tc-copy-status" role="status"></span>
                        <button class="tc-detail-toggle" type="button" popovertarget="tc-item-details">"Details"</button>
                    </div></div>
                </div>
                <div class="tc-actions"><a href=(format!("{full}#item-add-to-list")) class="tc-button tc-add-link" data-list-quality=(list_quality(id,quality_filter))>"Add to list"</a><a href=(format!("/alerts?tab=new&item={id}&market={name}{}",if quality_filter==Some(true){"&hq=1"}else{""}))>"Price alert"</a>
                    <button type="button" data-stock-open=(id) hidden="hidden">"On hand"</button></div>
            </div>
            if !navigating {item_stats(entry:entry)}
            <div class="tc-title tc-market-bar">
                <form method="get" class="tc-controls" action=(origin_path)>
                    <label><span class="tc-sr">"Market"</span><select name="market" data-place="true" title="Choose a world, data center or region">
                        <option value=(name)>(name.replace('-', " "))</option>
                        if !navigating {
                            for region in &worlds.world_data().regions {
                                <optgroup label=(&region.name)><option value=(&region.name)>(region.name.replace('-', " "))" · All worlds"</option>
                                for dc in &region.datacenters {
                                    <option value=(&dc.name)>(&dc.name)" · DC"</option>
                                    for w in &dc.worlds { <option value=(&w.name)>(&w.name)</option> }
                                }
                                </optgroup>
                            }
                        }
                    </select></label>
                    <input type="hidden" name="quality" value=(q.get("quality"))>
                    <input type="hidden" name="view" value=(if detailed {if q.get("view")=="grid"{"grid"}else{"overlay"}}else{view})>
                    if detailed {
                        for &key in history::KEYS{
                            if !q.get(key).is_empty() && !matches!(key,"show"|"values"){
                                <input type="hidden" name=(key) value=(q.get(key))>
                            }
                        }
                    }
                    <input type="hidden" name="period" value=(period)>
                    if !q.get("against").is_empty() {<input type="hidden" name="against" value=(q.get("against"))>}
                    if !exclusions.is_empty() {<input type="hidden" name="exclude-worlds" value=(q.get("exclude-worlds"))>}
                    if !q.get("compare-buy-from").is_empty() {<input type="hidden" name="compare-buy-from" value=(q.get("compare-buy-from"))>}
                    if let Some(target)=need {<input type="hidden" name="need" value=(target)>}
                    if !order.is_empty() {<input type="hidden" name="order" value=(order)>}
                    <button aria-label="Go to selected market">"Go"</button>
                </form>
                <nav class="tc-tabs tc-quality" aria-label="Filter by quality">
                    for (key,label) in controls {
                        <a data-filter-quality=(key) href=(q.url(&[("quality",key),("page",""),("hq","")])) aria-current=((key==q.get("quality")).to_string())>(label)</a>
                    }
                </nav>
                <div class="tc-nearby">
                    <nav class="tc-scopes" aria-label="Nearby markets">
                        for (place,kind) in scopes.into_iter().flatten().filter(|(place,_)|*place!=name) {
                            <a href=(q.url(&[("market",place),("page",""),("pick","")]))
                                title=(format!("{kind} · {place}"))
                                aria-label=(format!("Switch to {kind} {}",place.replace('-', " ")))>(if kind=="Home world"{"Home".to_owned()}else{place.replace('-', " ")})</a>
                        }
                    </nav>
                    if options.len()>1 || hidden>0 {
                        <div class="tc-omit">
                            <details>
                                <summary>(if hidden==0 {"Filter worlds".into()}else{format!("Hiding {hidden} of {} listing worlds",options.len())})</summary>
                                <form method="get" action="#overview">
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
                                    <button type="submit" class="tc-view-button">"Apply exclusions"</button>
                                </form>
                            </details>
                            if hidden>0 {<a href=(restore)>"Show all worlds"</a>}
                        </div>
                    }
                </div>
                <span class="tc-dim" id="tc-updated" data-freshness=(freshness)>(cadence)" · "(&updated)</span>
                if !watch.is_empty() {
                    <div class="tc-live" id="tc-watch" hidden="hidden" data-filter=(&watch) data-recent=(days.is_none().to_string())>
                        <span id="tc-live-status" role="status"></span>
                        <button type="button" id="tc-live-toggle" class="tc-view-button" title="Follow new listings and sales for this item">"Go live"</button>
                    </div>
                }
            </div>
            <a class="tc-skip-source" href="#listings">"Skip to listings"</a>
            } else {
                <span class="tc-dim" id="tc-updated" data-freshness=(freshness)>(cadence)" · "(&updated)</span>
            }
            item_prices(snapshot:&snapshot,site:site,q:q)
            if detailed {
                item_sections(sections:&sections,q:q)
            }
        </section>
    }.single().await.ok()?.render(cx);
    let extra = match view {
        "verdicts" => Some(verdicts::render(site, entry, name, &data, quality_filter, full).await?),
        "basket" => Some(basket::render(site, path, name, id, need, &data.listings).await?),
        "sources" => Some(sources::render(site, entry, name, full).await?),
        _ => None,
    };
    // Statistics and the other tabs need the entire book, but none needs
    // the order of listings outside the visible page.
    let visible_listings = if view == "listings" {
        let key = |l: &ultros_api_types::ActiveListing| {
            (
                match order {
                    "quantity" => -i64::from(l.quantity),
                    "total" => i64::from(l.quantity) * i64::from(l.price_per_unit),
                    "recent" => -l.timestamp.and_utc().timestamp(),
                    _ => i64::from(l.price_per_unit),
                },
                l.price_per_unit,
                l.quantity,
                l.world_id,
                l.hq,
                l.id,
            )
        };
        crate::web::agent::analyzers::ranked_page(data.listings, offset, PAGE, |(a, _), (b, _)| {
            key(a).cmp(&key(b))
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
    let mut secondary = view! {
        <section id="listings">
            if !detailed {
                <div class="tc-book-heading">
                    <a href="#overview" title="Back to item overview">(&entry.name)</a>
                    <span>(name.replace('-', " "))" · "(match quality_filter {Some(hq)=>quality(hq),None=>"All qualities"})</span>
                </div>
                item_sections(sections:&sections,q:q)
            } else {
                <div class="tc-title"><h2>"Listings · "(name)</h2><a href="#market-history">"Back to chart ↑"</a></div>
            }
            if view=="worlds" {
                <form method="get" action=(format!("{origin_path}#listings")) class="tc-controls tc-stack-search">
                    if origin!=name {<a class="tc-return-market" href=(sections.back(q))>"← Back to "(origin)</a>}
                    <input type="hidden" name="view" value="worlds">
                    <input type="hidden" name="market" value=(name)>
                    for (key,value) in &q.0 {
                        if !matches!(key.as_str(),"market"|"view"|"need"|"page"|"full"|"pick") && !value.is_empty(){
                            <input type="hidden" name=(key) value=(value)>
                        }
                    }
                    <label>"Minimum units"<input type="number" name="need" min="1" max="9999" required="required" value=(need.map(|n|n.to_string()).unwrap_or_default()) placeholder="Units"></label>
                    <button>"Find cheapest stack"</button>
                    if need.is_some(){<a class="tc-clear-target" href=(format!("{}#listings",q.url(&[("need",""),("page","")])))>"Clear target"</a>}
                </form>
            }
            if view=="basket" {
                <a href=(format!("{full}#bulk-basket"))>"Open live basket →"</a>
            } else if view=="sources" {
                <a href="#sources" class="tc-skip-source">"Skip to item sources"</a>
            } else if view=="verdicts" {
                <a href="#item-verdicts" class="tc-skip-source">"Skip to price verdicts"</a>
            } else if count==0 {
                <div class="tc-no-offers">
                    <p>"No matching records for "(name)" · "(if view=="sales"{"no recent sales"}else{"no available listings"})
                        if let Some(high)=quality_filter {" in "(quality(high))}"."</p>
                    <nav class="tc-links" aria-label="Try another market or source">
                        if quality_filter.is_some() {<a href=(q.url(&[("quality",""),("hq",""),("page","")]))>"All qualities"</a>}
                        if hidden>0 && view!="sales" {<a href=(restore)>"Show all worlds"</a>}
                        if name!=region.name {<a href=(q.url(&[("market",&region.name),("page","")]))>"Check "(&region.name)</a>}
                        <a href=(format!("{}#sources",q.url(&[("view","sources"),("page","")])))>"Sources & uses"</a>
                    </nav>
                </div>
            } else {
                <div class="tc-scroll"><table data-view=(view) data-large-prices=(large_amounts) role="table">
                    if view=="worlds" {
                        <caption>"Available " if let Some(high)=quality_filter {(quality(high))" "} "stock on "(name.replace('-', " "))(if need.is_some(){" · lowest qualifying stack total first, before taxes. A dash means no single stack covers the target."}else{" · cheapest unit first, before taxes"})</caption>
                        <thead role="rowgroup"><tr role="row"><th role="columnheader">"World"</th>
                            for (label,_) in stock_columns.into_iter().flatten() {<th role="columnheader">(label)</th>}
                            <th role="columnheader">"Cheapest stack"</th><th role="columnheader">"Listings"</th><th role="columnheader">"Units available"</th></tr></thead>
                        <tbody role="rowgroup">
                        for (world,s) in stock.iter().skip(offset).take(PAGE) {
                            <tr role="row"><th role="rowheader"><a href=(overview::world_href(q,&site.world(*world),id))>(site.world(*world))</a></th>
                                for (label,i) in stock_columns.into_iter().flatten() {
                                    <td role="cell" data-column=(label) class=(if s.lowest[i].is_some(){"tc-gil"}else{""})>(amount(s.lowest[i]))</td>
                                }
                                <td role="cell" data-column="Cheapest stack">if let Some((cost,qty,is_hq))=s.stack {<span class="tc-gil tc-price">(gil(cost))</span>" · "(qty)" "(quality(is_hq))}else{"—"}</td>
                                <td role="cell" data-column="Listings">(s.offers)</td>
                                <td role="cell" data-column="Units"><meter class="tc-stock" min="0" max=(most_units) value=(s.units) aria-label="Units listed"></meter>(gil(s.units))</td>
                            </tr>
                        }
                        </tbody>
                    } else if view=="sales" {
                        <thead><tr><th>"World"</th><th>"Quality"</th><th>"Unit price"</th><th>"Qty"</th><th>"Total gil"</th><th>"Buyer"</th><th>"Sold · UTC"</th></tr></thead>
                        <tbody>
                            for s in data.sales.iter().skip(offset).take(PAGE){
                                <tr><th>(site.world(s.world_id))</th><td>(quality(s.hq))</td><td class="tc-gil">(gil(s.price_per_item))</td><td>(s.quantity)</td>
                                    <td class="tc-gil">(gil(i64::from(s.price_per_item)*i64::from(s.quantity)))</td><td>(s.buyer_name.as_deref().unwrap_or("—"))</td><td>(s.sold_date.format("%b %d %H:%M").to_string())</td></tr>
                            }
                        </tbody>
                    } else if view=="depth" {
                        <thead><tr><th>"Up to (gil)"</th><th>"Units at price"</th><th>"Cumulative units"</th><th>"Total cost before tax"</th></tr></thead>
                        <tbody>
                            for tier in book.iter().skip(offset).take(PAGE) {
                                <tr><th class="tc-gil">(gil(tier.price))</th><td>(gil(tier.units))</td><td>(gil(tier.cumulative))</td><td class="tc-gil">(gil(tier.cost))</td></tr>
                            }
                        </tbody>
                    } else {
                        <thead><tr><th>"World"</th><th>"Quality"</th>
                        for (key,label,dir) in [("","Unit price","ascending"),("quantity","Qty","descending"),("total","Total gil","ascending"),("recent","Listed · UTC","descending")]{
                            if key=="recent"{<th>"Retainer"</th>}
                            <th scope="col" aria-sort=(if order==key{dir}else{"none"})>
                                <a aria-current=((order==key).to_string()) href=(format!("{}#listings",q.url(&[("order",key),("page","")])))
                                    title=(format!("Sort by {label}, {dir}"))>(label)
                                    if order==key {<span aria-hidden="true">(if dir=="ascending"{" ↑"}else{" ↓"})</span>}
                                </a>
                            </th>
                        }
                        </tr></thead>
                        <tbody>
                            for (l,r) in &visible_listings{
                                <tr><th><a href=(overview::world_href(q,&site.world(l.world_id),id))>(site.world(l.world_id))</a></th>
                                <td>(quality(l.hq))</td><td class="tc-price tc-gil">(gil(l.price_per_unit))</td><td>(l.quantity)</td>
                                <td class="tc-gil">(gil(i64::from(l.price_per_unit)*i64::from(l.quantity)))</td>
                                <td><a href=(format!("/retainers/listings/{}",l.retainer_id))>(&r.name)</a></td>
                                <td>(l.timestamp.format("%b %d %H:%M").to_string())</td></tr>
                            }
                        </tbody>
                    }
                </table></div>
                <nav aria-label="Market pages" class="tc-pager">
                    if page>1 {<a href=(format!("{}#listings",q.url(&[("page",&(page-1).to_string())])))>"← Previous"</a>}
                    <span>(offset+1)"–"((offset+PAGE).min(count))" of "(count)</span>
                    if page*PAGE<count {<a href=(format!("{}#listings",q.url(&[("page",&(page+1).to_string())])))>"Next →"</a>}
                </nav>
            }
            if !matches!(view,"basket"|"sources"|"verdicts") {
            <nav class="tc-links" aria-label="More item tools">
                    <a id="sources" href=(format!("{}#sources",q.url(&[("view","sources"),("page","")])))>"Recipes & vendors"</a>
                    <a id="related" href=(format!("{}#related",q.url(&[("view","sources"),("page","")])))>"Related items"</a>
                <a href=(format!("{}#item-verdicts",q.url(&[("view","verdicts"),("page","")])))>"Sell & craft →"</a>
                <a href=(format!("{}#bulk-basket",q.url(&[("view","basket"),("page","")])))>"Plan a bulk purchase →"</a>
            </nav>
            }
        </section>
    }.single().await.ok()?.render(cx);
    let mut page = site.page(
        format!("{} prices on {name}", entry.name),
        format!(
            "Check current listings, market depth and recent sales for {} on {name}.",
            entry.name
        ),
        content,
    );
    // Classic reads the market from the path, including after a change
    // made from the scope picker or the world comparison.
    page.classic_href = format!("{path}{}", site.query.url(&[("full", "1"), ("market", "")]));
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
        let chart = history::prepare(site, q, name, id, latest)?;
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
    // Publish prices and navigation before a slow optional history query.
    // Hold six small tiers across the stream, never the entire listing book.
    let tiers = book.iter().take(6).cloned().collect::<Vec<_>>();
    let mut markets = Markets {
        key,
        reuse,
        primary: name.to_owned(),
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
    if !partial && !reuse {
        for region in &worlds.world_data().regions {
            for dc in &region.datacenters {
                markets.choices.push(dc.name.clone());
                markets
                    .choices
                    .extend(dc.worlds.iter().map(|w| w.name.clone()));
            }
            markets.choices.push(region.name.clone());
        }
        markets.choices.retain(|other| other != name);
        markets.choices.sort();
    }
    let query = normalized;
    let api = site.api.clone();
    page.deferred = Some(
        async move {
            let summary = async {
                let samples = match days {
                    _ if markets.refresh == Refresh::Book || markets.reuse => None,
                    Some(days) => {
                        let peer = query.get("against");
                        let (main, other) = futures::join!(
                            historical(&api, &markets.primary, id, days, quality_filter, now),
                            async {
                                if peer.is_empty() {
                                    None
                                } else {
                                    historical(&api, peer, id, days, quality_filter, now).await
                                }
                            }
                        );
                        markets.other = other;
                        main
                    }
                    None => Some(PlotData {
                        samples: recent,
                        interval: None,
                    }),
                };
                charts(samples, &query, &tiers, markets)
                    .await
                    .unwrap_or_else(|| "<p>Chart unavailable.</p>".into())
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
#[derive(Default)]
struct Markets {
    key: String,
    reuse: bool,
    refresh: Refresh,
    primary: String,
    world_pair: bool,
    choices: Vec<String>,
    other: Option<PlotData>,
}

async fn charts(
    samples: Option<PlotData>,
    q: &Query,
    book: &[Tier],
    markets: Markets,
) -> Option<String> {
    let unavailable = samples.is_none();
    let samples = samples.unwrap_or_default();
    let interval = samples.interval;
    let label = sample_label(interval);
    let period = q.get("period");
    let period_link = |key: &str| {
        let query = if key.is_empty() {
            q.url(&[("period", ""), ("against", "")])
        } else {
            q.url(&[("period", key)])
        };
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
    // A failed history read has no reusable key, so the next action can
    // recover immediately even in the same minute.
    let token = if markets.reuse || (!unavailable && (against.is_empty() || comparing)) {
        markets.key.as_str()
    } else {
        ""
    };
    let plot::Plot {
        lines,
        readings,
        low,
        high,
        start,
        end,
        width,
        latest_overlap,
        show_band,
        split_quality,
    } = plot::draw(&samples, other, [&markets.primary, against]);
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
    let max_title = if show_band { "P75 high " } else { "High " };
    let min_title = if show_band { "P25 low " } else { "Low " };
    let aria = if comparing {
        format!(
            "Median prices and units sold for {} and {against}. See Chart values for each reading.",
            markets.primary
        )
    } else if split_quality {
        "NQ prices in a solid line and HQ prices in a dashed line, in sale order. Bars show units. See Chart values for each sale.".into()
    } else {
        "Unit price above transaction volume. See Chart values for each reading.".into()
    };
    let axis_time = |timestamp| {
        chrono::DateTime::from_timestamp(timestamp, 0)
            .map(|time| {
                time.format(if start.div_euclid(86_400) == end.div_euclid(86_400) {
                    "%H:%M"
                } else if end - start < 172_800 {
                    "%b %d %H:%M"
                } else {
                    "%b %d"
                })
                .to_string()
            })
            .unwrap_or_default()
    };
    Some(markup! {
        <details id="tc-chart-fold" open=(!period.is_empty() || !against.is_empty())>
        <summary>
            <span>"Price & volume"<small>"Market depth"</small></span>
            <svg viewBox="0 0 800 150" preserveAspectRatio="none" aria-hidden="true">
                <use href="#tc-thumb-primary"></use>
                <use href="#tc-thumb-peer" class="tc-thumb-alt"></use>
            </svg>
        </summary>
        <div class="tc-charts">
            if markets.refresh != Refresh::Book {
            <section id="market-history">
                if markets.refresh == Refresh::Full {
                <div class="tc-title"><h2>"Price & volume"</h2>
                    <nav class="tc-tabs" aria-label="Price history window">
                        for (key,title) in [("","Recent"),("7","7D"),("30","30D"),("90","90D")]{
                            <a href=(period_link(key)) aria-current=((key==period).to_string())>(title)</a>
                        }
                    </nav>
                </div>
                <form class="tc-compare" action="#market-history" method="get">
                    for (key,value) in &q.0 {
                        if !matches!(key.as_str(),"against"|"period"|"full") && !value.is_empty() {
                            <input type="hidden" name=(key) value=(value)>
                        }
                    }
                    <input type="hidden" name="period" value=(if period.is_empty(){"30"}else{period})>
                    <label for="tc-against">(&markets.primary)" vs"</label>
                    <select id="tc-against" name="against" data-place="true" required="required">
                        <option value="">"Choose market"</option>
                        for place in &markets.choices {<option selected=(place==against)>(place)</option>}
                    </select>
                    <button class="tc-view-button">(if period.is_empty(){"Compare 30D"}else{"Compare"})</button>
                    if !against.is_empty() {
                        <a href=(format!("{}#market-history",q.url(&[("market",against),("against",&markets.primary),("page","")]))) aria-label="Swap compared markets">"Swap"</a>
                        <a href=(format!("{}#market-history",q.url(&[("against","")])))>"Remove"</a>
                    }
                </form>
                if markets.world_pair && !against.is_empty() && q.get("compare-buy-from")!=against {
                    <a class="tc-verify" href=(format!("{}#tc-trade",q.url(&[("compare-buy-from",against)])))>"Check a flip from "(against)" → "(&markets.primary)</a>
                }
                }
                <div id="tc-market-series" data-series=(token) data-reuse=(markets.reuse.to_string())>
                if markets.reuse {
                    // The only URL inside the retained plot is updated below.
                } else if unavailable {
                    <p class="tc-note">"This price history is unavailable. "<a href=(q.url(&[("period",""),("against","")]))>"See recent sales"</a>" or try again later."</p>
                } else if n>1 || (comparing && n>0) {
                    if let Some(message)=&note {<p class="tc-chart-hint" role="status">(message)</p>}
                    if comparing {
                        <p class="tc-spread">
                            if let Some(message)=&latest_overlap {<strong>"Last shared interval"</strong>" "(message)}
                            else {"No intervals with sales in both markets."}
                        </p>
                    }
                    <div class="tc-axis"><span class="tc-gil">(max_title)(gil(high))</span>
                        <span class="tc-key">
                            if comparing {<span>(&markets.primary)</span><span class="tc-dashed">(against)</span>}
                            else if split_quality {<span>"NQ"</span><span class="tc-dashed">"HQ"</span>}
                            else {<span>(if interval.is_some(){"Median"}else{"Price"})</span>if show_band {<span class="tc-range">"Middle 50%"</span>}<span>"Units"</span>}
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
                                    <path d=(&trace.volume) stroke-width=(width) stroke-linecap="butt" class="tc-volume"
                                        transform=(format!("translate({} 0)",if comparing{if side==0{-(width as f32)/2.}else{width as f32/2.}}else{0.}))></path>
                                </g>
                            }
                        }
                    </svg>
                    <div class="tc-axis tc-time"><span>(axis_time(start))</span><span>(if interval.is_none(){"Sale order · UTC"}else{"UTC"})</span><span>(axis_time(end))</span></div>
                    <div class="tc-axis tc-observation"><span class="tc-gil">(min_title)(gil(low))</span><output id="tc-point" aria-live="off">(readings.last().map(String::as_str).unwrap_or_default())</output></div>
                    <details class="tc-chart-table"><summary>"Chart values"</summary>
                        <ol>for reading in &readings {<li>(reading)</li>}</ol>
                    </details>
                } else {<p class="tc-note">(if period.is_empty(){"At least two sales are needed to show price movement."}else{"Insufficient history for this window. Try Recent for individual sales."})</p>}
                <a class="tc-chart-more" href=(history::expand(q))>"Explore candles, price ranges and density →"</a>
                </div>
            </section>
            }
            <section id="tc-market-depth">
                <div class="tc-title"><h2>"Market depth"</h2><a href=(q.url(&[("view","depth"),("page","")]))>"All tiers →"</a></div>
                if book.is_empty(){<p class="tc-note">"No active offers in this selection."</p>}
                else {
                    <div class="tc-axis"><span>"Unit price"</span><span>"Cumulative units"</span></div>
                    for tier in book.iter().take(6){
                        <div class="tc-depth"><span class="tc-gil">(gil(tier.price))</span><meter min="0" max=(max_units) value=(tier.cumulative) aria-label="Units available up to this price"></meter><span>(gil(tier.cumulative))</span></div>
                    }
                }
            </section>
        </div>
        </details>
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn large_stacks_get_full_width_amounts_even_when_the_unit_price_fits() {
        assert!(!large_price(999_999, 10));
        assert!(large_price(1_000_000, 1));
        assert!(large_price(100_000, 100));
        assert!(large_price(999_999_999, 999));
    }

    #[test]
    fn only_reuse_a_plot_for_the_same_market_sales_and_window() {
        let q = |s: &str| Query::parse(&format!("/item/5057?{s}").parse().unwrap());
        let key = |s, time| series_key(5057, "Faerie", &q(s), time, &[]);
        let original = key("period=7", 60000);
        assert_eq!(
            original,
            key("period=7&view=sales&order=total&page=2", 60059)
        );
        assert_ne!(original, key("period=7", 60060));
        assert_ne!(original, key("period=30", 60000));
        assert_ne!(original, key("period=7&quality=hq", 60000));
        assert_ne!(original, key("period=7&against=Adamantoise", 60000));
        assert_ne!(
            original,
            series_key(5057, "Gilgamesh", &q("period=7"), 60000, &[])
        );
        assert_eq!(key("view=sales", 60000), key("view=depth", 60360));
        let sale = ultros_api_types::SaleHistory {
            id: 1,
            sold_item_id: 5057,
            world_id: 1,
            price_per_item: 300,
            quantity: 3,
            sold_date: chrono::DateTime::from_timestamp(60000, 0)
                .unwrap()
                .naive_utc(),
            hq: false,
            buying_character_id: 0,
            buyer_name: None,
        };
        let current = |s: &ultros_api_types::SaleHistory| {
            series_key(5057, "Faerie", &q(""), 60000, std::slice::from_ref(s))
        };
        assert_ne!(current(&sale), key("view=listings", 60000));
        assert_ne!(
            current(&sale),
            current(&ultros_api_types::SaleHistory {
                price_per_item: 301,
                ..sale
            })
        );
    }

    #[test]
    fn open_history_keeps_the_latest_bucket_and_shares_identical_windows() {
        let url = |t| history_path("Jenova", 5057, 7, Some(false), t);
        assert_eq!(url(600_000), url(600_059));
        assert_ne!(url(600_000), url(600_060));
        assert!(!url(600_001).contains("&to="));
        assert!(url(600_001).contains("&buckets_only=true&"));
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
}
