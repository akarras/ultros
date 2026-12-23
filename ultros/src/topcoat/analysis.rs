//! The page asks the same services as markdown/MCP, including their tax,
//! outlier and velocity rules. Sorting and filters apply to the whole
//! candidate set before slicing. The inspector only needs this page of rows.
use super::{shelf::Shelf, *};
use crate::web::agent::{
    AgentEnvelope,
    analyzers::*,
    table::{GridQuery, TableRequest},
};

mod advanced;
pub(super) mod board;
mod choose;
mod columns;
pub(crate) mod defaults;
mod flips;
use choose::tabs as analysis_tabs;
use flips::controls as flip_controls;
mod legacy;
mod market;
mod quotes;
mod recipe_feeds;
mod signals;
use quotes::Quote;
use signals::{category_control, controls as price_controls};
use traces::chart_cell;
pub(super) mod recipes;
use inventory::Stock;
use std::{sync::LazyLock, time::Duration};
use ultros_grid_core::metrics::GridValue;

/// Both interactive results and CSV exports calculate with this exact input.
#[derive(Default)]
struct Pricing {
    levels: CrafterLevels,
    stock: Option<Stock>,
}
use ultros_app::recipe_report::CrafterLevels;
pub(super) mod export;
use columns::{Column, Field};

pub(super) const TOOLS: [(&str, &str); 9] = [
    ("flip-finder", "Flip Finder"),
    ("vendor-resale", "Vendor Resale"),
    ("vendor-sell", "Vendor Sell"),
    ("recipe-analyzer", "Recipes"),
    ("fc-crafting-analyzer", "FC Crafting"),
    ("leve-analyzer", "Leves"),
    ("trends", "Trends"),
    ("scrip-sources", "Scrips"),
    ("venture-analyzer", "Ventures"),
];
const SIZE: usize = 40;

struct Row {
    item: i32,
    hq: Option<bool>,
    meta: String,
    /// A suffix kept separate for visual emphasis and joined back into CSV context.
    warning: String,
    values: Vec<String>,
    detail: String,
    /// A purchase tied to a particular listing can be on a different
    /// world from the home market that ran the report.
    listing_world: Option<String>,
    action: Option<(String, &'static str)>,
    trace: Option<PriceTrace>,
}

impl Row {
    fn market_target<'a>(&'a self, home: &'a str) -> (&'a str, &'static str) {
        // The result can be quality-specific even on the home market.
        // The item link and both CSV exports should open the same prices.
        let query = match self.hq {
            Some(true) => "?quality=hq",
            Some(false) => "?quality=nq",
            None => "",
        };
        (self.listing_world.as_deref().unwrap_or(home), query)
    }

    fn market_path(&self, home: &str) -> String {
        let (world, query) = self.market_target(home);
        format!("/item/{world}/{}{query}", self.item)
    }

    // A market feed can be ahead of the names pack. Preserve the item
    // identity in the table, add-to-list controls and CSV in that case.
    fn item_label(&self) -> std::borrow::Cow<'static, str> {
        match item_name(self.item).trim() {
            "" | "Unknown Item" => format!("#{}", self.item).into(),
            name => name.into(),
        }
    }
}

/// The market service pads missing hours with zero. Start a new segment
/// after each gap. Drawing to the baseline would suggest a real price drop.
struct PriceTrace {
    path: String,
    label: String,
}

fn price_trace(points: &[u32]) -> Option<PriceTrace> {
    use std::fmt::Write;

    if points.len() != 24 {
        return None;
    }
    let mut known = points.iter().copied().filter(|p| *p > 0);
    let first = known.next()?;
    let last = known.next_back()?;
    let (low, high) = known.fold((first.min(last), first.max(last)), |(lo, hi), p| {
        (lo.min(p), hi.max(p))
    });
    let mut path = String::with_capacity(160);
    let mut connected = false;
    let mut count = 0;
    for (hour, price) in points.iter().copied().enumerate() {
        if price == 0 {
            connected = false;
            continue;
        }
        let x = hour * 4 + 2;
        let y = if low == high {
            12
        } else {
            22 - u64::from(price - low) * 20 / u64::from(high - low)
        };
        if connected {
            write!(path, "L{x} {y}").ok()?;
        } else {
            // Round caps keep even an isolated hour visible.
            write!(path, "M{x} {y}h0").ok()?;
        }
        connected = true;
        count += 1;
    }
    let label = format!(
        "Hourly VWAP in gil for {count} of 24 hours. First {}, last {}, low {}, high {}.",
        gil(first),
        gil(last),
        gil(low),
        gil(high)
    );
    Some(PriceTrace { path, label })
}

fn partial_warning(missing: usize) -> String {
    match missing {
        0 => String::new(),
        1 => " · Partial · 1 unpriced input".to_owned(),
        n => format!(" · Partial · {n} unpriced inputs"),
    }
}

fn sale_basis(basis: &str) -> &str {
    match basis {
        "nq_listing" => "Lowest NQ listing",
        other => other,
    }
}

fn acquisition(method: &str) -> &str {
    match method {
        "buy_hq" => "Buy HQ",
        "buy_nq" => "Buy NQ",
        "craft_hq_estimate" => "Estimate for crafting HQ",
        "craft" => "Craft",
        other => other,
    }
}

struct Table {
    // Absolute rank of a search destination, before slicing the page.
    revealed: Option<usize>,
    columns: Vec<Column>,
    available: Vec<Column>,
    subjects: Vec<Option<report::Subject>>,
    notice: Option<String>,
    hidden_estimates: usize,
    /// The amounts behind cells that print words. Only a board needs them.
    order: Vec<board::Order>,
    rows: Vec<Row>,
    total: usize,
}

impl Table {
    fn choices(&self) -> impl Iterator<Item = (Column, bool)> + '_ {
        let hidden = self
            .available
            .iter()
            .filter(|col| !self.columns.iter().any(|v| v.key == col.key));
        self.columns
            .iter()
            .map(|&col| (col, true))
            .chain(hidden.map(|&col| (col, false)))
    }
}

fn table<T: market::Reference>(
    data: AgentEnvelope<Vec<T>>,
    q: &market::Scan,
    fields: &'static [Field<T>],
    map: impl Fn(T, Vec<String>) -> Row,
) -> Option<Table> {
    let total = data.total_matches.unwrap_or(data.data.len());
    render_rows(data.data, total, q, fields, map)
}

fn located_table<T: market::Reference>(
    data: LocatedRows<T>,
    q: &market::Scan,
    fields: &'static [Field<T>],
    map: impl Fn(T, Vec<String>) -> Row,
) -> Option<Table> {
    let mut table = table(data.response, q, fields, map)?;
    table.revealed = data.position;
    Some(table)
}

fn render_rows<T: market::Reference>(
    data: Vec<T>,
    total: usize,
    q: &market::Scan,
    fields: &'static [Field<T>],
    map: impl Fn(T, Vec<String>) -> Row,
) -> Option<Table> {
    let mut selected = columns::select(fields, q)?;
    // Sparkline history covers only the visible page. CSV exports carry
    // all and only the selected scalar fields, in the same order.
    if q.export {
        selected.retain(|c| !c.is_chart());
    }
    let native = selected
        .iter()
        .map(|col| fields.iter().find(|f| f.column.key == col.key))
        .collect::<Vec<_>>();
    let mut available = fields.iter().map(|f| f.column).collect::<Vec<_>>();
    if market::expanded(q) {
        available.extend(columns::market_columns());
    }
    let mut subjects = Vec::new();
    let mut order = Vec::new();
    let need_traces = selected.iter().any(|c| traces::is_chart(c.key));
    let rows = data
        .into_iter()
        .map(|r| {
            let subject = q.subject(&r);
            if need_traces {
                subjects.push(subject);
            }
            if q.board {
                order.push(
                    selected
                        .iter()
                        .zip(&native)
                        .map(|(c, field)| match (field, &q.snapshot, subject) {
                            (Some(field), _, _) => field.number(&r),
                            (None, Some(snapshot), Some(subject)) => {
                                match snapshot.measure(subject, c.key) {
                                    GridValue::Number(n) => Some(n),
                                    _ => None,
                                }
                            }
                            _ => None,
                        })
                        .collect(),
                );
            }
            let cells = selected
                .iter()
                .zip(&native)
                .map(|(c, field)| {
                    if c.is_chart() {
                        return String::new();
                    }
                    if let Some(field) = field {
                        return field.format(&r);
                    }
                    match (&q.snapshot, subject) {
                        (Some(snapshot), Some(subject)) => snapshot.format(subject, c.key).0,
                        _ => "—".to_string(),
                    }
                })
                .collect();
            map(r, cells)
        })
        .collect();
    Some(Table {
        revealed: None,
        columns: selected,
        available,
        notice: None,
        hidden_estimates: 0,
        subjects,
        order,
        rows,
        total,
    })
}

fn sorts(tool: &str) -> &'static [(&'static str, &'static str)] {
    match tool {
        "scrip-sources" => &[
            ("efficiency", "Lowest gil per scrip"),
            ("cost", "Lowest cost"),
            ("amount", "Most scrips"),
        ],
        "trends" => &[
            ("gil_volume", "Gil volume"),
            ("unit_volume", "Units traded"),
            ("pct_change", "Price vs VWAP"),
            ("sales_per_day", "Sales/day"),
            ("price", "Current price"),
            ("vwap", "VWAP"),
        ],
        "vendor-resale" => &[
            ("profit", "Profit"),
            ("roi", "Return"),
            ("daily_sales", "Sales/day"),
            ("sales", "Recent sales"),
            ("cost", "Lowest cost"),
            ("price", "Sell price"),
            ("sale_time", "Avg sale time"),
        ],
        "flip-finder" => &[
            ("profit", "Profit"),
            ("roi", "Return"),
            ("daily_sales", "Sales/day"),
            ("sales", "Recent sales"),
            ("cost", "Lowest cost"),
            ("price", "Sell price"),
        ],
        "recipe-analyzer" => &[
            ("profit", "Profit"),
            ("roi", "Return"),
            ("profit_per_day", "Profit/day"),
            ("daily_sales", "Sales/day"),
            ("cost", "Lowest cost"),
            ("price", "Sell price"),
            ("sales", "Recent sales"),
            ("level", "Level"),
            ("units", "7d units"),
        ],
        "venture-analyzer" => &[
            ("value", "Total value"),
            ("daily_sales", "Sales/day"),
            ("level", "Level"),
            ("price", "Unit price"),
            ("average", "Recent mean"),
            ("qty", "Quantity"),
            ("sales", "Recent sales"),
        ],
        "leve-analyzer" => &[
            ("profit", "Profit"),
            ("level", "Level"),
            ("cost", "Lowest cost"),
            ("reward", "Reward value"),
            ("gil", "Gil reward"),
            ("average", "Recent mean"),
            ("daily_sales", "Sales/day"),
        ],
        "vendor-sell" | "fc-crafting-analyzer" => &[
            ("profit", "Profit"),
            ("roi", "Return"),
            ("cost", "Lowest cost"),
            ("price", "Sell price"),
        ],
        _ => &[],
    }
}

const VENTURE_JOBS: &[(&str, &str)] = &[
    ("Disciples of War or Magic", "Combat"),
    ("BTN", "Botanist"),
    ("MIN", "Miner"),
    ("FSH", "Fisher"),
];

const SCRIPS: &[(&str, &str)] = &[
    ("OrangeCrafters", "Orange crafters"),
    ("PurpleCrafters", "Purple crafters"),
    ("OrangeGatherers", "Orange gatherers"),
    ("PurpleGatherers", "Purple gatherers"),
    ("WhiteCrafters", "White crafters"),
    ("WhiteGatherers", "White gatherers"),
];

fn scrip_label(key: &str) -> Option<&'static str> {
    SCRIPS
        .iter()
        .find(|(value, _)| *value == key)
        .map(|(_, label)| *label)
}

