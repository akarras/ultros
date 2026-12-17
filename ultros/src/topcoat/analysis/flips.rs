//! Full Flip Finder. The quick report uses the best-deals service. This
//! opt-in report ranks the whole board with the same model as the classic
//! analyzer, including connected markets and per-quality sale estimates.
use super::*;
use crate::web::agent::{decode_market_json, shared_heavy_semaphore, vendor_price_map};
use ::topcoat::context::Cx;
use ::topcoat::view::{View, component, view};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use ultros_api_types::{
    cheapest_listings::CheapestListings, recent_sales::RecentSales, trends::ConfidenceBand,
};
use ultros_calc::{
    analysis::{derived_confidence, price_drift_pct, sale_tax},
    flip::{CalculatedProfitData, ProfitTable, confidence_rank},
    pricing::StatsIndex,
};
use ultros_clickhouse::queries::parse_confidence_band;

pub(super) const COMMON_FILTERS: &[&str] = &[
    "profit",
    "sales",
    "vel",
    "sold",
    "max-roi",
    "quality",
    "suspicious",
    "max-cost",
];

pub(super) const KEYS: &[&str] = &[
    "scan",
    "roi",
    "ppd",
    "min-buy",
    "category",
    "source",
    "confidence",
    "min-volume",
    "drift",
    "last-sold",
    "next",
    "cross",
    "revenue",
    "outliers",
    "tax",
];

pub(super) fn full(q: &Query) -> bool {
    q.get("scan") == "all"
}

pub(super) fn supports(q: &Query) -> bool {
    if !full(q) {
        return !KEYS
            .iter()
            .chain(ultros_app::CONNECTED_REGIONS)
            .any(|&k| q.0.contains_key(k));
    }
    ["cross", "tax", "outliers"]
        .into_iter()
        .all(|k| matches!(q.get(k), "" | "0" | "1"))
        && ultros_app::CONNECTED_REGIONS
            .iter()
            .all(|k| matches!(q.get(k), "" | "false" | "true"))
        && q.get("source").len() <= 64
        && matches!(q.get("confidence"), "" | "low" | "medium" | "high")
        && (q.get("next").is_empty()
            || q.get("next").len() <= 48
                && ultros_app::sale_interval(q.get("next"))
                    .is_some_and(|v| v > 0. && v <= 90. * 86400.))
        && (q.get("min-buy").is_empty() || q.get("min-buy").parse::<u32>().is_ok())
        && (q.get("min-volume").is_empty() || q.get("min-volume").parse::<u32>().is_ok())
        && (q.get("ppd").is_empty() || q.get("ppd").parse::<i32>().is_ok())
        && (q.get("drift").is_empty() || q.get("drift").parse::<f32>().is_ok_and(f32::is_finite))
}

pub(super) struct Deal {
    pub data: CalculatedProfitData,
    pub source: Arc<(String, String)>,
    pub daily_sales: Option<f32>,
    pub vwap: Option<u32>,
    pub volume: Option<u32>,
    pub confidence: &'static str,
    pub drift: Option<f32>,
    pub flagged: bool,
    pub estimated: bool,
}

impl Deal {
    pub fn item(&self) -> i32 {
        self.data.inner.sale_summary.item_id
    }
    pub fn hq(&self) -> bool {
        self.data.inner.sale_summary.hq
    }
    pub fn tax(&self) -> i32 {
        sale_tax(self.data.inner.estimated_sale_price)
    }
    fn order(&self) -> (i32, i32, bool) {
        (self.item(), self.data.inner.cheapest_world_id, self.hq())
    }
}

impl market::Reference for Deal {
    fn reference(&self, _: i32) -> Option<report::Subject> {
        Some(report::Subject {
            item_id: self.item(),
            hq: self.hq(),
            world: Some(self.data.inner.cheapest_world_id),
            price: Some(self.data.inner.cheapest_price),
            prices_loaded: true,
        })
    }
}

async fn board(state: &WebState, name: &str) -> Option<CheapestListings> {
    let columns = state.market_client.price_snapshot(name, None).await.ok()?;
    let n = columns.item_id.len();
    if [
        columns.price.len(),
        columns.world_id.len(),
        columns.hq.len(),
    ]
    .into_iter()
    .any(|len| len != n)
    {
        return None;
    }
    Some(columns.into())
}

