//! Full Flip Finder. The quick report uses the best-deals service. This
//! opt-in report ranks the whole board with the same model as the classic
//! analyzer, including connected markets and per-quality sale estimates.
use super::*;
pub(super) mod ranking;
use crate::web::agent::{decode_market_json, shared_heavy_semaphore, vendor_price_map};
use ::topcoat::context::Cx;
use ::topcoat::view::{View, component, view};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use ultros_api_types::{
    cheapest_listings::CheapestListings, recent_sales::RecentSales, trends::ConfidenceBand,
    world_helper::WorldHelper,
};
use ultros_app::i18n::{Locale, td_string};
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

/// Columns read from a check of the listings behind each trade. Score comes
/// first. Unlike the others, it has a fallback when that check fails.
pub(super) const CHECKED: [&str; 6] = [
    "best",
    "stack_cost",
    "market-alive",
    "at_list",
    "competing",
    "checked",
];

pub(super) fn full(q: &Query) -> bool {
    q.get("scan") == "all"
}

// Bare numbers are days in Topcoat. Classic durations can include partial
// seconds, which matter at the inclusive Last sold cutoff.
fn last_sold_seconds(raw: &str) -> Option<f64> {
    let raw = raw.trim();
    if let Ok(days) = raw.parse::<u64>() {
        return Some(days as f64 * 86_400.0);
    }
    ultros_app::sale_interval(raw)
}

fn matches_sale_age(age: Option<chrono::Duration>, limit: Option<f64>) -> bool {
    limit.is_none_or(|seconds| age.is_some_and(|d| d.as_seconds_f64() <= seconds))
}

/// Best deals tests profit > floor before selecting the top 200. Both
/// Flip Finder modes accept the exact minimum, including negative limits.
pub(super) fn quick_profit_floor(minimum: Option<i32>) -> Option<i32> {
    minimum.and_then(|min| min.checked_sub(1))
}

fn flagged_price(band: ConfidenceBand, suspicion: f32) -> bool {
    matches!(band, ConfidenceBand::Unusable)
        || suspicion > ultros_clickhouse::ResaleQualityFilter::default().launder_threshold
}

fn flag_label(locale: Locale) -> &'static str {
    if locale == Locale::en {
        "Flagged"
    } else {
        td_string!(locale, market_listing_suspicious)
    }
}

pub(super) fn quick_warning(locale: Locale, band: ConfidenceBand, suspicion: f32) -> String {
    if flagged_price(band, suspicion) {
        format!(" · {}", flag_label(locale))
    } else {
        String::new()
    }
}