// An advanced grid link must never quietly lose filters because another
// analyzer happens to understand a key with the same name.
fn supports(tool: &str, q: &Query) -> bool {
    let filters: &[&str] = match tool {
        "flip-finder" => flips::COMMON_FILTERS,
        "recipe-analyzer" => &[
            "profit",
            "sales",
            "roi",
            "job",
            "buy",
            "subcrafts",
            "hq",
            "crystals",
            "max-cost",
            "min-level",
            "max-level",
            "all-levels",
            "vel",
            "cost-basis",
            "sell-scope",
            "revenue",
            "window",
            "suspicious",
            "sold-only",
            "partial",
            "last-sold",
            "outliers",
            "on-hand",
        ],
        "vendor-resale" => &[
            "category",
            "revenue",
            "profit",
            "sales",
            "roi",
            "vel",
            "suspicious",
            "tax",
            "max-cost",
        ],
        "vendor-sell" => &["buy", "profit", "roi", "max-cost", "quality", "category"],
        "fc-crafting-analyzer" => &[
            "buy",
            "profit",
            "roi",
            "max-cost",
            "on-hand",
            "crystals",
            "partial",
            "revenue",
            "cost-basis",
            "vel",
        ],
        "leve-analyzer" => &[
            "sell-scope",
            "method",
            "revenue",
            "cost-basis",
            "outliers",
            "vel",
            "profit",
            "job",
            "buy",
            "hq",
            "min-level",
            "max-level",
            "max-cost",
        ],
        "venture-analyzer" => &[
            "sell-scope",
            "item",
            "reward",
            "revenue",
            "outliers",
            "profit",
            "min-level",
            "max-level",
            "vel",
            "tax",
            "suspicious",
            "retainer-job",
        ],
        "scrip-sources" => &[
            "item",
            "cost-basis",
            "partial",
            "scrip",
            "job",
            "buy",
            "subcrafts",
            "prices",
            "crystals",
            "max-cost",
        ],
        "trends" => &["window", "quality", "vel", "suspicious", "category"],
        _ => return false,
    };
    q.0.keys().all(|key| {
        matches!(
            key.as_str(),
            "lang"
                | "full"
                | "world"
                | "page"
                | "metrics"
                | "q"
                | "rank"
                | "dir"
                | "gf"
                | "col-widths"
                | "research"
                | "window"
        ) || filters.contains(&key.as_str())
            || signals::purchase_scope(tool)
                && ultros_app::CONNECTED_REGIONS.contains(&key.as_str())
                && matches!(q.get(key), "" | "true" | "false")
            || tool == "flip-finder"
                && (flips::KEYS.contains(&key.as_str())
                    || ultros_app::CONNECTED_REGIONS.contains(&key.as_str()))
    }) && (tool != "flip-finder" || flips::supports(q))
        && (q.get("item").is_empty() || q.get("item").parse::<i32>().is_ok_and(|n| n > 0))
        && q.get("q").chars().count() <= 80
        && (q.get("category").is_empty() || signals::category_name(q.get("category")).is_some())
        && matches!(q.get("reward"), "" | "nq" | "any")
        && matches!(q.get("method"), "" | "best" | "market" | "craft")
        && (matches!(q.get("hq"), "" | "0" | "1")
            || (tool == "leve-analyzer" && q.get("hq") == "any"))
        && (q.get("retainer-job").is_empty()
            || q.get("retainer-job").split(',').count() <= VENTURE_JOBS.len()
                && q.get("retainer-job")
                    .split(',')
                    .all(|job| VENTURE_JOBS.iter().any(|(key, _)| *key == job)))
        && matches!(q.get("dir"), "" | "asc" | "desc")
        && matches!(q.get("quality"), "" | "hq" | "nq")
        && ["cost-basis", "revenue"].into_iter().all(|key| {
            q.get(key).is_empty()
                || recipes::SIGNALS
                    .iter()
                    .any(|(value, _)| *value == q.get(key))
        })
        && ["min-level", "max-level"].into_iter().all(|key| {
            q.get(key).is_empty()
                || q.get(key)
                    .parse::<u8>()
                    .is_ok_and(|n| (1..=127).contains(&n))
        })
        && (q.get("max-cost").is_empty() || q.get("max-cost").parse::<u32>().is_ok())
        && (q.get("last-sold").is_empty()
            || q.get("last-sold").len() <= 48
                && ultros_app::recipe_report::last_sold_seconds(q.get("last-sold"))
                    .is_some_and(|s| (1..=90 * 86400).contains(&s)))
        && columns::supports(tool, q)
        && (q.get("job").is_empty()
            || crate::web::agent::normalize_crafter_job(q.get("job")).is_some())
        && matches!(q.get("sold"), "" | "Day" | "Week" | "Month")
        && ["vel", "max-roi"].into_iter().all(|key| {
            q.get(key).is_empty()
                || q.get(key)
                    .parse::<f32>()
                    .is_ok_and(|n| n.is_finite() && n >= 0.0)
        })
        // Quick picks asks the public service, which counts buffered sales
        // in a byte. All trades counts them itself, as the classic analyzer does.
        && (q.get("sales").is_empty()
            || q.get("sales")
                .parse::<u32>()
                .is_ok_and(|n| tool != "flip-finder" || flips::full(q) || n <= 255))
        && (q.get("profit").is_empty() || q.get("profit").parse::<i32>().is_ok())
        && (q.get("roi").is_empty() || q.get("roi").parse::<i32>().is_ok_and(|n| n >= 0))
        && (q.get("scrip").is_empty() || scrip_label(q.get("scrip")).is_some())
        && ["buy", "sell-scope"].into_iter().all(|key| {
            matches!(q.get(key), "" | "world" | "datacenter" | "region")
                || key == "buy" && q.get(key) == "connected" && signals::purchase_scope(tool)
        })
        && matches!(q.get("prices"), "" | "mixed" | "listings")
        && (matches!(q.get("window"), "" | "7" | "30" | "90")
            || (tool != "trends" && q.get("window") == "1"))
        && [
            "research",
            "subcrafts",
            "crystals",
            "all-levels",
            "partial",
            "suspicious",
            "tax",
            "sold-only",
            "outliers",
            "on-hand",
        ]
        .into_iter()
        .all(|key| matches!(q.get(key), "" | "0" | "1"))
}

fn active_rank<'a>(tool: &str, q: &'a Query) -> &'a str {
    if tool == "flip-finder" && flips::full(q) && q.get("rank").is_empty() {
        "profit_per_day"
    } else if q.get("rank").is_empty() {
        sorts(tool).first().map(|r| r.0).unwrap_or_default()
    } else {
        q.get("rank")
    }
}

fn ascending(rank: &str, q: &Query) -> bool {
    match q.get("dir") {
        "asc" => true,
        "desc" => false,
        _ => matches!(
            rank,
            "cost"
                | "efficiency"
                | "item"
                | "quality"
                | "source"
                | "job"
                | "leve"
                | "currency"
                | "sale_time"
                | "sold"
                | "trip_worlds"
                | "list_cost"
                | "min_cost"
                | "median_cost"
                | "avg_cost"
        ),
    }
}

// The recipe grid warns by default. Tools with an "Include flagged prices"
// control keep their opt-in default, including on direct beta URLs.
fn show_suspicious(tool: &str, q: &Query) -> bool {
    if tool == "recipe-analyzer" {
        q.get("suspicious") != "0"
    } else {
        q.get("suspicious") == "1"
    }
}

fn table_filter(tool: &str, q: &Query) -> TableFilter {
    let rank = active_rank(tool, q);
    TableFilter {
        category: q.get("category").parse().ok(),
        model: PriceModel {
            revenue: q.get("revenue").parse().unwrap_or_default(),
            stats: None,
            outliers: q.get("outliers") == "1",
            cheaper_quality: q.get("reward") == "any" || q.get("hq") == "any",
            cost: q.get("cost-basis").parse().unwrap_or_default(),
            partial: q.get("partial") == "1",
            compare: match q.get("method") {
                "market" => TurnIn::Market,
                "craft" => TurnIn::Craft,
                _ => TurnIn::Best,
            },
            ..Default::default()
        },
        market_columns: market::expanded(q),
        terms: q
            .get("q")
            .to_lowercase()
            .split_whitespace()
            .map(str::to_owned)
            .collect(),
        reverse: ascending(rank, q) != matches!(rank, "cost" | "efficiency" | "sale_time"),
        max_cost: q.get("max-cost").parse().ok(),
        min_velocity: q.get("vel").parse().ok(),
        quality: match q.get("quality") {
            "hq" => Some(true),
            "nq" => Some(false),
            _ => None,
        },
        flip_rank: rank.to_owned(),
        show_suspicious: show_suspicious(tool, q),
        skip_tax: q.get("tax") == "0",
        venture_job: q.get("retainer-job").to_owned(),
    }
}

