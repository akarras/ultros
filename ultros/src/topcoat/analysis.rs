//! The page asks the same services as markdown/MCP, including their tax,
//! outlier and velocity rules. Sorting and filters apply to the whole
//! candidate set before slicing. The inspector only needs this page of rows.
use super::{shelf::Shelf, *};
use crate::web::agent::{
    AgentEnvelope,
    analyzers::*,
    table::{GridQuery, TableRequest},
};

use ::topcoat::{
    context::Cx,
    view::{ViewExt, view},
};

mod advanced;
pub(super) mod board;
mod choose;
mod columns;
pub(crate) mod defaults;
mod flips;
use choose::tabs as analysis_tabs;
use flips::{
    buy_limit as flip_buy, controls as flip_controls, limit_fields as flip_limits,
    source_control as flip_source,
};
mod legacy;
mod market;
mod quotes;
mod ranked;
mod recipe_feeds;
mod signals;
pub(super) mod visible;
use quotes::Quote;
use ranked::Ranked;
use signals::{category_control, controls as price_controls};
use traces::chart_cell;
pub(super) mod recipes;
use column_controls::{column_picker_in, table_pager_in, table_tools_in};
use fields::{panel_actions, rule_form_in};
use grid::{Heading, headings};
use inventory::Stock;
use leptos_i18n::Locale as _;
use std::{
    borrow::Cow,
    sync::{LazyLock, OnceLock},
    time::Duration,
};
use ultros_api_types::trends::ConfidenceBand;
use ultros_app::i18n::{Locale, td_string};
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
    /// Purchases may require several units even with the quantity column hidden.
    list_quantity: Option<u32>,
    meta: String,
    /// A suffix kept separate for visual emphasis and joined back into CSV context.
    warning: String,
    values: Vec<String>,
    detail: String,
    /// A purchase tied to a particular listing can be on a different
    /// world from the home market that ran the report.
    listing_world: Option<String>,
    action: Option<(String, &'static str)>,
    /// Optional shopping batch for the inputs, separate from the result item.
    batch: Option<String>,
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

    fn picker_quality(&self, tool: &str) -> &'static str {
        // Venture rewards default to one NQ item in Classic, even when the
        // comparison price and market link come from an HQ listing.
        let selected = if tool == "venture-analyzer" {
            Some(false)
        } else {
            self.hq
        };
        list_quality(self.item, selected)
    }

    // A market feed can be ahead of the names pack. Preserve the item
    // identity in the table, add-to-list controls and CSV in that case.
    #[cfg(test)]
    fn item_label(&self) -> Cow<'static, str> {
        self.item_label_in(xiv_gen_db::data())
    }

    fn item_label_in(&self, data: &'static xiv_gen::Data) -> Cow<'static, str> {
        match i18n::item_name_in(data, self.item).trim() {
            "" | "Unknown Item" => format!("#{}", self.item).into(),
            name => name.into(),
        }
    }
}

fn tool_title_in(locale: Locale, tool: &str) -> &'static str {
    if locale == Locale::en {
        return TOOLS
            .iter()
            .find(|(key, _)| *key == tool)
            .map_or("", |(_, title)| *title);
    }
    match tool {
        "flip-finder" => td_string!(locale, flip_finder),
        "vendor-resale" => td_string!(locale, vendor_resale),
        "vendor-sell" => td_string!(locale, vendor_sell),
        "recipe-analyzer" => td_string!(locale, recipe_analyzer),
        "fc-crafting-analyzer" => td_string!(locale, fc_crafting),
        "leve-analyzer" => td_string!(locale, leve_analyzer),
        "trends" => td_string!(locale, market_trends),
        "scrip-sources" => td_string!(locale, scrip_sources),
        "venture-analyzer" => td_string!(locale, venture_analyzer),
        _ => "",
    }
}

fn quality_in(locale: Locale, hq: bool) -> &'static str {
    if locale == Locale::en {
        quality(hq)
    } else if hq {
        td_string!(locale, lists_workspace_hq)
    } else {
        td_string!(locale, lists_workspace_nq)
    }
}

fn yes_no_in(locale: Locale, value: bool) -> &'static str {
    if locale == Locale::en {
        if value { "Yes" } else { "No" }
    } else if value {
        td_string!(locale, toolbar_pill_on)
    } else {
        td_string!(locale, toolbar_pill_off)
    }
}

fn confidence_band_in(locale: Locale, band: ConfidenceBand) -> &'static str {
    if locale == Locale::en {
        return match band {
            ConfidenceBand::High => "High",
            ConfidenceBand::Medium => "Medium",
            ConfidenceBand::Low => "Low",
            ConfidenceBand::Unusable => "Unusable",
            ConfidenceBand::Unknown => "Unknown",
        };
    }
    match band {
        ConfidenceBand::High => td_string!(locale, market_high),
        ConfidenceBand::Medium => td_string!(locale, market_medium),
        ConfidenceBand::Low => td_string!(locale, market_low),
        ConfidenceBand::Unusable => td_string!(locale, confidence_band_unusable),
        ConfidenceBand::Unknown => td_string!(locale, market_unknown),
    }
}

fn confidence_str_in(locale: Locale, raw: &str) -> &str {
    if locale == Locale::en {
        return raw;
    }
    match raw {
        "High" | "high" => td_string!(locale, market_high),
        "Medium" | "medium" => td_string!(locale, market_medium),
        "Low" | "low" => td_string!(locale, market_low),
        "Unusable" | "unusable" => td_string!(locale, confidence_band_unusable),
        "Unknown" | "unknown" => td_string!(locale, market_unknown),
        other => other,
    }
}

fn sold_bucket_in(locale: Locale, raw: &str) -> String {
    if locale == Locale::en {
        return raw.to_owned();
    }
    match raw {
        "Day" => td_string!(locale, market_window_days, days = 1),
        "Week" => td_string!(locale, market_window_days, days = 7),
        "Month" => td_string!(locale, market_window_days, days = 30),
        other => other.to_owned(),
    }
}

fn crafter_job_craft_type(code: &str) -> Option<i32> {
    let (abbr, _) = crate::web::agent::normalize_crafter_job(code)?;
    Some(match abbr {
        "CRP" => 0,
        "BSM" => 1,
        "ARM" => 2,
        "GSM" => 3,
        "LTW" => 4,
        "WVR" => 5,
        "ALC" => 6,
        "CUL" => 7,
        _ => return None,
    })
}

fn crafter_job_abbr_in<'a>(data: &'static xiv_gen::Data, code: &'a str) -> &'a str {
    if std::ptr::eq(data, xiv_gen_db::data()) {
        return crate::web::agent::normalize_crafter_job(code).map_or(code, |(abbr, _)| abbr);
    }
    crafter_job_craft_type(code)
        .map(|ct| i18n::craft_type_info_in(data, ct).0)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(code)
}

fn crafter_job_name_in<'a>(data: &'static xiv_gen::Data, code: &'a str) -> &'a str {
    if std::ptr::eq(data, xiv_gen_db::data()) {
        return crate::web::agent::normalize_crafter_job(code).map_or(code, |(_, full)| full);
    }
    crafter_job_craft_type(code)
        .map(|ct| i18n::craft_type_info_in(data, ct).1)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(code)
}