/// Only a bare address opts into the current recommendation. Explicit
/// queries, including older saved views, keep their original sort.
pub(super) fn open_view(tool: &str, q: &mut Query) {
    let view: &[(&str, &str)] = match tool {
        "flip-finder" => ranking::DEFAULT,
        "recipe-analyzer" => &[("rank", "profit_per_day")],
        _ => return,
    };
    // "Reset everything" sends a page number to get the whole Flip Finder. For
    // recipes the view is only an order, which a reset should bring back.
    let passive =
        |key: &str| matches!(key, "lang" | "world") || key == "page" && tool == "recipe-analyzer";
    if q.0.keys().all(|k| passive(k)) {
        for &(key, value) in view {
            q.0.insert(key.into(), value.into());
        }
    }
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
        // Any positive interval, like the classic analyzer. A long one only
        // keeps more slow sellers.
        && (q.get("next").is_empty()
            || q.get("next").len() <= 48
                && ultros_app::sale_interval(q.get("next")).is_some_and(|v| v.is_finite() && v > 0.))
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
    pub rank: u8,
    pub recommendation: ranking::Recommendation,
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

impl ranking::ListingCounts {
    /// Keep both cutoffs visible in Inspect even if the player's saved view
    /// only shows Score. The estimate follows the selected pricing model.
    fn detail_in(
        self,
        locale: Locale,
        world: &str,
        hq: bool,
        list_price: i32,
        capped_price: i32,
    ) -> String {
        let quality = quality_in(locale, hq);
        let total = i18n::gil_in(locale, self.total);
        let at_list = i18n::gil_in(locale, self.at_list);
        let at_cap = i18n::gil_in(locale, self.at_cap);
        let price = i18n::gil_in(locale, list_price);
        let cap = i18n::gil_in(locale, capped_price);
        match locale {
            Locale::en => {
                let noun = if self.total == 1 {
                    "listing"
                } else {
                    "listings"
                };
                format!(
                    "{total} {quality} {noun} on {world} · {at_list} at or below the {price} gil list price · {at_cap} at or below the {cap} gil score cap"
                )
            }
            Locale::ja => format!(
                "{world}の{quality}出品は{total}件 · 出品予定価格（{price}ギル）以下は{at_list}件 · スコア用上限（{cap}ギル）以下は{at_cap}件"
            ),
            Locale::de => {
                let noun = if self.total == 1 {
                    "Angebot"
                } else {
                    "Angebote"
                };
                format!(
                    "{total} {quality}-{noun} auf {world} · {at_list} bis zum Verkaufspreis von {price} Gil · {at_cap} bis zur Preisgrenze von {cap} Gil"
                )
            }
            Locale::fr => {
                let noun = if self.total == 1 { "offre" } else { "offres" };
                format!(
                    "{total} {noun} {quality} sur {world} · {at_list} au prix de vente de {price} gils ou moins · {at_cap} au plafond du score de {cap} gils ou moins"
                )
            }
            Locale::ko => format!(
                "{world} {quality} 매물 {total}건 · 판매 예정가({price}길) 이하 {at_list}건 · 점수 산정 상한가({cap}길) 이하 {at_cap}건"
            ),
            Locale::cn => format!(
                "{world} 的 {quality} 挂单共 {total} 份 · 不高于售价（{price} 金币）的有 {at_list} 份 · 不高于评分上限（{cap} 金币）的有 {at_cap} 份"
            ),
            Locale::tc => format!(
                "{world} 的 {quality} 掛單共 {total} 份 · 不高於售價（{price} 金幣）的有 {at_list} 份 · 不高於評分上限（{cap} 金幣）的有 {at_cap} 份"
            ),
        }
    }
}

impl market::Reference for Deal {
    fn board_key(&self) -> Option<(i32, i32, bool)> {
        Some(self.order())
    }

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
    filters: TableFilter,
) -> Option<Ranked> {
    let scope = state.world_helper.lookup_world_by_name(world)?;
    let id = scope.as_world()?.id;
    let region = &state.world_helper.get_region(scope).name;
    let partners = included_partners(region, q);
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
            // A partner that fails is named in the notice. The home boards
            // still rank, as the classic analyzer does.
            let mut boards = Vec::with_capacity(partners.len());
            let mut missing = Vec::new();
            for name in &partners {
                match board(state, name).await {
                    Some(board) => boards.push(board),
                    None => missing.push(*name),
                }
            }
            (boards, missing)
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
    let (home, buy, sales) = (home?, buy?, sales?);
    let (other, missing_partners) = other;
    // The listing boards and recent sales are the trades themselves. The
    // quality scan and history only refine them, so the classic analyzer
    // keeps ranking without them. Do the same and say what is missing.
    let quality = quality
        .map_err(|err| tracing::warn!(%err, "Flip Finder quality scan unavailable"))
        .ok();
    let prices = if selected && days != 7 {
        prices
    } else {
        seven.clone()
    };
    let mut notes = Degraded {
        listings: false,
        partners: missing_partners,
        quality: quality.is_none(),
        seven: seven.is_none(),
        window: selected && prices.is_none(),
    };
    // A download cannot carry the notice that explains a degraded ranking.
    if q.export && notes.any() {
        return None;
    }
    let quality = quality.unwrap_or_default();
    let q = q.clone();
    let world = world.to_owned();
    let candidates = move || {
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
        let age = last_sold_seconds(q.get("last-sold")).or_else(|| match q.get("sold") {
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
                && filters.matches_item(id)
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
        let mut lacking_data = 0usize;

        let grid = columns::grid(columns::DEALS, &q, "flip-finder", Deal::item)?;
        for line in all.0 {
            let summary = &line.sale_summary;
            let item = summary.item_id;
            if !filters.matches_flip_purchase(id, line.cheapest_world_id, line.cheapest_price)
                || allowed
                    .as_ref()
                    .is_some_and(|w| !w.contains(&line.cheapest_world_id))
                || min_cost.is_some_and(|n| i64::from(line.cheapest_price) < n)
                || next.is_some_and(|s| {
                    summary
                        .avg_sale_duration
                        .is_none_or(|d| d.as_seconds_f64() >= s)
                })
                || !matches_sale_age(summary.days_since_last_sale, age)
            {
                continue;
            }
            let Some(source) = worlds.get(&line.cheapest_world_id) else {
                continue;
            };
            let score = deep.get(&(item, summary.hq));
            let band = score.map(|s| parse_confidence_band(&s.confidence_band_raw));
            let flagged =
                score.is_some_and(|s| flagged_price(band.unwrap_or_default(), s.suspicion));
            let rank = confidence_rank(band, derived_confidence(summary));
            let drift = price_drift_pct(&line.prices);
            let rate = line.daily_sales(seven.as_deref());
            // As in the classic analyzer, only a known 30-day volume below
            // the minimum drops a row. Without one the row stays and is
            // counted, like a confidence floor judged on recent sales.
            if rank < min_confidence
                || below_volume(min_volume, score.map(|s| s.sample_size))
                || min_drift.is_some_and(|n| drift.is_none_or(|v| v < n))
                || filters
                    .min_velocity
                    .is_some_and(|n| rate.is_none_or(|v| v < n))
            {
                continue;
            }
            let data = line.calculate(
                filters.model.revenue,
                prices.as_deref(),
                seven.as_deref(),
                !filters.skip_tax,
            );
            if min.is_some_and(|n| data.profit < n)
                || ppd.is_some_and(|n| data.profit_per_day < n)
                || min_roi.is_some_and(|n| data.return_on_investment < n)
                || max_roi.is_some_and(|n| data.return_on_investment as f32 > n)
            {
                continue;
            }
            let unscored = matches!(band, None | Some(ConfidenceBand::Unknown));
            let vwap = score.map(|s| s.vwap).filter(|n| *n > 0);
            let deal = Deal {
                rank,
                recommendation: ranking::Recommendation {
                    safe: ranking::capped_price(line.estimated_sale_price, vwap),
                    typical_quantity: seven
                        .as_ref()
                        .and_then(|stats| stats.get(&(item, summary.hq)))
                        .filter(|stats| stats.num_sold > 0 && stats.units_sold > 0)
                        .map(|stats| stats.units_sold as f64 / stats.num_sold as f64),
                    ..Default::default()
                },
                data,
                source: source.clone(),
                daily_sales: rate,
                drift,
                flagged,
                vwap,
                volume: score.map(|s| s.sample_size),
                confidence: match rank {
                    3 => "High",
                    2 => "Medium",
                    1 => "Low",
                    _ => "Unusable",
                },
                estimated: unscored,
            };
            if (!flagged || filters.show_suspicious)
                && unscored
                && (min_volume.is_some() || min_confidence > 0)
            {
                lacking_data += 1;
            }
            rows.push(deal);
        }
        Some((rows, grid, q, filters, lacking_data))
    };
    let (mut rows, grid, q, filters, lacking_data) =
        tokio::task::spawn_blocking(candidates).await.ok()??;
    if CHECKED.iter().any(|key| q.needs(key)) && !ranking::enrich(state, id, &mut rows).await {
        notes.listings = true;
        if q.export
            || CHECKED[1..]
                .iter()
                .any(|key| q.rules.contains_key(*key) || q.get("rank") == *key)
        {
            return None;
        }
    }
    let rank_trades = move || {
        let _permit = permit;
        let locale = q.locale;
        let mut hidden_flagged = 0usize;
        if !filters.show_suspicious {
            rows.retain(|deal| {
                if deal.flagged {
                    hidden_flagged += usize::from(grid.matches(deal));
                }
                !deal.flagged
            });
        }
        let (rows, total) = grid.page(rows, 0, usize::MAX, |a, b| a.order().cmp(&b.order()));
        let skip_tax = filters.skip_tax;
        let mut ranked = Ranked::new(
            rows,
            total,
            &q,
            "flip-finder",
            columns::DEALS,
            move |r, values, q| {
                let is_en = locale == Locale::en;
                let item = r.item();
                let hq = r.hq();
                let source = &r.source.0;
                let meta = format!("{} · {source}", quality_in(locale, hq));
                let mut warning = String::new();
                if r.recommendation.listings.is_some() && r.recommendation.quantity.is_none() {
                    warning.push_str(" · ");
                    warning.push_str(
                        [
                            "Buy listing changed",
                            "購入先の出品に変更あり",
                            "Kaufangebot geändert",
                            "Offre d’achat modifiée",
                            "구매할 매물 변경됨",
                            "购买挂单已变更",
                            "購買掛單已變更",
                        ][i18n::locale_index(locale)],
                    );
                }
                if q.needs("best") && (r.estimated || r.vwap.is_none()) {
                    warning.push_str(" · ");
                    warning.push_str(
                        [
                            "Limited history",
                            "履歴不足",
                            "Wenig Daten",
                            "Historique limité",
                            "기록 부족",
                            "历史数据不足",
                            "歷史資料不足",
                        ][i18n::locale_index(locale)],
                    );
                }
                if r.data.price_fallback {
                    warning.push_str(" · ");
                    warning.push_str(if is_en {
                        "Estimate fallback"
                    } else {
                        td_string!(locale, market_fallback_badge)
                    });
                }
                if r.flagged {
                    warning.push_str(" · ");
                    warning.push_str(flag_label(locale));
                }
                let mut detail = if is_en {
                    let evidence = if r.estimated {
                        "estimated from recent sales"
                    } else {
                        "30-day data"
                    };
                    let tax = if skip_tax {
                        "tax excluded".to_string()
                    } else {
                        format!("{} gil tax", gil(r.tax()))
                    };
                    format!(
                        "Buy on {source} and list on {world} · {tax} · {} recent sales · {} confidence ({evidence}) · {}% return",
                        r.data.inner.sale_summary.num_sold,
                        r.confidence,
                        r.data.return_on_investment
                    )
                } else {
                    let route = td_string!(
                        locale,
                        top_opportunities_route,
                        source = source.as_str(),
                        home = world.as_str()
                    );
                    let tax = if skip_tax {
                        td_string!(locale, analyzer_tax_disabled).to_owned()
                    } else {
                        format!(
                            "{} {}",
                            i18n::gil_in(locale, r.tax()),
                            td_string!(locale, analyzer_col_tax)
                        )
                    };
                    let sales_text = td_string!(
                        locale,
                        analyzer_n_sales,
                        count = r.data.inner.sale_summary.num_sold
                    );
                    format!(
                        "{route} · {tax} · {sales_text} · {} · {}% {}",
                        confidence_str_in(locale, r.confidence),
                        r.data.return_on_investment,
                        td_string!(locale, roi)
                    )
                };
                if let Some(listings) = r.recommendation.listings {
                    detail.push_str(" · ");
                    detail.push_str(&listings.detail_in(
                        locale,
                        &world,
                        hq,
                        r.data.inner.estimated_sale_price,
                        r.recommendation.safe,
                    ));
                }
                Row {
                    item,
                    hq: Some(hq),
                    // Only a matching quote supplies a stack. Otherwise
                    // keep the list picker's usual single-item default.
                    list_quantity: Some(r.recommendation.quantity.unwrap_or(1)),
                    warning,
                    meta,
                    values,
                    detail,
                    batch: None,
                    trace: None,
                    listing_world: None,
                    action: Some((
                        format!(
                            "/item/{world}/{item}?compare-buy-from={source}&quality={}#tc-trade",
                            if hq { "hq" } else { "nq" }
                        ),
                        if is_en {
                            "Verify trade"
                        } else {
                            td_string!(locale, item_compare_action)
                        },
                    )),
                }
            },
        );
        ranked.notice = notes.message_in(locale, lacking_data);
        ranked.hidden_flagged = hidden_flagged;
        ranked
    };
    tokio::task::spawn_blocking(rank_trades).await.ok()
}

/// Only a known 30-day volume under the minimum drops a trade.
fn below_volume(min: Option<u32>, volume: Option<u32>) -> bool {
    min.zip(volume).is_some_and(|(min, volume)| volume < min)
}

/// Inputs the classic analyzer can rank without. Each one changes what
/// the table can show, so the notice names it rather than failing the scan.
struct Degraded {
    listings: bool,
    partners: Vec<&'static str>,
    quality: bool,
    seven: bool,
    window: bool,
}

impl Degraded {
    fn any(&self) -> bool {
        self.listings || !self.partners.is_empty() || self.quality || self.seven || self.window
    }

    #[cfg(test)]
    fn message(&self, lacking_data: usize) -> Option<String> {
        self.message_in(Locale::en, lacking_data)
    }

    fn message_in(&self, locale: Locale, lacking_data: usize) -> Option<String> {
        let is_en = locale == Locale::en;
        let mut notes = Vec::new();
        if self.listings {
            notes.push(
                [
                    "Listing checks unavailable. Scores use sales history alone.",
                    "出品を確認できないため、販売履歴のみで評価しています。",
                    "Angebote nicht verfügbar. Bewertung nur nach Verkäufen.",
                    "Offres indisponibles. Score basé sur les ventes seules.",
                    "매물 확인이 불가하여 판매 기록으로만 평가합니다.",
                    "无法检查在售情况，仅根据销售记录评分。",
                    "無法檢查在售情況，僅根據銷售紀錄評分。",
                ][i18n::locale_index(locale)]
                .to_owned(),
            );
        }
        if !self.partners.is_empty() {
            let joined = self.partners.join(", ");
            notes.push(if is_en {
                format!(
                    "Listings from {joined} are unavailable right now. Trades there are missing."
                )
            } else {
                td_string!(
                    locale,
                    connected_regions_load_failed,
                    regions = joined.as_str()
                )
            });
        }
        if self.quality {
            notes.push(
                if is_en {
                    "Market quality data is unavailable right now. Confidence uses recent sales and flagged prices are not detected."
                } else {
                    td_string!(locale, market_history_unavailable)
                }
                .to_owned(),
            );
        }
        if self.seven {
            notes.push(
                if is_en {
                    "Seven-day history is unavailable. Sales rates use recent sales."
                } else {
                    td_string!(locale, market_recent_fallback_title)
                }
                .to_owned(),
            );
        }
        if self.window {
            notes.push(
                if is_en {
                    "Sale history for this window is unavailable. Sale prices use listing estimates."
                } else {
                    td_string!(locale, recipe_analyzer_sale_stats_unavailable)
                }
                .to_owned(),
            );
        }
        if lacking_data > 0 {
            let formatted = i18n::gil_in(locale, lacking_data as u64);
            notes.push(if is_en {
                format!(
                    "{formatted} {} 30-day data for the volume or confidence minimum. {} kept, with confidence from recent sales.",
                    if lacking_data == 1 {
                        "trade lacks"
                    } else {
                        "trades lack"
                    },
                    if lacking_data == 1 {
                        "It is"
                    } else {
                        "They are"
                    },
                )
            } else {
                td_string!(locale, analyzer_rows_lacking_data, count = formatted.as_str())
            });
        }
        (!notes.is_empty()).then(|| notes.join(" "))
    }
}
// Only the common controls have the same meaning on the capped feed.
// A bare URL could restore a saved All trades view and trap the player there.
pub(super) fn quick_link(q: &Query, path_world: Option<&str>) -> String {
    let mut quick = q.clone();
    quick.0.retain(|key, value| {
        !value.is_empty()
            && (key != "sales" || value.parse::<u8>().is_ok())
            && (COMMON_FILTERS.contains(&key.as_str())
                || matches!(key.as_str(), "q" | "lang" | "world"))
    });
    let link = if !q.get("last-sold").is_empty() {
        let sold = match last_sold_seconds(q.get("last-sold")) {
            Some(86_400.0) => "Day",
            Some(604_800.0) => "Week",
            Some(2_592_000.0) => "Month",
            _ => "",
        };
        quick.url(&[("page", "1"), ("sold", sold)])
    } else {
        quick.url(&[("page", "1")])
    };
    // Without scan=all, a different query world beside a path world
    // means a Classic buy filter. Drop the path to keep the seller.
    let seller = quick.get("world");
    if !seller.is_empty() && path_world.is_some_and(|path| !seller.eq_ignore_ascii_case(path)) {
        format!("/flip-finder{link}")
    } else {
        link
    }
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

/// Limits of the full scan that a reader can drop with one click. They
/// leave the form folded, so the trades stay near the top of the page.
pub(super) fn limits_in(locale: Locale, q: &Query) -> Vec<(&'static str, String)> {
    let is_en = locale == Locale::en;
    let amount = |key: &str| match q.get(key).parse::<i64>() {
        Ok(n) => i18n::gil_in(locale, n),
        Err(_) => {
            if key == "confidence" && !is_en {
                confidence_str_in(locale, q.get(key)).to_owned()
            } else {
                q.get(key).to_owned()
            }
        }
    };
    let gil_suffix = if is_en {
        " gil".to_owned()
    } else {
        format!(" {}", td_string!(locale, grid_unit_gil))
    };
    let specs: [(&'static str, String, String); 8] = if is_en {
        [
            ("min-buy", "Buy ≥ ".into(), gil_suffix.clone()),
            ("ppd", "Profit/day ≥ ".into(), gil_suffix),
            ("last-sold", "Sold within ".into(), String::new()),
            ("next", "Sells within ".into(), String::new()),
            ("min-volume", "30d sales ≥ ".into(), String::new()),
            ("drift", "Drift ≥ ".into(), "%".into()),
            ("confidence", String::new(), " confidence or better".into()),
            ("source", "Buy on ".into(), String::new()),
        ]
    } else {
        [
            (
                "min-buy",
                td_string!(locale, analyzer_min_buy_gte).into(),
                gil_suffix.clone(),
            ),
            (
                "ppd",
                td_string!(locale, analyzer_profit_per_day_gte).into(),
                gil_suffix,
            ),
            (
                "last-sold",
                td_string!(locale, analyzer_last_sold_lte).into(),
                String::new(),
            ),
            (
                "next",
                td_string!(locale, analyzer_next_sale_lte).into(),
                String::new(),
            ),
            (
                "min-volume",
                format!("{} ", td_string!(locale, analyzer_volume_gte)),
                String::new(),
            ),
            (
                "drift",
                format!("{} ", td_string!(locale, analyzer_drift_gte)),
                "%".into(),
            ),
            (
                "confidence",
                format!("{} ", td_string!(locale, analyzer_confidence_gte)),
                String::new(),
            ),
            (
                "source",
                format!("{} ", td_string!(locale, item_compare_buy_on)),
                String::new(),
            ),
        ]
    };
    specs
        .into_iter()
        .filter(|(key, ..)| !q.get(key).is_empty())
        .map(|(key, label, unit)| (key, format!("{label}{}{unit}", amount(key))))
        .collect()
}

/// How this scan prices a trade, for the closed Pricing panel.
pub(super) fn summary_in(locale: Locale, q: &Query, home: Option<&str>) -> String {
    let is_en = locale == Locale::en;
    let mut parts = Vec::new();
    // Presets have no seller yet. On the actual report, every partner
    // can have been excluded by a bookmark or a change of selling world.
    let connected = home.map_or_else(
        || q.get("cross") == "1",
        |home| !included_partners(home, q).is_empty(),
    );
    parts.push(
        if connected {
            if is_en {
                "Connected regions"
            } else {
                td_string!(locale, connected_regions_enable)
            }
        } else if is_en {
            "Home region"
        } else {
            td_string!(locale, analyzer_scope_region)
        }
        .to_owned(),
    );
    let label = recipes::SIGNALS
        .iter()
        .skip(1)
        .find(|(k, _)| *k == q.get("revenue"));
    if let Some(&(key, _)) = label {
        let name = recipes::signal_label_in(locale, key);
        let days = market::days(q, "flip-finder");
        parts.push(if is_en {
            format!("{days}d {name}")
        } else {
            td_string!(locale, market_stat_window, stat = name, days = days)
        });
    } else {
        parts.push(
            if is_en {
                "Conservative price"
            } else {
                td_string!(locale, market_conservative_estimate)
            }
            .to_owned(),
        );
    }
    if q.get("tax") == "0" {
        parts.push(
            if is_en {
                "No sale tax"
            } else {
                td_string!(locale, analyzer_tax_disabled)
            }
            .into(),
        );
    }
    parts.join(" · ")
}

fn included_partners(home: &str, q: &Query) -> Vec<&'static str> {
    if q.get("cross") != "1" {
        return Vec::new();
    }
    let mut partners = ultros_app::partner_regions(home);
    partners.retain(|region| q.get(region) != "false");
    partners
}

fn home_region<'a>(worlds: &'a WorldHelper, name: &str) -> &'a str {
    worlds
        .lookup_world_by_name(name)
        .map(|s| worlds.get_region(s).name.as_str())
        .unwrap_or_default()
}

// A bookmark or change to Pricing can leave the active source outside
// the selected regions. Keep the filter until the player changes it.
pub(super) fn blocked_source(worlds: &WorldHelper, name: &str, q: &Query) -> bool {
    let source = q.get("source");
    if source.is_empty() {
        return false;
    }
    let home = home_region(worlds, name);
    let region = home_region(worlds, source);
    source.eq_ignore_ascii_case(name)
        || (region != home && !included_partners(home, q).contains(&region))
}

/// Where to buy. It mirrors the selling world beside it.
#[component]
pub(super) async fn source_control(
    cx: &Cx,
    locale: Locale,
    q: &Query,
    worlds: &WorldHelper,
    name: &str,
    blocked: bool,
) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let home = home_region(worlds, name);
    let partners = included_partners(home, q);
    let source = q.get("source");
    let buy_on_label = if is_en {
        "Buy on"
    } else {
        td_string!(locale, item_compare_buy_on)
    };
    let any_source = if is_en {
        "Any world"
    } else {
        td_string!(locale, grid_filter_any)
    };
    let any_world_suffix = if is_en {
        "any world"
    } else {
        td_string!(locale, analyzer_scope_region)
    };
    let dc_suffix = if is_en {
        "DC"
    } else {
        td_string!(locale, analyzer_scope_datacenter)
    };
    Ok(view! {
        <label class="tc-pill"><span>(buy_on_label)</span><select name="source" data-place="true" autocomplete="off">
            <option value="">(any_source)</option>
            if blocked {<option value=(source) hidden="hidden" selected="selected">(source)</option>}
            for area in &worlds.world_data().regions {
                if area.name==home || partners.contains(&area.name.as_str()) {
                    <optgroup label=(&area.name)>
                    <option value=(&area.name) selected=(source.eq_ignore_ascii_case(&area.name))>(format!("{} · {any_world_suffix}",area.name))</option>
                    for dc in &area.datacenters {
                        <option value=(&dc.name) selected=(source.eq_ignore_ascii_case(&dc.name))>(format!("{} · {dc_suffix}",dc.name))</option>
                        for w in &dc.worlds {
                            if w.name!=name {<option value=(&w.name) selected=(source.eq_ignore_ascii_case(&w.name))>(&w.name)</option>}
                        }
                    }
                    </optgroup>
                }
            }
        </select></label>
    })
}

/// Sits with the maximum, as one price range.
#[component]
pub(super) async fn buy_limit(cx: &Cx, locale: Locale, q: &Query) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let label = if is_en {
        "Min cost"
    } else {
        td_string!(locale, analyzer_filter_min_buy_label)
    };
    let gil = if is_en {
        "Gil"
    } else {
        td_string!(locale, grid_unit_gil)
    };
    Ok(view! {
        <label>(label)<input name="min-buy" type="number" min="0" max="4294967295" value=(q.get("min-buy")) placeholder=(gil)></label>
    })
}