async fn calculate(
    state: &WebState,
    q: &Query,
    tool: &str,
    world: &str,
    window: ResultWindow,
    pricing: Pricing,
) -> Option<Table> {
    let scan = market::Scan::load(state, q, tool, world, window).await?;
    let q = &scan;
    let mut filters = table_filter(tool, q);
    signals::prepare(state, world, q, tool, &mut filters).await?;
    // Market links and CSV exports should open the actual listing, including
    // when the scan covers a whole data center or region. Home is the default.
    let listing_world = |id| {
        state
            .world_helper
            .lookup_selector(ultros_api_types::world_helper::AnySelector::World(id))
            .map(|place| place.get_name().to_owned())
            .filter(|name| name != world)
    };
    let tax_note = if filters.skip_tax {
        "tax excluded"
    } else {
        "includes 5% tax"
    };
    let limit = Some(SIZE);
    let min_profit = q.get("profit").parse::<i32>().ok();
    let job = (!q.get("job").is_empty()).then(|| q.get("job").to_owned());
    let sort = sorts(tool)
        .iter()
        .find(|(k, _)| *k == q.get("rank"))
        .map(|(k, _)| (*k).to_owned());
    let hq = Some(q.get("hq") == "1");
    let min_sales = q.get("sales").parse::<usize>().ok();
    let min_roi = q.get("roi").parse::<i32>().ok();
    let buy_scope = Some(
        match q.get("buy") {
            "region" | "connected" => "region",
            "world" => "world",
            _ => "datacenter",
        }
        .to_owned(),
    );
    let use_subcrafts = Some(q.get("subcrafts") == "1");
    let scrip_planner =
        (tool == "scrip-sources" && !q.export).then(|| recipes::plan_options(q, world, false));
    let hourly = tool == "trends"
        && !q.export
        && (q.get("metrics").is_empty() || q.get("metrics").split(',').any(|key| key == "trend"));
    let mut table = match tool {
        "vendor-sell" | "fc-crafting-analyzer" => {
            quotes::quotes(
                state,
                q,
                world,
                tool == "vendor-sell",
                pricing.stock,
                window,
                filters,
            )
            .await
        }
        "flip-finder" if flips::full(q) => flips::calculate(state, q, world, window, filters).await,
        "flip-finder" => table(
            query_flips_page(
                state,
                world,
                PublicFlipsQuery {
                    limit,
                    min_profit,
                    min_buffer_sales: q.get("sales").parse().ok(),
                    filter_sale: Some(q.get("sold").to_owned()),
                    min_velocity: q.get("vel").parse().ok(),
                    max_roi: q.get("max-roi").parse().ok(),
                    show_suspicious: Some(filters.show_suspicious),
                },
                columns::request(columns::FLIPS, q, tool, window, filters, |r| r.item_id)?,
            )
            .await
            .ok()?,
            q,
            columns::FLIPS,
            |r, values| Row {
                item: r.item_id,
                hq: Some(r.hq),
                warning: String::new(),
                meta: format!("{} · {}", quality(r.hq), r.buy_world),
                values,
                detail: format!(
                    "Buy on {} and list on {}. {:.1}% return after 5% tax · {} recent sales · {}",
                    r.buy_world,
                    r.sell_world,
                    r.roi_pct,
                    r.recent_sales_count,
                    if r.vwap_30d > 0 {
                        format!("30-day VWAP {} gil", gil(r.vwap_30d))
                    } else {
                        "30-day VWAP unavailable".to_owned()
                    }
                ),
                trace: None,
                listing_world: None,
                action: Some((
                    format!(
                        "/item/{world}/{}?compare-buy-from={}&quality={}#tc-trade",
                        r.item_id,
                        r.buy_world,
                        if r.hq { "hq" } else { "nq" }
                    ),
                    "Verify trade",
                )),
            },
        ),
        "vendor-resale" => table(
            query_vendor_resale_page(
                state,
                world,
                PublicVendorResaleQuery {
                    limit,
                    min_profit: if q.0.contains_key("profit") {
                        min_profit
                    } else {
                        Some(1)
                    },
                    min_roi,
                    min_sales,
                    sort,
                    show_suspicious: Some(filters.show_suspicious),
                    tax: Some(!filters.skip_tax),
                },
                columns::request(columns::RESALE, q, tool, window, filters, |r| r.item_id)?,
            )
            .await
            .ok()?,
            q,
            columns::RESALE,
            |r, values| Row {
                item: r.item_id,
                hq: None,
                warning: String::new(),
                meta: r.category.unwrap_or_default(),
                values,
                detail: format!(
                    "{}% return · {} recent sales · {} · {tax_note}",
                    r.roi_pct,
                    r.recent_sales_count,
                    sale_basis(r.price_basis)
                ),
                trace: None,
                listing_world: None,
                action: None,
            },
        ),
        "recipe-analyzer" => recipes::calculate(state, world, q, window, pricing, filters).await,
        "leve-analyzer" => table(
            query_leves_page(
                state,
                world,
                PublicLevesQuery {
                    limit,
                    min_profit,
                    sort,
                    job,
                    buy_scope,
                    hq,
                    min_level: q.get("min-level").parse().ok(),
                    max_level: q.get("max-level").parse().ok(),
                },
                columns::request(columns::LEVES, q, tool, window, filters, |r| r.item_id)?,
            )
            .await
            .ok()?,
            q,
            columns::LEVES,
            |r, values| Row {
                item: r.item_id,
                hq: Some(r.hq),
                warning: String::new(),
                meta: format!(
                    "{} {} · {}{}",
                    r.job,
                    r.level,
                    quality(r.hq),
                    if r.price_fallback {
                        " · Listing fallback"
                    } else {
                        ""
                    }
                ),
                values,
                detail: format!(
                    "{} · {} · {} gil plus an estimated {} gil in item rewards",
                    r.leve_name,
                    acquisition(r.best_method),
                    gil(r.gil_reward),
                    gil(r.expected_item_reward_value)
                ),
                trace: None,
                listing_world: r
                    .listing
                    .filter(|_| matches!(r.best_method, "buy_nq" | "buy_hq"))
                    .and_then(|offer| listing_world(offer.world_id)),
                action: None,
            },
        ),
        "venture-analyzer" => located_table(
            query_ventures_page(
                state,
                world,
                PublicVenturesQuery {
                    limit,
                    min_profit: min_profit.map(i64::from),
                    sort,
                    min_level: q.get("min-level").parse().ok(),
                    max_level: q.get("max-level").parse().ok(),
                },
                columns::request(columns::VENTURES, q, tool, window, filters, |r| r.item_id)?,
            )
            .await
            .ok()?,
            q,
            columns::VENTURES,
            |r, values| Row {
                item: r.item_id,
                hq: Some(r.hq),
                warning: String::new(),
                meta: format!("{} · Lv {} · {}", r.job_category, r.level, quality(r.hq)),
                values,
                detail: format!(
                    "{} recent sales · {} · {tax_note}",
                    r.recent_sales_count,
                    sale_basis(r.price_basis)
                ),
                trace: None,
                listing_world: r.listing_world.and_then(listing_world),
                action: None,
            },
        ),
        "scrip-sources" => located_table(
            query_scrips_page(
                state,
                world,
                PublicScripsQuery {
                    scrip: Some(q.get("scrip").to_owned()),
                    limit,
                    buy_scope,
                    use_subcrafts,
                    job,
                },
                columns::request(columns::SCRIPS, q, tool, window, filters, |r| r.item_id)?,
                ScripOptions {
                    listings_only: q.get("prices") == "listings",
                    include_crystals: q.get("crystals") == "1",
                    rank: match q.get("rank") {
                        "cost" => ScripRank::Cost,
                        "amount" => ScripRank::Amount,
                        _ => ScripRank::Efficiency,
                    },
                },
            )
            .await
            .ok()?,
            q,
            columns::SCRIPS,
            |r, values| Row {
                item: r.item_id,
                hq: None,
                warning: partial_warning(r.missing as usize),
                meta: {
                    let mut text = scrip_label(&r.scrip_type)
                        .unwrap_or(&r.scrip_type)
                        .to_owned();
                    if let Some(ingredient) = r.ingredient {
                        text.push_str(&format!(
                            " · {} {}",
                            item_name(ingredient.item_id),
                            quality(ingredient.hq)
                        ));
                    }
                    if r.fallback {
                        text.push_str(" · Listing fallback");
                    }
                    text
                },
                values,
                detail: if r.acquisition == "gathered" {
                    "Gathered at maximum collectability. No crafting cost.".into()
                } else {
                    format!(
                        "{} at maximum collectability · {} · {} crystals · {} subcrafts",
                        r.job.unwrap_or("Crafted"),
                        if q.get("prices") == "listings" {
                            "Market only"
                        } else {
                            "Market and NPC prices"
                        },
                        if q.get("crystals") == "1" {
                            "includes"
                        } else {
                            "excludes"
                        },
                        if q.get("subcrafts") == "1" {
                            "includes"
                        } else {
                            "excludes"
                        },
                    )
                },
                trace: None,
                listing_world: None,
                action: r
                    .recipe_id
                    .zip(scrip_planner.as_ref())
                    .map(|(id, options)| (format!("/recipe/{id}{options}"), "Plan craft")),
            },
        ),
        "trends" => table(
            query_trends_page(
                state,
                world,
                PublicTrendsQuery {
                    limit,
                    sort,
                    window: q.get("window").parse().ok(),
                    show_suspicious: Some(filters.show_suspicious),
                },
                columns::request(columns::TRENDS, q, tool, window, filters, |r| r.item_id)?,
            )
            .await
            .ok()?,
            q,
            columns::TRENDS,
            |r, values| Row {
                item: r.item_id,
                hq: Some(r.hq),
                warning: String::new(),
                meta: format!("{} · {}", quality(r.hq), r.category.unwrap_or_default()),
                values,
                detail: format!(
                    "{} units · {} gil traded in this window",
                    gil(r.unit_volume_window),
                    gil(r.gil_volume_window)
                ),
                trace: if hourly {
                    price_trace(&r.sparkline_24h)
                } else {
                    None
                },
                listing_world: None,
                action: None,
            },
        ),
        _ => None,
    }?;
    if let Some(snapshot) = &q.snapshot {
        let missing = snapshot.warnings();
        if !missing.is_empty() {
            let existing = table.notice.take().unwrap_or_default();
            table.notice = Some(
                format!(
                    "{existing} Market data unavailable for {}. A dash means no observation.",
                    missing.join(", ")
                )
                .trim()
                .to_owned(),
            );
        }
    }
    Some(table)
}

/// Removing one constraint keeps the other filters, column rules and layout.
fn applied_limits(tool: &str, q: &Query) -> Vec<(&'static str, String)> {
    let mut limits = Vec::new();
    if !q.get("q").trim().is_empty() {
        limits.push(("q", format!("“{}”", q.get("q").trim())));
    }
    if let Some((job, _)) = crate::web::agent::normalize_crafter_job(q.get("job")) {
        limits.push(("job", format!("Job · {job}")));
    }
    if !q.get("retainer-job").is_empty() {
        let jobs = VENTURE_JOBS
            .iter()
            .filter(|(key, _)| q.get("retainer-job").split(',').any(|j| j == *key))
            .map(|(_, job)| *job)
            .collect::<Vec<_>>();
        limits.push(("retainer-job", jobs.join(", ")));
    }
    if let Some(name) = signals::category_name(q.get("category")) {
        limits.push(("category", name.to_owned()));
    }
    if let Some(label) = scrip_label(q.get("scrip")) {
        limits.push(("scrip", label.to_owned()));
    }
    if !q.get("quality").is_empty() {
        limits.push(("quality", q.get("quality").to_uppercase()));
    }
    let default_profit = matches!(
        tool,
        "vendor-resale" | "vendor-sell" | "fc-crafting-analyzer"
    );
    if default_profit && q.0.get("profit").is_some_and(String::is_empty) {
        limits.push(("profit", "Includes losses".into()));
    }
    for (key, label, unit) in [
        ("min-level", "Level ≥", ""),
        ("max-level", "Level ≤", ""),
        (
            "profit",
            if tool == "venture-analyzer" {
                "Value ≥"
            } else {
                "Profit ≥"
            },
            " gil",
        ),
        ("max-cost", "Cost ≤", " gil"),
        ("sales", "Sales ≥", ""),
        ("vel", "Sales/day ≥", ""),
        ("roi", "≥", "% ROI"),
        ("max-roi", "≤", "% ROI"),
    ] {
        let value = q.get(key);
        if value.is_empty() || (key == "profit" && default_profit && value == "1") {
            continue;
        }
        let amount = value
            .parse::<i64>()
            .map(gil)
            .unwrap_or_else(|_| value.to_owned());
        limits.push((key, format!("{label} {amount}{unit}")));
    }
    if !q.get("sold").is_empty() && !flips::full(q) {
        limits.push((
            "sold",
            format!("Sold in the past {}", q.get("sold").to_ascii_lowercase()),
        ));
    }
    if tool == "flip-finder" && flips::full(q) {
        limits.extend(flips::limits(q));
    }
    if tool != "recipe-analyzer" && q.get("suspicious") == "1" {
        limits.push(("suspicious", "Includes flagged prices".into()));
    }
    limits
}

/// The folded summary shows pricing and rank next to the removable limits.
fn filter_summary(tool: &str, q: &Query) -> String {
    let choices = sorts(tool);
    let rank = choices
        .iter()
        .find(|(k, _)| *k == q.get("rank"))
        .or_else(|| choices.first())
        .map(|(_, label)| *label)
        .unwrap_or("Profit after tax");
    let rank = columns::extra_sort(tool, active_rank(tool, q), q)
        .map(|c| c.label)
        .unwrap_or(rank);
    let rank = if tool == "flip-finder" && q.get("tax") != "0" && active_rank(tool, q) == "profit" {
        "Profit after tax"
    } else {
        rank
    };
    let mut parts = vec![if q.get("dir").is_empty() {
        rank.to_owned()
    } else {
        format!(
            "{} {}",
            rank.trim_start_matches("Lowest ")
                .trim_start_matches("Most "),
            if q.get("dir") == "asc" { "↑" } else { "↓" }
        )
    }];
    if signals::supports(tool)
        && (tool == "leve-analyzer"
            || q.get("partial") == "1"
            || q.get("revenue").starts_with("sale-")
            || q.get("cost-basis").starts_with("sale-"))
    {
        parts.push(signals::label(q, tool));
    }
    if tool == "leve-analyzer" && q.get("hq") == "any" {
        parts.push("Cheaper quality · Base gil".into());
    }
    if q.get("reward") == "any" {
        parts.push("Cheaper quality".into());
    }
    if q.get("tax") == "0" && tool != "flip-finder" {
        parts.push("Before tax".into());
    }
    if tool == "recipe-analyzer" && !show_suspicious(tool, q) {
        parts.push("Flagged prices hidden".into());
    }
    if tool == "recipe-analyzer" {
        parts.push(recipe_summary(q));
    }
    if tool == "trends" {
        let days = q.get("window").parse::<u8>().unwrap_or(30);
        parts.push(format!("{days} days"));
    }
    if (signals::purchase_scope(tool) || tool == "recipe-analyzer")
        && !q.get("scrip").ends_with("Gatherers")
    {
        parts.push(
            match q.get("buy") {
                "" if matches!(tool, "vendor-sell" | "fc-crafting-analyzer") => "World",
                "connected" => "Connected regions",
                "region" => "Region",
                "world" => "World",
                _ => "Data center",
            }
            .to_owned(),
        );
    }
    if tool == "scrip-sources" && !q.get("scrip").ends_with("Gatherers") {
        parts.push(
            if q.get("prices") == "listings" {
                "Listings only"
            } else {
                "Listings + NPCs"
            }
            .to_owned(),
        );
    }
    for (key, label) in [
        ("crystals", "Crystals"),
        ("subcrafts", "Subcrafts"),
        ("hq", "HQ"),
    ] {
        if q.get(key) == "1" {
            parts.push(label.to_owned());
        }
    }
    if tool == "flip-finder" && flips::full(q) {
        parts.push(flips::summary(q));
    }
    parts.join(" · ")
}