fn venture_job_label_in(locale: Locale, data: &'static xiv_gen::Data, key: &str) -> &'static str {
    let en_label = VENTURE_JOBS
        .iter()
        .find(|(k, _)| *k == key)
        .map_or("", |(_, label)| *label);
    if locale == Locale::en {
        return en_label;
    }
    type VentureJobIds = (
        Option<xiv_gen::ClassJobCategoryId>,
        Option<xiv_gen::ClassJobId>,
        Option<xiv_gen::ClassJobId>,
        Option<xiv_gen::ClassJobId>,
    );
    static IDS: OnceLock<VentureJobIds> = OnceLock::new();
    let &(combat, btn, min, fsh) = IDS.get_or_init(|| {
        let en = xiv_gen_db::data();
        let combat = en
            .class_job_categorys
            .iter()
            .find(|(_, c)| c.name == "Disciples of War or Magic")
            .map(|(id, _)| *id);
        let find_job = |abbr: &str| {
            en.class_jobs
                .iter()
                .find(|(_, j)| j.abbreviation == abbr)
                .map(|(id, _)| *id)
        };
        (combat, find_job("BTN"), find_job("MIN"), find_job("FSH"))
    });
    match key {
        "Disciples of War or Magic" => combat
            .and_then(|id| data.class_job_categorys.get(&id))
            .map(|c| c.name.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(en_label),
        "BTN" => btn
            .and_then(|id| data.class_jobs.get(&id))
            .map(|j| j.name.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(en_label),
        "MIN" => min
            .and_then(|id| data.class_jobs.get(&id))
            .map(|j| j.name.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(en_label),
        "FSH" => fsh
            .and_then(|id| data.class_jobs.get(&id))
            .map(|j| j.name.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(en_label),
        _ => en_label,
    }
}

fn leve_name_in<'a>(data: &'static xiv_gen::Data, leve_id: i32, fallback: &'a str) -> &'a str {
    if std::ptr::eq(data, xiv_gen_db::data()) {
        return fallback;
    }
    data.leves
        .get(&xiv_gen::LeveId(leve_id))
        .map(|l| l.name.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(fallback)
}

fn leve_job_in<'a>(data: &'static xiv_gen::Data, leve_id: i32, fallback: &'a str) -> &'a str {
    if std::ptr::eq(data, xiv_gen_db::data()) {
        return fallback;
    }
    data.leves
        .get(&xiv_gen::LeveId(leve_id))
        .and_then(|l| {
            data.class_job_categorys
                .get(&xiv_gen::ClassJobCategoryId(l.class_job_category))
        })
        .map(|c| c.name.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(fallback)
}

fn venture_task_job_in<'a>(
    data: &'static xiv_gen::Data,
    task_id: i32,
    fallback: &'a str,
) -> &'a str {
    if std::ptr::eq(data, xiv_gen_db::data()) {
        return fallback;
    }
    data.retainer_tasks
        .get(&xiv_gen::RetainerTaskId(task_id))
        .and_then(|t| {
            data.class_job_categorys
                .get(&xiv_gen::ClassJobCategoryId(t.class_job_category))
        })
        .map(|c| c.name.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(fallback)
}

fn item_category_in(
    data: &'static xiv_gen::Data,
    item_id: i32,
    fallback: Option<String>,
) -> String {
    if std::ptr::eq(data, xiv_gen_db::data()) {
        return fallback.unwrap_or_default();
    }
    let key = xiv_gen::ItemId(item_id);
    data.items
        .get(&key)
        .or_else(|| xiv_gen_db::data().items.get(&key))
        .and_then(|item| i18n::item_category_name_in(data, item))
        .map(str::to_owned)
        .or(fallback)
        .unwrap_or_default()
}

/// The market service pads missing hours with zero. Start a new segment
/// after each gap. Drawing to the baseline would suggest a real price drop.
struct PriceTrace {
    path: String,
    label: String,
    prices: String,
}

#[cfg(test)]
fn price_trace(points: &[u32]) -> Option<PriceTrace> {
    price_trace_in(Locale::en, points)
}

fn price_trace_in(locale: Locale, points: &[u32]) -> Option<PriceTrace> {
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
    let label = if locale == Locale::en {
        format!(
            "Hourly VWAP in gil for {count} of 24 hours. First {}, last {}, low {}, high {}.",
            gil(first),
            gil(last),
            gil(low),
            gil(high)
        )
    } else {
        format!(
            "{} ({count}/24h): {} → {} ({} {}, {} {})",
            td_string!(locale, trends_col_vwap),
            i18n::gil_in(locale, first),
            i18n::gil_in(locale, last),
            td_string!(locale, grid_filter_min),
            i18n::gil_in(locale, low),
            td_string!(locale, grid_filter_max),
            i18n::gil_in(locale, high),
        )
    };
    Some(PriceTrace {
        path,
        label,
        prices: traces::spark_prices(points),
    })
}

#[cfg(test)]
fn partial_warning(missing: usize) -> String {
    partial_warning_in(Locale::en, missing)
}

fn partial_warning_in(locale: Locale, missing: usize) -> String {
    if missing == 0 {
        return String::new();
    }
    if locale == Locale::en {
        return match missing {
            1 => " · Partial · 1 unpriced input".to_owned(),
            n => format!(" · Partial · {n} unpriced inputs"),
        };
    }
    format!(
        " · {} · {}",
        td_string!(locale, lists_estimate_incomplete),
        td_string!(locale, analyzer_cost_unpriced, n = missing)
    )
}

fn sale_basis_in<'a>(locale: Locale, basis: &'a str) -> Cow<'a, str> {
    if locale == Locale::en {
        return match basis {
            "nq_listing" => Cow::Borrowed("Lowest NQ listing"),
            other => Cow::Borrowed(other),
        };
    }
    match basis {
        "nq_listing" => Cow::Owned(format!(
            "{} ({})",
            td_string!(locale, market_listing_basis),
            td_string!(locale, lists_workspace_nq)
        )),
        "Lowest HQ listing" => Cow::Owned(format!(
            "{} ({})",
            td_string!(locale, market_listing_basis),
            td_string!(locale, lists_workspace_hq)
        )),
        "Lowest NQ listing" => Cow::Owned(format!(
            "{} ({})",
            td_string!(locale, market_listing_basis),
            td_string!(locale, lists_workspace_nq)
        )),
        "Lowest listing" => Cow::Borrowed(td_string!(locale, market_listing_basis)),
        "Listing fallback" => Cow::Borrowed(td_string!(locale, market_listing_fallback)),
        "Mean sale" => Cow::Borrowed(td_string!(locale, market_stat_sale_avg)),
        "Median sale" => Cow::Borrowed(td_string!(locale, market_stat_sale_median)),
        "Lowest sale" => Cow::Borrowed(td_string!(locale, market_stat_sale_min)),
        other => Cow::Borrowed(other),
    }
}

fn acquisition_in<'a>(locale: Locale, method: &'a str) -> Cow<'a, str> {
    if locale == Locale::en {
        return Cow::Borrowed(match method {
            "buy_hq" => "Buy HQ",
            "buy_nq" => "Buy NQ",
            "craft_hq_estimate" => "Estimate for crafting HQ",
            "craft" => "Craft",
            other => other,
        });
    }
    match method {
        "buy_hq" => Cow::Owned(format!(
            "{} {}",
            td_string!(locale, craft_choice_buy),
            td_string!(locale, lists_workspace_hq)
        )),
        "buy_nq" => Cow::Owned(format!(
            "{} {}",
            td_string!(locale, craft_choice_buy),
            td_string!(locale, lists_workspace_nq)
        )),
        "craft_hq_estimate" => Cow::Owned(format!(
            "{} {}",
            td_string!(locale, craft_choice_craft),
            td_string!(locale, lists_workspace_hq)
        )),
        "craft" => Cow::Borrowed(td_string!(locale, craft_choice_craft)),
        other => Cow::Borrowed(other),
    }
}

/// The market column points at a single priced input. It can have a
/// different quality from the ingredients in a new shopping batch.
#[derive(serde::Serialize)]
struct IngredientAction {
    id: i32,
    quality: &'static str,
    href: String,
}

fn ingredient_action(subject: report::Subject, world: &str) -> IngredientAction {
    let id = subject.item_id;
    let grade = if subject.hq { "hq" } else { "nq" };
    IngredientAction {
        id,
        quality: list_quality(id, Some(subject.hq)),
        href: format!("/item/{world}/{id}?quality={grade}"),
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
    /// Rows that match everything but were left out for a flagged price.
    hidden_flagged: usize,
    /// A change in filter or ranking can change which recipe costs get priced.
    capped_costs: bool,
    /// Raw comparison and filter values for the interactive board.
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

/// Print some rows of a ranking in the columns `q` shows.
fn render_rows<T: market::Reference>(
    data: &[T],
    total: usize,
    q: &market::Scan,
    tool: &str,
    fields: &'static [Field<T>],
    map: impl Fn(&T, Vec<String>, &market::Scan) -> Row,
) -> Option<Table> {
    let locale = q.locale;
    let loc_data = q.data;
    let mut selected = columns::select_in(locale, tool, fields, q)?;
    // Sparkline history covers only the visible page. CSV exports carry
    // all and only the selected scalar fields, in the same order.
    if q.export {
        selected.retain(|c| !c.is_chart());
    }
    if !q.only.is_empty() {
        selected.retain(|c| q.only.iter().any(|key| key == c.key));
    }
    let native = selected
        .iter()
        .map(|col| fields.iter().find(|f| f.column.key == col.key))
        .collect::<Vec<_>>();
    let mut available = fields
        .iter()
        .map(|f| columns::localize_column(locale, tool, f.column))
        .collect::<Vec<_>>();
    if market::expanded(q) {
        available.extend(columns::market_columns_in(locale).filter(|c| market::shared(q, c.key)));
    }
    let mut subjects = Vec::new();
    let mut order = Vec::new();
    let ordering = q
        .board
        .then(|| board::ordering(fields, &selected, locale, loc_data));
    let need_subjects = selected.iter().any(|c| traces::is_chart(c.key))
        || (!q.export
            && tool == "scrip-sources"
            && selected.iter().any(|c| c.key == "market-subject"));
    let rows = data
        .iter()
        .map(|r| {
            let subject = q.subject(r);
            if need_subjects {
                subjects.push(subject);
            }
            if let Some(project) = &ordering {
                let mut market_text = Vec::new();
                let mut key = project(
                    r,
                    selected
                        .iter()
                        .zip(&native)
                        .map(|(c, field)| match (field, &q.snapshot, subject) {
                            (Some(field), _, _) => field.number(r, locale, loc_data),
                            (None, Some(snapshot), Some(subject)) => {
                                match snapshot.measure(subject, c.key) {
                                    GridValue::Number(n) => Some(n),
                                    GridValue::Text(token) if locale != Locale::en => {
                                        market_text.push((c.key, token));
                                        None
                                    }
                                    _ => None,
                                }
                            }
                            _ => None,
                        })
                        .collect(),
                );
                key.market_text = market_text;
                order.push(key);
            }
            let cells = selected
                .iter()
                .zip(&native)
                .map(|(c, field)| {
                    if c.is_chart() {
                        return String::new();
                    }
                    if let Some(field) = field {
                        return field.format_in(locale, loc_data, r);
                    }
                    match (&q.snapshot, subject) {
                        (Some(snapshot), Some(subject)) => snapshot.format(subject, c.key).0,
                        _ => "—".to_string(),
                    }
                })
                .collect();
            map(r, cells, q)
        })
        .collect();
    Some(Table {
        revealed: None,
        columns: selected,
        available,
        notice: None,
        hidden_estimates: 0,
        hidden_flagged: 0,
        capped_costs: false,
        subjects,
        order,
        rows,
        total,
    })
}

fn sorts_in(locale: Locale, tool: &str) -> Vec<(&'static str, &'static str)> {
    let base = sorts(tool);
    if locale == Locale::en {
        return base.to_vec();
    }
    base.iter()
        .map(|&(key, fallback)| {
            let label = match (tool, key) {
                ("scrip-sources", "efficiency") => td_string!(locale, scrip_sources_cost_per_scrip),
                ("scrip-sources", "cost") => td_string!(locale, cost),
                ("scrip-sources", "amount") => td_string!(locale, scrip_sources_scrips),
                ("trends", "gil_volume") => td_string!(locale, market_pulse_gil_volume),
                ("trends", "unit_volume") => td_string!(locale, market_history_units_traded),
                ("trends", "pct_change") => td_string!(locale, trends_col_pct_change),
                ("trends", "sales_per_day") => td_string!(locale, analyzer_col_sales_per_day),
                ("trends", "price") => td_string!(locale, trends_col_price),
                ("trends", "vwap") => td_string!(locale, trends_col_vwap),
                ("vendor-resale", "cost") => td_string!(locale, vendor_resale_vendor_price),
                ("vendor-resale" | "fc-crafting-analyzer", "price") => {
                    td_string!(locale, market_price)
                }
                ("vendor-resale", "sale_time") => td_string!(locale, avg_sale_time),
                ("flip-finder", "cost") => td_string!(locale, buy_price),
                ("flip-finder" | "recipe-analyzer", "price") => {
                    td_string!(locale, market_sale_estimate)
                }
                ("recipe-analyzer", "cost") => td_string!(locale, cost_per_unit),
                ("recipe-analyzer", "profit_per_day") => {
                    td_string!(locale, analyzer_col_profit_per_day)
                }
                ("recipe-analyzer", "units") => td_string!(locale, recipe_analyzer_col_volume),
                ("venture-analyzer", "value") => td_string!(locale, profit),
                ("venture-analyzer", "price") => td_string!(locale, unit_price),
                ("venture-analyzer", "qty") => td_string!(locale, cart_qty),
                ("leve-analyzer", "reward") => td_string!(locale, revenue),
                ("leve-analyzer", "gil") => td_string!(locale, calculation_fixed_gil),
                ("vendor-sell", "roi") => td_string!(locale, vendor_sell_col_margin),
                ("vendor-sell", "price") => td_string!(locale, vendor_sell_col_vendor_price),
                ("fc-crafting-analyzer", "cost") => td_string!(locale, total_cost),
                (_, "profit") => td_string!(locale, profit),
                (_, "roi") => td_string!(locale, roi),
                (_, "daily_sales") => td_string!(locale, analyzer_col_sales_per_day),
                (_, "sales") => td_string!(locale, market_stat_sales),
                (_, "cost") => td_string!(locale, cost),
                (_, "level") => td_string!(locale, level),
                (_, "average") => td_string!(locale, avg_price),
                _ => fallback,
            };
            (key, label)
        })
        .collect()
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

fn scrip_label_in(locale: Locale, key: &str) -> Option<&'static str> {
    if locale == Locale::en {
        return scrip_label(key);
    }
    Some(match key {
        "OrangeCrafters" => td_string!(locale, scrip_sources_orange_crafters),
        "PurpleCrafters" => td_string!(locale, scrip_sources_purple_crafters),
        "OrangeGatherers" => td_string!(locale, scrip_sources_orange_gatherers),
        "PurpleGatherers" => td_string!(locale, scrip_sources_purple_gatherers),
        "WhiteCrafters" => td_string!(locale, scrip_sources_white_crafters),
        "WhiteGatherers" => td_string!(locale, scrip_sources_white_gatherers),
        _ => return None,
    })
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

/// The durations the filters read, checked before a form is sent. A value the
/// server cannot read would open Classic instead.
const DURATION: &str = r"\s*\d+(\s*[A-Za-z]+(\s*\d+\s*[A-Za-z]+)*)?\s*";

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
                | "stack_cost"
                | "at_list"
                | "competing"
                | "checked"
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

/// Listings nobody would pay lead every ranking by profit. They are hidden
/// and counted unless asked for, whichever tool is open.
fn show_suspicious(q: &Query) -> bool {
    q.get("suspicious") == "1"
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
        names: None,
        // Extra grid ranks apply after Classic selects a reward by efficiency.
        // Only an explicit descending direction reverses that selection.
        reverse: if tool == "scrip-sources" && !matches!(rank, "amount" | "cost" | "efficiency") {
            q.get("dir") == "desc"
        } else {
            ascending(rank, q) != matches!(rank, "cost" | "efficiency" | "sale_time")
        },
        max_cost: q.get("max-cost").parse().ok(),
        min_velocity: q.get("vel").parse().ok(),
        quality: match q.get("quality") {
            "hq" => Some(true),
            "nq" => Some(false),
            _ => None,
        },
        flip_rank: rank.to_owned(),
        show_suspicious: show_suspicious(q),
        skip_tax: q.get("tax") == "0",
        venture_job: q.get("retainer-job").to_owned(),
    }
}

fn batch_title_in(locale: Locale, tool: &str) -> &'static str {
    if tool == "scrip-sources" {
        td_string!(locale, add_recipe_tooltip)
    } else {
        td_string!(locale, analyzer_project_materials)
    }
}

fn scrip_batch(
    data: &'static xiv_gen::Data,
    recipe_id: i32,
    include_crystals: bool,
) -> Option<String> {
    // Use the same recipe as the cost scan. One craft includes unquoted inputs
    // too. The picker lets the player edit each ingredient before saving.
    let recipe = xiv_gen_db::data()
        .recipes
        .get(&xiv_gen::RecipeId(recipe_id))?;
    let mut quantities = BTreeMap::new();
    for (id, amount) in recipe.ingredient.into_iter().zip(recipe.amount_ingredient) {
        if id > 0
            && amount > 0
            && (include_crystals || !crate::web::agent::is_shard_item(xiv_gen::ItemId(id)))
        {
            let quantity = quantities.entry(id).or_insert(0i32);
            *quantity = quantity.checked_add(amount)?;
        }
    }
    list_picker::batch_items(
        data,
        quantities.into_iter().map(|(id, n)| (id, n, Some(false))),
    )
}

/// Price, filter and order a whole market once. See `ranked` for how the
/// result is shared between columns, pages and boards.
///
/// The market service marks warming or unverified snapshots no-store. `None`
/// keeps an outage from reading as zero matches or as unfiltered trades.
async fn rank(
    state: &WebState,
    q: &Query,
    tool: &str,
    world: &str,
    window: ResultWindow,
    pricing: Pricing,
    locale: Locale,
) -> Option<Ranked> {
    let scan = market::Scan::load(state, q, tool, world, window, locale).await?;
    let q = &scan;
    let is_en = locale == Locale::en;
    let loc_data = q.data;
    let mut filters = table_filter(tool, q);
    filters.names = (!is_en).then_some(loc_data);
    filters.model.sample_predicate = matches!(tool, "leve-analyzer" | "venture-analyzer")
        && ["average", "daily_sales", "sales"]
            .iter()
            .any(|key| q.rules.contains_key(*key));
    signals::prepare(state, world, q, tool, &mut filters).await?;
    // Market links and CSV exports should open the actual listing, including
    // when the scan covers a whole data center or region. Home is the default.
    let home = world.to_owned();
    let worlds = state.world_helper.clone();
    let listing_world = move |id| {
        worlds
            .lookup_selector(ultros_api_types::world_helper::AnySelector::World(id))
            .map(|place| place.get_name().to_owned())
            .filter(|name| *name != home)
    };
    let tax_note = if filters.skip_tax {
        if is_en {
            "tax excluded"
        } else {
            td_string!(locale, analyzer_tax_disabled)
        }
    } else if is_en {
        "includes 5% tax"
    } else {
        td_string!(locale, analyzer_tax_enabled)
    };
    // Rank everything. A page is read from the result.
    let limit = None;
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
    let mut ranked = match tool {
        "vendor-sell" | "fc-crafting-analyzer" => {
            quotes::quotes(
                state,
                q,
                world,
                tool == "vendor-sell",
                pricing.stock,
                filters,
            )
            .await
        }
        "flip-finder" if flips::full(q) => flips::calculate(state, q, world, filters).await,
        "flip-finder" => {
            let deals = query_flips_page(
                state,
                world,
                PublicFlipsQuery {
                    limit,
                    min_profit: flips::quick_profit_floor(min_profit),
                    min_buffer_sales: q.get("sales").parse().ok(),
                    filter_sale: Some(q.get("sold").to_owned()),
                    min_velocity: q.get("vel").parse().ok(),
                    max_roi: q.get("max-roi").parse().ok(),
                    show_suspicious: Some(filters.show_suspicious),
                },
                columns::request(columns::FLIPS, q, tool, window, filters, |r| r.item_id)?,
            )
            .await
            .ok()?;
            let world = world.to_owned();
            Some(Ranked::from_service(
                deals,
                q,
                tool,
                columns::FLIPS,
                move |r, values, _| Row {
                    item: r.item_id,
                    hq: Some(r.hq),
                    list_quantity: None,
                    warning: flips::quick_warning(locale, r.confidence_band, r.launder_suspicion),
                    meta: format!("{} · {}", quality_in(locale, r.hq), r.buy_world),
                    values,
                    detail: if is_en {
                        format!(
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
                        )
                    } else {
                        let route = td_string!(
                            locale,
                            top_opportunities_route,
                            source = r.buy_world.as_str(),
                            home = r.sell_world.as_str()
                        );
                        let sales =
                            td_string!(locale, analyzer_n_sales, count = r.recent_sales_count);
                        let vwap = if r.vwap_30d > 0 {
                            let price = i18n::gil_in(locale, r.vwap_30d);
                            format!(
                                "{}: {}",
                                td_string!(locale, analyzer_col_vwap_30d),
                                td_string!(locale, lists_workspace_gil, price = price.as_str())
                            )
                        } else {
                            format!(
                                "{}: {}",
                                td_string!(locale, analyzer_col_vwap_30d),
                                td_string!(locale, market_unknown)
                            )
                        };
                        format!(
                            "{route} · {:.1}% {} · {sales} · {vwap}",
                            r.roi_pct,
                            td_string!(locale, roi)
                        )
                    },
                    batch: None,
                    trace: None,
                    listing_world: None,
                    action: Some((
                        format!(
                            "/item/{world}/{}?compare-buy-from={}&quality={}#tc-trade",
                            r.item_id,
                            r.buy_world,
                            if r.hq { "hq" } else { "nq" }
                        ),
                        if is_en {
                            "Verify trade"
                        } else {
                            td_string!(locale, item_compare_action)
                        },
                    )),
                },
            ))
        }
        "vendor-resale" => Some(Ranked::from_service(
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
            tool,
            columns::RESALE,
            move |r, values, _| Row {
                item: r.item_id,
                hq: None,
                list_quantity: None,
                warning: String::new(),
                meta: item_category_in(loc_data, r.item_id, r.category.clone()),
                values,
                detail: if is_en {
                    format!(
                        "{}% return · {} recent sales · {} · {tax_note}",
                        r.roi_pct,
                        r.recent_sales_count,
                        sale_basis_in(locale, r.price_basis)
                    )
                } else {
                    format!(
                        "{}% {} · {} · {} · {tax_note}",
                        r.roi_pct,
                        td_string!(locale, roi),
                        td_string!(locale, analyzer_n_sales, count = r.recent_sales_count),
                        sale_basis_in(locale, r.price_basis)
                    )
                },
                batch: None,
                trace: None,
                listing_world: None,
                action: None,
            },
        )),
        "recipe-analyzer" => recipes::calculate(state, world, q, pricing, filters).await,
        "leve-analyzer" => {
            let page = query_leves_page(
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
            .ok()?;
            let sampled = !page.sales_unavailable;
            Some(Ranked::from_service(
            page.response,
            q,
            tool,
            columns::LEVES,
            move |r, values, _| {
                let job_label = leve_job_in(loc_data, r.leve_id, &r.job);
                let leve_label = leve_name_in(loc_data, r.leve_id, &r.leve_name);
                Row {
                    item: r.item_id,
                    hq: Some(r.hq),
                    list_quantity: Some(r.quantity_required),
                    warning: String::new(),
                    meta: format!(
                        "{job_label} {} · {}{}",
                        r.level,
                        quality_in(locale, r.hq),
                        if r.price_fallback {
                            if is_en {
                                " · Listing fallback"
                            } else {
                                td_string!(locale, market_listing_fallback_badge)
                            }
                        } else {
                            ""
                        }
                    ),
                    values,
                    detail: if is_en {
                        format!(
                            "{leve_label} · {} · {} gil plus an estimated {} gil in item rewards",
                            acquisition_in(locale, r.best_method),
                            gil(r.gil_reward),
                            gil(r.expected_item_reward_value)
                        )
                    } else {
                        let gil_rew = i18n::gil_in(locale, r.gil_reward);
                        let item_rew = i18n::gil_in(locale, r.expected_item_reward_value);
                        format!(
                            "{leve_label} · {} · {}: {} · {}: {}",
                            acquisition_in(locale, r.best_method),
                            td_string!(locale, calculation_fixed_gil),
                            td_string!(locale, lists_workspace_gil, price = gil_rew.as_str()),
                            td_string!(locale, calculation_reward_value),
                            td_string!(locale, lists_workspace_gil, price = item_rew.as_str()),
                        )
                    },
                    batch: None,
                    trace: None,
                    listing_world: r
                        .listing
                        .filter(|_| matches!(r.best_method, "buy_nq" | "buy_hq"))
                        .and_then(|offer| listing_world(offer.world_id)),
                    action: None,
                }
            },
        ).sampled(sampled))
        }
        "venture-analyzer" => {
            let page = query_ventures_page(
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
            .ok()?;
            let sampled = !page.sales_unavailable;
            Some(
                Ranked::searchable(
                    page.response,
                    q,
                    tool,
                    columns::VENTURES,
                    |r| r.item_id,
                    move |r, values, _| Row {
                        item: r.item_id,
                        hq: Some(r.hq),
                        list_quantity: None,
                        warning: String::new(),
                        meta: format!(
                            "{} · {} {} · {}",
                            venture_task_job_in(loc_data, r.task_id, &r.job_category),
                            if is_en {
                                "Lv"
                            } else {
                                td_string!(locale, venture_analyzer_lv)
                            },
                            r.level,
                            quality_in(locale, r.hq)
                        ),
                        values,
                        detail: {
                            let sample = match r.recent_sales_count {
                                Some(n) if is_en => format!("{n} recent sales"),
                                Some(n) => {
                                    td_string!(locale, analyzer_n_sales, count = n).to_string()
                                }
                                None => td_string!(locale, analyzer_recent_sample_unavailable)
                                    .to_owned(),
                            };
                            format!(
                                "{sample} · {} · {tax_note}",
                                sale_basis_in(locale, r.price_basis)
                            )
                        },
                        batch: None,
                        trace: None,
                        listing_world: r.listing_world.and_then(&listing_world),
                        action: None,
                    },
                )
                .sampled(sampled),
            )
        }
        "scrip-sources" => Some(Ranked::searchable(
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
            tool,
            columns::SCRIPS,
            |r| r.item_id,
            move |r, values, q| Row {
                item: r.item_id,
                hq: None,
                list_quantity: None,
                warning: partial_warning_in(locale, r.missing as usize),
                meta: {
                    let mut text = scrip_label_in(locale, &r.scrip_type)
                        .unwrap_or(&r.scrip_type)
                        .to_owned();
                    if let Some(ingredient) = r.ingredient {
                        text.push_str(&format!(
                            " · {} {}",
                            i18n::item_name_in(loc_data, ingredient.item_id),
                            quality_in(locale, ingredient.hq)
                        ));
                    }
                    if r.fallback {
                        text.push_str(if is_en {
                            " · Listing fallback"
                        } else {
                            td_string!(locale, market_listing_fallback_badge)
                        });
                    }
                    text
                },
                values,
                detail: if r.acquisition == "gathered" {
                    gathered_note_in(locale).to_owned()
                } else if is_en {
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
                } else {
                    let job_name = r
                        .job
                        .map(|j| crafter_job_name_in(loc_data, j))
                        .unwrap_or_else(|| td_string!(locale, craft_choice_craft));
                    let crystals = if q.get("crystals") == "1" {
                        td_string!(locale, lists_workspace_crystals)
                    } else {
                        td_string!(locale, recipe_breakdown_crystals_excluded)
                    };
                    let subcrafts = format!(
                        "{}: {}",
                        td_string!(locale, recipe_analyzer_filter_subcrafts_label),
                        yes_no_in(locale, q.get("subcrafts") == "1")
                    );
                    format!(
                        "{job_name} · {} · {crystals} · {subcrafts}",
                        td_string!(locale, scrip_sources_assumption_high_reward)
                    )
                },
                batch: r
                    .recipe_id
                    .filter(|_| !q.export)
                    .and_then(|id| scrip_batch(loc_data, id, q.get("crystals") == "1")),
                trace: None,
                listing_world: None,
                action: r
                    .recipe_id
                    .zip(scrip_planner.as_ref())
                    .map(|(id, options)| {
                        (
                            format!("/recipe/{id}{options}"),
                            if is_en {
                                "Plan craft"
                            } else {
                                td_string!(locale, craft_targets_open_plan)
                            },
                        )
                    }),
            },
        )),
        "trends" => Some(Ranked::from_service(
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
            tool,
            columns::TRENDS,
            move |r, values, q| Row {
                item: r.item_id,
                hq: Some(r.hq),
                list_quantity: None,
                warning: String::new(),
                meta: format!(
                    "{} · {}",
                    quality_in(locale, r.hq),
                    item_category_in(loc_data, r.item_id, r.category.clone())
                ),
                values,
                detail: if is_en {
                    format!(
                        "{} units · {} gil traded in this window",
                        gil(r.unit_volume_window),
                        gil(r.gil_volume_window)
                    )
                } else {
                    let gil_vol = i18n::gil_in(locale, r.gil_volume_window);
                    format!(
                        "{}: {} · {}: {}",
                        td_string!(locale, market_history_units_traded),
                        i18n::gil_in(locale, r.unit_volume_window),
                        td_string!(locale, market_pulse_gil_volume),
                        td_string!(locale, lists_workspace_gil, price = gil_vol.as_str()),
                    )
                },
                batch: None,
                trace: q
                    .prints("trend")
                    .then(|| price_trace_in(locale, &r.sparkline_24h))
                    .flatten(),
                listing_world: None,
                action: None,
            },
        )),
        _ => None,
    }?;
    if let Some(snapshot) = &q.snapshot {
        let missing = snapshot.warnings();
        if !missing.is_empty() {
            let existing = ranked.notice.take().unwrap_or_default();
            ranked.notice = Some(
                if is_en {
                    format!(
                        "{existing} Market data unavailable for {}. A dash means no observation.",
                        missing.join(", ")
                    )
                } else {
                    format!(
                        "{existing} {} ({})",
                        td_string!(locale, market_history_unavailable),
                        missing.join(", ")
                    )
                }
                .trim()
                .to_owned(),
            );
        }
    }
    Some(ranked)
}

#[cfg(test)]
fn applied_limits(tool: &str, q: &Query) -> Vec<(&'static str, String)> {
    applied_limits_in(Locale::en, tool, q)
}

/// Removing one constraint keeps the other filters, column rules and layout.
fn applied_limits_in(locale: Locale, tool: &str, q: &Query) -> Vec<(&'static str, String)> {
    let is_en = locale == Locale::en;
    let loc_data = i18n::data_for_locale(locale);
    let mut limits = Vec::new();
    if !q.get("q").trim().is_empty() {
        limits.push(("q", format!("“{}”", q.get("q").trim())));
    }
    if let Some((job, _)) = crate::web::agent::normalize_crafter_job(q.get("job")) {
        let job_label = if is_en {
            "Job"
        } else {
            td_string!(locale, recipe_analyzer_filter_job_label)
        };
        limits.push((
            "job",
            format!("{job_label} · {}", crafter_job_abbr_in(loc_data, job)),
        ));
    }
    if !q.get("retainer-job").is_empty() {
        let jobs = VENTURE_JOBS
            .iter()
            .filter(|(key, _)| q.get("retainer-job").split(',').any(|j| j == *key))
            .map(|(key, _)| venture_job_label_in(locale, loc_data, key))
            .collect::<Vec<_>>();
        limits.push(("retainer-job", jobs.join(", ")));
    }
    if let Some(name) = signals::category_name_in(locale, q.get("category")) {
        limits.push(("category", name.to_owned()));
    }
    if let Some(label) = scrip_label_in(locale, q.get("scrip")) {
        limits.push(("scrip", label.to_owned()));
    }
    if !q.get("quality").is_empty() {
        let q_text = match q.get("quality") {
            "hq" => quality_in(locale, true).to_owned(),
            "nq" => quality_in(locale, false).to_owned(),
            other => other.to_uppercase(),
        };
        limits.push(("quality", q_text));
    }
    let default_profit = matches!(
        tool,
        "vendor-resale" | "vendor-sell" | "fc-crafting-analyzer"
    );
    if default_profit && q.0.get("profit").is_some_and(String::is_empty) {
        limits.push((
            "profit",
            if is_en {
                "Includes losses"
            } else {
                td_string!(locale, grid_view_unrestricted)
            }
            .into(),
        ));
    }
    let gil_unit = if is_en {
        " gil".to_owned()
    } else {
        format!(" {}", td_string!(locale, grid_unit_gil))
    };
    let roi_unit = if is_en {
        "% ROI".to_owned()
    } else {
        format!("% {}", td_string!(locale, roi))
    };
    let min_level_label = if is_en {
        "Level ≥".to_owned()
    } else {
        format!("{} ≥", td_string!(locale, level))
    };
    let max_level_label = if is_en {
        "Level ≤".to_owned()
    } else {
        format!("{} ≤", td_string!(locale, level))
    };
    let profit_label = if is_en {
        if tool == "venture-analyzer" {
            "Value ≥".to_owned()
        } else {
            "Profit ≥".to_owned()
        }
    } else {
        format!("{} ≥", td_string!(locale, profit))
    };
    let max_cost_label = if is_en {
        "Cost ≤".to_owned()
    } else {
        format!("{} ≤", td_string!(locale, cost))
    };
    let sales_label = if is_en {
        "Sales ≥".to_owned()
    } else {
        format!("{} ≥", td_string!(locale, market_stat_sales))
    };
    let vel_label = if is_en {
        "Sales/day ≥".to_owned()
    } else {
        format!("{} ≥", td_string!(locale, analyzer_col_sales_per_day))
    };
    for (key, label, unit) in [
        ("min-level", min_level_label.as_str(), ""),
        ("max-level", max_level_label.as_str(), ""),
        ("profit", profit_label.as_str(), gil_unit.as_str()),
        ("max-cost", max_cost_label.as_str(), gil_unit.as_str()),
        ("sales", sales_label.as_str(), ""),
        ("vel", vel_label.as_str(), ""),
        ("roi", "≥", roi_unit.as_str()),
        ("max-roi", "≤", roi_unit.as_str()),
    ] {
        let value = q.get(key);
        if value.is_empty() || (key == "profit" && default_profit && value == "1") {
            continue;
        }
        let amount = value
            .parse::<i64>()
            .map(|n| i18n::gil_in(locale, n))
            .unwrap_or_else(|_| value.to_owned());
        limits.push((key, format!("{label} {amount}{unit}")));
    }
    if !q.get("sold").is_empty() && !flips::full(q) {
        limits.push((
            "sold",
            if is_en {
                format!("Sold in the past {}", q.get("sold").to_ascii_lowercase())
            } else {
                format!(
                    "{}: {}",
                    td_string!(locale, market_last_sold),
                    sold_bucket_in(locale, q.get("sold"))
                )
            },
        ));
    }
    if tool == "flip-finder" && flips::full(q) {
        limits.extend(flips::limits_in(locale, q));
    }
    if tool == "recipe-analyzer" && !q.get("last-sold").is_empty() {
        let duration = q.get("last-sold").trim();
        let unit = if duration.parse::<u64>().is_ok() {
            "d"
        } else {
            ""
        };
        limits.push((
            "last-sold",
            if is_en {
                format!("Sold within {duration}{unit}")
            } else {
                format!(
                    "{} {duration}{unit}",
                    td_string!(locale, analyzer_last_sold_lte).trim_end()
                )
            },
        ));
    }
    if q.get("sold-only") == "1" {
        limits.push((
            "sold-only",
            if is_en {
                "Sold in window"
            } else {
                td_string!(locale, recipe_analyzer_filter_sold_label)
            }
            .into(),
        ));
    }
    if show_suspicious(q) {
        limits.push((
            "suspicious",
            if is_en {
                "Includes flagged prices"
            } else {
                td_string!(locale, vendor_resale_suspicious_chip)
            }
            .into(),
        ));
    }
    limits
}

#[cfg(test)]
fn filter_summary(tool: &str, q: &Query) -> String {
    filter_summary_in(Locale::en, tool, q)
}

/// The folded summary shows pricing and rank next to the removable limits.
fn filter_summary_in(locale: Locale, tool: &str, q: &Query) -> String {
    let is_en = locale == Locale::en;
    let choices = sorts_in(locale, tool);
    let default_rank = if is_en {
        "Profit after tax"
    } else {
        td_string!(locale, item_compare_profit_after_tax)
    };
    let rank = choices
        .iter()
        .find(|(k, _)| *k == q.get("rank"))
        .or_else(|| choices.first())
        .map(|(_, label)| *label)
        .unwrap_or(default_rank);
    let rank = columns::extra_sort_in(locale, tool, active_rank(tool, q), q)
        .map(|c| c.label)
        .unwrap_or(rank);
    let rank = if tool == "flip-finder" && q.get("tax") != "0" && active_rank(tool, q) == "profit" {
        default_rank
    } else {
        rank
    };
    let mut parts = vec![if q.get("dir").is_empty() {
        rank.to_owned()
    } else {
        let base = if is_en {
            rank.trim_start_matches("Lowest ")
                .trim_start_matches("Most ")
        } else {
            rank
        };
        format!("{base} {}", if q.get("dir") == "asc" { "↑" } else { "↓" })
    }];
    if signals::supports(tool)
        && (tool == "leve-analyzer"
            || q.get("partial") == "1"
            || q.get("revenue").starts_with("sale-")
            || q.get("cost-basis").starts_with("sale-"))
    {
        parts.push(signals::label_in(locale, q, tool));
    }
    if tool == "leve-analyzer" && q.get("hq") == "any" {
        parts.push(
            if is_en {
                "Cheaper quality · Base gil"
            } else {
                td_string!(locale, market_cheapest_quality)
            }
            .into(),
        );
    }
    if q.get("reward") == "any" {
        parts.push(
            if is_en {
                "Cheaper quality"
            } else {
                td_string!(locale, market_cheapest_quality)
            }
            .into(),
        );
    }
    if q.get("tax") == "0" && tool != "flip-finder" {
        parts.push(
            if is_en {
                "Before tax"
            } else {
                td_string!(locale, analyzer_pre_tax)
            }
            .into(),
        );
    }
    if tool == "recipe-analyzer" {
        parts.push(recipe_summary_in(locale, q));
    }
    if tool == "trends" {
        let days = q.get("window").parse::<u8>().unwrap_or(30);
        parts.push(if is_en {
            format!("{days} days")
        } else {
            td_string!(locale, market_history_interval_days, value = days)
        });
    }
    if (signals::purchase_scope(tool) || tool == "recipe-analyzer")
        && !q.get("scrip").ends_with("Gatherers")
    {
        parts.push(if is_en {
            match q.get("buy") {
                "" if matches!(tool, "vendor-sell" | "fc-crafting-analyzer") => "World",
                "connected" => "Connected regions",
                "region" => "Region",
                "world" => "World",
                _ => "Data center",
            }
            .to_owned()
        } else {
            match q.get("buy") {
                "" if matches!(tool, "vendor-sell" | "fc-crafting-analyzer") => {
                    td_string!(locale, analyzer_scope_world).to_owned()
                }
                "connected" => td_string!(
                    locale,
                    analyzer_scope_connected_regions,
                    region = td_string!(locale, analyzer_scope_region)
                ),
                "region" => td_string!(locale, analyzer_scope_region).to_owned(),
                "world" => td_string!(locale, analyzer_scope_world).to_owned(),
                _ => td_string!(locale, analyzer_scope_datacenter).to_owned(),
            }
        });
    }
    if tool == "scrip-sources" && !q.get("scrip").ends_with("Gatherers") {
        parts.push(
            if is_en {
                if q.get("prices") == "listings" {
                    "Listings only"
                } else {
                    "Listings + NPCs"
                }
            } else if q.get("prices") == "listings" {
                td_string!(locale, market_picker_group_listings)
            } else {
                td_string!(locale, vendor_resale_filter_prices_label)
            }
            .to_owned(),
        );
    }
    for (key, en_label, loc_label) in [
        (
            "crystals",
            "Crystals",
            td_string!(locale, job_set_detail_materials_crystals),
        ),
        (
            "subcrafts",
            "Subcrafts",
            td_string!(locale, recipe_analyzer_filter_subcrafts_label),
        ),
        ("hq", "HQ", quality_in(locale, true)),
    ] {
        if q.get(key) == "1" {
            parts.push(if is_en { en_label } else { loc_label }.to_owned());
        }
    }
    if tool == "flip-finder" && flips::full(q) {
        parts.push(flips::summary_in(locale, q, None));
    }
    parts.join(" · ")
}

fn recipe_summary_in(locale: Locale, q: &Query) -> String {
    let is_en = locale == Locale::en;
    let signal = |key| recipes::signal_label_in(locale, q.get(key));
    let days = q.get("window").parse::<u16>().unwrap_or(7);
    let mut parts = if signal("cost-basis") == signal("revenue") {
        if is_en {
            vec![format!("{} for materials and sales", signal("revenue"))]
        } else {
            vec![signal("revenue").to_owned()]
        }
    } else if is_en {
        vec![
            format!("Materials · {}", signal("cost-basis")),
            format!("Sell · {}", signal("revenue")),
        ]
    } else {
        vec![
            format!(
                "{} · {}",
                td_string!(locale, recipe_analyzer_cost_basis_label),
                signal("cost-basis")
            ),
            format!(
                "{} · {}",
                td_string!(locale, recipe_analyzer_revenue_label),
                signal("revenue")
            ),
        ]
    };
    parts.push(if is_en {
        format!("{days}d")
    } else {
        td_string!(locale, market_window_days, days = days)
    });
    match q.get("sell-scope") {
        "datacenter" => parts.push(
            if is_en {
                "DC sale estimate"
            } else {
                td_string!(locale, analyzer_scope_datacenter)
            }
            .into(),
        ),
        "region" => parts.push(
            if is_en {
                "Regional sale estimate"
            } else {
                td_string!(locale, analyzer_scope_region)
            }
            .into(),
        ),
        _ => {}
    }
    if q.get("partial") == "1" {
        parts.push(
            if is_en {
                "Partial estimates"
            } else {
                td_string!(locale, lists_estimate_incomplete)
            }
            .into(),
        );
    }
    if q.get("outliers") == "1" {
        parts.push(
            if is_en {
                "Filter outliers"
            } else {
                td_string!(locale, filter_outliers)
            }
            .into(),
        );
    }
    if q.get("all-levels") == "1" {
        parts.push(
            if is_en {
                "All crafter levels"
            } else {
                td_string!(locale, crafter_levels_title)
            }
            .into(),
        );
    }
    parts.join(" · ")
}

fn normalize_view(tool: &str, q: &mut Query, path_world: Option<&str>) -> Option<()> {
    if path_world.is_some() && tool != "flip-finder" {
        // Classic uses the path market. Only Flip Finder can use a separate
        // query world as a purchase filter, translated below.
        q.0.remove("world");
        // Classic's profit shortcut can appear without a version or scope.
        // Topcoat submits its filters to /vendor-sell with an explicit buy area.
        if tool == "vendor-sell"
            && !q.get("profit").is_empty()
            && q.supports(&["profit", "category"])
        {
            q.0.insert("buy".into(), "region".into());
        }
    }

    // An explicit recipe view can lose its only key (v=1) in translation.
    if tool == "recipe-analyzer" {
        flips::open_view(tool, q);
    }
    legacy::translate(tool, q, path_world)?;
    // A Classic buy world must become a source before the recommendation
    // adds scan=all, which would mark ?world= as the selling world.
    if tool == "flip-finder" {
        flips::open_view(tool, q);
    }
    Some(())
}

fn view_world<'a>(q: &'a Query, path_world: Option<&'a str>, home: Option<&'a str>) -> &'a str {
    match q.get("world") {
        "" => path_world.or(home).unwrap_or_default(),
        world => world,
    }
}

pub(super) async fn render(
    site: &Site<'_>,
    tool: &str,
    path_world: Option<&str>,
    zone: &str,
) -> Option<Page> {
    let &(tool, _) = TOOLS.iter().find(|(key, _)| *key == tool)?;
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let title = tool_title_in(locale, tool);
    let mut query = site.query.clone();
    normalize_view(tool, &mut query, path_world)?;
    let levels = recipes::preferences(tool, &mut query, site.headers);
    let schema = columns::menu_in(locale, tool, &query);
    let specs = columns::specs(&schema);
    let applied = fields::Filters::read_in(locale, &query, &specs, &[])?;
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
    let chips = applied.chips_in(locale, &specs);
    let problem = applied.problem;
    let query = applied.query;
    let q = &query;
    if !supports(tool, q) {
        return None;
    }
    let world = view_world(q, path_world, site.home);
    if world.is_empty() {
        return choose::market(site, tool, title, q, zone).await;
    }
    let name = site.worlds().find(|w| w.eq_ignore_ascii_case(world))?;
    let native = (tool == "flip-finder").then(|| flips::ranking::presets(locale));
    let presets = native
        .iter()
        .flatten()
        .chain(legacy::starting_views_in(tool, locale));
    let job_filter = matches!(tool, "recipe-analyzer" | "scrip-sources" | "leve-analyzer");
    let partners = signals::travel_options(site.state, name, tool, q)?;
    let selected_job = crate::web::agent::normalize_crafter_job(q.get("job"));
    let job_code = selected_job.map(|(code, _)| code);
    let buy_filter = matches!(tool, "recipe-analyzer" | "vendor-resale");
    let quote_filter = matches!(tool, "vendor-sell" | "fc-crafting-analyzer");
    let full = advanced::url(tool, name, q);
    let classic_notice = advanced::notice_in(locale, tool, q, &applied.raw, &full);
    let recipe = tool == "recipe-analyzer";
    let levels_filter = recipe || matches!(tool, "leve-analyzer" | "venture-analyzer");
    let custom_levels = levels != CrafterLevels::default();
    let research = market::expanded(q);
    let window_days = market::days(q, tool);
    let all_trades = tool == "flip-finder" && flips::full(q);
    let blocked_source = all_trades && flips::blocked_source(&site.state.world_helper, name, q);
    // A control in the bar shows its own value. Chips are for the ones a
    // closed panel would hide.
    let limits = applied_limits_in(locale, tool, q)
        .into_iter()
        .filter(|(key, _)| !matches!(*key, "q" | "job" | "scrip" | "quality" | "source"))
        .collect::<Vec<_>>();
    let narrowed = limits.len() + chips.len();
    let clear = (narrowed > 0).then(|| {
        let mut changes = vec![("gf", ""), ("page", "1"), ("item", "")];
        changes.extend(limits.iter().map(|(key, _)| (*key, "")));
        q.url(&changes)
    });
    let sort_choices = sorts_in(locale, tool);
    let explicit_lang =
        ultros_app::social_card::parse_locale(q.get("lang")).map(|_| locale.as_str());
    let reset = format!(
        "/{tool}/{name}?page=1{}{}",
        if all_trades { "&scan=all" } else { "" },
        explicit_lang.map_or(String::new(), |code| format!("&lang={code}"))
    );
    let stock_tool = recipe || tool == "fc-crafting-analyzer";
    let use_stock = stock_tool && q.get("on-hand") == "1";
    let stock_url = format!(
        "/market-beta/inventory/{tool}{}",
        q.url(&[("world", name), ("on-hand", "1")])
    );
    let normal_url = q.url(&[("on-hand", ""), ("page", "")]);
    let velocity = !matches!(tool, "vendor-sell" | "scrip-sources");

    let saved_views_label = if is_en {
        "Saved views"
    } else {
        td_string!(locale, analyzer_saved_views)
    };
    let quick_title = if is_en {
        "Best verified trades, with basic filters"
    } else {
        td_string!(locale, grid_view_recommended)
    };
    let all_title = if is_en && drop_bucket {
        "Every trade. Removes the Last sold column filter, which measures time here."
    } else if is_en {
        "Every trade, with a choice of buying world"
    } else {
        td_string!(locale, grid_view_unrestricted)
    };
    let world_field_label = if matches!(
        tool,
        "flip-finder" | "recipe-analyzer" | "vendor-resale" | "venture-analyzer"
    ) {
        if is_en {
            "Sell on"
        } else {
            td_string!(locale, item_compare_sell_on)
        }
    } else if is_en {
        "World"
    } else {
        td_string!(locale, world)
    };
    let item_label = if is_en {
        "Item"
    } else {
        td_string!(locale, item)
    };
    let scrip_field_label = if is_en {
        "Scrip"
    } else {
        td_string!(locale, scrip_sources_scrip_type)
    };
    let any_label = if is_en {
        "Any"
    } else {
        td_string!(locale, lists_workspace_any)
    };
    let all_scrips_label = if is_en {
        "All scrips"
    } else {
        td_string!(locale, lists_workspace_any)
    };
    let job_field_label = if is_en {
        "Job"
    } else {
        td_string!(locale, recipe_analyzer_filter_job_label)
    };
    let all_jobs_label = if is_en {
        "All jobs"
    } else {
        td_string!(locale, lists_workspace_any)
    };
    let buy_field_label = if tool == "fc-crafting-analyzer" {
        if is_en {
            "Price in"
        } else {
            td_string!(locale, recipe_analyzer_sell_scope_label)
        }
    } else if is_en {
        "Buy in"
    } else {
        td_string!(locale, recipe_analyzer_buy_from_label)
    };
    let scope_dc = if is_en {
        "Data center"
    } else {
        td_string!(locale, analyzer_scope_datacenter)
    };
    let scope_world = if is_en {
        "World"
    } else {
        td_string!(locale, analyzer_scope_world)
    };
    let scope_region = if is_en {
        "Region"
    } else {
        td_string!(locale, analyzer_scope_region)
    };
    let connected_label = if is_en {
        if partners.len() == 1 {
            "Region + Oceania".to_owned()
        } else {
            "Connected regions".to_owned()
        }
    } else {
        td_string!(
            locale,
            analyzer_scope_connected_regions,
            region = td_string!(locale, analyzer_scope_region)
        )
    };
    let quality_field_label = if is_en {
        "Quality"
    } else {
        td_string!(locale, analyzer_quality_label)
    };
    let hq_label = quality_in(locale, true);
    let nq_label = quality_in(locale, false);
    let leve_hq_label = if is_en {
        "HQ · double gil".to_owned()
    } else {
        format!("{hq_label} ×2")
    };
    let leve_any_label = if is_en {
        "Cheaper · base gil"
    } else {
        td_string!(locale, market_cheapest_quality)
    };
    let min_profit_label = if tool == "venture-analyzer" {
        if is_en {
            "Min value"
        } else {
            td_string!(locale, venture_analyzer_filter_profit_min_label)
        }
    } else if is_en {
        "Min profit"
    } else {
        td_string!(locale, analyzer_filter_profit_min_label)
    };
    let gil_placeholder = if is_en {
        "Gil"
    } else {
        td_string!(locale, grid_unit_gil)
    };
    let period_label = if is_en {
        "Period"
    } else {
        td_string!(locale, trends_window_label)
    };
    let more_columns_label = if is_en {
        "More columns"
    } else {
        td_string!(locale, analyzer_columns_button)
    };
    let order_default = if is_en {
        "Default"
    } else {
        td_string!(locale, list_view_sort_default)
    };
    let order_desc = if is_en {
        "High first"
    } else {
        td_string!(locale, grid_query_descending)
    };
    let order_asc = if is_en {
        "Low first"
    } else {
        td_string!(locale, grid_query_ascending)
    };
    let apply_btn = if is_en {
        "Apply"
    } else {
        td_string!(locale, grid_filter_apply)
    };
    let presets_btn = if is_en {
        "Presets"
    } else {
        td_string!(locale, grid_view_recommended)
    };
    let max_cost_label = if is_en {
        "Max cost"
    } else {
        td_string!(locale, analyzer_filter_buy_max_label)
    };
    let min_sales_label = if is_en {
        "Min sales"
    } else {
        td_string!(locale, analyzer_filter_sales_min_label)
    };
    let min_roi_label = if is_en {
        "Min ROI %"
    } else {
        td_string!(locale, analyzer_filter_roi_min_label)
    };
    let min_vel_label = if is_en {
        "Min sales/day"
    } else {
        td_string!(locale, analyzer_filter_velocity_min_label)
    };
    let max_roi_label = if is_en {
        "Max ROI %".to_owned()
    } else {
        format!(
            "{} ({})",
            td_string!(locale, roi),
            td_string!(locale, grid_filter_max)
        )
    };
    let last_sold_label = if is_en {
        "Last sold"
    } else {
        td_string!(locale, market_last_sold)
    };
    let prices_field_label = if is_en {
        "Prices"
    } else {
        td_string!(locale, vendor_resale_filter_prices_label)
    };
    let crystals_label = if is_en {
        "Crystals"
    } else {
        td_string!(locale, job_set_detail_materials_crystals)
    };
    let subcrafts_label = if is_en {
        "Subcrafts"
    } else {
        td_string!(locale, recipe_analyzer_filter_subcrafts_label)
    };
    let exclude_label = if is_en {
        "Exclude"
    } else {
        td_string!(locale, toolbar_pill_off)
    };
    let include_label = if is_en {
        "Include"
    } else {
        td_string!(locale, toolbar_pill_on)
    };
    let min_level_label = if is_en {
        "Min level".to_owned()
    } else {
        format!(
            "{} ({})",
            td_string!(locale, level),
            td_string!(locale, grid_filter_min)
        )
    };
    let max_level_label = if is_en {
        "Max level".to_owned()
    } else {
        format!(
            "{} ({})",
            td_string!(locale, level),
            td_string!(locale, grid_filter_max)
        )
    };
    let show_flagged_label = if is_en {
        "Include flagged prices"
    } else {
        td_string!(locale, analyzer_show_suspicious)
    };
    let ing_cost_label = if is_en {
        "Ingredient cost"
    } else {
        td_string!(locale, recipe_analyzer_cost_basis_label)
    };
    let sell_price_label = if is_en {
        "Sell price"
    } else {
        td_string!(locale, recipe_analyzer_revenue_label)
    };
    let sale_est_label = if is_en {
        "Sale estimate"
    } else {
        td_string!(locale, recipe_analyzer_sell_scope_label)
    };
    let home_world_opt = if is_en {
        "Home world"
    } else {
        td_string!(locale, analyzer_scope_world)
    };
    let sale_window_label = if is_en {
        "Sale window"
    } else {
        td_string!(locale, trends_window_label)
    };
    let last_sold_within_label = if is_en {
        "Last sold within"
    } else {
        td_string!(locale, analyzer_last_sold_within)
    };
    let ingredients_label = if is_en {
        "Ingredients"
    } else {
        td_string!(locale, recipe_breakdown_ingredients)
    };
    let cheapest_opt = if is_en {
        "Cheapest"
    } else {
        td_string!(locale, lists_workspace_any)
    };
    let require_hq_opt = if is_en {
        "Require HQ"
    } else {
        td_string!(locale, recipe_analyzer_filter_require_hq_label)
    };
    let sold_in_window_label = if is_en {
        "Sold in window"
    } else {
        td_string!(locale, recipe_analyzer_filter_sold_label)
    };
    let outliers_label = if is_en {
        "Filter sales outliers"
    } else {
        td_string!(locale, filter_outliers)
    };
    let ignore_levels_label = if is_en {
        "Ignore saved levels"
    } else {
        td_string!(locale, crafter_levels_title)
    };
    let include_partial_label = if is_en {
        "Include partial estimates"
    } else {
        td_string!(locale, lists_estimate_incomplete)
    };
    let recipe_model_note = if is_en {
        "Prices are per unit. Missing ingredient sales use listings. Sales/day uses the 7-day rate or recent sales with outliers filtered. Recipes without sales in the selected window show costs only. Set a profit or return minimum to hide them. Partial estimates skip materials with unknown prices."
    } else {
        td_string!(locale, recipe_analyzer_calc_details)
    };
    let presets_title = if is_en {
        "Presets"
    } else {
        td_string!(locale, grid_view_recommended)
    };
    let close_label = if is_en {
        "Close"
    } else {
        td_string!(locale, grid_close)
    };
    let presets_aria = if is_en {
        "Analyzer presets"
    } else {
        td_string!(locale, grid_view_recommended)
    };
    let applied_filters_aria = if is_en {
        "Applied filters"
    } else {
        td_string!(locale, analyzer_add_filter)
    };
    let remove_filter_prefix = if is_en {
        "Remove filter"
    } else {
        td_string!(locale, aria_remove_filter)
    };
    let col_filter_summary = if is_en {
        if research {
            "Filter by column · Market data".to_owned()
        } else {
            "Filter by column".to_owned()
        }
    } else if research {
        format!(
            "{} · {}",
            td_string!(locale, grid_query_filter),
            td_string!(locale, analyzer_picker_group_market)
        )
    } else {
        td_string!(locale, grid_query_filter).to_owned()
    };
    let add_market_filters_link = if is_en {
        "Add sales and listings filters"
    } else {
        td_string!(locale, market_picker_group_history)
    };
    let col_filter_note = if is_en {
        "Filters apply to all results and exports, including hidden columns. Leave a range end blank for no limit. Use 1.5k for 1,500."
    } else {
        td_string!(locale, grid_query_partial)
    };
    let applied_col_filters_aria = if is_en {
        "Applied column filters"
    } else {
        td_string!(locale, grid_query_filter)
    };
    let on_hand_btn = if is_en {
        "On hand"
    } else {
        td_string!(locale, craft_step_on_hand)
    };
    let market_only_link = if is_en {
        "Use market prices only"
    } else {
        td_string!(locale, market_price)
    };
    let apply_stock_link = if is_en {
        "Apply on-hand items"
    } else {
        td_string!(locale, recipe_analyzer_filter_use_on_hand_label)
    };
    let stock_note = if use_stock {
        if is_en {
            "Waiting for on-hand quantities from this browser."
        } else {
            td_string!(locale, loading)
        }
    } else if is_en {
        "On-hand items excluded."
    } else {
        td_string!(locale, on_hand_heading)
    };
    let stock_noscript = if is_en {
        "Enable JavaScript to use inventory, or choose market prices only."
    } else {
        td_string!(locale, tooltip_use_on_hand)
    };
    let settings_label = if is_en {
        "Settings"
    } else {
        td_string!(locale, settings)
    };

    let cx = &Cx::new();
    let content = view! {
        <section id="tc-analysis">
            <div class="tc-title">
                <div><h1>(title)<i>" · "</i><span>(name)</span></h1><p class="tc-deck">(choose::purpose_in(locale, tool))</p></div>
                if tool=="flip-finder" {
                    <nav aria-label=(if is_en {"Trade scan"} else {title}) class="tc-tabs tc-flip-modes">
                        <a (crate::topcoat::intent(cx, if all_trades {flips::quick_link(q,path_world)}else{q.url(&[])})) aria-current=((!all_trades).to_string()) title=(quick_title)>(if is_en {"Quick picks"} else {td_string!(locale, grid_view_recommended)})</a>
                        <a (crate::topcoat::intent(cx, &all_link)) aria-current=(all_trades.to_string()) title=(all_title)>(if is_en {"All trades"} else {td_string!(locale, grid_view_unrestricted)})</a>
                    </nav>
                }
                <button type="button" class="tc-view-button tc-saved-views" aria-haspopup="dialog" hidden="hidden">(saved_views_label)</button>
            </div>
            <div class="tc-tool-bar">
                analysis_tabs(locale:locale,tool:tool,world:Some(name),q:q)
            </div>
            if let Some(notice) = classic_notice {
                <p class="tc-dim" id="tc-classic-changes">(notice)</p>
            }
            // What to look for and where stay in view. Everything else is behind
            // two buttons, in the same form, so any of them submits all of it.
            <form id="tc-filters" action=(format!("/{tool}")) method="get" data-tc-browse="true" class="tc-bar">
                if let Some(code) = explicit_lang {<input type="hidden" name="lang" value=(code)>}
                if !q.get("col-widths").is_empty(){<input type="hidden" name="col-widths" value=(q.get("col-widths"))>}
                if research {<input type="hidden" name="research" value="1">}
                if !recipe && !all_trades && !signals::supports(tool) && tool!="trends" && !q.get("window").is_empty() {<input type="hidden" name="window" value=(q.get("window"))>}
                if use_stock{<input type="hidden" name="on-hand" value="1">}
                if !q.get("gf").is_empty(){<input type="hidden" name="gf" value=(q.get("gf"))>}
                if !q.get("metrics").is_empty() {<input type="hidden" name="metrics" value=(q.get("metrics"))>}
                if all_trades {<input type="hidden" name="scan" value="all">}
                <label class="tc-item-filter"><span class="tc-sr">(item_label)</span><input type="search" name="q" value=(q.get("q")) maxlength="80" placeholder=(td_string!(locale, topcoat_find_item)) autocomplete="off" enterkeyhint="search"></label>
                <div class="tc-bar-fields">
                if all_trades {flip_source(locale:locale,q:q,worlds:&site.state.world_helper,name:name,blocked:blocked_source)}
                <label class="tc-pill"><span>(world_field_label)</span><select name="world" data-place="true" autocomplete="off" required="required">
                    world_options(site:site,selected:name)
                </select></label>
                if tool=="scrip-sources" {
                    <label class="tc-pill"><span>(scrip_field_label)</span><select name="scrip">
                        <option value="">(all_scrips_label)</option>
                        for &(key, _) in SCRIPS {
                            <option value=(key) selected=(q.get("scrip")==key)>(scrip_label_in(locale, key).unwrap_or(key))</option>
                        }
                    </select></label>
                }
                if job_filter{
                    <label class="tc-pill"><span>(job_field_label)</span><select name="job">
                        <option value="">(all_jobs_label)</option>
                        for job in ["CRP","BSM","ARM","GSM","LTW","WVR","ALC","CUL"]{<option value=(job) selected=(job_code==Some(job))>(crafter_job_abbr_in(site.data, job))</option>}
                    </select></label>
                }
                if job_filter || quote_filter {
                    <label class="tc-pill"><span>(buy_field_label)</span><select name="buy">
                        for (key,label) in [("datacenter",scope_dc), ("world",scope_world), ("region",scope_region)] {
                            <option value=(key) selected=(q.get("buy")==key || (quote_filter && q.get("buy").is_empty() && key=="world"))>(label)</option>
                        }
                        if !partners.is_empty(){
                            <option value="connected" selected=(q.get("buy")=="connected")>(&connected_label)</option>
                        }
                    </select></label>
                    if tool=="leve-analyzer" {
                        <label class="tc-pill"><span>(quality_field_label)</span><select name="hq">
                            <option value="0">(nq_label)</option>
                            <option value="1" selected=(q.get("hq")=="1")>(&leve_hq_label)</option>
                            <option value="any" selected=(q.get("hq")=="any")>(leve_any_label)</option>
                        </select></label>
                    }
                }
                if matches!(tool, "vendor-sell"|"flip-finder"|"trends"){
                    <label class="tc-pill"><span>(quality_field_label)</span><select name="quality">
                        for (key,label) in [("",any_label), ("nq",nq_label), ("hq",hq_label)] {
                            <option value=(key) selected=(q.get("quality")==key)>(label)</option>
                        }
                    </select></label>
                }
                if tool=="trends" {
                    <label class="tc-pill"><span>(period_label)</span><select name="window">
                        for days in ["7","30","90"] {
                            let day_opt = if is_en {
                                format!("{days} days")
                            } else {
                                td_string!(locale, market_history_interval_days, value = days)
                            };
                            <option value=(days) selected=(q.get("window")==days || q.get("window").is_empty() && days=="30")>(day_opt)</option>
                        }
                    </select></label>
                }
                <details id="tc-limits" class="tc-panel" name="tc-panel">
                    <summary>(td_string!(locale, topcoat_filters)) if narrowed>0{<b class="tc-count">(narrowed)<span class="tc-sr">" "(td_string!(locale, topcoat_filters_applied))</span></b>}</summary>
                    <div class="tc-panel-body">
                        <div class="tc-controls">
                            if !matches!(tool,"trends"|"scrip-sources") {
                                <label>(min_profit_label)<input type="number" name="profit" value=(if (tool=="vendor-resale" || quote_filter) && !q.0.contains_key("profit"){"1"}else{q.get("profit")}) min="-2147483648" max="2147483647" placeholder=(if quote_filter || tool=="vendor-resale"{any_label}else{gil_placeholder})></label>
                            }
                            if buy_filter || quote_filter || all_trades {<label>(min_roi_label)<input type="number" name="roi" min="0" max="2147483647" value=(q.get("roi")) placeholder=(any_label)></label>}
                            if tool=="flip-finder"{
                                <label>(&max_roi_label)<input type="number" name="max-roi" min="0" step="any" value=(q.get("max-roi")) placeholder=(any_label)></label>
                            }
                            if all_trades {flip_buy(locale:locale,q:q)}
                            if !matches!(tool,"trends"|"venture-analyzer") {
                                <label>(max_cost_label)<input type="number" name="max-cost" min="0" max="4294967295" value=(q.get("max-cost")) placeholder=(gil_placeholder)></label>
                            }
                            if buy_filter || tool=="flip-finder" {
                                <label>(min_sales_label)<input type="number" name="sales" min="0" max=(if tool=="flip-finder" && !all_trades {"255"}else{"4294967295"}) value=(q.get("sales")) placeholder=(any_label)></label>
                            }
                            if velocity {
                                <label>(min_vel_label)<input type="number" name="vel" min="0" step="any" value=(q.get("vel")) placeholder=(any_label)></label>
                            }
                            if tool=="flip-finder" && !all_trades {
                                <label>(last_sold_label)<select name="sold">
                                    for (key, en_label) in [("", "Any time"), ("Day","Past day"), ("Week","Past week"), ("Month","Past month")] {
                                        let sold_opt = if is_en {
                                            en_label.to_owned()
                                        } else if key.is_empty() {
                                            any_label.to_owned()
                                        } else {
                                            sold_bucket_in(locale, key)
                                        };
                                        <option value=(key) selected=(q.get("sold")==key)>(sold_opt)</option>
                                    }
                                </select></label>
                            }
                            if recipe {
                                <label>(last_sold_within_label)<input name="last-sold" maxlength="48" value=(q.get("last-sold")) placeholder="7d, 12h" pattern=(DURATION) title=(td_string!(locale, topcoat_duration_hint))></label>
                            }
                            if all_trades {flip_limits(locale:locale,q:q)}
                            if all_trades || matches!(tool,"vendor-sell"|"vendor-resale"|"trends"){category_control(locale:locale,q:q)}
                            if tool=="scrip-sources" {
                                <label>(prices_field_label)<select name="prices">
                                    <option value="mixed">(if is_en {"Listings + NPCs"} else {td_string!(locale, vendor_resale_filter_prices_label)})</option>
                                    <option value="listings" selected=(q.get("prices")=="listings")>(if is_en {"Listings only"} else {td_string!(locale, market_picker_group_listings)})</option>
                                </select></label>
                            }
                            if levels_filter {
                                for (key,label) in [("min-level",min_level_label.as_str()),("max-level",max_level_label.as_str())] {
                                    <label>(label)<input type="number" name=(key) min="1" max="127" value=(q.get(key)) placeholder=(any_label)></label>
                                }
                            }
                            if tool=="venture-analyzer" {
                                <fieldset class="tc-jobs">
                                    <legend>(if is_en {"Retainer jobs"} else {td_string!(locale, venture_analyzer_filter_by_job)})</legend>
                                    for &(key, _) in VENTURE_JOBS {
                                        <label><input type="checkbox" name="retainer-job" value=(key) checked=(q.get("retainer-job").split(',').any(|job|job==key))>(venture_job_label_in(locale, site.data, key))</label>
                                    }
                                </fieldset>
                            }
                            if q.get("buy")=="connected"{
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
                            if recipe {
                                <label class="tc-toggle"><input type="checkbox" name="sold-only" value="1" checked=(q.get("sold-only")=="1")>(sold_in_window_label)</label>
                            }
                            if velocity && !matches!(tool,"fc-crafting-analyzer"|"leve-analyzer") {<label class="tc-toggle"><input type="checkbox" name="suspicious" value="1" checked=(q.get("suspicious")=="1")>(show_flagged_label)</label>}
                            if !sort_choices.is_empty(){
                                <div class="tc-panel-sort">
                                    <label>(td_string!(locale, topcoat_sort_by))<select name="rank">
                                        for &(k,v) in &sort_choices {<option value=(k) selected=(q.get("rank")==k)>(v)</option>}
                                        <optgroup label=(more_columns_label)>
                                            for col in &schema {
                                                if !sort_choices.iter().any(|(id,_)|*id==col.key) {
                                                    <option value=(col.key) selected=(active_rank(tool,q)==col.key)>(col.label)</option>
                                                }
                                            }
                                        </optgroup>
                                    </select></label>
                                    <label>(td_string!(locale, topcoat_sort_order))<select name="dir">
                                        <option value="">(order_default)</option>
                                        <option value="desc" selected=(q.get("dir")=="desc")>(order_desc)</option>
                                        <option value="asc" selected=(q.get("dir")=="asc")>(order_asc)</option>
                                    </select></label>
                                </div>
                            }
                        </div>
                        panel_actions(locale:locale,clear:clear.as_deref(),columns:true)
                    </div>
                </details>
                if all_trades {flip_controls(locale:locale,q:q,name:name,state:site.state)}
                if signals::supports(tool) {
                    price_controls(locale:locale,q:q,tool:tool)
                }
                if recipe {
                    <details id="tc-model" class="tc-panel" name="tc-panel">
                        <summary title=(recipe_summary_in(locale,q))>(td_string!(locale, topcoat_pricing))<span class="tc-panel-hint">(recipe_summary_in(locale,q))</span></summary>
                        <div class="tc-panel-body">
                            <div class="tc-controls">
                                for (key,label) in [("cost-basis",ing_cost_label), ("revenue",sell_price_label)] {
                                    <label>(label)<select name=(key)>
                                        for &(value, _) in recipes::SIGNALS {
                                            <option value=(value) selected=(q.get(key)==value)>(recipes::signal_label_in(locale, value))</option>
                                        }
                                    </select></label>
                                }
                                <label>(sale_est_label)<select name="sell-scope">
                                    for (key,label) in [("world",home_world_opt), ("datacenter",scope_dc), ("region",scope_region)] {
                                        <option value=(key) selected=(q.get("sell-scope")==key)>(label)</option>
                                    }
                                </select></label>
                                <label>(sale_window_label)<select name="window">
                                    for days in ["1","7","30","90"] {
                                        let day_opt = if is_en {
                                            format!("{days}{}", if days == "1" { " day" } else { " days" })
                                        } else {
                                            td_string!(locale, market_history_interval_days, value = days)
                                        };
                                        <option value=(days) selected=(q.get("window")==days || q.get("window").is_empty() && days=="7")>(day_opt)</option>
                                    }
                                </select></label>
                                <label>(ingredients_label)<select name="hq">
                                    <option value="0">(cheapest_opt)</option><option value="1" selected=(q.get("hq")=="1")>(require_hq_opt)</option>
                                </select></label>
                                for (key,label) in [("subcrafts",subcrafts_label),("crystals",crystals_label)] {
                                    <label>(label)<select name=(key)>
                                        <option value="0">(exclude_label)</option><option value="1" selected=(q.get(key)=="1")>(include_label)</option>
                                    </select></label>
                                }
                                for (key,label) in [("outliers",outliers_label),("all-levels",ignore_levels_label),("partial",include_partial_label)] {
                                    <label class="tc-toggle"><input type="checkbox" name=(key) value="1" checked=(q.get(key)=="1")>(label)</label>
                                }
                            </div>
                            <p>(recipe_model_note)</p>
                            panel_actions(locale:locale,clear:None,columns:false)
                        </div>
                    </details>
                }
                <button type="button" class="tc-starting-views" popovertarget="tc-presets" aria-haspopup="dialog">(presets_btn)</button>
                <button type="submit" class="tc-bar-go">(apply_btn)</button>
                </div>
            </form>
            <div id="tc-presets" popover="auto" role="dialog" aria-labelledby="tc-presets-title">
                <div class="tc-title">
                    <h2 id="tc-presets-title">(presets_title)</h2>
                    <button type="button" class="tc-view-button" popovertarget="tc-presets" popovertargetaction="hide">(close_label)</button>
                </div>
                if is_en {
                    <p class="tc-dim">"Replace the current filters and columns on "(name)". Saved views stay unchanged."</p>
                }
                <nav aria-label=(presets_aria)>
                    for preset in presets{
                        let preset_href = match explicit_lang {
                            Some(code) if preset.query.contains('?') => format!("/{tool}/{name}{}&lang={code}", preset.query),
                            Some(code) => format!("/{tool}/{name}{}?lang={code}", preset.query),
                            None => format!("/{tool}/{name}{}", preset.query),
                        };
                        <a (crate::topcoat::intent(cx, preset_href))>
                            (&preset.label)<small>(&preset.description)</small>
                        </a>
                    }
                </nav>
                <a class="tc-reset" (crate::topcoat::intent(cx, &reset))>(td_string!(locale, topcoat_reset_view))</a>
            </div>
            if narrowed>0 {
                <div class="tc-applied">
                    if !limits.is_empty(){
                        <div class="tc-applied-limits" role="group" aria-label=(applied_filters_aria)>
                            for (key,label) in &limits {
                                <a data-limit=(*key) (crate::topcoat::intent(cx, q.url(&[(key,""),("page","1"),("item","")]))) aria-label=(format!("{remove_filter_prefix} {label}"))>(label)<span aria-hidden="true">"×"</span></a>
                            }
                        </div>
                    }
                    if !chips.is_empty(){
                        <div class="tc-links tc-rule-chips" role="group" aria-label=(applied_col_filters_aria)>
                            for (label,href) in chips{
                                <a class="tc-view-button" (crate::topcoat::intent(cx, href)) aria-label=(format!("{remove_filter_prefix} {label}"))>(label)" ×"</a>
                            }
                        </div>
                    }
                    if narrowed>1 {
                        <a class="tc-clear-all" (crate::topcoat::intent(cx, clear.as_deref().unwrap_or_default()))>(td_string!(locale, topcoat_clear_all))</a>
                    }
                </div>
            }
            <details id="tc-column-filters" open=(problem.is_some())>
                <summary>(&col_filter_summary)</summary>
                rule_form_in(locale:locale,q:q,rules:&applied.raw,original:&site.query,specs:&specs,days:(research && tool!="trends").then_some(window_days),invalid:problem.is_some())
                if let Some(why)=problem{<p class="tc-note" role="alert">(why)</p>}
                if !research { <a (crate::topcoat::intent(cx, format!("{}#tc-column-filters",q.url(&[("research","1")]))))>(add_market_filters_link)</a> }
                <p class="tc-dim">(col_filter_note)</p>
            </details>
            if stock_tool {
                <div id="tc-stock-scan" data-enabled=(use_stock.to_string()) data-endpoint=(&stock_url) class="tc-stock-controls tc-controls">
                    <button type="button" data-stock-open="true" hidden="hidden">(on_hand_btn)</button>
                    if use_stock {
                        <a href=(&normal_url)>(market_only_link)</a>
                    }else{
                        <a hidden="hidden" data-stock-start="true" href=(q.url(&[("on-hand","1"),("page","")]))>(apply_stock_link)</a>
                    }
                    <span class="tc-dim" id="tc-stock-note" role="status">(stock_note)</span>
                </div>
                if use_stock{
                    <div id="tc-stock-results">
                        <noscript>(stock_noscript)</noscript>
                    </div>
                }
            }
            if blocked_source {
                <section id="tc-results" data-tool=(tool) data-page="1">
                    <p class="tc-note" role="status">
                        if is_en {
                            "You can’t buy on "(q.get("source"))" with the current selling world and region settings. Choose another source or change Pricing. "
                        } else {
                            (q.get("source"))" · "(td_string!(locale, list_item_row_unavailable_on_market))" · "
                        }
                        <a (crate::topcoat::intent(cx, q.url(&[("source",""),("page","")])))>(if is_en {"Clear buy filter"} else {td_string!(locale, cart_clear_filters)})</a>
                    </p>
                </section>
            }
            if recipe && custom_levels {
                if is_en {
                    <p class="tc-dim">"Using your saved crafter levels. Change them in "<a href="/settings">(settings_label)</a>" or override them in Pricing."</p>
                } else {
                    <p class="tc-dim">(td_string!(locale, recipe_analyzer_assumption_crafter_levels))" · "<a href="/settings">(settings_label)</a></p>
                }
            }
            if tool=="fc-crafting-analyzer" {
                if q.get("partial")=="1" {
                    <p role="status" class="tc-notice">(if is_en {"Partial estimates skip unpriced materials. Their profit and return can be too high."} else {td_string!(locale, scrip_sources_coverage_hint)})</p>
                }else{<p class="tc-dim">(if is_en {"Fully priced projects · Local market and vendors · Before tax"} else {td_string!(locale, fc_crafting_calc_details)})</p>}
            }
            if tool=="vendor-sell" {<p class="tc-dim">(if is_en {"Includes 5% purchase tax. Enter a negative minimum to include losses."} else {td_string!(locale, vendor_sell_calc_details)})</p>}
        </section>
    }.single().await.ok()?.render(cx);
    let page_desc = if is_en {
        format!("Compare {title} opportunities for {name} with current FFXIV market data.")
    } else {
        format!("{title} ({name}) · {}", choose::purpose_in(locale, tool))
    };
    let mut page = site.page(format!("{title} {name}"), page_desc, content);
    page.styles = &["grid", "fields"];
    page.classic_href.clone_from(&full);
    if use_stock || blocked_source {
        // Wait for browser stock or an eligible buy source before ranking.
        return Some(page);
    }
    let market = name.to_owned();
    let state = site.state.clone();
    let api = site.api.clone();
    page.deferred = Some(
        async move {
            let view = query.clone();
            let ready = async {
                let ranked = ranked::shared(&state, &view, tool, &market, levels, locale).await?;
                let key = format!("{}|{}", ranked.id, view.url(&[]));
                VIEWS
                    .get(key, move || async move {
                        let html =
                            results(&state, &api, &view, tool, &market, &ranked, locale).await?;
                        let cost = html.len();
                        Some((html, cost))
                    })
                    .await
            };
            match ready.await {
                Some(html) => html.as_ref().clone(),
                None => unavailable_in(locale, tool, &query, &full).await,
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
    let region = crate::web::country_code_decoder::Region::from_headers(headers)
        .unwrap_or(crate::web::country_code_decoder::Region::NorthAmerica);
    let locale = i18n::resolve_locale(&q, headers, region.as_ref());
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
    let window = ResultWindow::Board;
    let html = async {
        let ranked = rank(state, &q, tool, &name.name, window, pricing, locale).await?;
        results(state, api, &q, tool, &name.name, &ranked, locale).await
    };
    match html.await {
        Some(html) => Some(html),
        None => Some(unavailable_in(locale, tool, &q, &advanced::url(tool, &name.name, &q)).await),
    }
}

/// One page of a ranking in one layout. On-hand quantities never enter it.
static VIEWS: LazyLock<Shelf<String>> = LazyLock::new(|| ranked::prints(16 * 1024 * 1024));

/// Never stored, so Retry asks again.
async fn unavailable_in(locale: Locale, tool: &str, q: &Query, full: &str) -> String {
    let is_en = locale == Locale::en;
    let message = if is_en {
        if tool == "flip-finder" {
            "Trade checks are unavailable. Unverified deals are hidden."
        } else {
            "We couldn’t calculate results for this market and these filters."
        }
    } else {
        td_string!(locale, analyzer_failed_to_load)
    };
    let retry_label = if is_en {
        "Retry"
    } else {
        td_string!(locale, connected_regions_retry)
    };
    let classic_label = if is_en {
        "Open the advanced table"
    } else {
        td_string!(locale, labs_topcoat_return)
    };
    let render = async {
        Some(markup! {
            <section id="tc-results" data-tool=(tool) data-page="1">
                <p class="tc-note" role="status">
                    (message)
                    " "<a href=(q.url(&[]))>(retry_label)</a>" · "<a href=(full)>(classic_label)</a>
                </p>
            </section>
        })
    };
    render.await.unwrap_or_else(|| {
        if is_en {
            "<p>Unable to load results. Try the advanced table.</p>".into()
        } else {
            format!("<p>{}</p>", td_string!(locale, analyzer_failed_to_load))
        }
    })
}

#[cfg(test)]
fn results_note(tool: &str, q: &Query) -> String {
    results_note_in(Locale::en, tool, q)
}

fn gathered_note_in(locale: Locale) -> &'static str {
    [
        "Gathered at maximum collectability. No crafting cost.",
        "収集価値が最高の採集品です。製作費用はかかりません。",
        "Gesammelt mit maximalem Sammlerwert. Keine Herstellungskosten.",
        "Objet récolté à la valeur de collection maximale. Aucun coût de fabrication.",
        "채집한 소장품의 최대 소장 가치를 기준으로 합니다. 제작 비용은 없습니다.",
        "按最高收藏价值计算采集品奖励，无制作成本。",
        "按最高收藏價值計算採集品獎勵，無製作成本。",
    ][i18n::locale_index(locale)]
}

fn scrip_note_in(locale: Locale, q: &Query) -> String {
    if q.get("scrip").ends_with("Gatherers") {
        return gathered_note_in(locale).to_owned();
    }
    let mut note = match (locale, q.get("partial") == "1") {
        (Locale::en, true) => "Maximum collectability · Partial estimates exclude missing prices",
        (Locale::en, false) => "Maximum collectability · Fully priced crafts and gathered items",
        (_, true) => td_string!(locale, scrip_sources_coverage_hint),
        (_, false) => td_string!(locale, scrip_sources_context),
    }
    .to_owned();
    if q.get("buy") == "connected" {
        note.push_str(" · ");
        note.push_str(
            [
                "Plan craft checks your home region only",
                "製作プランの対象はホームワールドのリージョンのみです。",
                "Der Herstellungsplan berücksichtigt nur deine Heimatregion.",
                "Le plan de fabrication se limite à votre région d’origine.",
                "제작 계획에는 홈 월드가 속한 지역만 포함됩니다.",
                "制作计划仅查询本服所在地区。",
                "製作計畫僅查詢本服所在地區。",
            ][i18n::locale_index(locale)],
        );
    }
    note
}

fn results_note_in(locale: Locale, tool: &str, q: &Query) -> String {
    if tool == "scrip-sources" {
        return scrip_note_in(locale, q);
    }
    if locale != Locale::en {
        return match tool {
            "flip-finder" if flips::full(q) && q.get("tax") == "0" => {
                td_string!(locale, analyzer_pre_tax).to_owned()
            }
            "flip-finder" => td_string!(locale, flip_finder_tool_context).to_owned(),
            "leve-analyzer" => {
                td_string!(locale, leve_analyzer_assumption_expected_value).to_owned()
            }
            "recipe-analyzer" => td_string!(locale, recipe_analyzer_profit_sub).to_owned(),
            "trends" => td_string!(locale, trends_tool_context).to_owned(),
            _ => td_string!(locale, item_view_item_details).to_owned(),
        };
    }
    match tool {
        "flip-finder" if flips::full(q) && q.get("tax") == "0" => "All trades · before tax",
        "flip-finder" if flips::full(q) => "All trades · profit includes 5% tax",
        "flip-finder" => "Up to 200 verified trades · profit includes 5% tax",
        "leve-analyzer" => "¹ Includes estimated item rewards",
        "recipe-analyzer" if q.get("hq") == "1" => "Per unit · HQ ingredients · 5% sale tax",
        "recipe-analyzer" => "Per unit · cheaper ingredients · 5% sale tax",
        "trends" => "Top 500 items · hourly prices over 24h · % compares today’s listing to volume-weighted average price",
        _ => "Select a row to inspect the calculation",
    }.to_owned()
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
    ranked: &Ranked,
    locale: Locale,
) -> Option<String> {
    let is_en = locale == Locale::en;
    let data = i18n::data_for_locale(locale);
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
    let t = ranked.page(q, requested, target)?;
    let heat_html = if tool == "trends" {
        super::home::heat_band_html(api, name).await
    } else {
        String::new()
    };
    let position = t.revealed;
    let number = position.map_or(requested, |index| index / SIZE + 1);
    let prices_in = signals::market_name(state, name, signals::market_scope(q, tool))?;
    let board = board::address(&t, tool, name, q);
    let history = if !t.subjects.is_empty() && t.columns.iter().any(|c| traces::is_chart(c.key)) {
        let subjects = t.subjects.iter().flatten().copied().collect::<Vec<_>>();
        let cols = t
            .columns
            .iter()
            .map(|c| (c.key, c.label))
            .collect::<Vec<_>>();
        traces::History::load_in(locale, state, api, prices_in, &cols, &subjects).await
    } else {
        traces::History::default()
    };
    let rank = active_rank(tool, q);
    let asc = ascending(rank, q);
    let widths = legacy::widths(q, &t.columns);
    let form_widths = column_controls::packed_widths(&widths);
    let pinned = column_controls::pinned_width(&widths);
    let research = market::expanded(q);
    let total_fmt = i18n::gil_in(locale, t.total as u64);
    let matches_heading = if is_en {
        format!(
            "{total_fmt}{}",
            if t.total == 1 { " match" } else { " matches" }
        )
    } else {
        match tool {
            "recipe-analyzer" => {
                td_string!(locale, recipe_analyzer_result_count, n = total_fmt.as_str())
            }
            "fc-crafting-analyzer" => {
                td_string!(locale, fc_crafting_result_count, n = total_fmt.as_str())
            }
            "leve-analyzer" => {
                td_string!(locale, leve_analyzer_result_count, n = total_fmt.as_str())
            }
            "venture-analyzer" => td_string!(
                locale,
                venture_analyzer_result_count,
                n = total_fmt.as_str()
            ),
            "vendor-sell" => td_string!(locale, vendor_sell_result_count, n = total_fmt.as_str()),
            "scrip-sources" => {
                td_string!(locale, scrip_sources_results_count, n = total_fmt.as_str())
            }
            "trends" => td_string!(locale, trends_summary_results_count, n = total_fmt.as_str()),
            _ => td_string!(locale, vendor_resale_results_count, n = total_fmt.as_str()),
        }
    };
    let market_toggle_label = if is_en {
        if research {
            "Market data ×".to_owned()
        } else {
            "+ Market data".to_owned()
        }
    } else if research {
        format!("{} ×", td_string!(locale, analyzer_picker_group_market))
    } else {
        format!("+ {}", td_string!(locale, analyzer_picker_group_market))
    };
    let market_toggle_aria = if is_en {
        if research {
            "Remove market data, ranking and filters"
        } else {
            "Add market data"
        }
    } else {
        td_string!(locale, analyzer_picker_group_market)
    };
    let market_toggle_title = if is_en {
        if research {
            "Remove market columns, ranking and filters"
        } else {
            "Add median sale price, price check and a 7-day trend"
        }
    } else {
        td_string!(locale, analyzer_picker_group_market)
    };
    let export_all_label = if is_en {
        "Export all"
    } else {
        td_string!(locale, guest_workspace_export)
    };
    let export_all_aria = if is_en {
        "Export all matching rows as a fresh CSV"
    } else {
        td_string!(locale, guest_workspace_export)
    };
    let export_all_title = if is_en {
        "Refresh all matching rows and download a CSV"
    } else {
        td_string!(locale, guest_workspace_export)
    };
    let item_col_label = if is_en {
        "Item"
    } else {
        td_string!(locale, item)
    };
    let details_col_label = if is_en {
        "Details"
    } else {
        td_string!(locale, gil_col_details)
    };
    let default_market_verb = if is_en {
        "Market"
    } else {
        td_string!(locale, analyzer_picker_group_market)
    };
    let inspect_label = if is_en {
        "Inspect"
    } else {
        td_string!(locale, item_view_item_details)
    };
    let inspect_title = if is_en {
        "View calculation and compare results"
    } else {
        td_string!(locale, item_view_item_details)
    };
    let close_label = if is_en {
        "Close"
    } else {
        td_string!(locale, grid_close)
    };
    let pager_label = if is_en {
        "Analyzer pages"
    } else {
        tool_title_in(locale, tool)
    };
    let scope_window = if is_en {
        format!("{}d", market::days(q, tool))
    } else {
        td_string!(locale, market_window_days, days = market::days(q, tool))
    };
    let compare_headers = if is_en {
        ["Metric", "Pinned", "Selected", "Change"]
    } else {
        [
            td_string!(locale, item_view_item_details),
            td_string!(locale, topcoat_pinned_result),
            td_string!(locale, analyzer_columns_window_selected),
            td_string!(locale, trends_col_pct_change),
        ]
    };

    let reverse = q.url(&[("dir", if asc { "desc" } else { "asc" }), ("page", "")]);
    let mut heads = vec![Heading {
        key: "item",
        label: item_col_label,
        link: Some(if rank == "item" {
            reverse.clone()
        } else {
            q.url(&[("rank", "item"), ("dir", "asc"), ("page", "")])
        }),
        ascending: (rank == "item").then_some(asc),
        title: None,
    }];
    heads.extend(t.columns.iter().map(|col| {
        let ranked = !col.is_chart() && rank == col.key;
        let (link, title) = if col.is_chart() {
            let title = if is_en {
                "History for visible rows"
            } else {
                col.label
            };
            (None, title.to_owned())
        } else if ranked {
            let title = if is_en {
                "Reverse ranking"
            } else if asc {
                td_string!(locale, grid_query_descending)
            } else {
                td_string!(locale, grid_query_ascending)
            };
            (Some(reverse.clone()), title.to_owned())
        } else {
            let title = if is_en {
                format!("Rank all matches by {}", col.label)
            } else {
                td_string!(locale, cart_sort_column, column = col.label)
            };
            let link = q.url(&[("rank", col.key), ("dir", ""), ("page", "")]);
            (Some(link), title)
        };
        Heading {
            key: col.key,
            label: col.label,
            link,
            ascending: ranked.then_some(asc),
            title: Some(title),
        }
    }));

    let headline = headline(&t.columns);
    let lead = t
        .columns
        .iter()
        .find(|c| c.key == rank && !c.is_chart())
        .map(|c| c.key)
        .or(headline);
    let own_columns = !q.get("metrics").is_empty();
    let explain_flips = tool == "flip-finder"
        && flips::full(q)
        && std::iter::once(rank)
            .chain(t.columns.iter().map(|c| c.key))
            .any(|key| matches!(key, "best" | "market-alive" | "at_list" | "competing"));
    let cx = &Cx::new();
    let html = view! {
        <section id="tc-results" data-tool=(tool) data-page=(number) data-board=(board)>
            if !heat_html.is_empty() { (::topcoat::view::Unescaped::new_unchecked(heat_html)) }
            <div class="tc-title">
                <h2>(&matches_heading)</h2>
                if t.total > 0 {
                    // In a row beside the count, or behind one button on a phone.
                    <button type="button" class="tc-view-button tc-view-options" popovertarget="tc-view-options" aria-haspopup="dialog">(if is_en {"Table"} else {td_string!(locale, topcoat_table_options)})</button>
                    <div class="tc-exports" id="tc-view-options" popover="auto" role="group" aria-label=(td_string!(locale, topcoat_table_options))>
                                                <a class="tc-view-button tc-market-fields" data-active=(research.to_string()) (crate::topcoat::intent(cx, market::toggle(q,&t.columns))) aria-label=(market_toggle_aria) title=(market_toggle_title)>
                            (&market_toggle_label)
                        </a>
                        if tool=="flip-finder" {
                            <button type="button" id="tc-live-flips" class="tc-view-button" hidden="hidden" aria-pressed="false" data-world=(name) data-tax=(q.get("tax"))
                                title=(["Follow buy and home prices for visible rows. Ranking and exports keep their original prices.","表示中の購入価格とホームの価格を追跡します。順位と出力は変わりません。","Live-Preise für sichtbare Zeilen. Rangfolge und Export bleiben unverändert.","Prix en direct pour les lignes visibles. Classement et export inchangés.","보이는 행의 실시간 가격입니다. 순위와 내보내기는 유지됩니다.","实时查看可见行的价格，排名和导出保持不变。","即時查看可見列的價格，排名和匯出維持不變。"][i18n::locale_index(locale)])>
                                (["Live prices","リアルタイム価格","Live-Preise","Prix en direct","실시간 가격","实时价格","即時價格"][i18n::locale_index(locale)])
                            </button>
                        }
                        table_tools_in(locale:locale)
                        <a class="tc-export-all tc-view-button" rel="nofollow" download=(format!("ultros-{tool}.csv"))
                           aria-label=(export_all_aria)
                           title=(export_all_title)
                           href=(format!("/market-beta/{tool}/export.csv{}",q.url(&[("page",""),("full",""),("world",name)])))>(export_all_label)</a>
                    </div>
                }
                <span class="tc-dim">(results_note_in(locale,tool,q))</span>
            </div>
            if tool=="flip-finder" && t.total>0 {
                <div id="tc-flip-status" hidden="hidden" class="tc-dim">
                    <span role="status"></span>" · "
                    (["Buy × quantity → home floor. Ranking and exports use the original snapshot.","購入単価 × 数量 → ホーム最安値。順位・出力は更新前の価格です。","Kauf × Menge → Heimatpreis. Rangfolge und Export bleiben unverändert.","Achat × quantité → prix local. Classement et export inchangés.","구매가 × 수량 → 홈 최저가. 순위와 내보내기는 원래 가격 기준입니다.","买价 × 数量 → 本服底价。排名和导出使用原始价格。","買價 × 數量 → 本服底價。排名和匯出使用原始價格。"][i18n::locale_index(locale)])
                </div>
            }
            if explain_flips {
                <details class="tc-market-scope">
                    <summary>(["How Flip Finder counts listings and scores trades","出品数とスコアの見方","Angebote und Punkte erklärt","Offres et calcul du score","매물 수와 점수 산정 방식","挂单数量与评分说明","掛單數量與評分說明"][i18n::locale_index(locale)])</summary>
                    <p class="tc-dim">(["Counts include same-quality listings on your selling world. The list price comes from “List at”. The score uses “Capped price”, which can be lower. Zero means no listings at or below that price. Inspect a trade to see both counts and the total.",
                    "販売先ワールドの同じ品質の出品を数えます。出品予定価格は販売見積額です。スコアには上限適用価格以下の出品だけを使うので、すべての出品がそれより高い場合も0件になります。詳細で両方の価格と件数を確認できます。",
                    "Gezählt werden Angebote gleicher Qualität auf der Verkaufswelt. Der Verkaufspreis ist der geschätzte Erlös pro Stück. Für die Punkte zählen nur Angebote bis zum gedeckelten Preis. Eine Null kann bedeuten, dass alle teurer sind. Die Details zeigen beide Preise und Anzahlen.",
                    "Seules les offres de même qualité sur le Monde de vente comptent. Le prix de vente est le prix estimé. Le score ne tient compte que des offres au prix plafonné ou en dessous. Zéro peut donc signifier que toutes les offres sont plus chères. Consultez les détails pour comparer les deux seuils et les offres.",
                    "판매 월드의 같은 품질 매물만 셉니다. 판매 예정가는 예상 판매가입니다. 점수에는 상한 적용가 이하 매물만 반영하므로 모든 매물이 더 비싸면 0건입니다. 상세 정보에서 두 가격과 매물 수를 확인하세요.",
                    "只统计出售服中同品质的挂单。售价为预计售价。评分只计入不高于封顶价的挂单，因此所有挂单都更贵时也会显示 0。查看详情可比较两个价格及对应的挂单数量。",
                    "只統計出售服中同品質的掛單。售價為預計售價。評分只計入不高於封頂價的掛單，因此所有掛單都更貴時也會顯示 0。查看詳情可比較兩個價格及對應的掛單數量。"][i18n::locale_index(locale)])</p>
                    <p class="tc-dim">(["The score caps the conservative estimate at the 30-day volume-weighted price when available. It starts with profit after 5% tax at that price, or at the cheapest listing on your selling world if that is lower, multiplied by sales per day up to one. Low confidence, missing history, falling prices, listings at or below the cap, older checks and stacks larger than a typical sale lower it. A dash in Score means the buy price could not be confirmed. Stack cost is the cheapest whole stack at that price. Profit and ROI use your selected pricing settings.",
                    "保守的な価格、30日間の出来高加重平均、販売先の最安出品のうち最も低い価格から税引後利益を計算し、1日1件を上限に販売数を掛けます。信頼度の低さ、履歴不足、値下がり、競合、古い情報や大きすぎる出品数で減点します。— は購入価格未確認です。",
                    "Der Gewinn nach 5 % Steuer zum niedrigsten Wert aus Schätzwert, 30-Tage-VWAP und günstigstem Angebot am Verkaufsort zählt für bis zu einen Verkauf pro Tag. Unsicherheit, fehlende Daten, Preisverfall, Konkurrenz, alte Angebote und große Stapel senken die Punkte. — bedeutet ungeprüfter Kaufpreis.",
                    "Bénéfice après taxe de 5 % au plus bas de l’estimation prudente, du prix pondéré sur 30 jours et de l’offre la moins chère sur le Monde de vente, pour une vente par jour maximum. Incertitude, historique incomplet, baisse, concurrence, ancienneté et lots trop gros réduisent le score. — indique un achat non confirmé.",
                    "보수적 가격, 30일 거래량 가중평균, 판매 월드 최저가 중 가장 낮은 가격의 세후 이익에 일일 판매량을 최대 1까지 곱합니다. 신뢰도 부족, 기록 부족, 하락세, 경쟁, 오래된 매물과 큰 묶음은 감점합니다. — 표시는 구매가 미확인입니다.",
                    "保守估价、30天成交量加权均价与出售服最低挂单价取最低值，扣税后利润乘以每日销量（上限1）。低置信度、缺失记录、跌价、竞争、过时数据和过大的整组数量会降低评分。— 表示买价未确认。",
                    "保守估價、30天成交量加權均價與出售服最低掛單價取最低值，稅後利潤乘以每日銷量（上限1）。低可信度、缺失紀錄、跌價、競爭、過時資料和過大的整組數量會降低評分。— 表示買價未確認。"][i18n::locale_index(locale)])</p>
                </details>
            }
            if research {
                <details class="tc-market-scope">
                    <summary>(if is_en {"Market data"} else {td_string!(locale, analyzer_picker_group_market)})" · "(prices_in)" · "(&scope_window)</summary>
                    if is_en {
                        <p class="tc-dim">"Columns with a period keep their own window. "
                        (match tool {
                            "flip-finder" => "Lowest listing and Listing world show where to buy. Sales and listing counts are for the selling world.",
                            "fc-crafting-analyzer" if q.get("buy")=="connected" => "Only material listings include travel destinations. Finished projects and sales history use your home region.",
                            "leve-analyzer" | "scrip-sources" | "vendor-sell" if q.get("buy")=="connected" => "Purchase listings include the selected travel destinations. Sale statistics reflect your region.",
                            "scrip-sources" => "The item line names the costliest listed ingredient. Gathered turn-ins have no market reference.",
                            "recipe-analyzer" => "Raw home listing for the exact output quality.",
                            "leve-analyzer" => "Listing is the unit price in your selected buying area. Recent sales use the home world.",
                            "venture-analyzer" => "Listing is the unit price in your selected reward market. Recent sales use the home world.",
                            _ => "Use Columns for sales, listings and history."
                        })
                        if t.columns.iter().any(|c|c.is_chart()){ " Charts load for visible rows and are omitted from the full CSV." }
                        </p>
                    } else {
                        <p class="tc-dim">(td_string!(locale, market_fallback_note))</p>
                    }
                </details>
                if t.total==0 { <a (crate::topcoat::intent(cx, market::toggle(q,&t.columns)))>(if is_en {"Remove market data"} else {td_string!(locale, lists_workspace_remove)})</a> }
            }
            if let Some(id)=target {
                let target_name = i18n::item_name_in(data, id);
                if let Some(index)=position {
                    <p class="tc-reveal" role="status">
                        <a href="#tc-search-match">(if is_en {"Jump to "} else {"→ "})(target_name)" · "(if is_en {"Rank "} else {"#"})(i18n::gil_in(locale, (index+1) as u64))</a>
                    </p>
                } else {
                    <p class="tc-reveal" role="status">
                        if is_en {
                            "No matching result for "(target_name)" on "(name)" with this view. "
                            <a (crate::topcoat::intent(cx, format!("/item/{name}/{id}")))>"Check the item"</a>
                        } else {
                            (td_string!(locale, cart_no_matches))" ("(target_name)") "
                            <a (crate::topcoat::intent(cx, format!("/item/{name}/{id}")))>(td_string!(locale, item_view_item_details))</a>
                        }
                    </p>
                }
            }
            if history.unavailable {<p class="tc-note" role="status">(if is_en {"Some chart history is temporarily unavailable."} else {td_string!(locale, market_history_unavailable)})</p>}
            if let Some(notice)=&t.notice {<p class="tc-note" role="status">(notice)</p>}
            if tool == "recipe-analyzer" && q.get("partial") == "1" {
                <p class="tc-estimates" role="status">
                    if is_en {
                        <strong>"Partial estimates included."</strong>
                        " Missing prices can inflate profit. "
                        <a (crate::topcoat::intent(cx, format!("{}#tc-results",q.url(&[("partial",""),("page","")]))))>"Hide partial estimates"</a>
                    } else {
                        <strong>(td_string!(locale, lists_estimate_incomplete))</strong>
                        " · "(td_string!(locale, scrip_sources_coverage_hint))" "
                        <a (crate::topcoat::intent(cx, format!("{}#tc-results",q.url(&[("partial",""),("page","")]))))>(td_string!(locale, grid_filter_clear))</a>
                    }
                </p>
            } else if t.hidden_estimates > 0 {
                <p class="tc-estimates">
                    if is_en {
                        (gil(t.hidden_estimates as u64))
                        (if t.hidden_estimates==1 {" recipe has missing material prices. "} else {" recipes have missing material prices. "})
                        <a (crate::topcoat::intent(cx, format!("{}#tc-results",q.url(&[("partial","1"),("page","")]))))>"Include partial estimates"</a>
                    } else {
                        (td_string!(locale, analyzer_cost_unpriced, n = t.hidden_estimates))" · "
                        <a (crate::topcoat::intent(cx, format!("{}#tc-results",q.url(&[("partial","1"),("page","")]))))>(td_string!(locale, lists_estimate_incomplete))</a>
                    }
                </p>
            }
            if t.hidden_flagged > 0 {
                <p class="tc-estimates">
                    (td_string!(locale, topcoat_flagged_hidden, n = i18n::gil_in(locale, t.hidden_flagged as u64)))" "
                    <a (crate::topcoat::intent(cx, format!("{}#tc-results",q.url(&[("suspicious","1"),("page","")]))))>(td_string!(locale, topcoat_show))</a>
                </p>
            }
            if t.total > 0 {
                if tool == "scrip-sources" {
                    <template id="tc-scrip-crafts">
                        <label>(td_string!(locale, add_recipe_number_of_crafts))
                            <input type="number" name="crafts" value="1" min="1" max=(i32::MAX) required="required">
                        </label>
                    </template>
                }
                column_picker_in(locale: locale, query: q, world: name, widths: &form_widths,
                    options: t.choices().map(|(col,checked)|(col.key,col.label,checked)).collect(),
                )
            }
            if t.total>0 && t.rows.is_empty() {
                <p class="tc-note">
                    if is_en {
                        "This page is past the last result. "<a (crate::topcoat::intent(cx, q.url(&[("page","1")])))>"Go to the first page"</a>
                    } else {
                        (td_string!(locale, cart_no_matches))" "<a (crate::topcoat::intent(cx, q.url(&[("page","1")])))>(td_string!(locale, topcoat_first_page))</a>
                    }
                </p>
            } else if t.total==0 && t.hidden_estimates>0 {
                <p class="tc-note">(if is_en {"No matches have complete costs. Try a wider buying area."} else {td_string!(locale, fc_crafting_missing_prices)})</p>
            } else if t.total==0 && tool=="flip-finder" && !flips::full(q) && q.get("gf").is_empty() {
                <p class="tc-note">
                    if is_en {
                        "No quick picks match these filters. "<a (crate::topcoat::intent(cx, flips::all_link(q)))>"Search all trades"</a>
                    } else {
                        (td_string!(locale, analyzer_empty_title))" "<a (crate::topcoat::intent(cx, flips::all_link(q)))>(td_string!(locale, grid_view_unrestricted))</a>
                    }
                </p>
            } else if t.total==0 && !q.get("q").is_empty() {
                <p class="tc-note">
                    if is_en {
                        "No matches for “"(q.get("q"))"” with these filters. "<a (crate::topcoat::intent(cx, q.url(&[("q",""),("page","1")])))>"Clear item search"</a>
                    } else {
                        (td_string!(locale, cart_no_matches))" "<a (crate::topcoat::intent(cx, q.url(&[("q",""),("page","1")])))>(td_string!(locale, cart_clear_filters))</a>
                    }
                </p>
            } else if t.rows.is_empty() && tool=="trends" && t.total==0 {
                <p class="tc-note">(if is_en {"No priced sales in this window. Choose a different period or world."} else {td_string!(locale, trends_empty_filtered)})</p>
            } else if t.total==0 && tool=="scrip-sources" && q.get("scrip").ends_with("Gatherers") && !q.get("job").is_empty() {
                <p class="tc-note">
                    (if is_en {"Gathered items have no crafting job."} else {td_string!(locale, scrip_sources_no_results_title)})" "
                    <a (crate::topcoat::intent(cx, q.url(&[("job",""),("page","")])))>(if is_en {"Clear job filter"} else {td_string!(locale, recipe_analyzer_empty_clear_job_filter)})</a>
                </p>
            } else if t.total==0 && tool=="scrip-sources" {
                <p class="tc-note">(if is_en {"No qualifying turn-ins. Check the currency or widen the market for missing ingredient prices."} else {td_string!(locale, scrip_sources_no_results_title)})</p>
            } else if t.rows.is_empty() {
                <p class="tc-note">(if is_en {
                    "No matches on this page. Check the selected world and widen the filters."
                } else if tool == "recipe-analyzer" {
                    td_string!(locale, recipe_analyzer_empty_filters_title)
                } else {
                    td_string!(locale, cart_no_matches)
                })</p>
            }
            else {
                <div id="tc-table-page" class="tc-scroll" style=(pinned) tabindex="0" role="region" aria-label=(if is_en {"Analyzer results"} else {tool_title_in(locale, tool)})><table id="tc-trades" role="table" data-headline=(headline) data-own=(own_columns.then_some("true"))>
                headings(columns: heads, widths: &widths, live: None, details: Some(details_col_label))
                <tbody role="rowgroup">
                for (index,row) in t.rows.iter().enumerate() {
                    let row_item_label = row.item_label_in(data);
                    let inspect_row_aria = format!("{inspect_label} {row_item_label}");
                    // Flip Finder hides the last part, the world to buy on, beside a column
                    // that has it. workspace-board.js splits its rows the same way.
                    let (meta, place) = row.meta.rfind(" · ").map_or((row.meta.as_str(), ""), |at| row.meta.split_at(at));
                    <tr role="row" data-note=(&row.detail)>
                        <th role="rowheader" data-list-item=(row.item) data-list-quantity=(row.list_quantity) data-list-quality=(row.picker_quality(tool))><div class="tc-list-choice"><a (crate::topcoat::intent(cx, row.market_path(name)))><img alt="" width="28" height="28" loading="lazy" src=(icon(row.item))><span>(row_item_label.into_owned())<small>(meta)if !place.is_empty() {<span class="tc-meta-place">(place)</span>}
                            if let Some(source)=&row.listing_world {" · "(source)}
                            if !row.warning.is_empty() {<strong class="tc-caution" title=(&row.detail)>(&row.warning)</strong>}
                        </small>
                        if let Some(absolute)=position.filter(|pos|pos % SIZE==index) {
                            <small id="tc-search-match">(if is_en {"Search result · Rank "} else {"#"})(i18n::gil_in(locale, (absolute+1) as u64))</small>
                        }
                        </span></a><span class="tc-row-tools"><button (crate::topcoat::copy_action_in(cx,locale,data,row.item))></button>
                            if tool != "scrip-sources" || row.action.is_none() {
                                <button (crate::topcoat::add_action_in(cx,locale,data,row.item))></button>
                            }
                        </span></div>
                        if let Some(items) = row.batch.as_deref() {
                            let label = td_string!(locale, analyzer_add_ingredients);
                            <button type="button" class="tc-view-button tc-list-batch" aria-haspopup="dialog"
                                data-list-items=(items) title=(batch_title_in(locale, tool))
                                aria-label=(format!("{label} · {}", i18n::item_name_in(data,row.item)))>(label)</button>
                        }
                        </th>
                        for (column,v) in t.columns.iter().zip(&row.values) {
                            if traces::is_chart(column.key) {
                                chart_cell(key:column.key,label:column.label,trace:t.subjects[index].and_then(|s|history.at(s,column.key)))
                            } else {
                            <td role="cell" data-field=(column.key) data-column=(column.label) class=(column.class_in(locale, v))
                                data-brief=((Some(column.key)==headline || in_brief(tool,column.key)).then_some("true"))
                                data-lead=((Some(column.key)==lead).then_some("true"))>
                                if column.key=="trend" {
                                    if let Some(trace)=&row.trace {
                                        <svg class="tc-trace" viewBox="0 0 96 24" role="img" aria-label=(&trace.label) data-spark=(&trace.prices)>
                                            <desc>(&trace.label)</desc>
                                            <path d=(&trace.path) fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round" stroke-linecap="round"></path>
                                        </svg>
                                    } else {
                                        <span class="tc-dim">"—"</span>
                                    }
                                } else if tool=="scrip-sources" && column.key=="market-subject" {
                                    if let Some(subject) = t.subjects[index] {
                                        let ingredient = ingredient_action(subject, name);
                                        <div class="tc-list-choice" data-list-item=(ingredient.id) data-list-quality=(ingredient.quality)>
                                            <a (crate::topcoat::intent(cx, ingredient.href))>(v)</a>
                                            <span class="tc-row-tools">
                                                <button (crate::topcoat::copy_action_in(cx, locale, data, ingredient.id))></button>
                                                <button (crate::topcoat::add_action_in(cx, locale, data, ingredient.id))></button>
                                            </span>
                                        </div>
                                    } else { (v) }
                                } else if let Some((active, href)) = place_toggle(tool, q, *column, v) {
                                    <a class="tc-filter-toggle"
                                        data-topcoat-link="never"
                                        data-filter-col=(column.key)
                                        data-filter-val=(v)
                                        aria-current=(active.then_some("true"))
                                        title=(match (is_en, active) { (true, true) => format!("Show all · remove {v} filter"), (true, false) => format!("Only show {v}"), (false, true) => format!("{}: {v}", td_string!(locale, grid_filter_clear)), (false, false) => format!("{}: {v}", td_string!(locale, grid_filter_apply)) })
                                        href=(href)>(v)</a>
                                } else {
                                    (v)
                                }
                            </td>
                            }
                        }
                        <td role="cell">
                            let (href, label) = row.action.clone().unwrap_or_else(|| (row.market_path(name), default_market_verb));
                            let full_label = format!("{label} ↗︎");
                            let (verb, rest) = full_label.split_once(' ').unwrap_or((full_label.as_str(), ""));
                            <div class="tc-result-actions">
                                <button class="tc-inspect-open" type="button" hidden="hidden" title=(inspect_title) aria-expanded="false" aria-controls="tc-inspect" aria-label=(inspect_row_aria)><span>(inspect_label)</span></button>
                                <a data-topcoat-link=(href.starts_with("/item/").then_some("intent")) href=(href)>(verb)if !rest.is_empty(){<span>" "(rest)</span>}</a>
                            </div>
                        </td>
                    </tr>
                }
                </tbody></table></div>
                <aside id="tc-inspect" aria-label=(if is_en {"Result details"} else {details_col_label}) hidden="hidden">
                    <div class="tc-inspect-heading">
                        <div class="tc-inspect-item" aria-live="polite"></div>
                        <button type="button" title=(td_string!(locale, topcoat_previous_result)) aria-label=(td_string!(locale, topcoat_previous_result))>"↑"</button>
                        <button type="button" title=(td_string!(locale, topcoat_next_result)) aria-label=(td_string!(locale, topcoat_next_result))>"↓"</button>
                        <button type="button" aria-pressed="false">(td_string!(locale, topcoat_pin_result))</button>
                        <button type="button" class="tc-inspect-add">(td_string!(locale, add_to_list_tooltip))</button>
                        <button type="button" title=(if is_en {"Close details"} else {close_label}) aria-label=(if is_en {"Close details"} else {close_label})>(close_label)</button>
                    </div>
                    <div class="tc-inspect-body" tabindex="0" role="region" aria-label=(if is_en {"Calculation and comparison"} else {details_col_label})></div>
                    // The local scheduler binds one selected row and one pin. Keep
                    // the template out of the repeated, exportable market rows.
                    <template id="tc-inspect-actions">
                        <div class="tc-result-actions">
                            <button class="tc-inspect-open" type="button" title=(inspect_title)
                                aria-controls="tc-inspect" aria-expanded="false"><span>(inspect_label)</span></button>
                        </div>
                    </template>
                    <template id="tc-comparison">
                        <table class="tc-compare-rows">
                            <caption></caption>
                            <thead><tr>
                                for label in compare_headers {
                                    <th scope="col">(label)</th>
                                }
                            </tr></thead>
                            <tbody></tbody>
                        </table>
                    </template>
                </aside>
            }
            table_pager_in(locale: locale, query: q, number: number, pages: t.total.div_ceil(SIZE), label: pager_label)
        </section>
    }.single().await.ok()?.render(cx);
    Some(html)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrip_candidate_direction_precedes_extra_grid_sorting() {
        for (params, reverse) in [
            ("rank=item", false),
            ("rank=item&dir=asc", false),
            ("rank=item&dir=desc", true),
            ("rank=missing", false),
            ("rank=efficiency&dir=desc", true),
            ("rank=amount&dir=asc", true),
            ("rank=amount", false),
        ] {
            let q = Query::parse(&format!("/?{params}").parse().unwrap());
            assert_eq!(
                table_filter("scrip-sources", &q).reverse,
                reverse,
                "{params}"
            );
        }
    }

    #[test]
    fn scrip_planner_preserves_the_selected_market_and_discloses_partner_limits() {
        for (scope, planner_scope) in [
            ("world", "world"),
            ("datacenter", "datacenter"),
            ("region", "region"),
            ("connected", "region"),
        ] {
            let (world, q) = rendered_view(&format!(
                "/scrip-sources/Siren?v=1&job=Blacksmith&sort=efficiency&market-scope={scope}&lang=ja"
            ));
            let options = recipes::plan_options(&q, &world, false);
            let plan = Query::parse(&format!("/recipe/1{options}").parse().unwrap());
            assert!(crate::topcoat::planning::valid(&plan));
            assert_eq!(plan.get("world"), "Siren");
            assert_eq!(plan.get("buy-scope"), planner_scope);
            assert_eq!(plan.get("lang"), "ja");
            assert_eq!(plan.get("shards-exclude"), "false");
            assert_eq!(plan.get("include-vendors"), "false");
            assert_eq!(
                scrip_note_in(Locale::ja, &q).contains("ホームワールド"),
                scope == "connected"
            );
        }
        let gathered = Query::parse(&"/?scrip=PurpleGatherers&buy=connected".parse().unwrap());
        assert_eq!(
            scrip_note_in(Locale::ja, &gathered),
            gathered_note_in(Locale::ja)
        );
    }

    #[test]
    fn scrip_batch_uses_one_full_craft_and_the_selected_crystal_policy() {
        // Titanium Ingot is available from two jobs. Price and shop for the
        // same recipe, even when there is no price for one of its inputs.
        let recipes = &crate::web::agent::recipes_by_output()[&xiv_gen::ItemId(12525)];
        assert!(recipes.len() >= 2);
        let recipe = recipes[0];
        let data = i18n::data_for_locale(Locale::ja);
        let rows = |crystals| {
            let raw = scrip_batch(data, recipe.key_id.0, crystals).unwrap();
            serde_json::from_str::<Vec<(i32, i32, String, String)>>(&raw).unwrap()
        };
        let full = rows(true);
        let without = rows(false);
        assert!(!without.is_empty() && without.len() < full.len());
        let mut expected = BTreeMap::new();
        for (id, qty) in recipe.ingredient.into_iter().zip(recipe.amount_ingredient) {
            if id > 0 && qty > 0 {
                *expected.entry(id).or_insert(0) += qty;
            }
        }
        assert_eq!(full.len(), expected.len());
        for (id, n, quality, label) in &full {
            assert_eq!(expected[id], *n);
            assert_ne!(*id, recipe.item_result);
            assert_eq!(quality, list_quality(*id, Some(false)));
            assert_eq!(label, i18n::item_name_in(data, *id));
        }
        assert_eq!(
            without,
            full.into_iter()
                .filter(|r| !crate::web::agent::is_shard_item(xiv_gen::ItemId(r.0)))
                .collect::<Vec<_>>()
        );
        assert!(scrip_batch(data, -1, true).is_none());
    }

    fn rendered_view(url: &str) -> (String, Query) {
        let uri: Uri = url.parse().unwrap();
        let mut path = uri.path().trim_start_matches('/').split('/');
        let tool = path.next().unwrap();
        let path_world = path.next();
        let mut q = Query::parse(&uri);
        normalize_view(tool, &mut q, path_world).unwrap();
        recipes::preferences(tool, &mut q, &HeaderMap::new());
        let specs = columns::specs(&columns::menu(tool, &q));
        let applied = fields::Filters::read(&q, &specs, &[]).unwrap();
        assert!(
            applied.problem.is_none() && supports(tool, &applied.query),
            "{url}"
        );
        let world = view_world(&applied.query, path_world, Some("Cactuar"));
        (world.to_owned(), applied.query)
    }

    #[test]
    fn flip_buy_world_is_resolved_before_opening_the_recommended_view() {
        let (world, q) = rendered_view("/flip-finder/Gilgamesh?world=Jenova");
        assert_eq!(world, "Gilgamesh");
        assert_eq!(q.get("source"), "Jenova");
        assert!(flips::full(&q));
        assert_eq!(q.get("rank"), "");
        assert_eq!(q.get("min-buy"), "");

        for url in ["/flip-finder/Jenova", "/flip-finder?world=Jenova"] {
            let (world, q) = rendered_view(url);
            assert_eq!(world, "Jenova");
            assert_eq!(q.get("source"), "");
            assert_eq!(q.get("rank"), "best");
        }
        let (world, q) =
            rendered_view("/flip-finder/Gilgamesh?scan=all&world=Jenova&source=Faerie");
        assert_eq!(world, "Jenova");
        assert_eq!(q.get("source"), "Faerie");
        let (world, quick) = rendered_view(&flips::quick_link(&q, Some("Gilgamesh")));
        assert_eq!(world, "Jenova");
        assert_eq!(quick.get("source"), "");
        assert!(!flips::full(&quick));
    }

    #[test]
    fn analyzer_paths_keep_their_market_and_explicit_language() {
        for (tool, _) in TOOLS {
            if tool == "flip-finder" {
                continue;
            }
            let query = "world=Jenova&v=1&lang=ja";
            let (world, q) = rendered_view(&format!("/{tool}/Gilgamesh?{query}"));
            assert_eq!(world, "Gilgamesh", "{tool}");
            assert!(!q.0.contains_key("world"), "{tool}");
            assert_eq!(q.get("lang"), "ja", "{tool}");
            let (world, _) = rendered_view(&format!("/{tool}?{query}"));
            assert_eq!(world, "Jenova", "{tool}");
        }
    }

    #[test]
    fn vendor_paths_take_precedence_over_obsolete_market_queries() {
        for tool in ["vendor-resale", "vendor-sell"] {
            for query in ["world=Jenova", "world=Jenova&v=1&profit=10"] {
                let (world, q) = rendered_view(&format!("/{tool}/Gilgamesh?{query}"));
                assert_eq!(world, "Gilgamesh");
                assert!(!q.0.contains_key("world"));
            }
            let (world, _) = rendered_view(&format!("/{tool}?world=Jenova&profit=10"));
            assert_eq!(world, "Jenova");
        }
    }

    #[test]
    fn vendor_sell_profit_shortcuts_use_classic_region_without_widening_native_views() {
        for url in [
            "/vendor-sell/Gilgamesh?profit=10",
            "/vendor-sell/Gilgamesh?world=Jenova&profit=10&lang=en",
        ] {
            let (world, q) = rendered_view(url);
            assert_eq!(world, "Gilgamesh");
            assert_eq!(q.get("profit"), "10");
            assert_eq!(signals::market_scope(&q, "vendor-sell"), "region");
        }
        for (url, scope) in [
            ("/vendor-sell/Gilgamesh", "world"),
            ("/vendor-sell/Gilgamesh?profit=10&rank=listing", "world"),
            ("/vendor-sell?world=Gilgamesh&profit=10", "world"),
            ("/vendor-sell?world=Gilgamesh&profit=10&buy=world", "world"),
            (
                "/vendor-sell/Gilgamesh?profit=10&market-scope=datacenter",
                "datacenter",
            ),
        ] {
            let (_, q) = rendered_view(url);
            assert_eq!(signals::market_scope(&q, "vendor-sell"), scope, "{url}");
        }
    }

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
        check("recipe-analyzer", columns::RECIPES, "profit_per_day", trade);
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
        assert_eq!(trace.prices, traces::spark_prices(&prices));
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
            &format!("/flip-finder{}", flips::quick_link(&q, None))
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
        assert_eq!(flips::quick_link(&custom, None), "?page=1");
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
    fn japanese_analyzer_helpers_render_localized_labels() {
        assert_eq!(
            tool_title_in(Locale::ja, "recipe-analyzer"),
            td_string!(Locale::ja, recipe_analyzer)
        );
        assert_ne!(
            tool_title_in(Locale::ja, "recipe-analyzer"),
            tool_title_in(Locale::en, "recipe-analyzer")
        );
        let ja_sorts = sorts_in(Locale::ja, "recipe-analyzer");
        assert!(
            ja_sorts
                .iter()
                .any(|(k, v)| *k == "profit" && *v == td_string!(Locale::ja, profit))
        );
        let q = Query::parse(&"/?job=CRP&profit=200&buy=region".parse().unwrap());
        let ja_summary = filter_summary_in(Locale::ja, "recipe-analyzer", &q);
        assert!(ja_summary.contains(td_string!(Locale::ja, profit)));
        assert!(ja_summary.contains(td_string!(Locale::ja, analyzer_scope_region)));
        let ja_limits = applied_limits_in(Locale::ja, "recipe-analyzer", &q);
        let ja_data = i18n::data_for_locale(Locale::ja);
        let ja_crp = crafter_job_abbr_in(ja_data, "CRP");
        assert!(
            ja_limits
                .iter()
                .any(|(k, v)| *k == "job" && v.contains(ja_crp))
        );
        let ja_cols = columns::menu_in(Locale::ja, "recipe-analyzer", &q);
        assert!(
            ja_cols
                .iter()
                .any(|c| c.key == "profit" && c.label == td_string!(Locale::ja, profit))
        );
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