/// The limits only a scan of every trade can apply.
#[component]
pub(super) async fn limit_fields(
    cx: &Cx,
    locale: Locale,
    q: &Query,
) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let last = match q.get("sold") {
        "Day" => "1d",
        "Week" => "7d",
        "Month" => "30d",
        _ => q.get("last-sold"),
    };
    let min_ppd_label = if is_en {
        "Min profit/day"
    } else {
        td_string!(locale, analyzer_filter_profit_per_day_min_label)
    };
    let min_drift_label = if is_en {
        "Min drift %"
    } else {
        td_string!(locale, analyzer_filter_drift_min_label)
    };
    let min_conf_label = if is_en {
        "Min confidence"
    } else {
        td_string!(locale, analyzer_filter_confidence_min_label)
    };
    let min_vol_label = if is_en {
        "Min 30d sales"
    } else {
        td_string!(locale, analyzer_filter_volume_min_label)
    };
    let last_sold_label = if is_en {
        "Last sold within"
    } else {
        td_string!(locale, analyzer_last_sold_within)
    };
    let avg_time_label = if is_en {
        "Avg sale time under"
    } else {
        td_string!(locale, analyzer_filter_max_sale_time_label)
    };
    let gil_ph = if is_en {
        "Gil"
    } else {
        td_string!(locale, grid_unit_gil)
    };
    let any_ph = if is_en {
        "Any"
    } else {
        td_string!(locale, grid_filter_any)
    };
    let duration_hint = td_string!(locale, topcoat_duration_hint);
    Ok(view! {
        <label>(last_sold_label)<input name="last-sold" maxlength="48" value=(last) pattern=(DURATION) title=(duration_hint) placeholder="7d, 12h"></label>
        <label>(avg_time_label)<input name="next" maxlength="48" value=(q.get("next")) pattern=(DURATION) title=(duration_hint) placeholder="1d, 2h"></label>
        <label>(min_ppd_label)<input name="ppd" type="number" min="-2147483648" max="2147483647" value=(q.get("ppd")) placeholder=(gil_ph)></label>
        <label>(min_vol_label)<input name="min-volume" type="number" min="0" max="4294967295" value=(q.get("min-volume")) placeholder=(any_ph)></label>
        <label>(min_drift_label)<input name="drift" type="number" step="any" value=(q.get("drift")) placeholder=(any_ph)></label>
        <label>(min_conf_label)<select name="confidence">
            <option value="">(any_ph)</option>
            for (value,label) in [
                ("low", confidence_str_in(locale, "Low")),
                ("medium", confidence_str_in(locale, "Medium")),
                ("high", confidence_str_in(locale, "High")),
            ] {
                <option value=(value) selected=(q.get("confidence")==value)>(label)</option>
            }
        </select></label>
    })
}