fn recipe_summary(q: &Query) -> String {
    let signal = |key| {
        recipes::SIGNALS
            .iter()
            .find(|(value, _)| *value == q.get(key))
            .map_or(recipes::SIGNALS[0].1, |(_, label)| *label)
    };
    let days = q.get("window").parse::<u16>().unwrap_or(7);
    let mut parts = if signal("cost-basis") == signal("revenue") {
        vec![format!("{} for materials and sales", signal("revenue"))]
    } else {
        vec![
            format!("Materials · {}", signal("cost-basis")),
            format!("Sell · {}", signal("revenue")),
        ]
    };
    parts.push(format!("{days}d"));
    match q.get("sell-scope") {
        "datacenter" => parts.push("DC sale estimate".into()),
        "region" => parts.push("Regional sale estimate".into()),
        _ => {}
    }
    if q.get("sold-only") == "1" {
        parts.push("Sold only".into());
    }
    if q.get("partial") == "1" {
        parts.push("Partial estimates".into());
    }
    if !q.get("last-sold").is_empty() {
        let duration = q.get("last-sold").trim();
        let unit = if duration.parse::<u64>().is_ok() {
            "d"
        } else {
            ""
        };
        parts.push(format!("Sold within {duration}{unit}"));
    }
    if q.get("outliers") == "1" {
        parts.push("Filter outliers".into());
    }
    if q.get("all-levels") == "1" {
        parts.push("All crafter levels".into());
    }
    parts.join(" · ")
}