async fn history(
    state: &WebState,
    q: &market::Scan,
    world: &str,
    days: u16,
) -> Option<Arc<StatsIndex>> {
    if let Some(index) = q.snapshot.as_ref().and_then(|m| m.sales(days)) {
        return index;
    }
    recipes::stats(state, world, days).await.map(Arc::new)
}

pub(super) async fn calculate(
    state: &WebState,
    q: &market::Scan,
    world: &str,
    window: ResultWindow,
    filters: TableFilter,
) -> Option<Table> {
    let scope = state.world_helper.lookup_world_by_name(world)?;
    let id = scope.as_world()?.id;
    let region = &state.world_helper.get_region(scope).name;
    let partners = ultros_app::partner_regions(region)
        .into_iter()
        .filter(|r| q.get("cross") == "1" && q.get(r) != "false")
        .collect::<Vec<_>>();
    let allowed = if q.get("source").is_empty() {
        None
    } else {
        Some(
            state
                .world_helper
                .lookup_world_by_name(q.get("source"))?
                .all_worlds()
                .map(|w| w.id)
                .collect::<HashSet<_>>(),
        )
    };
    let worlds = q
        .snapshot
        .as_ref()
        .map_or_else(|| report::locations(state), |m| m.worlds.clone());
    let days = market::days(q, "flip-finder");
    let selected = filters.model.revenue.sale_stat().is_some();
    let permit = shared_heavy_semaphore()
        .clone()
        .acquire_owned()
        .await
        .ok()?;
    let (home, buy, other, sales, quality, seven, prices) = tokio::join!(
        board(state, world),
        board(state, region),
        async {
            // At most three additional boards, requested only with explicit opt-in.
            let mut boards = Vec::with_capacity(partners.len());
            for name in &partners {
                boards.push(board(state, name).await?);
            }
            Some(boards)
        },
        async {
            let response = state
                .market_client
                .recent_sales(world, None, &Default::default())
                .await
                .ok()?;
            decode_market_json::<RecentSales>(response).await.ok()
        },
        state.market_client.flip_quality(id),
        history(state, q, world, 7),
        async {
            if selected && days != 7 {
                history(state, q, world, days).await
            } else {
                None
            }
        }
    );
    let (home, buy, other, sales, seven) = (home?, buy?, other?, sales?, seven?);
    let quality = quality
        .map_err(|err| tracing::warn!(%err,"Flip Finder quality scan unavailable"))
        .ok()?;
    let prices = if selected && days != 7 {
        prices?
    } else {
        seven.clone()
    };
    let q = q.clone();
    let world = world.to_owned();
    let rank_trades = move || {
        let _permit = permit;
        let deep = quality
            .into_iter()
            .map(|s| ((s.item_id, s.hq != 0), s))
            .collect::<HashMap<_, _>>();
        let min = q.get("profit").parse::<i32>().ok();
        let ppd = q.get("ppd").parse::<i32>().ok();
        let min_cost = q.get("min-buy").parse::<i64>().ok();
        let min_roi = q.get("roi").parse::<i32>().ok();
        let max_roi = q.get("max-roi").parse::<f32>().ok();
        let min_drift = q.get("drift").parse::<f32>().ok();
        let min_volume = q.get("min-volume").parse::<u32>().ok();
        let minimum_sales = q.get("sales").parse::<usize>().unwrap_or_default();
        let min_confidence = match q.get("confidence") {
            "high" => 3,
            "medium" => 2,
            "low" => 1,
            _ => 0,
        };
        let next = ultros_app::sale_interval(q.get("next"));
        let age = ultros_app::recipe_report::last_sold_seconds(q.get("last-sold"))
            .map(|n| n as f64)
            .or_else(|| match q.get("sold") {
                "Day" => Some(86400.),
                "Week" => Some(7. * 86400.),
                "Month" => Some(30. * 86400.),
                _ => None,
            });
        // Discard cheap constraints before building the more expensive summary,
        // pricing and quality data for each trade.
        let mut sales = sales;
        let db = xiv_gen_db::data();
        sales.sales.retain(|sale| {
            let id = sale.item_id;
            sale.sales.len() >= minimum_sales
                && filters.quality.is_none_or(|v| v == sale.hq)
                && filters.category.is_none_or(|cat| {
                    db.items
                        .get(&xiv_gen::ItemId(id))
                        .is_some_and(|item| item.item_search_category == cat)
                })
                && (filters.terms.is_empty() || filters.matches_name(item_name(id)))
        });
        let all = ProfitTable::new(
            sales,
            buy,
            home,
            other,
            filters.model.outliers,
            vendor_price_map(),
        );
        let mut rows = Vec::with_capacity(all.0.len());
        for line in all.0 {
            let summary = &line.sale_summary;
            let item = summary.item_id;
            if line.cheapest_world_id == id
                || line.cheapest_price <= 0
                || allowed
                    .as_ref()
                    .is_some_and(|w| !w.contains(&line.cheapest_world_id))
                || min_cost.is_some_and(|n| i64::from(line.cheapest_price) < n)
                || !filters.matches_cost(i64::from(line.cheapest_price))
                || next.is_some_and(|s| {
                    summary
                        .avg_sale_duration
                        .is_none_or(|d| d.as_seconds_f64() >= s)
                })
                || age.is_some_and(|s| {
                    summary
                        .days_since_last_sale
                        .is_none_or(|d| d.as_seconds_f64() > s)
                })
            {
                continue;
            }
            let Some(source) = worlds.get(&line.cheapest_world_id) else {
                continue;
            };
            let score = deep.get(&(item, summary.hq));
            let band = score.map(|s| parse_confidence_band(&s.confidence_band_raw));
            let flagged = matches!(band, Some(ConfidenceBand::Unusable))
                || score.is_some_and(|s| s.suspicion > 0.7);
            let rank = confidence_rank(band, derived_confidence(summary));
            let drift = price_drift_pct(&line.prices);
            let rate = line.daily_sales(Some(&seven));
            if (!filters.show_suspicious && flagged)
                || rank < min_confidence
                || min_volume.is_some_and(|n| score.is_none_or(|s| s.sample_size < n))
                || min_drift.is_some_and(|n| drift.is_none_or(|v| v < n))
                || filters
                    .min_velocity
                    .is_some_and(|n| rate.is_none_or(|v| v < n))
            {
                continue;
            }
            let data = line.calculate(
                filters.model.revenue,
                Some(&prices),
                Some(&seven),
                !filters.skip_tax,
            );
            if min.is_some_and(|n| data.profit < n)
                || ppd.is_some_and(|n| data.profit_per_day < n)
                || min_roi.is_some_and(|n| data.return_on_investment < n)
                || max_roi.is_some_and(|n| data.return_on_investment as f32 > n)
            {
                continue;
            }
            rows.push(Deal {
                data,
                source: source.clone(),
                daily_sales: rate,
                drift,
                flagged,
                vwap: score.map(|s| s.vwap).filter(|n| *n > 0),
                volume: score.map(|s| s.sample_size),
                confidence: match rank {
                    3 => "High",
                    2 => "Medium",
                    1 => "Low",
                    _ => "Unusable",
                },
                estimated: matches!(band, None | Some(ConfidenceBand::Unknown)),
            });
        }
        let grid = columns::grid(columns::DEALS, &q, "flip-finder", Deal::item)?;
        let (offset, limit) = window.bounds(Some(SIZE));
        let (page, total) = grid.page(rows, offset, limit, |a, b| a.order().cmp(&b.order()));
        render_rows(page, total, &q, columns::DEALS, |r, values| {
            let item = r.item();
            let hq = r.hq();
            let source = &r.source.0;
            let mut meta = format!("{} · {source}", super::quality(hq));
            if r.data.price_fallback {
                meta.push_str(" · Estimate fallback");
            }
            let evidence = if r.estimated {
                "estimated from recent sales"
            } else {
                "30-day data"
            };
            let tax = if filters.skip_tax {
                "tax excluded".to_string()
            } else {
                format!("{} gil tax", gil(r.tax()))
            };
            let detail = format!(
                "Buy on {source} and list on {world} · {tax} · {} recent sales · {} confidence ({evidence}) · {}% return",
                r.data.inner.sale_summary.num_sold, r.confidence, r.data.return_on_investment
            );
            Row {
                item,
                hq: Some(hq),
                warning: if r.flagged {
                    " · Flagged".to_owned()
                } else {
                    String::new()
                },
                meta,
                values,
                detail,
                trace: None,
                listing_world: None,
                action: Some((
                    format!(
                        "/item/{world}/{item}?compare-buy-from={source}&quality={}#tc-trade",
                        if hq { "hq" } else { "nq" }
                    ),
                    "Verify trade",
                )),
            }
        })
    };
    tokio::task::spawn_blocking(rank_trades).await.ok()?
}
// Only the common controls have the same meaning on the capped feed.
// A bare URL could restore a saved All trades view and trap the player there.
pub(super) fn quick_link(q: &Query) -> String {
    let mut quick = q.clone();
    quick.0.retain(|key, value| {
        !value.is_empty()
            && (COMMON_FILTERS.contains(&key.as_str())
                || matches!(key.as_str(), "q" | "lang" | "world"))
    });
    if !q.get("last-sold").is_empty() {
        let sold = match ultros_app::recipe_report::last_sold_seconds(q.get("last-sold")) {
            Some(86_400) => "Day",
            Some(604_800) => "Week",
            Some(2_592_000) => "Month",
            _ => "",
        };
        return quick.url(&[("page", "1"), ("sold", sold)]);
    }
    quick.url(&[("page", "1")])
}