/// How to price a trade. What to leave out is with the other filters.
#[component]
pub(super) async fn controls(
    cx: &Cx,
    locale: Locale,
    q: &Query,
    state: &WebState,
    name: &str,
) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let home = home_region(&state.world_helper, name);
    let partners = ultros_app::partner_regions(home);
    let days = market::days(q, "flip-finder");
    let cross_label = if is_en {
        if partners.len() == 1 {
            "Include Oceania".to_owned()
        } else {
            "Include connected regions".to_owned()
        }
    } else if partners.len() == 1 {
        td_string!(locale, connected_regions_include, region = partners[0])
    } else {
        td_string!(locale, connected_regions_enable).to_owned()
    };
    let sell_price_label = if is_en {
        "Sell price"
    } else {
        td_string!(locale, recipe_analyzer_revenue_label)
    };
    let conservative_label = if is_en {
        "Conservative"
    } else {
        td_string!(locale, market_conservative_estimate)
    };
    let window_label = if is_en {
        "Sale window"
    } else {
        td_string!(locale, trends_window_label)
    };
    let tax_label = if is_en {
        "Sale tax"
    } else {
        td_string!(locale, analyzer_tax_calculation)
    };
    let include_tax = if is_en {
        "Include 5%"
    } else {
        td_string!(locale, calculation_tax_on)
    };
    let exclude_tax = if is_en {
        "Exclude"
    } else {
        td_string!(locale, calculation_tax_off)
    };
    let outliers_label = if is_en {
        "Filter recent mean outliers"
    } else {
        td_string!(locale, filter_outliers)
    };
    let note_1 = if is_en {
        "Conservative uses the lower of the recent median and a credible local listing. Missing sale prices use this estimate. Sales/day uses 7 days of sales or recent trades when history is thin."
    } else {
        td_string!(locale, market_conservative_note)
    };
    let note_2 = if is_en {
        "Only purchases can use connected regions. Sale estimates stay on your selected world."
    } else {
        td_string!(locale, flip_finder_tool_context)
    };
    let summary = summary_in(locale, q, Some(home));
    Ok(view! {
        <details id="tc-model" class="tc-panel" name="tc-panel">
            <summary title=(&summary)>(td_string!(locale, topcoat_pricing))<span class="tc-panel-hint">(&summary)</span></summary>
            <div class="tc-panel-body">
                <div class="tc-controls">
                    <label>(sell_price_label)<select name="revenue">
                        <option value="listing-min">(conservative_label)</option>
                        for &(key, _) in recipes::SIGNALS.iter().skip(1) {
                            <option value=(key) selected=(q.get("revenue")==key)>(recipes::signal_label_in(locale, key))</option>
                        }
                    </select></label>
                    <label>(window_label)<select name="window">
                        for n in [1u16,7,30,90] {
                            let day_opt = if is_en {
                                format!("{n}{}", if n == 1 { " day" } else { " days" })
                            } else {
                                td_string!(locale, market_history_interval_days, value = n)
                            };
                            <option value=(n) selected=(days==n)>(day_opt)</option>
                        }
                    </select></label>
                    <label>(tax_label)<select name="tax">
                        <option value="1">(include_tax)</option><option value="0" selected=(q.get("tax")=="0")>(exclude_tax)</option>
                    </select></label>
                    if !partners.is_empty(){
                        <label class="tc-toggle"><input type="checkbox" name="cross" value="1" checked=(q.get("cross")=="1")>(cross_label)</label>
                        for region in &partners {
                            if partners.len()>1 || q.get(region)=="false" {
                                let skip_label = if is_en {
                                    format!("Skip {region}")
                                } else {
                                    td_string!(locale, connected_regions_exclude, region = *region)
                                };
                                <label class="tc-toggle"><input type="checkbox" name=(*region) value="false" checked=(q.get(region)=="false")>(skip_label)</label>
                            }
                        }
                    }
                    <label class="tc-toggle"><input type="checkbox" name="outliers" value="1" checked=(q.get("outliers")=="1")>(outliers_label)</label>
                </div>
                <p>(note_1)" "(note_2)</p>
                panel_actions(locale:locale,clear:None,columns:false)
            </div>
        </details>
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_picks_include_the_profit_floor_before_ranking() {
        assert_eq!(quick_profit_floor(None), None);
        for min in [i32::MIN, -100, 0, 10_000, i32::MAX] {
            let floor = quick_profit_floor(Some(min));
            for profit in [min.saturating_sub(1), min, min.saturating_add(1)] {
                assert_eq!(floor.is_none_or(|n| profit > n), profit >= min);
            }
        }
    }

    #[test]
    fn quick_picks_flag_both_reasons_for_hiding_a_price() {
        assert_eq!(
            quick_warning(Locale::en, ConfidenceBand::Unusable, 0.),
            " · Flagged"
        );
        assert_eq!(
            quick_warning(Locale::en, ConfidenceBand::High, 0.71),
            " · Flagged"
        );
        assert!(quick_warning(Locale::en, ConfidenceBand::Low, 0.7).is_empty());
        assert!(quick_warning(Locale::en, ConfidenceBand::Unknown, 0.).is_empty());
    }

    #[test]
    fn flip_last_sold_preserves_partial_seconds_and_only_maps_exact_quick_buckets() {
        let mut q = Query::parse(
            &"/flip-finder/Gilgamesh?v=1&last-sold=1500ms"
                .parse()
                .unwrap(),
        );
        normalize_view("flip-finder", &mut q, Some("Gilgamesh")).unwrap();
        assert!(super::super::supports("flip-finder", &q));
        let limit = last_sold_seconds(q.get("last-sold"));
        for (ms, expected) in [(1250, true), (1500, true), (1501, false)] {
            assert_eq!(
                matches_sale_age(Some(chrono::Duration::milliseconds(ms)), limit),
                expected
            );
        }
        assert!(!matches_sale_age(None, limit));
        for (raw, bucket) in [
            ("1", "Day"),
            ("7d", "Week"),
            ("30d", "Month"),
            ("86400500ms", ""),
        ] {
            q.0.insert("last-sold".into(), raw.into());
            let quick = Query::parse(&format!("/{}", quick_link(&q, None)).parse().unwrap());
            assert_eq!(quick.get("sold"), bucket, "{raw}");
        }
    }

    #[test]
    fn quick_link_only_keeps_sales_counts_the_service_accepts() {
        for (sales, expected) in [("255", "255"), ("256", ""), ("4294967295", "")] {
            let q = Query::parse(
                &format!("/?scan=all&sales={sales}&profit=1")
                    .parse()
                    .unwrap(),
            );
            let quick = Query::parse(&format!("/{}", quick_link(&q, None)).parse().unwrap());
            assert!(super::super::supports("flip-finder", &quick));
            assert_eq!(quick.get("sales"), expected);
            assert_eq!(quick.get("profit"), "1");
        }
    }

    #[tokio::test]
    async fn buy_picker_tracks_travel_and_preserves_an_excluded_source_for_recovery() {
        use ::topcoat::view::ViewExt;
        use ultros_api_types::world::{Datacenter, Region, World, WorldData};

        let region = |id, area: &str, dc: &str, name: &str| Region {
            id,
            name: area.into(),
            datacenters: vec![Datacenter {
                id,
                name: dc.into(),
                region_id: id,
                worlds: vec![World {
                    id,
                    name: name.into(),
                    datacenter_id: id,
                }],
            }],
        };
        let worlds = &WorldHelper::new(WorldData {
            regions: vec![
                region(1, "North-America", "Aether", "Gilgamesh"),
                region(2, "Oceania", "Materia", "Ravana"),
                region(3, "Europe", "Chaos", "Cerberus"),
            ],
        });
        for (params, available, blocked) in [
            ("", false, false),
            ("source=Ravana", false, true),
            ("cross=1&source=Ravana", true, false),
            ("cross=1&Oceania=false&source=Materia", false, true),
            ("cross=1&source=Europe", true, true),
            ("source=Gilgamesh", false, true),
        ] {
            let q = &Query::parse(&format!("/?scan=all&{params}").parse().unwrap());
            assert_eq!(
                summary_in(Locale::en, q, Some("North-America")).starts_with("Connected regions"),
                available,
                "{params}"
            );
            assert_eq!(blocked_source(worlds, "Gilgamesh", q), blocked, "{params}");
            let cx = &Cx::new();
            let html = view! {
                source_control(locale:Locale::en,q:q,worlds:worlds,name:"Gilgamesh",blocked:blocked)
            }
            .single()
            .await
            .unwrap()
            .render(cx);
            assert!(html.contains(r#"<optgroup label="North-America""#));
            assert!(!html.contains(r#"<optgroup label="Europe""#));
            assert_eq!(
                html.contains(r#"<optgroup label="Oceania""#),
                available,
                "{params}"
            );
            if blocked {
                assert!(html.contains(&format!(
                    r#"value="{}" hidden="hidden" selected="selected""#,
                    q.get("source")
                )));
            }
        }
        let skip = Query::parse(&"/?scan=all&cross=1&Europe=false".parse().unwrap());
        assert_eq!(
            included_partners("Oceania", &skip),
            ["Japan", "North-America"]
        );
    }

    #[test]
    fn a_plain_recipe_page_ranks_by_profit_per_day() {
        let rank = |uri: &str| {
            let mut q = Query::parse(&uri.parse().unwrap());
            normalize_view("recipe-analyzer", &mut q, None).unwrap();
            q.get("rank").to_owned()
        };
        assert_eq!(rank("/recipe-analyzer/Gilgamesh"), "profit_per_day");
        assert_eq!(
            rank("/recipe-analyzer?world=Gilgamesh&lang=de"),
            "profit_per_day"
        );
        assert_eq!(rank("/recipe-analyzer/Gilgamesh?page=1"), "profit_per_day");
        assert_eq!(rank("/recipe-analyzer/Gilgamesh?rank=cost"), "cost");
        assert_eq!(rank("/recipe-analyzer/Gilgamesh?job=BSM"), "");
        assert_eq!(rank("/recipe-analyzer/Gilgamesh?v=1"), "");
    }

    #[test]
    fn unknown_volume_passes_the_minimum_like_classic() {
        assert!(!below_volume(None, Some(1)));
        assert!(!below_volume(Some(10), None));
        assert!(!below_volume(Some(10), Some(10)));
        assert!(below_volume(Some(10), Some(9)));
    }

    #[test]
    fn degraded_inputs_are_named_instead_of_failing_the_scan() {
        let none = Degraded {
            listings: false,
            partners: Vec::new(),
            quality: false,
            seven: false,
            window: false,
        };
        assert!(!none.any());
        assert_eq!(none.message(0), None);
        let one = none.message(1).unwrap();
        assert!(one.starts_with("1 trade lacks"), "{one}");
        assert!(one.contains("It is kept"), "{one}");
        let all = Degraded {
            listings: false,
            partners: vec!["Japan", "Oceania"],
            quality: true,
            seven: true,
            window: true,
        };
        assert!(all.any());
        let text = all.message(2).unwrap();
        for part in [
            "Listings from Japan, Oceania are unavailable",
            "flagged prices are not detected",
            "Sales rates use recent sales",
            "Sale prices use listing estimates",
            "2 trades lack",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
    }
}