pub(super) async fn render(
    site: &Site<'_>,
    tool: &str,
    path_world: Option<&str>,
    zone: &str,
) -> Option<Page> {
    let &(tool, title) = TOOLS.iter().find(|(key, _)| *key == tool)?;
    let mut query = site.query.clone();
    flips::open_view(tool, &mut query);
    // The filter form lists what this address asked for, defaults included.
    let original = query.clone();
    legacy::translate(tool, &mut query, path_world)?;
    let world = path_world.or(site.home);
    let levels = recipes::preferences(tool, &mut query, site.headers);
    let schema = columns::menu(tool, &query);
    let specs = columns::specs(&schema);
    let applied = fields::Filters::read(&query, &specs, &[])?;
    // Last sold is a text bucket on Quick picks but a duration on All
    // trades. Carrying the column predicate across would change its meaning.
    let drop_bucket =
        tool == "flip-finder" && !flips::full(&applied.query) && applied.raw.contains_key("sold");
    let all_link = if drop_bucket {
        flips::all_link(&applied.without("sold")?)
    } else if tool == "flip-finder" {
        flips::all_link(&applied.query)
    } else {
        String::new()
    };
    let chips = applied.chips(&specs);
    let applied_count = chips.len();
    let problem = applied.problem;
    let query = applied.query;
    let q = &query;
    if !supports(tool, q) {
        return None;
    }
    let world = if q.get("world").is_empty() {
        world.unwrap_or("")
    } else {
        q.get("world")
    };
    if world.is_empty() {
        return choose::market(site, tool, title, q, zone).await;
    }
    let name = site.worlds().find(|w| w.eq_ignore_ascii_case(world))?;
    let presets = legacy::starting_views(tool);
    let job_filter = matches!(tool, "recipe-analyzer" | "scrip-sources" | "leve-analyzer");
    let partners = signals::travel_options(site.state, name, tool, q)?;
    let selected_job = crate::web::agent::normalize_crafter_job(q.get("job"));
    let job_code = selected_job.map(|(code, _)| code);
    let buy_filter = matches!(tool, "recipe-analyzer" | "vendor-resale");
    let quote_filter = matches!(tool, "vendor-sell" | "fc-crafting-analyzer");
    let full = advanced::url(tool, name, q);
    let advanced = full.as_str();
    let recipe = tool == "recipe-analyzer";
    let levels_filter = recipe || matches!(tool, "leve-analyzer" | "venture-analyzer");
    let active_model = recipe
        && (matches!(q.get("sell-scope"), "datacenter" | "region")
            || !q.get("last-sold").is_empty()
            || q.get("partial") == "1"
            || !show_suspicious(tool, q)
            || [
                "outliers",
                "sold-only",
                "all-levels",
                "crystals",
                "hq",
                "subcrafts",
            ]
            .into_iter()
            .any(|key| q.get(key) == "1")
            || ["cost-basis", "revenue"]
                .into_iter()
                .any(|key| q.get(key).starts_with("sale-")));
    let custom_levels = levels != CrafterLevels::default();
    let research = market::expanded(q);
    let window_days = market::days(q, tool);
    let all_trades = tool == "flip-finder" && flips::full(q);
    let limits = applied_limits(tool, q);
    let narrowed = limits.len() + applied_count;
    let limit_hint = match tool {
        "flip-finder" if all_trades => "Cost, ROI, sales & category",
        "flip-finder" => "Cost, ROI & sales",
        "scrip-sources" => "Cost, NPCs & subcrafts",
        "trends" => "Sales & category",
        "venture-analyzer" => "Jobs, levels, sales & tax",
        "leve-analyzer" => "Levels, cost & sales",
        "vendor-resale" => "Cost, ROI, sales, category & tax",
        "vendor-sell" => "Cost, ROI & category",
        "fc-crafting-analyzer" => "Cost, ROI & sales",
        _ => "Levels, cost, ROI & sales",
    };
    let reset = format!(
        "/{tool}/{name}?page=1{}",
        if all_trades { "&scan=all" } else { "" }
    );
    let stock_tool = recipe || tool == "fc-crafting-analyzer";
    let use_stock = stock_tool && q.get("on-hand") == "1";
    let stock_url = format!(
        "/market-beta/inventory/{tool}{}",
        q.url(&[("lang", ""), ("world", name), ("on-hand", "1")])
    );
    let normal_url = q.url(&[("on-hand", ""), ("page", "")]);
    let velocity = !matches!(tool, "vendor-sell" | "scrip-sources");
    use ::topcoat::{
        context::Cx,
        view::{ViewExt, view},
    };
    let cx = &Cx::new();
    let content = view! {
        <section id="tc-analysis">
            <div class="tc-title"><div><h1>(title)<i>" · "</i><span>(name)</span></h1><p class="tc-deck">(choose::purpose(tool))</p></div>
                <a href=(advanced) aria-label="Advanced table · Classic" title="Open this view in Classic">"Advanced"<span class="tc-classic-label">" table · Classic"</span>" ↗︎"</a>
                <button type="button" class="tc-view-button tc-saved-views" aria-haspopup="dialog" hidden="hidden">"Saved views"</button>
            </div>
            <div class="tc-tool-bar">
            analysis_tabs(tool:tool,world:Some(name),q:q)
            if tool=="flip-finder" {
                <div class="tc-flip-modes">
                    <nav aria-label="Trade scan" class="tc-tabs">
                        <a (crate::topcoat::intent(cx, if all_trades {flips::quick_link(q)}else{q.url(&[])})) aria-current=((!all_trades).to_string())>"Quick picks"</a>
                        <a (crate::topcoat::intent(cx, &all_link)) aria-current=(all_trades.to_string())>"All trades"</a>
                    </nav>
                    <span>(if drop_bucket {"All trades measures time since sale and removes the Last sold column filter."}else if all_trades {"Switching to Quick picks keeps only basic filters."}else{"Choose a buying world in All trades."})</span>
                </div>
            }
            </div>
            <details id="tc-filter-fold">
                <summary>"Filters & sort" if narrowed>0{<b class="tc-count">(narrowed)<span class="tc-sr">" applied"</span></b>}<span class="tc-dim">(filter_summary(tool,q))</span></summary>
            <form action=(format!("/{tool}")) method="get" data-tc-browse="true" class="tc-controls">
                if !q.get("col-widths").is_empty(){<input type="hidden" name="col-widths" value=(q.get("col-widths"))>}
                if research {<input type="hidden" name="research" value="1">}
                if !recipe && !all_trades && !signals::supports(tool) && tool!="trends" && !q.get("window").is_empty() {<input type="hidden" name="window" value=(q.get("window"))>}
                if use_stock{<input type="hidden" name="on-hand" value="1">}
                if !q.get("gf").is_empty(){<input type="hidden" name="gf" value=(q.get("gf"))>}
                if !q.get("metrics").is_empty() {<input type="hidden" name="metrics" value=(q.get("metrics"))>}
                <label>(if matches!(tool,"flip-finder"|"recipe-analyzer"|"vendor-resale"|"venture-analyzer"){"Sell on"}else{"World"})<select name="world" data-place="true" autocomplete="off" required="required">
                    world_options(site:site,selected:name)
                </select></label>
                <label class="tc-item-filter">"Item"<input type="search" name="q" value=(q.get("q")) maxlength="80" placeholder="Item name" autocomplete="off"></label>
                if tool=="scrip-sources" {
                    <label>"Scrip"<select name="scrip">
                        <option value="">"All scrips"</option>
                        for &(key,label) in SCRIPS {
                            <option value=(key) selected=(q.get("scrip")==key)>(label)</option>
                        }
                    </select></label>
                }
                if job_filter{
                    <label>"Job"<select name="job">
                        <option value="">"All jobs"</option>
                        for job in ["CRP","BSM","ARM","GSM","LTW","WVR","ALC","CUL"]{<option selected=(job_code==Some(job))>(job)</option>}
                    </select></label>
                }
                if job_filter || quote_filter {
                    <label>(if tool=="fc-crafting-analyzer" {"Price in"} else {"Buy in"})<select name="buy">
                        for (key,label) in [("datacenter","Data center"), ("world","World"), ("region","Region")] {
                            <option value=(key) selected=(q.get("buy")==key || (quote_filter && q.get("buy").is_empty() && key=="world"))>(label)</option>
                        }
                        if !partners.is_empty(){
                            <option value="connected" selected=(q.get("buy")=="connected")>
                                (if partners.len()==1{"Region + Oceania"}else{"Connected regions"})
                            </option>
                        }
                    </select></label>
                    if q.get("buy")=="connected"{
                        for region in &partners {
                            if partners.len()>1 || q.get(region)=="false" {
                                <label class="tc-toggle"><input type="checkbox" name=(*region) value="false" checked=(q.get(region)=="false")>(format!("Skip {region}"))</label>
                            }
                        }
                    }
                    if tool=="leve-analyzer" {
                        <label>"Quality"<select name="hq">
                            <option value="0">"NQ"</option>
                            <option value="1" selected=(q.get("hq")=="1")>"HQ · double gil"</option>
                            <option value="any" selected=(q.get("hq")=="any")>"Cheaper · base gil"</option>
                        </select></label>
                    }
                }
                if matches!(tool, "vendor-sell"|"flip-finder"|"trends"){
                    <label>"Quality"<select name="quality">
                        for (key,label) in [("","Any"), ("nq","NQ"), ("hq","HQ")] {
                            <option value=(key) selected=(q.get("quality")==key)>(label)</option>
                        }
                    </select></label>
                }
                if !matches!(tool,"trends"|"scrip-sources") {
                    <label>(if tool=="venture-analyzer"{"Min value"}else{"Min profit"})<input type="number" name="profit" value=(if (tool=="vendor-resale" || quote_filter) && !q.0.contains_key("profit"){"1"}else{q.get("profit")}) min="-2147483648" max="2147483647" placeholder=(if quote_filter || tool=="vendor-resale"{"Any"}else{"Gil"})></label>
                }
                if tool=="trends" {
                    <label>"Period"<select name="window">
                        for days in ["7","30","90"] {
                            <option value=(days) selected=(q.get("window")==days || q.get("window").is_empty() && days=="30")>(days)" days"</option>
                        }
                    </select></label>
                }
                if !sorts(tool).is_empty(){
                    <label>"Rank by"<select name="rank">
                        for &(k,v) in sorts(tool){<option value=(k) selected=(q.get("rank")==k)>(v)</option>}
                        <optgroup label="More columns">
                            for col in &schema {
                                if !sorts(tool).iter().any(|(id,_)|*id==col.key) {
                                    <option value=(col.key) selected=(active_rank(tool,q)==col.key)>(col.label)</option>
                                }
                            }
                        </optgroup>
                    </select></label>
                    <label>"Order"<select name="dir">
                        <option value="">"Default"</option>
                        <option value="desc" selected=(q.get("dir")=="desc")>"High first"</option>
                        <option value="asc" selected=(q.get("dir")=="asc")>"Low first"</option>
                    </select></label>
                }
                <button type="submit">"Apply"</button><a (crate::topcoat::intent(cx, &reset)) title="Reset all filters, pricing and columns for this market">"Reset"</a>
                <button type="button" class="tc-starting-views" popovertarget="tc-presets" aria-haspopup="dialog">"Presets"</button>
                <div class="tc-analysis-options">
                    <details id="tc-limits">
                        <summary>(if tool=="scrip-sources"{"Craft filters"}else{"More filters"})<span>(limit_hint)</span></summary>
                        <div class="tc-controls">
                            if !matches!(tool,"trends"|"venture-analyzer") {
                                <label>"Max cost"<input type="number" name="max-cost" min="0" max="4294967295" value=(q.get("max-cost")) placeholder="Gil"></label>
                            }
                            if buy_filter || tool=="flip-finder" {
                                <label>"Min sales"<input type="number" name="sales" min="0" max=(if tool=="flip-finder" && !all_trades {"255"}else{"4294967295"}) value=(q.get("sales")) placeholder="Any"></label>
                            }
                            if buy_filter || quote_filter || all_trades {<label>"Min ROI %"<input type="number" name="roi" min="0" max="2147483647" value=(q.get("roi")) placeholder="Any"></label>}
                            if velocity {
                                <label>"Min sales/day"<input type="number" name="vel" min="0" step="any" value=(q.get("vel")) placeholder="Any"></label>
                            }
                            if all_trades || matches!(tool,"vendor-sell"|"vendor-resale"|"trends"){category_control(q:q)}
                            if tool=="flip-finder"{
                                <label>"Max ROI %"<input type="number" name="max-roi" min="0" step="any" value=(q.get("max-roi")) placeholder="Any"></label>
                                if !all_trades {<label>"Last sold"<select name="sold">
                                    for (key,label) in [("", "Any time"), ("Day","Past day"), ("Week","Past week"), ("Month","Past month")] {
                                        <option value=(key) selected=(q.get("sold")==key)>(label)</option>
                                    }
                                </select></label>}
                            }
                            if tool=="scrip-sources" {
                                <label>"Prices"<select name="prices">
                                    <option value="mixed">"Listings + NPCs"</option>
                                    <option value="listings" selected=(q.get("prices")=="listings")>"Listings only"</option>
                                </select></label>
                                <label>"Crystals"<select name="crystals">
                                    <option value="0">"Exclude"</option>
                                    <option value="1" selected=(q.get("crystals")=="1")>"Include"</option>
                                </select></label>
                                <label>"Subcrafts"<select name="subcrafts">
                                    <option value="0">"Exclude"</option><option value="1" selected=(q.get("subcrafts")=="1")>"Include"</option>
                                </select></label>
                            }
                            if tool=="venture-analyzer" {
                                <fieldset class="tc-jobs">
                                    <legend>"Retainer jobs · "(if q.get("retainer-job").is_empty() {"All"}else{"Any selected"})</legend>
                                    for &(key,label) in VENTURE_JOBS {
                                        <label><input type="checkbox" name="retainer-job" value=(key) checked=(q.get("retainer-job").split(',').any(|job|job==key))>(label)</label>
                                    }
                                </fieldset>
                            }
                            if levels_filter {
                                for (key,label) in [("min-level","Min level"),("max-level","Max level")] {
                                    <label>(label)<input type="number" name=(key) min="1" max="127" value=(q.get(key)) placeholder="Any"></label>
                                }
                            }
                            if matches!(tool,"venture-analyzer"|"vendor-resale") {
                                <label>"Sale tax"<select name="tax">
                                    <option value="1">"Include 5%"</option><option value="0" selected=(q.get("tax")=="0")>"Exclude"</option>
                                </select></label>
                            }
                            if !recipe && velocity && !matches!(tool,"fc-crafting-analyzer"|"leve-analyzer") {<label class="tc-toggle"><input type="checkbox" name="suspicious" value="1" checked=(q.get("suspicious")=="1")>"Include flagged prices"</label>}
                            <button type="submit">"Apply filters"</button>
                        </div>
                    </details>
                    if all_trades {flip_controls(q:q,state:site.state,name:name)}
                    if signals::supports(tool) {
                        price_controls(q:q,tool:tool)
                    }
                    if recipe {
                        <details id="tc-model" open=(active_model)>
                            <summary>"Pricing & crafting"<span>(recipe_summary(q))</span></summary>
                            <div class="tc-controls">
                                for (key,label) in [("cost-basis","Ingredient cost"), ("revenue","Sell price")] {
                                    <label>(label)<select name=(key)>
                                        for &(value,title) in recipes::SIGNALS {
                                            <option value=(value) selected=(q.get(key)==value)>(title)</option>
                                        }
                                    </select></label>
                                }
                                <label>"Sale estimate"<select name="sell-scope">
                                    for (key,label) in [("world","Home world"), ("datacenter","Data center"), ("region","Region")] {
                                        <option value=(key) selected=(q.get("sell-scope")==key)>(label)</option>
                                    }
                                </select></label>
                                <label>"Sale window"<select name="window">
                                    for days in ["1","7","30","90"] {
                                        <option value=(days) selected=(q.get("window")==days || q.get("window").is_empty() && days=="7")>(days)(if days=="1" {" day"} else {" days"})</option>
                                    }
                                </select></label>
                                <label>"Last sold within"<input name="last-sold" maxlength="48" value=(q.get("last-sold")) placeholder="e.g. 7d or 12h" title="Days or a duration up to 90 days"></label>
                                <label>"Ingredients"<select name="hq">
                                    <option value="0">"Cheapest"</option><option value="1" selected=(q.get("hq")=="1")>"Require HQ"</option>
                                </select></label>
                                for (key,label) in [("subcrafts","Subcrafts"),("crystals","Crystals")] {
                                    <label>(label)<select name=(key)>
                                        <option value="0">"Exclude"</option><option value="1" selected=(q.get(key)=="1")>"Include"</option>
                                    </select></label>
                                }
                                for (key,label) in [("sold-only","Sold in window"), ("outliers","Filter sales outliers"),("all-levels","Ignore saved levels"),("partial","Include partial estimates")] {
                                    <label class="tc-toggle"><input type="checkbox" name=(key) value="1" checked=(q.get(key)=="1")>(label)</label>
                                }
                                <label class="tc-toggle"><input type="checkbox" name="suspicious" value="0" checked=(!show_suspicious(tool,q))>"Hide flagged prices"</label>
                                <button>"Apply pricing"</button>
                            </div>
                            <p>"Prices are per unit. Missing ingredient sales use listings. Sales/day uses the 7-day rate or recent sales with outliers filtered. Recipes without sales in the selected window show costs only. Set a profit or return minimum to hide them. Partial estimates skip materials with unknown prices."</p>
                        </details>
                    }
                </div>
            </form>
            </details>
            <div class="tc-unapplied" hidden="hidden">
                <span role="status">"Results still use the previous filters."</span>
                <button type="button">"Apply changes"</button>
                <button type="button">"Undo edits"</button>
            </div>
            <div id="tc-presets" popover="auto" role="dialog" aria-labelledby="tc-presets-title">
                <div class="tc-title">
                    <h2 id="tc-presets-title">"Starting views"</h2>
                    <button type="button" class="tc-view-button" popovertarget="tc-presets" popovertargetaction="hide">"Close"</button>
                </div>
                <p class="tc-dim">"Replace the current filters and columns on "(name)". Saved views stay unchanged."</p>
                <nav aria-label="Analyzer presets">
                    for preset in presets{
                        <a (crate::topcoat::intent(cx, format!("/{tool}/{name}{}",preset.query)))>
                            (&preset.label)<small>(&preset.description)</small>
                        </a>
                    }
                </nav>
            </div>
            if !limits.is_empty(){
                <div class="tc-applied-limits" role="group" aria-label="Applied filters">
                    for (key,label) in limits {
                        <a data-limit=(key) (crate::topcoat::intent(cx, q.url(&[(key,""),("page","1"),("item","")]))) aria-label=(format!("Remove filter {label}"))>(label)<span aria-hidden="true">"×"</span></a>
                    }
                </div>
            }
            <details id="tc-column-filters" open=(problem.is_some() || q.get("research")=="1" && q.get("metrics").is_empty() && !q.get("rank").starts_with("market-") && chips.is_empty())>
                <summary>(if research{"Filter by column · Market data"}else{"Filter by column"})</summary>
                rule_form(q:q,rules:&applied.raw,original:&original,specs:&specs,days:(research && tool!="trends").then_some(window_days),invalid:problem.is_some())
                if let Some(why)=problem{<p class="tc-note" role="alert">(why)</p>}
                if !research { <a (crate::topcoat::intent(cx, format!("{}#tc-column-filters",q.url(&[("research","1")]))))>"Add sales and listings filters"</a> }
                <p class="tc-dim">"Filters apply to all results and exports, including hidden columns. Leave a range end blank for no limit. Use 1.5k for 1,500."</p>
            </details>
            if !chips.is_empty(){
                <div class="tc-links tc-rule-chips" role="group" aria-label="Applied column filters">
                    for (label,href) in chips{
                        <a class="tc-view-button" (crate::topcoat::intent(cx, href)) aria-label=(format!("Remove filter {label}"))>(label)" ×"</a>
                    }
                    if applied_count>1{<a (crate::topcoat::intent(cx, q.url(&[("gf",""),("page","1")])))>"Clear column filters"</a>}
                </div>
            }
            if stock_tool {
                <div id="tc-stock-scan" data-enabled=(use_stock.to_string()) data-endpoint=(&stock_url) class="tc-stock-controls tc-controls">
                    <button type="button" data-stock-open="true" hidden="hidden">"On hand"</button>
                    if use_stock {
                        <a href=(&normal_url)>"Use market prices only"</a>
                    }else{
                        <a hidden="hidden" data-stock-start="true" href=(q.url(&[("on-hand","1"),("page","")]))>"Apply on-hand items"</a>
                    }
                    <span class="tc-dim" id="tc-stock-note" role="status">
                        if use_stock{"Waiting for on-hand quantities from this browser."}else{"On-hand items excluded."}
                    </span>
                </div>
                if use_stock{
                    <div id="tc-stock-results">
                        <noscript>"Enable JavaScript to use inventory, or choose market prices only."</noscript>
                    </div>
                }
            }
            if recipe && custom_levels {<p class="tc-dim">"Using your saved crafter levels. Change them in "<a href="/settings">"Settings"</a>" or override them in Pricing & crafting."</p>}
            if tool=="fc-crafting-analyzer" {
                if q.get("partial")=="1" {
                    <p role="status" class="tc-notice">"Partial estimates skip unpriced materials. Their profit and return can be too high."</p>
                }else{<p class="tc-dim">"Fully priced projects · Local market and vendors · Before tax"</p>}
            }
            if tool=="vendor-sell" {<p class="tc-dim">"Includes 5% purchase tax. Enter a negative minimum to include losses."</p>}
        </section>
    }.single().await.ok()?.render(cx);
    let mut page = site.page(
        format!("{title} {name}"),
        format!("Compare {title} opportunities for {name} with current FFXIV market data."),
        content,
    );
    page.styles = &["grid", "fields"];
    if use_stock {
        // Do not rank a second, misleading table while waiting for browser stock.
        return Some(page);
    }
    let market = name.to_owned();
    let state = site.state.clone();
    let api = site.api.clone();
    page.deferred = Some(
        async move {
            let key = format!("{tool}|{market}|{}|{levels:?}", query.url(&[]));
            let view = query.clone();
            let ready = VIEWS
                .get(key, move || async move {
                    let pricing = Pricing {
                        levels,
                        stock: None,
                    };
                    let html = results(&state, &api, &view, tool, &market, pricing).await?;
                    let cost = html.len();
                    Some((html, cost))
                })
                .await;
            match ready {
                Some(html) => html.as_ref().clone(),
                None => unavailable(tool, &query, &full).await,
            }
        }
        .boxed()
        .shared(),
    );
    Some(page)
}