pub(super) fn all_link(q: &Query) -> String {
    if full(q) {
        return q.url(&[]);
    }
    let rank = if q.get("rank").is_empty() {
        "profit_per_day"
    } else {
        q.get("rank")
    };
    q.url(&[("page", ""), ("scan", "all"), ("rank", rank)])
}

pub(super) fn summary(q: &Query) -> String {
    let mut parts = Vec::new();
    parts.push(if q.get("cross") == "1" {
        "Connected regions".to_owned()
    } else {
        "Home region".to_owned()
    });
    if !q.get("source").is_empty() {
        parts.push(q.get("source").to_owned());
    }
    let label = recipes::SIGNALS
        .iter()
        .skip(1)
        .find(|(k, _)| *k == q.get("revenue"));
    if let Some((_, name)) = label {
        parts.push(format!("{}d {name}", market::days(q, "flip-finder")));
    } else {
        parts.push("Conservative price".to_owned());
    }
    if q.get("tax") == "0" {
        parts.push("No sale tax".into());
    }
    for (key, unit) in [
        ("ppd", "gil/day"),
        ("min-buy", "gil buy"),
        ("min-volume", "sales in 30d"),
        ("drift", "% drift"),
    ] {
        if !q.get(key).is_empty() {
            parts.push(format!("{}+ {unit}", q.get(key)));
        }
    }
    if !q.get("confidence").is_empty() {
        parts.push(format!("{} confidence or better", q.get("confidence")));
    }
    if !q.get("last-sold").is_empty() {
        parts.push(format!("Last sale within {}", q.get("last-sold")));
    }
    if !q.get("next").is_empty() {
        parts.push(format!("Sale interval under {}", q.get("next")));
    }
    parts.join(" · ")
}