pub(super) async fn with_stock(
    state: &WebState,
    api: &SsrApi,
    tool: &str,
    headers: &HeaderMap,
    uri: &Uri,
    stock: Stock,
) -> Option<String> {
    let mut q = Query::parse(uri);
    let levels = recipes::preferences(tool, &mut q, headers);
    if !matches!(tool, "recipe-analyzer" | "fc-crafting-analyzer")
        || q.get("on-hand") != "1"
        || !supports(tool, &q)
    {
        return None;
    }
    let name = state
        .world_helper
        .lookup_world_by_name(q.get("world"))?
        .as_world()?;
    let pricing = Pricing {
        levels,
        stock: Some(stock),
    };
    match results(state, api, &q, tool, &name.name, pricing).await {
        Some(html) => Some(html),
        None => Some(unavailable(tool, &q, &advanced::url(tool, &name.name, &q)).await),
    }
}

/// The first page of a view. Everyone asking for the same market, filters
/// and columns shares one ranking. On-hand quantities never enter it.
static VIEWS: LazyLock<Shelf<String>> = LazyLock::new(|| {
    Shelf::new(
        Duration::from_secs(45),
        Duration::from_secs(300),
        48 * 1024 * 1024,
    )
});

/// Never stored, so Retry asks again.
async fn unavailable(tool: &str, q: &Query, full: &str) -> String {
    let render = async {
        Some(markup! {
            <section id="tc-results" data-tool=(tool) data-page="1">
                <p class="tc-note" role="status">
                    (if tool=="flip-finder" {"Trade checks are unavailable. Unverified deals are hidden."} else {"We couldn’t calculate results for this market and these filters."})
                    " "<a href=(q.url(&[]))>"Retry"</a>" · "<a href=(full)>"Open the advanced table"</a>
                </p>
            </section>
        })
    };
    render
        .await
        .unwrap_or_else(|| "<p>Unable to load results. Try the advanced table.</p>".into())
}

fn results_note(tool: &str, q: &Query) -> String {
    let mut note = match tool {
        "flip-finder" if flips::full(q) && q.get("tax") == "0" => "All trades · before tax",
        "flip-finder" if flips::full(q) => "All trades · profit includes 5% tax",
        "flip-finder" => "Up to 200 verified trades · profit includes 5% tax",
        "leve-analyzer" => "¹ Includes estimated item rewards",
        "recipe-analyzer" if q.get("hq") == "1" => "Per unit · HQ ingredients · 5% sale tax",
        "recipe-analyzer" => "Per unit · cheaper ingredients · 5% sale tax",
        "scrip-sources" if q.get("scrip").ends_with("Gatherers") => {
            "Maximum collectability · No crafting cost"
        }
        "scrip-sources" if q.get("partial") == "1" => {
            "Maximum collectability · Partial estimates exclude missing prices"
        }
        "scrip-sources" => "Maximum collectability · Fully priced crafts and gathered items",
        "trends" => "Top 500 items · hourly prices over 24h · % compares today’s listing to volume-weighted average price",
        _ => "Select a row to inspect the calculation",
    }.to_owned();
    if tool == "scrip-sources"
        && q.get("buy") == "connected"
        && !q.get("scrip").ends_with("Gatherers")
    {
        note.push_str(" · Plan craft checks your home region only");
    }
    note
}

/// A phone row gives the figure it is ranked by a place beside the name. This
/// one stands there when the ranking has no visible column of its own.
fn headline(columns: &[Column]) -> Option<&'static str> {
    [
        "profit_per_day",
        "profit",
        "value",
        "efficiency",
        "pct_change",
    ]
    .into_iter()
    .find(|key| columns.iter().any(|c| c.key == *key))
    .or_else(|| columns.iter().rfind(|c| !c.is_chart()).map(|c| c.key))
}

/// The two amounts a phone row spells out under the name. The rest is one
/// tap away, unless the reader picked the columns themselves.
fn in_brief(tool: &str, key: &str) -> bool {
    match tool {
        "trends" => matches!(key, "price" | "vwap"),
        "scrip-sources" => matches!(key, "cost" | "amount"),
        "leve-analyzer" => matches!(key, "cost" | "reward"),
        "venture-analyzer" => matches!(key, "qty" | "price"),
        _ => matches!(key, "cost" | "price"),
    }
}

/// Build `(active, href)` for a one-click world/DC filter cell.
/// Clicking an inactive place filters to it (clearing its paired DC/world
/// filter); clicking an active place clears the filter to show every match.
fn place_toggle(tool: &str, q: &Query, column: Column, value: &str) -> Option<(bool, String)> {
    use ultros_grid_core::metrics::{FilterOp, MetricFilter, MetricFilters};

    let pair = column.toggle_pair()?;
    if value.is_empty() || value == "—" {
        return None;
    }
    let mut filters: MetricFilters = match q.get("gf") {
        "" => MetricFilters::new(),
        raw => serde_json::from_str(raw).ok()?,
    };
    let eq_matches = |filters: &MetricFilters, key: &str| {
        filters
            .get(key)
            .is_some_and(|f| f.op == FilterOp::Eq && f.value.eq_ignore_ascii_case(value))
    };
    let mut next = q.clone();
    next.0.remove("page");
    let use_source =
        tool == "flip-finder" && flips::full(q) && matches!(column.key, "source" | "dc");
    let active = if use_source {
        let active =
            q.get("source").eq_ignore_ascii_case(value) || eq_matches(&filters, column.key);
        filters.remove(column.key);
        filters.remove(pair);
        if active {
            next.0.remove("source");
        } else {
            next.0.insert("source".into(), value.to_owned());
        }
        active
    } else {
        let active = eq_matches(&filters, column.key);
        if active {
            filters.remove(column.key);
        } else {
            filters.remove(pair);
            filters.insert(
                column.key.to_owned(),
                MetricFilter {
                    op: FilterOp::Eq,
                    value: value.to_owned(),
                },
            );
        }
        active
    };
    if filters.is_empty() {
        next.0.remove("gf");
    } else {
        next.0
            .insert("gf".into(), serde_json::to_string(&filters).ok()?);
    }
    // A bare address may open a saved or default view instead of the unfiltered table.
    if !next
        .0
        .keys()
        .any(|k| !matches!(k.as_str(), "lang" | "world"))
    {
        next.0.insert("page".into(), "1".into());
    }
    Some((active, next.url(&[])))
}

async fn results(
    state: &WebState,
    api: &SsrApi,
    q: &Query,
    tool: &str,
    name: &str,
    pricing: Pricing,
) -> Option<String> {
    // A search target is a one-time navigation hint, never a predicate.
    // All links below, including pagination and exports, use the actual view.
    let mut view = q.clone();
    let target = view
        .0
        .remove("item")
        .filter(|_| q.get("page").is_empty())
        .and_then(|raw| raw.parse::<i32>().ok());
    let q = &view;
    let requested = q.get("page").parse::<usize>().unwrap_or(1).clamp(1, 10000);
    let window = target.map_or(
        ResultWindow::Page((requested - 1) * SIZE),
        ResultWindow::Reveal,
    );
    // The market service marks warming or unverified snapshots no-store.
    // Don't publish unfiltered trades or present an outage as zero matches.
    let (dataset, heat_html) =
        tokio::join!(calculate(state, q, tool, name, window, pricing), async {
            if tool == "trends" {
                super::home::heat_band_html(api, name).await
            } else {
                String::new()
            }
        });
    let t = dataset?;
    let position = t.revealed;
    let number = position.map_or(requested, |index| index / SIZE + 1);
    let prices_in = signals::market_name(state, name, signals::market_scope(q, tool))?;
    let board = board::address(&t, tool, name, q);
    let history = if !t.subjects.is_empty() {
        let subjects = t.subjects.iter().flatten().copied().collect::<Vec<_>>();
        let cols = t
            .columns
            .iter()
            .map(|c| (c.key, c.label))
            .collect::<Vec<_>>();
        traces::History::load(state, api, prices_in, &cols, &subjects).await
    } else {
        traces::History::default()
    };
    let rank = active_rank(tool, q);
    let asc = ascending(rank, q);
    let widths = legacy::widths(q, &t.columns);
    let form_widths = column_controls::packed_widths(&widths);
    let pinned = column_controls::pinned_width(&widths);
    let width = |key: &str| {
        widths
            .get(key)
            .map(|px| format!("min-width:{px:.0}px"))
            .unwrap_or_default()
    };
    let research = market::expanded(q);
    let headline = headline(&t.columns);
    let lead = t
        .columns
        .iter()
        .find(|c| c.key == rank && !c.is_chart())
        .map(|c| c.key)
        .or(headline);
    let own_columns = !q.get("metrics").is_empty();
    use ::topcoat::{
        context::Cx,
        view::{ViewExt, view},
    };
    let cx = &Cx::new();
    let html = view! {
        <section id="tc-results" data-tool=(tool) data-page=(number) data-board=(board)>
            if !heat_html.is_empty() { (::topcoat::view::Unescaped::new_unchecked(heat_html)) }
            <div class="tc-title">
                <h2>(gil(t.total as u64))(if t.total==1 {" match"} else {" matches"})</h2>
                if t.total > 0 {
                    // In a row beside the count, or behind one button on a phone.
                    <button type="button" class="tc-view-button tc-view-options" popovertarget="tc-view-options" aria-haspopup="dialog">"Table"</button>
                    <div class="tc-exports" id="tc-view-options" popover="auto" role="group" aria-label="Table options">
                        <a class="tc-view-button tc-market-fields" data-active=(research.to_string()) (crate::topcoat::intent(cx, market::toggle(q,&t.columns))) aria-label=(if research {"Remove market data, ranking and filters"} else {"Add market data"}) title=(if research {"Remove market columns, ranking and filters"} else {"Add median sale price, price check and a 7-day trend"})>
                            (if research {"Market data ×"}else{"+ Market data"})
                        </a>
                        table_tools()
                        <a class="tc-export-all tc-view-button" rel="nofollow" download=(format!("ultros-{tool}.csv"))
                           aria-label="Export all matching rows as a fresh CSV"
                           title="Refresh all matching rows and download a CSV"
                           href=(format!("/market-beta/{tool}/export.csv{}",q.url(&[("page",""),("lang",""),("full",""),("world",name)])))>"Export all"</a>
                    </div>
                }
                <span class="tc-dim">(results_note(tool,q))</span>
            </div>
            if research {
                <details class="tc-market-scope">
                    <summary>"Market data · "(prices_in)" · "(market::days(q,tool))"d"</summary>
                    <p class="tc-dim">"Columns with a period keep their own window. "
                    (match tool {
                        "flip-finder" => "Listing and world refer to the purchase. Sales reflect the destination.",
                        "fc-crafting-analyzer" if q.get("buy")=="connected" => "Only material listings include travel destinations. Finished projects and sales history use your home region.",
                        "leve-analyzer" | "scrip-sources" | "vendor-sell" if q.get("buy")=="connected" => "Purchase listings include the selected travel destinations. Sale statistics reflect your region.",
                        "scrip-sources" => "The item line names the costliest listed ingredient. Gathered turn-ins have no market reference.",
                        "recipe-analyzer" => "Raw home listing for the exact output quality.",
                        "leve-analyzer" => "Listing is the unit price in your selected buying area. Recent sales use the home world.",
                        "venture-analyzer" => "Listing is the unit price in your selected reward market. Recent sales use the home world.",
                        _ => "Use Columns for sales, listings and history."
                    })
                    if t.columns.iter().any(|c|c.is_chart()){ " Charts only cover this page and are omitted from the full CSV." }
                    </p>
                </details>
                if t.total==0 { <a (crate::topcoat::intent(cx, market::toggle(q,&t.columns)))>"Remove market data"</a> }
            }
            if let Some(id)=target {
                if let Some(index)=position {
                    <p class="tc-reveal" role="status">
                        <a href="#tc-search-match">"Jump to "(item_name(id))" · Rank "(gil((index+1) as u64))</a>
                    </p>
                } else {
                    <p class="tc-reveal" role="status">
                        "No matching result for "(item_name(id))" on "(name)" with this view. "
                        <a (crate::topcoat::intent(cx, format!("/item/{name}/{id}")))>"Check the item"</a>
                    </p>
                }
            }
            if history.unavailable {<p class="tc-note" role="status">"Some chart history is temporarily unavailable."</p>}
            if let Some(notice)=&t.notice {<p class="tc-note" role="status">(notice)</p>}
            if tool == "recipe-analyzer" && q.get("partial") == "1" {
                <p class="tc-estimates" role="status">
                    <strong>"Partial estimates included."</strong>
                    " Missing prices can inflate profit. "
                    <a (crate::topcoat::intent(cx, format!("{}#tc-results",q.url(&[("partial",""),("page","")]))))>"Hide partial estimates"</a>
                </p>
            } else if t.hidden_estimates > 0 {
                <p class="tc-estimates">
                    (gil(t.hidden_estimates as u64))
                    (if t.hidden_estimates==1 {" recipe has missing material prices. "} else {" recipes have missing material prices. "})
                    <a (crate::topcoat::intent(cx, format!("{}#tc-results",q.url(&[("partial","1"),("page","")]))))>"Include partial estimates"</a>
                </p>
            }
            if t.total > 0 {
                column_picker(query: q, world: name, widths: &form_widths,
                    options: t.choices().map(|(col,checked)|(col.key,col.label,checked)).collect(),
                )
            }
            if t.total>0 && t.rows.is_empty() {
                <p class="tc-note">"This page is past the last result. "<a (crate::topcoat::intent(cx, q.url(&[("page","1")])))>"Go to the first page"</a></p>
            } else if t.total==0 && t.hidden_estimates>0 {
                <p class="tc-note">"No matches have complete costs. Try a wider buying area."</p>
            } else if t.total==0 && tool=="flip-finder" && !flips::full(q) && q.get("gf").is_empty() {
                <p class="tc-note">"No quick picks match these filters. "<a (crate::topcoat::intent(cx, flips::all_link(q)))>"Search all trades"</a></p>
            } else if t.total==0 && !q.get("q").is_empty() {
                <p class="tc-note">"No matches for “"(q.get("q"))"” with these filters. "<a (crate::topcoat::intent(cx, q.url(&[("q",""),("page","1")])))>"Clear item search"</a></p>
            } else if t.rows.is_empty() && tool=="trends" && t.total==0 {
                <p class="tc-note">"No priced sales in this window. Choose a different period or world."</p>
            } else if t.total==0 && tool=="scrip-sources" && q.get("scrip").ends_with("Gatherers") && !q.get("job").is_empty() {
                <p class="tc-note">"Gathered items have no crafting job. "<a (crate::topcoat::intent(cx, q.url(&[("job",""),("page","")])))>"Clear job filter"</a></p>
            } else if t.total==0 && tool=="scrip-sources" {
                <p class="tc-note">"No qualifying turn-ins. Check the currency or widen the market for missing ingredient prices."</p>
            } else if t.rows.is_empty() {<p class="tc-note">"No matches on this page. Check the selected world and widen the filters."</p>}
            else {
                <div id="tc-table-page" class="tc-scroll" style=(pinned) tabindex="0" role="region" aria-label="Analyzer results"><table id="tc-trades" role="table" data-headline=(headline) data-own=(own_columns.then_some("true"))><thead role="rowgroup"><tr role="row">
                if rank=="item" {
                    <th role="columnheader" data-rank-label="Item" data-width-key="item" style=(width("item")) aria-sort=(if asc{"ascending"}else{"descending"})>
                        <a (crate::topcoat::intent(cx, q.url(&[("dir",if asc {"desc"}else{"asc"}),("page","")])))>"Item"</a>
                    </th>
                } else {
                    <th role="columnheader" data-rank-label="Item" data-width-key="item" style=(width("item"))>
                        <a class="tc-rank" (crate::topcoat::intent(cx, q.url(&[("rank","item"),("dir","asc"),("page","")])))>"Item"</a>
                    </th>
                }
                    for col in &t.columns {
                        if col.is_chart() {
                            <th role="columnheader" data-width-key=(col.key) style=(width(col.key)) data-rank-label=(col.label)><span title="Charts cover this page only">(col.label)</span></th>
                        } else if rank == col.key {
                            <th role="columnheader" data-width-key=(col.key) style=(width(col.key)) aria-sort=(if asc {"ascending"}else{"descending"}) data-rank-label=(col.label)>
                                <a (crate::topcoat::intent(cx, q.url(&[("dir",if asc {"desc"}else{"asc"}),("page","")]))) title="Reverse ranking">(col.label)</a>
                            </th>
                        } else {
                            <th role="columnheader" data-width-key=(col.key) style=(width(col.key)) data-rank-label=(col.label)><a class="tc-rank" (crate::topcoat::intent(cx, q.url(&[("rank",col.key),("dir",""),("page","")]))) title=(format!("Rank all matches by {}",col.label))>(col.label)</a></th>
                        }
                    }
                    <th role="columnheader">"Details"</th>
                </tr></thead><tbody role="rowgroup">
                for (index,row) in t.rows.iter().enumerate() {
                    <tr role="row" data-note=(&row.detail)>
                        <th role="rowheader" data-list-item=(row.item) data-list-quality=(list_quality(row.item,row.hq))><div class="tc-list-choice"><a (crate::topcoat::intent(cx, row.market_path(name)))><img alt="" width="28" height="28" loading="lazy" src=(icon(row.item))><span>(row.item_label().into_owned())<small>(&row.meta)
                            if let Some(source)=&row.listing_world {" · "(source)}
                            if !row.warning.is_empty() {<strong class="tc-caution" title=(&row.detail)>(&row.warning)</strong>}
                        </small>
                        if let Some(absolute)=position.filter(|pos|pos % SIZE==index) {
                            <small id="tc-search-match">"Search result · Rank "(gil((absolute+1) as u64))</small>
                        }
                        </span></a><span class="tc-row-tools"><button (crate::topcoat::copy_action(cx,row.item))></button><button (crate::topcoat::add_action(cx,row.item))></button></span></div></th>
                        for (column,v) in t.columns.iter().zip(&row.values) {
                            if traces::is_chart(column.key) {
                                chart_cell(key:column.key,label:column.label,trace:t.subjects[index].and_then(|s|history.at(s,column.key)))
                            } else {
                            <td role="cell" data-field=(column.key) data-column=(column.label) class=(column.class(v))
                                data-brief=((Some(column.key)==headline || in_brief(tool,column.key)).then_some("true"))
                                data-lead=((Some(column.key)==lead).then_some("true"))>
                                if column.key=="trend" {
                                    if let Some(trace)=&row.trace {
                                        <svg class="tc-trace" viewBox="0 0 96 24" role="img" aria-label=(&trace.label)>
                                            <title>(&trace.label)</title>
                                            <path d=(&trace.path) fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round" stroke-linecap="round"></path>
                                        </svg>
                                    } else {
                                        <span class="tc-dim">"—"</span>
                                    }
                                } else if let Some((active, href)) = place_toggle(tool, q, *column, v) {
                                    <a class="tc-filter-toggle"
                                        data-topcoat-link="never"
                                        data-filter-col=(column.key)
                                        data-filter-val=(v)
                                        aria-current=(active.then_some("true"))
                                        title=(if active { format!("Show all · remove {v} filter") } else { format!("Only show {v}") })
                                        href=(href)>(v)</a>
                                } else {
                                    (v)
                                }
                            </td>
                            }
                        }
                        <td role="cell">
                            let (href, label) = row.action.clone().unwrap_or_else(|| (row.market_path(name), "Market"));
                            let full_label = format!("{label} ↗︎");
                            let (verb, rest) = full_label.split_once(' ').unwrap_or((full_label.as_str(), ""));
                            <div class="tc-result-actions">
                                <button class="tc-inspect-open" type="button" hidden="hidden" title="View calculation and compare results" aria-expanded="false" aria-controls="tc-inspect" aria-label=(format!("Inspect {}", row.item_label()))><span>"Inspect"</span></button>
                                <a data-topcoat-link=(href.starts_with("/item/").then_some("intent")) href=(href)>(verb)if !rest.is_empty(){<span>" "(rest)</span>}</a>
                            </div>
                        </td>
                    </tr>
                }
                </tbody></table></div>
                <aside id="tc-inspect" aria-label="Result details" hidden="hidden">
                    <div class="tc-inspect-heading">
                        <div class="tc-inspect-item" aria-live="polite"></div>
                        <button type="button" title="Previous result" aria-label="Previous result">"↑"</button>
                        <button type="button" title="Next result" aria-label="Next result">"↓"</button>
                        <button type="button" aria-pressed="false">"Pin"</button>
                        <button type="button" class="tc-inspect-add">"Add to list"</button>
                        <button type="button" title="Close details" aria-label="Close details">"Close"</button>
                    </div>
                    <div class="tc-inspect-body" tabindex="0" role="region" aria-label="Calculation and comparison"></div>
                    // The local scheduler binds one selected row and one pin. Keep
                    // the template out of the repeated, exportable market rows.
                    <template id="tc-inspect-actions">
                        <div class="tc-result-actions">
                            <button class="tc-inspect-open" type="button" title="View calculation and compare results"
                                aria-controls="tc-inspect" aria-expanded="false"><span>"Inspect"</span></button>
                        </div>
                    </template>
                    <template id="tc-comparison">
                        <table class="tc-compare-rows">
                            <caption></caption>
                            <thead><tr>
                                for label in ["Metric", "Pinned", "Selected", "Change"] {
                                    <th scope="col">(label)</th>
                                }
                            </tr></thead>
                            <tbody></tbody>
                        </table>
                    </template>
                </aside>
            }
            table_pager(query: q, number: number, pages: t.total.div_ceil(SIZE), label: "Analyzer pages")
        </section>
    }.single().await.ok()?.render(cx);
    Some(html)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_preserve_order_across_native_forms_and_links() {
        let q = Query::parse(
            &"/?metrics=roi&metrics=cost&metrics=profit&world=Gilgamesh&page=3"
                .parse()
                .unwrap(),
        );
        assert_eq!(q.get("metrics"), "roi,cost,profit");
        let next = Query::parse(&format!("/{}", q.url(&[("page", "4")])).parse().unwrap());
        let fields = columns::select(columns::RECIPES, &next).unwrap();
        assert_eq!(
            fields.iter().map(|f| f.label).collect::<Vec<_>>(),
            ["Return", "Craft cost", "Profit"]
        );
        assert!(supports("recipe-analyzer", &next));
        assert!(!supports("scrip-sources", &next));
        for query in [
            "cols=profit,level",
            "metrics=profit,profit",
            "metrics=profit,",
            "metrics=profit&metrics=unknown",
            "metrics=cost&metrics=cost",
        ] {
            assert!(
                !supports(
                    "recipe-analyzer",
                    &Query::parse(&format!("/?{query}").parse().unwrap())
                ),
                "{query}"
            );
        }
    }

    #[test]
    fn phone_rows_lead_with_one_amount_and_spell_out_two_more() {
        fn check<T>(tool: &str, fields: &[columns::Field<T>], lead: &str, brief: [&str; 2]) {
            let q = Query::parse(&"/".parse().unwrap());
            let shown = columns::select(fields, &q).unwrap();
            assert_eq!(headline(&shown), Some(lead), "{tool}");
            let keys = shown
                .iter()
                .map(|c| c.key)
                .filter(|key| in_brief(tool, key));
            assert_eq!(keys.collect::<Vec<_>>(), brief, "{tool}");
        }
        let trade = ["cost", "price"];
        check("flip-finder", columns::FLIPS, "profit", trade);
        check("flip-finder", columns::DEALS, "profit_per_day", trade);
        check("vendor-resale", columns::RESALE, "profit", trade);
        check("recipe-analyzer", columns::RECIPES, "profit", trade);
        check("vendor-sell", columns::VENDOR, "profit", trade);
        check("fc-crafting-analyzer", columns::FC, "profit", trade);
        check(
            "leve-analyzer",
            columns::LEVES,
            "profit",
            ["cost", "reward"],
        );
        check(
            "venture-analyzer",
            columns::VENTURES,
            "value",
            ["qty", "price"],
        );
        check(
            "scrip-sources",
            columns::SCRIPS,
            "efficiency",
            ["cost", "amount"],
        );
        check("trends", columns::TRENDS, "pct_change", ["price", "vwap"]);
        // Picked columns without a profit lead with the last one that has text.
        let q = Query::parse(&"/?metrics=cost,level".parse().unwrap());
        let picked = columns::select(columns::RECIPES, &q).unwrap();
        assert_eq!(headline(&picked), Some("level"));
    }

    #[test]
    fn partial_recipe_prices_are_explicit_and_can_be_filtered() {
        let tool = "recipe-analyzer";
        let complete = Query::parse(&"/?job=BSM".parse().unwrap());
        assert!(!table_filter(tool, &complete).model.partial);
        let with_estimates = Query::parse(
            &"/?job=BSM&partial=1&metrics=cost,missing&rank=missing"
                .parse()
                .unwrap(),
        );
        assert!(supports(tool, &with_estimates));
        assert!(table_filter(tool, &with_estimates).model.partial);
        assert!(filter_summary(tool, &with_estimates).contains("Partial estimates"));
        let complete_again = with_estimates.url(&[("partial", ""), ("page", "")]);
        let q = Query::parse(&format!("/{complete_again}").parse().unwrap());
        assert!(!table_filter(tool, &q).model.partial);
        assert_eq!(q.get("metrics"), "cost,missing");
        let invalid = Query::parse(&"/?partial=maybe".parse().unwrap());
        assert!(!supports(tool, &invalid));
    }

    #[test]
    fn recipe_price_and_level_controls_are_bounded() {
        let q=Query::parse(&"/?q=INGOT+iron&min-level=1&max-level=42&cost-basis=sale-avg&revenue=sale-median&window=1&rank=cost&dir=desc&vel=1.5&max-cost=500".parse().unwrap());
        assert!(supports("recipe-analyzer", &q));
        let filters = table_filter("recipe-analyzer", &q);
        assert!(filters.matches_name("Iron Ingot"));
        assert!(!filters.matches_name("Iron Ore"));
        assert!(filters.reverse);
        assert!(filters.matches_cost(500) && !filters.matches_cost(501));
        assert!(filters.matches_velocity(1.5) && !filters.matches_velocity(1.49));
        for invalid in [
            "cost-basis=zero",
            "revenue=min",
            "min-level=0",
            "max-level=128",
            "last-sold=91",
            "max-cost=-1",
            "dir=random",
            "vel=NaN",
            "suspicious=true",
            "window=14",
        ] {
            assert!(
                !supports(
                    "recipe-analyzer",
                    &Query::parse(&format!("/?{invalid}").parse().unwrap())
                ),
                "{invalid}"
            );
        }
    }

    #[test]
    fn cookie_options_obey_explicit_cost_choices() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            "CRAFT_OPTIONS=%7B%22exclude_shards%22%3Afalse%2C%22include_subcrafts%22%3Atrue%7D"
                .parse()
                .unwrap(),
        );
        let mut q = Query::parse(&"/?subcrafts=0".parse().unwrap());
        recipes::preferences("recipe-analyzer", &mut q, &headers);
        assert_eq!(q.get("crystals"), "1");
        assert_eq!(q.get("subcrafts"), "0");
    }
    #[test]
    fn missing_hours_are_gaps_and_constant_prices_stay_level() {
        assert!(price_trace(&[0; 24]).is_none());
        assert!(price_trace(&[100; 23]).is_none());
        let mut prices = [0; 24];
        prices[0] = 50;
        assert!(price_trace(&prices).is_none());
        prices[1] = 100;
        prices[4] = 75;
        let trace = price_trace(&prices).unwrap();
        assert_eq!(trace.path, "M2 22h0L6 2M18 12h0");
        assert!(trace.label.contains("First 50, last 75, low 50, high 100"));
        let flat = price_trace(&[u32::MAX; 24]).unwrap();
        assert!(flat.path.starts_with("M2 12h0L6 12"));
        assert!(flat.path.ends_with("L94 12"));
    }

    #[test]
    fn folded_filters_keep_pricing_visible_and_limits_removable() {
        let summary = |tool: &str, query: &str| {
            filter_summary(tool, &Query::parse(&format!("/?{query}").parse().unwrap()))
        };
        assert_eq!(summary("trends", ""), "Gil volume · 30 days");
        assert_eq!(
            summary("trends", "window=7&rank=unit_volume"),
            "Units traded · 7 days"
        );
        assert_eq!(
            summary(
                "scrip-sources",
                "job=BSM&buy=region&prices=listings&crystals=1&rank=amount"
            ),
            "Most scrips · Region · Listings only · Crystals"
        );
        let q = Query::parse(&"/?job=BSM&buy=region&prices=listings".parse().unwrap());
        assert_eq!(
            applied_limits("scrip-sources", &q),
            [("job", "Job · BSM".into())]
        );
        let q = Query::parse(&"/?max-roi=20&profit=200&sold=Day".parse().unwrap());
        assert_eq!(filter_summary("flip-finder", &q), "Profit after tax");
        assert_eq!(
            applied_limits("flip-finder", &q),
            [
                ("profit", "Profit ≥ 200 gil".into()),
                ("max-roi", "≤ 20% ROI".into()),
                ("sold", "Sold in the past day".into())
            ]
        );
        let q = Query::parse(&"/?profit=1&sales=&q=".parse().unwrap());
        assert!(applied_limits("vendor-resale", &q).is_empty());
    }

    #[test]
    fn quick_picks_carry_basic_filters_and_override_saved_all_trade_defaults() {
        let q = Query::parse(&"/?scan=all&world=Gilgamesh&q=Iron+%26+Steel&source=Cactuar&confidence=high&quality=hq&last-sold=7d&tax=0&profit=2400&rank=profit_per_day&metrics=tax&page=3".parse().unwrap());
        let quick = Query::parse(
            &format!("/flip-finder{}", flips::quick_link(&q))
                .parse()
                .unwrap(),
        );
        assert!(supports("flip-finder", &quick));
        assert!(!flips::full(&quick));
        assert_eq!(quick.get("page"), "1");
        assert_eq!(quick.get("world"), "Gilgamesh");
        assert_eq!(quick.get("q"), "Iron & Steel");
        assert_eq!(quick.get("quality"), "hq");
        assert_eq!(quick.get("sold"), "Week");
        assert_eq!(quick.get("profit"), "2400");
        let custom = Query::parse(&"/?scan=all&last-sold=12h".parse().unwrap());
        assert_eq!(flips::quick_link(&custom), "?page=1");
    }

    #[test]
    fn filter_support_is_specific_to_the_selected_tool() {
        let accepts = |tool: &str, query: &str| {
            supports(tool, &Query::parse(&format!("/?{query}").parse().unwrap()))
        };
        for (tool, _) in TOOLS {
            assert!(accepts(tool, "world=Gilgamesh&page=2&lang=en"));
            assert!(!accepts(tool, "gf=hidden-grid-state"));
        }
        assert!(accepts(
            "scrip-sources",
            "scrip=PurpleCrafters&job=BSM&buy=region"
        ));
        assert!(!accepts("scrip-sources", "scrip=Mystery"));
        assert!(accepts(
            "scrip-sources",
            "prices=listings&crystals=1&rank=amount"
        ));
        assert!(accepts("scrip-sources", "prices=mixed&rank=cost"));
        assert!(!accepts("scrip-sources", "prices=invalid"));
        assert!(!accepts("scrip-sources", "crystals=maybe"));
        assert!(!accepts("scrip-sources", "rank=profit"));
        assert!(accepts("recipe-analyzer", "crystals=0"));
        assert!(accepts("recipe-analyzer", "last-sold=1d+12h"));
        assert!(accepts("recipe-analyzer", "last-sold=45m"));
        assert!(!accepts("recipe-analyzer", "last-sold=90d+1h"));
        assert!(accepts(
            "recipe-analyzer",
            "sell-scope=region&buy=world&metrics=scope_delta,trip_worlds,rev_gil,cost_gil&rank=avg_cost"
        ));
        assert!(!accepts("recipe-analyzer", "sell-scope=everywhere"));
        assert!(!accepts("scrip-sources", "sell-scope=world"));
        assert!(!accepts("scrip-sources", "profit=200"));
        assert!(!accepts("vendor-resale", "job=BSM"));
        assert!(accepts(
            "flip-finder",
            "max-roi=500.5&vel=0.25&sold=Week&sales=2"
        ));
        for invalid in [
            "max-roi=NaN",
            "vel=inf",
            "vel=-1",
            "sales=256",
            "profit=99999999999",
            "sold=Now",
        ] {
            assert!(!accepts("flip-finder", invalid), "{invalid}");
        }
        // All trades counts sales itself and accepts any interval, as Classic does.
        assert!(accepts("flip-finder", "scan=all&sales=256"));
        assert!(accepts("flip-finder", "scan=all&next=120d"));
        assert!(!accepts("flip-finder", "scan=all&next=0d"));
        assert!(!accepts("vendor-resale", "max-roi=500"));
        assert!(accepts("recipe-analyzer", "hq=1&rank=profit_per_day"));
        assert!(!accepts("recipe-analyzer", "hq=true"));
        assert!(!accepts("trends", "rank=profit"));
        assert!(!accepts("trends", "window=56"));
    }

    #[test]
    fn place_toggle_builds_clean_urls_for_all_trades_and_gf_analyzers() {
        let all_q = Query::parse(&"/?scan=all&world=Gilgamesh&page=2".parse().unwrap());
        let all_cols = columns::menu("flip-finder", &all_q);
        let source = *all_cols.iter().find(|c| c.key == "source").unwrap();
        let dc = *all_cols.iter().find(|c| c.key == "dc").unwrap();

        // Activating a world on All trades uses ?source= and resets page.
        let (active, href) = place_toggle("flip-finder", &all_q, source, "Sargatanas").unwrap();
        assert!(!active);
        let next = Query::parse(&format!("/{href}").parse().unwrap());
        assert_eq!(next.get("source"), "Sargatanas");
        assert_eq!(next.get("page"), "");
        assert_eq!(next.get("gf"), "");

        // Clicking the active world toggles it off (case-insensitively).
        let (active, off_href) = place_toggle("flip-finder", &next, source, "sargatanas").unwrap();
        assert!(active);
        let cleared = Query::parse(&format!("/{off_href}").parse().unwrap());
        assert_eq!(cleared.get("source"), "");
        assert_eq!(cleared.get("scan"), "all");

        // Clicking a DC while a world is active switches ?source= to the DC.
        let (active, dc_href) = place_toggle("flip-finder", &next, dc, "Aether").unwrap();
        assert!(!active);
        let dc_q = Query::parse(&format!("/{dc_href}").parse().unwrap());
        assert_eq!(dc_q.get("source"), "Aether");

        // Quick picks and other analyzers use gf exact-match and swap paired columns cleanly.
        let quick_q = Query::parse(&"/?world=Gilgamesh".parse().unwrap());
        let (active, q_href) = place_toggle("flip-finder", &quick_q, source, "Cactuar").unwrap();
        assert!(!active);
        let q_world = Query::parse(&format!("/{q_href}").parse().unwrap());
        assert_eq!(q_world.get("source"), "");
        assert_eq!(
            q_world.get("gf"),
            r#"{"source":{"op":"eq","value":"Cactuar"}}"#
        );

        // Switching to DC on Quick picks removes source from gf and sets dc.
        let (active, q_dc_href) = place_toggle("flip-finder", &q_world, dc, "Aether").unwrap();
        assert!(!active);
        let q_dc = Query::parse(&format!("/{q_dc_href}").parse().unwrap());
        assert_eq!(q_dc.get("gf"), r#"{"dc":{"op":"eq","value":"Aether"}}"#);

        // Clearing the last filter adds page=1 so a bare URL doesn't trigger saved defaults.
        let (active, q_off_href) = place_toggle("flip-finder", &q_dc, dc, "Aether").unwrap();
        assert!(active);
        let q_off = Query::parse(&format!("/{q_off_href}").parse().unwrap());
        assert_eq!(q_off.get("gf"), "");
        assert_eq!(q_off.get("page"), "1");

        // Non-place columns and missing dashes never become toggle links.
        let scrip_source = columns::SCRIPS
            .iter()
            .find(|f| f.column.key == "source")
            .unwrap()
            .column;
        assert!(place_toggle("scrip-sources", &quick_q, scrip_source, "Gathered").is_none());
        assert!(place_toggle("flip-finder", &all_q, source, "—").is_none());
        assert!(place_toggle("flip-finder", &all_q, source, "").is_none());
    }
}