#[component]
pub(super) async fn controls(
    cx: &Cx,
    q: &Query,
    state: &WebState,
    name: &str,
) -> ::topcoat::Result<impl View> {
    let home = state
        .world_helper
        .lookup_world_by_name(name)
        .map(|s| state.world_helper.get_region(s).name.as_str())
        .unwrap_or_default();
    let partners = ultros_app::partner_regions(home);
    let days = market::days(q, "flip-finder");
    let last = match q.get("sold") {
        "Day" => "1d",
        "Week" => "7d",
        "Month" => "30d",
        _ => q.get("last-sold"),
    };
    let active = KEYS.iter().any(|key| {
        !matches!(*key, "scan" | "tax" | "revenue" | "roi" | "category") && !q.get(key).is_empty()
    });
    Ok(view! {
        <details id="tc-model" open=(active || q.get("revenue").starts_with("sale-") || q.get("tax")=="0")>
            <summary>"Trade strategy"<span>(summary(q))</span></summary>
            <input type="hidden" name="scan" value="all">
            <div class="tc-controls">
                <label>"Buy on"<select name="source" data-place="true">
                    <option value="">"Any source"</option>
                    for area in &state.world_helper.world_data().regions {
                        if area.name==home || partners.contains(&area.name.as_str()) || home.is_empty() {
                            <optgroup label=(&area.name)>
                            <option value=(&area.name) selected=(q.get("source")==area.name)>(format!("{} · any world",area.name))</option>
                            for dc in &area.datacenters {
                                <option value=(&dc.name) selected=(q.get("source")==dc.name)>(format!("{} · DC",dc.name))</option>
                                for w in &dc.worlds {
                                    if w.name!=name {<option value=(&w.name) selected=(q.get("source")==w.name)>(format!("{} · {}",w.name,dc.name))</option>}
                                }
                            }
                            </optgroup>
                        }
                    }
                </select></label>
                if !partners.is_empty(){
                    <label class="tc-toggle"><input type="checkbox" name="cross" value="1" checked=(q.get("cross")=="1")>(if partners.len()==1 {"Include Oceania"}else{"Include connected regions"})</label>
                    for region in &partners {
                        if partners.len()>1 || q.get(region)=="false" {
                            <label class="tc-toggle"><input type="checkbox" name=(*region) value="false" checked=(q.get(region)=="false")>(format!("Skip {region}"))</label>
                        }
                    }
                }
                <label>"Sell price"<select name="revenue">
                    <option value="listing-min">"Conservative"</option>
                    for &(key,label) in recipes::SIGNALS.iter().skip(1) {
                        <option value=(key) selected=(q.get("revenue")==key)>(label)</option>
                    }
                </select></label>
                <label>"Sale window"<select name="window">
                    for n in [1u16,7,30,90] {
                        <option value=(n) selected=(days==n)>(n)(if n==1{" day"}else{" days"})</option>
                    }
                </select></label>
                <label>"Sale tax"<select name="tax">
                    <option value="1">"Include 5%"</option><option value="0" selected=(q.get("tax")=="0")>"Exclude"</option>
                </select></label>
                <label>"Min buy"<input name="min-buy" type="number" min="0" max="4294967295" value=(q.get("min-buy")) placeholder="Gil"></label>
                <label>"Min profit/day"<input name="ppd" type="number" min="-2147483648" max="2147483647" value=(q.get("ppd")) placeholder="Gil"></label>
                <label>"Min drift %"<input name="drift" type="number" step="any" value=(q.get("drift")) placeholder="Any"></label>
                <label>"Min confidence"<select name="confidence">
                    <option value="">"Any"</option>
                    for (value,label) in [("low","Low"),("medium","Medium"),("high","High")] {
                        <option value=(value) selected=(q.get("confidence")==value)>(label)</option>
                    }
                </select></label>
                <label>"Min 30d sales"<input name="min-volume" type="number" min="0" max="4294967295" value=(q.get("min-volume")) placeholder="Any"></label>
                <label>"Last sold within"<input name="last-sold" maxlength="48" value=(last) title="Up to 90 days" placeholder="7d or 12h"></label>
                <label>"Avg sale time under"<input name="next" maxlength="48" value=(q.get("next")) title="Up to 90 days" placeholder="1d or 2h"></label>
                <label class="tc-toggle"><input type="checkbox" name="outliers" value="1" checked=(q.get("outliers")=="1")>"Filter recent mean outliers"</label>
                <button>"Apply strategy"</button>
            </div>
            <p>"Conservative uses the lower of the recent median and a credible local listing. Missing sale prices use this estimate. Sales/day uses 7 days of sales or recent trades when history is thin."</p>
            <p>"Buy on filters where the cheapest offer was found. Only purchases can use connected regions. Sale estimates stay on your selected world."</p>
        </details>
    })
}
