//! A layout is just an ordered list of stable keys. The server validates the
//! list against this tool before doing any market work. Both CSV paths use
//! the same labels and cell text as the table.
use super::*;
use Kind::*;
use ultros_app::{
    i18n::{Locale, td_string},
    recipe_report::RecipeQuote,
};
use ultros_grid_core::{
    metrics::{GridValue, ValueExtractor, ValueKind},
    units::Unit,
};

#[derive(Clone, Copy)]
pub(super) struct Column {
    pub key: &'static str,
    pub label: &'static str,
    kind: Kind,
}

#[derive(Clone, Copy)]
enum Kind {
    Shared(ultros_app::market_report::Field),
    Chart,
    Timestamp,
    Seconds,
    Number,
    Gil,
    Net,
    Rate,
    Velocity,
    Percent,
    Change,
    Text,
    /// A world or data center column whose cells toggle an exact filter.
    /// Carries the paired DC/world column key to clear when switching level.
    Place(&'static str),
}

impl Column {
    pub(super) fn is_chart(self) -> bool {
        matches!(self.kind, Chart)
    }

    pub fn class_in(self, locale: Locale, value: &str) -> &'static str {
        if matches!(value, "—" | "Needed")
            || (locale != Locale::en && value == td_string!(locale, analyzer_hop_needed))
        {
            return "";
        }
        match self.kind {
            Shared(_)
                if self.key == "market-listing-assessment"
                    && (value == "suspicious"
                        || (locale != Locale::en
                            && value == td_string!(locale, market_listing_suspicious))) =>
            {
                "tc-loss"
            }
            Shared(_)
                if self.key == "market-listing-assessment"
                    && (value == "plausible"
                        || (locale != Locale::en
                            && value == td_string!(locale, market_listing_plausible))) =>
            {
                "tc-gain"
            }
            Shared(_) if self.key == "market-listing-assessment" => "tc-dim",
            Shared(field) if field.is_text() => "tc-text",
            Shared(field) if field.unit() == Unit::Gil => "tc-gil",
            Shared(_) | Chart | Timestamp | Seconds | Number | Percent | Velocity | Change => "",
            Text | Place(_) => "tc-text",
            Gil => "tc-gil",
            Net if value.starts_with('−') => "tc-gil tc-loss",
            Net if value == "0" => "tc-gil",
            Net => "tc-gil tc-gain",
            Rate => "tc-gil tc-price",
        }
    }
}

impl Column {
    pub(super) fn value_kind(self) -> ValueKind {
        if self.key == "travel" {
            ValueKind::Mixed
        } else if matches!(self.kind, Text | Place(_))
            || matches!(self.kind, Shared(f) if f.is_text())
        {
            ValueKind::Text
        } else {
            ValueKind::Number
        }
    }
    pub(super) fn toggle_pair(self) -> Option<&'static str> {
        match self.kind {
            Place(pair) => Some(pair),
            Shared(field) if field.id() == "market-world" => Some("market-datacenter"),
            Shared(field) if field.id() == "market-datacenter" => Some("market-world"),
            _ => None,
        }
    }
    pub(super) fn unit(self) -> Unit {
        match self.kind {
            Shared(field) => field.unit(),
            Gil | Net | Rate => Unit::Gil,
            Percent | Change => Unit::Percent,
            Velocity => Unit::Rate,
            Timestamp => Unit::Timestamp,
            Seconds => Unit::Seconds,
            _ => Unit::Plain,
        }
    }
}
const ITEM: Column = Column {
    key: "item",
    label: "Item",
    kind: Text,
};

/// Keep the integer precision of prices and totals. Formatting, filtering
/// and ordering read the same typed value, including unavailable prices.
enum Cell {
    Integer(i128),
    Decimal(f64),
    Label(String),
    Confidence(u8, &'static str),
    Scrip(String),
    Places(Vec<std::sync::Arc<(String, String)>>),
    Required,
    Missing,
}

impl Cell {
    // The Classic recipe grid exposes "needed" to filters when the
    // ingredients cannot all be bought at home. It has no numeric savings
    // in that case, so ranking still groups it with the unpriced rows.
    #[cfg(test)]
    fn filter_value(self) -> GridValue {
        self.filter_value_in(Locale::en)
    }

    fn filter_value_in(self, locale: Locale) -> GridValue {
        match self {
            Self::Required => GridValue::Text("needed".into()),
            Self::Confidence(_, label) => GridValue::Text(label.into()),
            other => other.grid_in(locale),
        }
    }

    #[cfg(test)]
    fn grid(self) -> GridValue {
        self.grid_in(Locale::en)
    }

    fn grid_in(self, locale: Locale) -> GridValue {
        match self {
            Self::Integer(n) => GridValue::Number(n as f64),
            Self::Confidence(rank, _) => GridValue::Number(rank.into()),
            Self::Decimal(n) => GridValue::Number(n),
            Self::Label(label) => GridValue::Text(label),
            // Saved filters can contain the full game name or the stable
            // query token. The compact table also accepts its short label.
            Self::Scrip(key) => {
                let mut names = Vec::with_capacity(4);
                if let Some(name) = ultros_game_sources::ScripType::from_filter_key(&key)
                    .and_then(|s| s.item_name())
                {
                    names.push(name.to_owned());
                }
                if let Some(label) = scrip_label_in(locale, &key) {
                    names.push(label.to_owned());
                }
                if locale != Locale::en
                    && let Some(label) = scrip_label(&key)
                {
                    names.push(label.to_owned());
                }
                names.push(key);
                GridValue::Set(names)
            }
            Self::Places(places) => GridValue::Set(
                places
                    .into_iter()
                    .flat_map(|p| [p.0.clone(), p.1.clone()])
                    .collect::<std::collections::BTreeSet<_>>()
                    .into_iter()
                    .collect(),
            ),
            Self::Required | Self::Missing => GridValue::Missing,
        }
    }
}

pub(super) struct Field<T> {
    pub column: Column,
    read: fn(&T, Locale, &'static xiv_gen::Data) -> Cell,
    default: bool,
}

impl<T> Field<T> {
    pub(super) fn members(
        &self,
        row: &T,
        locale: Locale,
        data: &'static xiv_gen::Data,
    ) -> Option<Vec<String>> {
        match (self.read)(row, locale, data).grid_in(locale) {
            GridValue::Set(values) => Some(values),
            _ => None,
        }
    }

    /// The amount behind a cell, for ordering text such as "2h".
    pub fn number(&self, row: &T, locale: Locale, data: &'static xiv_gen::Data) -> Option<f64> {
        match (self.read)(row, locale, data) {
            Cell::Integer(n) => Some(n as f64),
            Cell::Confidence(rank, _) => Some(rank.into()),
            Cell::Decimal(n) => Some(n).filter(|n| n.is_finite()),
            _ => None,
        }
    }

    pub fn format_in(&self, locale: Locale, data: &'static xiv_gen::Data, row: &T) -> String {
        let is_en = locale == Locale::en;
        match (self.column.kind, (self.read)(row, locale, data)) {
            (Seconds, Cell::Decimal(n)) => {
                ultros_grid_core::units::format_input(Unit::Seconds, &n.to_string())
            }
            (Timestamp, Cell::Integer(n)) => i64::try_from(n)
                .ok()
                .and_then(|s| chrono::DateTime::from_timestamp(s, 0))
                .map_or_else(
                    || "—".into(),
                    |t| {
                        if is_en {
                            t.format("%Y-%m-%d %H:%M UTC").to_string()
                        } else {
                            i18n::format_date_short(locale, t)
                        }
                    },
                ),
            (Percent, Cell::Integer(n)) => format!("{n}%"),
            (_, Cell::Integer(n)) => i18n::gil_in(locale, n),
            (Percent, Cell::Decimal(n)) => format!("{n:.1}%"),
            (Change, Cell::Decimal(n)) => format!("{n:+.1}%"),
            (Rate, Cell::Decimal(n)) => format!("{n:.1}"),
            (_, Cell::Decimal(n)) => format!("{n:.2}"),
            (_, Cell::Label(label)) => label,
            (_, Cell::Confidence(_, label)) => label.into(),
            (_, Cell::Scrip(key)) => scrip_label_in(locale, &key).unwrap_or(&key).to_owned(),
            (_, Cell::Places(places)) if places.is_empty() => if is_en {
                "No travel"
            } else {
                td_string!(locale, recipe_planner_route_stay_home)
            }
            .into(),
            (_, Cell::Places(places)) => places
                .iter()
                .map(|p| format!("{} ({})", p.0, p.1))
                .collect::<Vec<_>>()
                .join(", "),
            (_, Cell::Required) => if is_en {
                "Needed"
            } else {
                td_string!(locale, analyzer_hop_needed)
            }
            .into(),
            (_, Cell::Missing) => "—".into(),
        }
    }
}

const fn field<T>(
    key: &'static str,
    label: &'static str,
    kind: Kind,
    read: fn(&T, Locale, &'static xiv_gen::Data) -> Cell,
) -> Field<T> {
    Field {
        column: Column { key, label, kind },
        read,
        default: false,
    }
}

const fn shown<T>(
    key: &'static str,
    label: &'static str,
    kind: Kind,
    read: fn(&T, Locale, &'static xiv_gen::Data) -> Cell,
) -> Field<T> {
    Field {
        column: Column { key, label, kind },
        read,
        default: true,
    }
}

pub(super) fn localize_column(locale: Locale, tool: &str, mut col: Column) -> Column {
    if locale == Locale::en {
        return col;
    }
    col.label = match (tool, col.key) {
        ("flip-finder", "best") => ["Score", "スコア", "Punkte", "Score", "점수", "评分", "評分"]
            [i18n::locale_index(locale)],
        ("flip-finder", "safe") => [
            "Capped price",
            "上限適用価格",
            "Gedeckelter Preis",
            "Prix plafonné",
            "상한 적용 가격",
            "封顶价格",
            "封頂價格",
        ][i18n::locale_index(locale)],
        ("flip-finder", "stack_cost") => [
            "Stack cost",
            "まとめ買い価格",
            "Stapelpreis",
            "Prix du lot",
            "묶음 가격",
            "整组价格",
            "整組價格",
        ][i18n::locale_index(locale)],
        ("flip-finder", "market-alive") => [
            "Total listings",
            "販売先の出品数",
            "Angebote am Verkaufsort",
            "Offres sur le Monde de vente",
            "판매 월드 매물",
            "出售服挂单",
            "出售服掛單",
        ][i18n::locale_index(locale)],
        ("flip-finder", "at_list") => [
            "Listings ≤ list price",
            "出品予定価格以下",
            "Angebote ≤ Verkaufspreis",
            "Offres ≤ prix de vente",
            "판매 예정가 이하 매물",
            "不高于售价的挂单",
            "不高於售價的掛單",
        ][i18n::locale_index(locale)],
        ("flip-finder", "competing") => [
            "Listings ≤ score cap",
            "上限適用価格以下",
            "Angebote ≤ Preisgrenze",
            "Offres ≤ plafond",
            "상한 적용가 이하 매물",
            "不高于封顶价的挂单",
            "不高於封頂價的掛單",
        ][i18n::locale_index(locale)],
        ("flip-finder", "checked") => [
            "Checked ago",
            "最終確認",
            "Zuletzt geprüft",
            "Dernier relevé",
            "마지막 확인",
            "上次检查",
            "上次檢查",
        ][i18n::locale_index(locale)],
        (_, "item") => td_string!(locale, item),
        ("flip-finder", "cost") => td_string!(locale, buy_price),
        ("vendor-resale", "cost") => td_string!(locale, vendor_resale_vendor_price),
        ("recipe-analyzer", "cost") => td_string!(locale, cost_per_unit),
        ("fc-crafting-analyzer", "cost") => td_string!(locale, total_cost),
        (_, "cost") => td_string!(locale, cost),
        ("flip-finder", "price") => td_string!(locale, market_sale_estimate),
        ("vendor-resale" | "fc-crafting-analyzer", "price") => td_string!(locale, market_price),
        ("venture-analyzer", "price") => td_string!(locale, unit_price),
        ("trends", "price") => td_string!(locale, trends_col_price),
        ("vendor-sell", "price") => td_string!(locale, vendor_sell_col_vendor_price),
        (_, "price") => td_string!(locale, price),
        (_, "daily_sales" | "sales_per_day") => td_string!(locale, analyzer_col_sales_per_day),
        (_, "profit") => td_string!(locale, profit),
        (_, "profit_per_day") => td_string!(locale, analyzer_col_profit_per_day),
        ("vendor-sell", "roi") => td_string!(locale, vendor_sell_col_margin),
        (_, "roi") => td_string!(locale, roi),
        (_, "sales") => td_string!(locale, market_stat_sales),
        ("flip-finder", "vwap") => td_string!(locale, analyzer_col_vwap_30d),
        ("recipe-analyzer", "vwap") => td_string!(locale, recipe_analyzer_col_vwap),
        (_, "vwap") => td_string!(locale, trends_col_vwap),
        (_, "sold" | "last_sale") => td_string!(locale, analyzer_col_last_sold),
        (_, "sale_time") => td_string!(locale, avg_sale_time),
        (_, "confidence") => td_string!(locale, analyzer_col_confidence),
        (_, "quality") => td_string!(locale, lists_workspace_quality),
        ("flip-finder", "source") => td_string!(locale, item_compare_buy_on),
        ("scrip-sources", "source") => td_string!(locale, recipe_analyzer_filter_job_label),
        (_, "dc" | "listing_dc") => td_string!(locale, datacenter),
        (_, "tax") => td_string!(locale, analyzer_col_tax),
        (_, "drift") => td_string!(locale, analyzer_col_drift),
        (_, "volume_30d") => td_string!(locale, analyzer_col_volume_30d),
        (_, "median") => td_string!(locale, median_label),
        (_, "average") => td_string!(locale, avg_price),
        (_, "fallback") => td_string!(locale, market_listing_fallback),
        (_, "flagged") => td_string!(locale, market_listing_suspicious),
        (_, "basis") => td_string!(locale, recipe_analyzer_revenue_label),
        (_, "yield" | "qty") => td_string!(locale, cart_qty),
        (_, "missing") => td_string!(locale, lists_estimate_incomplete),
        (_, "job") => td_string!(locale, recipe_analyzer_filter_job_label),
        (_, "level") => td_string!(locale, level),
        (_, "units") => td_string!(locale, recipe_analyzer_col_volume),
        (_, "listing_world") => td_string!(locale, world),
        (_, "trip_stops") => td_string!(locale, list_shop_route),
        (_, "scope_delta") => td_string!(locale, analyzer_col_scope_vs_home),
        (_, "rev_gil" | "gil_volume") => td_string!(locale, market_pulse_gil_volume),
        (_, "cost_gil") => td_string!(locale, craft_summary_materials_cost),
        (_, "trip_worlds") => td_string!(locale, analyzer_col_hop_worlds),
        (_, "travel") => td_string!(locale, analyzer_col_hop_gain),
        (_, "list_cost") => td_string!(locale, market_listing_basis),
        (_, "min_cost") => td_string!(locale, market_stat_sale_min),
        (_, "avg_cost") => td_string!(locale, market_stat_sale_avg),
        (_, "median_cost") => td_string!(locale, market_stat_sale_median),
        (_, "list_price" | "listing") => td_string!(locale, vendor_sell_col_listing),
        (_, "min_price") => td_string!(locale, chart_stat_min),
        (_, "median_price") => td_string!(locale, chart_stat_median),
        (_, "avg_price") => td_string!(locale, market_history_avg_sale),
        (_, "reward") => td_string!(locale, revenue),
        (_, "gil") => td_string!(locale, calculation_fixed_gil),
        (_, "items") => td_string!(locale, calculation_reward_value),
        (_, "market") => td_string!(locale, buy_price),
        (_, "craft") => td_string!(locale, craft_choice_craft),
        (_, "leve") => td_string!(locale, leve_analyzer),
        (_, "method") => td_string!(locale, endpoints_method_label),
        (_, "value") => td_string!(locale, profit),
        (_, "amount") => td_string!(locale, scrip_sources_scrips),
        (_, "efficiency") => td_string!(locale, scrip_sources_cost_per_scrip),
        (_, "currency") => td_string!(locale, scrip_sources_scrip_type),
        (_, "trend") => td_string!(locale, trends_col_spark),
        (_, "pct_change") => td_string!(locale, trends_col_pct_change),
        (_, "unit_volume") => td_string!(locale, market_history_units_traded),
        (_, "sales_count") => td_string!(locale, trends_col_sales),
        (_, "inputs") => td_string!(locale, recipe_breakdown_ingredients),
        (_, "savings") => td_string!(locale, recipe_breakdown_on_hand_savings),
        (_, "shard_cost") => td_string!(locale, job_set_detail_materials_crystals),
        _ => col.label,
    };
    col
}

fn number(n: impl Into<i128>) -> Cell {
    Cell::Integer(n.into())
}
fn decimal(n: impl Into<f64>) -> Cell {
    Cell::Decimal(n.into())
}
fn optional(n: Option<impl Into<i128>>) -> Cell {
    n.map_or(Cell::Missing, number)
}

// Columns marked `shown` open by default when `metrics` is omitted.
// Flip Finder keeps Buy on and Buy DC visible so players can click a world
// or data center in place to see other deals there.
pub(super) const FLIPS: &[Field<PublicFlipRow>] = &[
    shown("cost", "Buy", Gil, |r, _, _| number(r.buy_price)),
    shown("price", "List at", Gil, |r, _, _| number(r.est_sale_price)),
    shown("source", "Buy on", Place("dc"), |r, _, _| {
        Cell::Label(r.buy_world.clone())
    }),
    shown("dc", "Buy DC", Place("source"), |r, _, _| {
        if r.buy_dc.is_empty() {
            Cell::Missing
        } else {
            Cell::Label(r.buy_dc.clone())
        }
    }),
    shown("daily_sales", "Sales/day", Velocity, |r, _, _| {
        r.velocity_per_day.map_or(Cell::Missing, decimal)
    }),
    shown("profit", "Net profit", Net, |r, _, _| number(r.profit)),
    field("roi", "Return", Percent, |r, _, _| decimal(r.roi_pct)),
    field("sales", "Recent sales", Number, |r, _, _| {
        number(r.recent_sales_count)
    }),
    field("vwap", "30d VWAP", Gil, |r, _, _| {
        optional((r.vwap_30d > 0).then_some(r.vwap_30d))
    }),
    field("sold", "Last sold", Text, |r, locale, _| {
        Cell::Label(sold_bucket_in(locale, &r.sold_within))
    }),
    field("confidence", "Confidence", Text, |r, locale, _| {
        Cell::Confidence(
            match r.confidence_band {
                ConfidenceBand::High => 3,
                ConfidenceBand::Medium => 2,
                ConfidenceBand::Low => 1,
                ConfidenceBand::Unusable | ConfidenceBand::Unknown => 0,
            },
            confidence_band_in(locale, r.confidence_band),
        )
    }),
    field("quality", "Quality", Text, |r, locale, _| {
        Cell::Label(quality_in(locale, r.hq).to_owned())
    }),
];

pub(super) const DEALS: &[Field<flips::Deal>] = &[
    field("best", "Score", Number, |r, _, _| {
        optional(r.recommendation.best)
    }),
    field("safe", "Capped price", Gil, |r, _, _| {
        number(r.recommendation.safe)
    }),
    field("stack_cost", "Stack cost", Gil, |r, _, _| {
        optional(r.recommendation.stack_cost)
    }),
    field("market-alive", "Total listings", Number, |r, _, _| {
        optional(r.recommendation.listings.map(|n| n.total))
    }),
    field("at_list", "Listings ≤ list price", Number, |r, _, _| {
        optional(r.recommendation.listings.map(|n| n.at_list))
    }),
    field("competing", "Listings ≤ score cap", Number, |r, _, _| {
        optional(r.recommendation.listings.map(|n| n.at_cap))
    }),
    field("checked", "Checked ago", Seconds, |r, _, _| {
        r.recommendation
            .age
            .map_or(Cell::Missing, |n| decimal(n as f64))
    }),
    shown("cost", "Buy", Gil, |r, _, _| {
        number(r.data.inner.cheapest_price)
    }),
    shown("price", "List at", Gil, |r, _, _| {
        number(r.data.inner.estimated_sale_price)
    }),
    shown("profit", "Profit", Net, |r, _, _| number(r.data.profit)),
    shown("profit_per_day", "Profit/day", Net, |r, _, _| {
        number(r.data.profit_per_day)
    }),
    shown("roi", "Return", Percent, |r, _, _| {
        number(r.data.return_on_investment)
    }),
    shown("daily_sales", "Sales/day", Velocity, |r, _, _| {
        r.daily_sales.map_or(Cell::Missing, decimal)
    }),
    shown("confidence", "Confidence", Text, |r, locale, _| {
        Cell::Confidence(r.rank, confidence_str_in(locale, r.confidence))
    }),
    shown("source", "Buy on", Place("dc"), |r, _, _| {
        Cell::Label(r.source.0.clone())
    }),
    shown("dc", "Buy DC", Place("source"), |r, _, _| {
        Cell::Label(r.source.1.clone())
    }),
    field("sales", "Recent sales", Number, |r, _, _| {
        number(r.data.inner.sale_summary.num_sold as u64)
    }),
    field("vwap", "30d VWAP", Gil, |r, _, _| optional(r.vwap)),
    field("sold", "Last sold", Seconds, |r, _, _| {
        r.data
            .inner
            .sale_summary
            .days_since_last_sale
            .map_or(Cell::Missing, |s| decimal(s.as_seconds_f64()))
    }),
    field("sale_time", "Avg sale time", Seconds, |r, _, _| {
        r.data
            .inner
            .sale_summary
            .avg_sale_duration
            .map_or(Cell::Missing, |s| decimal(s.as_seconds_f64()))
    }),
    field("quality", "Quality", Text, |r, locale, _| {
        Cell::Label(quality_in(locale, r.hq()).to_owned())
    }),
    field("tax", "5% sale tax", Gil, |r, _, _| number(r.tax())),
    field("drift", "Recent drift", Change, |r, _, _| {
        r.drift.map_or(Cell::Missing, decimal)
    }),
    field("volume_30d", "30d sales", Number, |r, _, _| {
        optional(r.volume)
    }),
    field("median", "Recent median", Gil, |r, _, _| {
        number(r.data.inner.sale_summary.median_price)
    }),
    field("average", "Recent mean", Gil, |r, _, _| {
        number(r.data.inner.sale_summary.avg_price)
    }),
    field("fallback", "Price fallback", Text, |r, locale, _| {
        Cell::Label(yes_no_in(locale, r.data.price_fallback).to_owned())
    }),
    field("flagged", "Flagged", Text, |r, locale, _| {
        Cell::Label(
            if r.flagged {
                yes_no_in(locale, true)
            } else if r.estimated {
                if locale == Locale::en {
                    "Unknown"
                } else {
                    td_string!(locale, unknown)
                }
            } else {
                yes_no_in(locale, false)
            }
            .to_owned(),
        )
    }),
];

pub(super) const RESALE: &[Field<PublicVendorResaleRow>] = &[
    shown("cost", "Vendor", Gil, |r, _, _| number(r.vendor_price)),
    shown("price", "Market", Gil, |r, _, _| number(r.market_price)),
    shown("daily_sales", "Sales/day", Velocity, |r, _, _| {
        decimal(r.daily_sales)
    }),
    shown("profit", "Net profit", Net, |r, _, _| number(r.profit)),
    field("roi", "Return", Percent, |r, _, _| number(r.roi_pct)),
    field("median", "Median sale", Gil, |r, _, _| {
        optional(r.median_sale_price)
    }),
    field("sale_time", "Avg sale time", Seconds, |r, _, _| {
        r.interval_secs.map_or(Cell::Missing, decimal)
    }),
    field("basis", "Price from", Text, |r, locale, _| {
        Cell::Label(sale_basis_in(locale, r.price_basis).into_owned())
    }),
    field("tax", "Tax", Gil, |r, _, _| {
        number(r.market_price - r.profit - r.vendor_price)
    }),
    field("sales", "Recent sales", Number, |r, _, _| {
        number(r.recent_sales_count as u64)
    }),
];

pub(super) const RECIPES: &[Field<RecipeQuote>] = &[
    shown("cost", "Craft cost", Gil, |r, _, _| number(r.crafting_cost)),
    shown("price", "Sell", Gil, |r, _, _| {
        optional(r.line.map(|l| l.revenue))
    }),
    shown("daily_sales", "Sales/day", Velocity, |r, _, _| {
        decimal(r.daily_sales)
    }),
    shown("profit", "Profit", Net, |r, _, _| {
        optional(r.line.map(|l| l.profit))
    }),
    field("roi", "Return", Percent, |r, _, _| {
        optional(r.line.map(|l| l.roi))
    }),
    shown("profit_per_day", "Profit/day", Net, |r, _, _| {
        optional(r.profit_per_day)
    }),
    field("tax", "Tax", Gil, |r, _, _| optional(r.line.map(|l| l.tax))),
    field("sales", "Recent sales", Number, |r, _, _| {
        number(r.recent_sales_count as u64)
    }),
    field("yield", "Yield", Number, |r, _, _| number(r.yield_amount)),
    field("missing", "Unpriced inputs", Number, |r, _, _| {
        number(r.missing)
    }),
    field("job", "Job", Text, |r, _, data| {
        Cell::Label(crafter_job_abbr_in(data, r.job).to_owned())
    }),
    field("level", "Level", Number, |r, _, _| number(r.recipe_level)),
    field("quality", "Quality", Text, |r, locale, _| {
        Cell::Label(quality_in(locale, r.hq).to_owned())
    }),
    field("units", "7d units", Number, |r, _, _| optional(r.units)),
    field("average", "Recent mean", Gil, |r, _, _| optional(r.average)),
    field("last_sale", "7d last sold", Timestamp, |r, _, _| {
        optional(r.last_sold)
    }),
    field(
        "listing_world",
        "Cheapest world",
        Place("listing_dc"),
        |r, _, _| {
            r.location
                .as_ref()
                .map_or(Cell::Missing, |p| Cell::Label(p.0.clone()))
        },
    ),
    field(
        "listing_dc",
        "Cheapest DC",
        Place("listing_world"),
        |r, _, _| {
            r.location
                .as_ref()
                .map_or(Cell::Missing, |p| Cell::Label(p.1.clone()))
        },
    ),
    field("trip_stops", "Shopping stops", Text, |r, _, _| {
        r.travel_locations
            .clone()
            .map_or(Cell::Missing, Cell::Places)
    }),
    field("scope_delta", "Sell vs home", Gil, |r, _, _| {
        optional(r.scope_delta)
    }),
    field("rev_gil", "Output turnover", Gil, |r, _, _| {
        optional(r.revenue_volume)
    }),
    field("cost_gil", "Thinnest input", Gil, |r, _, _| {
        optional(r.ingredient_volume)
    }),
    field("trip_worlds", "Worlds to visit", Number, |r, _, _| {
        optional(r.travel_worlds.as_ref().map(|v| v.len() as u64))
    }),
    field("confidence", "Confidence", Text, |r, locale, _| {
        Cell::Confidence(
            match r.confidence {
                ConfidenceBand::Unknown => 0,
                ConfidenceBand::Unusable => 1,
                ConfidenceBand::Low => 2,
                ConfidenceBand::Medium => 3,
                ConfidenceBand::High => 4,
            },
            confidence_band_in(locale, r.confidence),
        )
    }),
    field("vwap", "7d VWAP", Gil, |r, _, _| {
        optional((r.vwap > 0).then_some(r.vwap))
    }),
    field("travel", "Trip savings", Gil, |r, _, _| {
        if r.travel_required {
            Cell::Required
        } else {
            optional(r.hop_saving)
        }
    }),
    field("list_cost", "Listing cost", Gil, |r, _, _| {
        optional(r.cost_alt[0])
    }),
    field("min_cost", "Lowest sale cost", Gil, |r, _, _| {
        optional(r.cost_alt[1])
    }),
    field("avg_cost", "Mean cost", Gil, |r, _, _| {
        optional(r.cost_alt[3])
    }),
    field("median_cost", "Median cost", Gil, |r, _, _| {
        optional(r.cost_alt[2])
    }),
    field("list_price", "Listing price", Gil, |r, _, _| {
        optional(r.rev_alt[0])
    }),
    field("min_price", "Lowest sale", Gil, |r, _, _| {
        optional(r.rev_alt[1])
    }),
    field("median_price", "Median sale", Gil, |r, _, _| {
        optional(r.rev_alt[2])
    }),
    field("avg_price", "Mean sale", Gil, |r, _, _| {
        optional(r.rev_alt[3])
    }),
];

pub(super) const LEVES: &[Field<PublicLeveRow>] = &[
    shown("qty", "Required", Number, |r, _, _| {
        number(r.quantity_required)
    }),
    shown("cost", "Cost", Gil, |r, _, _| number(r.best_cost)),
    shown("reward", "Reward¹", Gil, |r, _, _| number(r.total_revenue)),
    shown("profit", "Profit", Net, |r, _, _| number(r.profit)),
    field("gil", "Gil reward", Gil, |r, _, _| number(r.gil_reward)),
    field("items", "Item rewards", Gil, |r, _, _| {
        number(r.expected_item_reward_value)
    }),
    field("market", "Buy cost", Gil, |r, _, _| {
        optional(r.market_buy_cost)
    }),
    field("craft", "Craft batch", Gil, |r, _, _| {
        optional(r.craft_batch_cost)
    }),
    field("level", "Level", Number, |r, _, _| number(r.level)),
    field("job", "Job", Text, |r, _, data| {
        Cell::Label(leve_job_in(data, r.leve_id, &r.job).to_owned())
    }),
    field("leve", "Leve", Text, |r, _, data| {
        Cell::Label(leve_name_in(data, r.leve_id, &r.leve_name).to_owned())
    }),
    field("daily_sales", "Sales/day", Velocity, |r, _, _| {
        r.daily_sales.map_or(Cell::Missing, decimal)
    }),
    field("average", "Recent mean", Gil, |r, _, _| optional(r.average)),
    field("quality", "Quality", Text, |r, locale, _| {
        Cell::Label(quality_in(locale, r.hq).to_owned())
    }),
    field("method", "Acquire by", Text, |r, locale, _| {
        Cell::Label(acquisition_in(locale, r.best_method).into_owned())
    }),
    field("fallback", "Listing fallback", Text, |r, locale, _| {
        Cell::Label(yes_no_in(locale, r.price_fallback).to_owned())
    }),
];

pub(super) const VENTURES: &[Field<PublicVentureRow>] = &[
    shown("qty", "Qty", Number, |r, _, _| number(r.quantity)),
    shown("price", "Unit price", Gil, |r, _, _| number(r.unit_price)),
    shown("daily_sales", "Sales/day", Velocity, |r, _, _| {
        if r.recent_sales_count.is_none_or(|n| n == 0) {
            Cell::Missing
        } else {
            decimal(r.daily_sales)
        }
    }),
    shown("value", "Net value", Net, |r, _, _| number(r.total_value)),
    field("average", "Recent mean", Gil, |r, _, _| optional(r.average)),
    field("basis", "Price from", Text, |r, locale, _| {
        Cell::Label(sale_basis_in(locale, r.price_basis).into_owned())
    }),
    field("quality", "Quality", Text, |r, locale, _| {
        Cell::Label(quality_in(locale, r.hq).to_owned())
    }),
    field("sales", "Recent sales", Number, |r, _, _| {
        optional(r.recent_sales_count.map(|n| n as u64))
    }),
    field("level", "Level", Number, |r, _, _| number(r.level)),
    field("job", "Job", Text, |r, _, data| {
        Cell::Label(venture_task_job_in(data, r.task_id, &r.job_category).to_owned())
    }),
];

pub(super) const SCRIPS: &[Field<PublicScripRow>] = &[
    shown("source", "Source", Text, |r, locale, data| {
        Cell::Label(
            if let Some(job) = r.job {
                crafter_job_abbr_in(data, job)
            } else if r.acquisition == "gathered" {
                if locale == Locale::en {
                    "Gathered"
                } else {
                    td_string!(locale, gathering)
                }
            } else if locale == Locale::en {
                "Crafted"
            } else {
                td_string!(locale, craft_choice_craft)
            }
            .to_owned(),
        )
    }),
    shown("cost", "Cost", Gil, |r, _, _| optional(r.craft_cost)),
    shown("amount", "Scrips", Number, |r, _, _| number(r.scrip_amount)),
    shown("efficiency", "Gil/scrip", Rate, |r, _, _| {
        r.gil_per_scrip.map_or(Cell::Missing, decimal)
    }),
    field("currency", "Currency", Text, |r, _, _| {
        Cell::Scrip(r.scrip_type.clone())
    }),
    field("missing", "Unpriced", Number, |r, _, _| {
        if r.recipe_id.is_some() {
            number(r.missing)
        } else {
            Cell::Missing
        }
    }),
    field("fallback", "Listing fallback", Text, |r, locale, _| {
        if r.recipe_id.is_some() {
            Cell::Label(yes_no_in(locale, r.fallback).to_owned())
        } else {
            Cell::Missing
        }
    }),
];

pub(super) const TRENDS: &[Field<PublicTrendRow>] = &[
    shown("price", "Current", Gil, |r, _, _| number(r.current_price)),
    shown("vwap", "VWAP", Gil, |r, _, _| number(r.vwap_window)),
    shown("sales_per_day", "Sales/day", Velocity, |r, _, _| {
        decimal(r.sales_per_day)
    }),
    shown("pct_change", "vs VWAP", Change, |r, _, _| {
        decimal(r.pct_change_window)
    }),
    // Supplied by the Trends response itself. It has no scalar extractor
    // and must stay out of the sort and filter menus.
    field("trend", "24h price", Chart, |_, _, _| Cell::Missing),
    field("unit_volume", "Units traded", Number, |r, _, _| {
        number(r.unit_volume_window)
    }),
    field("gil_volume", "Gil volume", Gil, |r, _, _| {
        number(r.gil_volume_window)
    }),
    field("sales_count", "Window sales", Number, |r, _, _| {
        number(r.sales_in_window)
    }),
    field("confidence", "Confidence", Text, |r, locale, _| {
        match r.confidence_band {
            ConfidenceBand::High => Cell::Confidence(3, td_string!(locale, confidence_band_high)),
            ConfidenceBand::Medium => {
                Cell::Confidence(2, td_string!(locale, confidence_band_medium))
            }
            ConfidenceBand::Low => Cell::Confidence(1, td_string!(locale, confidence_band_low)),
            ConfidenceBand::Unusable => {
                Cell::Confidence(0, td_string!(locale, confidence_band_unusable))
            }
            ConfidenceBand::Unknown => Cell::Missing,
        }
    }),
    field("quality", "Quality", Text, |r, locale, _| {
        Cell::Label(quality_in(locale, r.hq).to_owned())
    }),
];

pub(super) const VENDOR: &[Field<Quote>] = &[
    shown("cost", "With tax", Gil, |r, _, _| number(r.cost)),
    shown("price", "NPC pays", Gil, |r, _, _| number(r.price)),
    shown("roi", "Return", Percent, |r, _, _| number(r.roi)),
    shown("profit", "Profit", Net, |r, _, _| number(r.profit())),
    field("listing", "Listed", Gil, |r, _, _| number(r.cost - r.tax)),
    field("tax", "Tax", Gil, |r, _, _| number(r.tax)),
    field("quality", "Quality", Text, |r, locale, _| {
        Cell::Label(quality_in(locale, r.hq).to_owned())
    }),
];

pub(super) const FC: &[Field<Quote>] = &[
    shown("cost", "Materials", Gil, |r, _, _| number(r.cost)),
    shown("price", "Market", Gil, |r, _, _| number(r.price)),
    shown("roi", "Return", Percent, |r, _, _| number(r.roi)),
    shown("profit", "Gross profit", Net, |r, _, _| number(r.profit())),
    field("inputs", "Materials used", Number, |r, _, _| {
        optional(r.project.as_ref().map(|p| p.inputs as u64))
    }),
    field("daily_sales", "Sales/day", Velocity, |r, _, _| {
        r.daily_sales.map_or(Cell::Missing, decimal)
    }),
    field("savings", "Stock savings", Gil, |r, _, _| {
        optional(r.project.as_ref().map(|p| p.saved))
    }),
    field("shard_cost", "Crystal value", Gil, |r, _, _| {
        optional(r.project.as_ref().map(|p| p.crystals))
    }),
    field("missing", "Unpriced", Number, |r, _, _| {
        optional(r.project.as_ref().map(|p| p.missing as u64))
    }),
    field("fallback", "Listing fallback", Text, |r, locale, _| {
        Cell::Label(yes_no_in(locale, r.fallback).to_owned())
    }),
];

static FOLLOW_LABELS: [std::sync::OnceLock<[String; 4]>; 7] =
    [const { std::sync::OnceLock::new() }; 7];

pub(super) fn market_columns_in(locale: Locale) -> impl Iterator<Item = Column> {
    let follow = (locale != Locale::en).then(|| {
        FOLLOW_LABELS[i18n::locale_index(locale)].get_or_init(|| {
            [
                td_string!(
                    locale,
                    analyzer_columns_follows_window,
                    stat = td_string!(locale, market_stat_sale_median)
                ),
                td_string!(
                    locale,
                    analyzer_columns_follows_window,
                    stat = td_string!(locale, market_stat_sale_min)
                ),
                td_string!(
                    locale,
                    analyzer_columns_follows_window,
                    stat = td_string!(locale, market_stat_sale_avg)
                ),
                td_string!(
                    locale,
                    analyzer_columns_follows_window,
                    stat = td_string!(locale, market_stat_sales_per_day)
                ),
            ]
        })
    });
    report::columns_in(locale).filter_map(move |(key, label)| {
        // Distinguish the selected window from the tool's own fixed
        // samples and projections, including in exported headers.
        let label = if locale == Locale::en {
            match key {
                "market-scope" => "Market scope",
                "market-quality" => "Market quality",
                "market-sale-median" => "Median sale · window",
                "market-sale-min" => "Lowest sale · window",
                "market-sale-avg" => "Mean sale · window",
                "market-sales-per-day" => "Sales/day · window",
                _ => label,
            }
        } else if let Some(follow) = follow {
            match key {
                "market-sale-median" => follow[0].as_str(),
                "market-sale-min" => follow[1].as_str(),
                "market-sale-avg" => follow[2].as_str(),
                "market-sales-per-day" => follow[3].as_str(),
                _ => label,
            }
        } else {
            label
        };
        let kind = if traces::is_chart(key) {
            Chart
        } else {
            Shared(ultros_app::market_report::field(key)?)
        };
        Some(Column { key, label, kind })
    })
}

#[cfg(test)]
pub(super) fn select<T>(fields: &[Field<T>], q: &Query) -> Option<Vec<Column>> {
    select_in(Locale::en, "", fields, q)
}

pub(super) fn select_in<T>(
    locale: Locale,
    tool: &str,
    fields: &[Field<T>],
    q: &Query,
) -> Option<Vec<Column>> {
    let keys = q.get("metrics");
    if keys.is_empty() {
        return Some(
            fields
                .iter()
                .filter(|f| f.default || f.column.is_chart())
                .map(|f| localize_column(locale, tool, f.column))
                .collect(),
        );
    }
    let mut selected = Vec::new();
    for key in keys.split(',') {
        let column = fields
            .iter()
            .map(|f| localize_column(locale, tool, f.column))
            .chain(market_columns_in(locale))
            .find(|f| f.key == key)?;
        if selected.iter().any(|f: &Column| f.key == key) {
            return None;
        }
        selected.push(column);
    }
    Some(selected)
}

fn schema_in<T>(locale: Locale, tool: &str, fields: &[Field<T>]) -> Vec<Column> {
    std::iter::once(localize_column(locale, tool, ITEM))
        .chain(
            fields
                .iter()
                .map(|f| localize_column(locale, tool, f.column)),
        )
        .collect()
}

pub(super) fn columns_in(locale: Locale, tool: &str) -> Vec<Column> {
    match tool {
        "flip-finder" => schema_in(locale, tool, FLIPS),
        "vendor-resale" => schema_in(locale, tool, RESALE),
        "recipe-analyzer" => schema_in(locale, tool, RECIPES),
        "leve-analyzer" => schema_in(locale, tool, LEVES),
        "venture-analyzer" => schema_in(locale, tool, VENTURES),
        "scrip-sources" => schema_in(locale, tool, SCRIPS),
        "trends" => schema_in(locale, tool, TRENDS),
        "vendor-sell" => schema_in(locale, tool, VENDOR),
        "fc-crafting-analyzer" => schema_in(locale, tool, FC),
        _ => Vec::new(),
    }
}

#[cfg(test)]
pub(super) fn columns(tool: &str) -> Vec<Column> {
    columns_in(Locale::en, tool)
}

pub(super) fn menu(tool: &str, q: &Query) -> Vec<Column> {
    menu_in(Locale::en, tool, q)
}

pub(super) fn menu_in(locale: Locale, tool: &str, q: &Query) -> Vec<Column> {
    let mut schema = if tool == "flip-finder" && flips::full(q) {
        schema_in(locale, tool, DEALS)
    } else {
        columns_in(locale, tool)
    };
    schema.retain(|column| !column.is_chart());
    if market::expanded(q) {
        schema.extend(
            market_columns_in(locale).filter(|c| market::shared(q, c.key) && !c.is_chart()),
        );
    }
    schema
}

pub(super) fn specs(columns: &[Column]) -> Vec<super::fields::Spec> {
    columns
        .iter()
        .map(|col| super::fields::Spec {
            key: col.key,
            label: col.label,
            unit: col.unit(),
            kind: col.value_kind(),
        })
        .collect()
}

pub(super) fn extra_sort_in(locale: Locale, tool: &str, key: &str, q: &Query) -> Option<Column> {
    if tool == "flip-finder" && flips::full(q) {
        return menu_in(locale, tool, q)
            .into_iter()
            .find(|column| column.key == key);
    }
    if sorts(tool).iter().any(|(id, _)| *id == key) {
        return None;
    }
    columns_in(locale, tool)
        .into_iter()
        .chain(market_columns_in(locale))
        .find(|column| column.key == key && !column.is_chart())
}

pub(super) fn supports(tool: &str, q: &Query) -> bool {
    let schema = menu(tool, q);
    if !q.get("metrics").is_empty() {
        let mut seen = std::collections::BTreeSet::new();
        for key in q.get("metrics").split(',') {
            if key == "item"
                || !(traces::is_chart(key)
                    || tool == "trends" && key == "trend"
                    || schema.iter().any(|c| c.key == key))
                || !seen.insert(key)
            {
                return false;
            }
        }
    }
    if !q.get("rank").is_empty()
        && !sorts(tool).iter().any(|r| r.0 == q.get("rank"))
        && !schema.iter().any(|c| c.key == q.get("rank"))
    {
        return false;
    }
    super::fields::Filters::read(q, &specs(&schema), &[]).is_some()
}

pub(super) fn request<T: market::Reference>(
    fields: &'static [Field<T>],
    q: &market::Scan,
    tool: &str,
    window: ResultWindow,
    filters: TableFilter,
    id: fn(&T) -> i32,
) -> Option<TableRequest<T>> {
    let grid = grid(fields, q, tool, id)?;
    Some(TableRequest {
        window,
        filters,
        grid,
    })
}

fn item_extractor<T: 'static>(
    fields: &'static [Field<T>],
    locale: Locale,
    data: &'static xiv_gen::Data,
    id: fn(&T) -> i32,
) -> ValueExtractor<T> {
    // Classic's leve item metric joins the quest and turn-in names, even
    // when the separate Leve column is hidden in the server table.
    let leve = fields.iter().find(|field| field.column.key == "leve");
    std::sync::Arc::new(move |row| {
        let item = i18n::item_name_in(data, id(row));
        GridValue::Text(match leve {
            Some(field) => format!("{} {item}", field.format_in(locale, data, row)),
            None => item.to_owned(),
        })
    })
}

pub(super) fn grid<T: market::Reference>(
    fields: &'static [Field<T>],
    q: &market::Scan,
    tool: &str,
    id: fn(&T) -> i32,
) -> Option<GridQuery<T>> {
    let locale = q.locale;
    let data = q.data;
    let read = |key: &str, predicate: bool| -> Option<ValueExtractor<T>> {
        if key == "item" {
            return Some(item_extractor(fields, locale, data, id));
        }
        if market::shared(q, key) {
            return q.extractor(key);
        }
        let field = fields
            .iter()
            .find(|f| f.column.key == key && !f.column.is_chart())?;
        Some(std::sync::Arc::new(move |row| {
            let cell = (field.read)(row, locale, data);
            if predicate {
                cell.filter_value_in(locale)
            } else {
                cell.grid_in(locale)
            }
        }))
    };
    let mut grid = GridQuery::default();
    for (key, rule) in &q.rules {
        grid.predicates.push((read(key, true)?, rule.clone()));
    }
    let rank = active_rank(tool, q);
    if let Some(column) = extra_sort_in(locale, tool, rank, q) {
        grid.rank = Some((read(column.key, false)?, ascending(rank, q)));
    }
    Some(grid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ultros_grid_core::metrics::{FilterOp, MetricFilter};

    fn trend(confidence_band: ConfidenceBand) -> PublicTrendRow {
        PublicTrendRow {
            item_id: 1,
            item_name: String::new(),
            category: None,
            hq: false,
            current_price: 100,
            vwap_window: 100,
            sparkline_24h: Vec::new(),
            sales_in_window: 1,
            pct_change_window: 0.,
            sales_per_day: 1.,
            unit_volume_window: 1,
            gil_volume_window: 100,
            confidence_band,
            item_url: String::new(),
        }
    }

    #[test]
    fn trends_confidence_sorts_by_strength_with_unknown_last_even_when_hidden() {
        use ConfidenceBand::{High, Low, Medium, Unknown, Unusable};

        let data = i18n::data_for_locale(Locale::en);
        for (dir, metrics, expected) in [
            ("desc", "confidence", [High, Medium, Low, Unusable, Unknown]),
            ("asc", "price", [Unusable, Low, Medium, High, Unknown]),
        ] {
            let url = format!("/trends?rank=confidence&dir={dir}&metrics={metrics}");
            let q = Query::parse(&url.parse().unwrap());
            assert!(supports("trends", &q));
            assert_eq!(select(TRENDS, &q).unwrap()[0].key, metrics);
            let rank = active_rank("trends", &q);
            let column = extra_sort_in(Locale::en, "trends", rank, &q).unwrap();
            let field = TRENDS.iter().find(|f| f.column.key == column.key).unwrap();
            let value = |band| (field.read)(&trend(band), Locale::en, data).grid();
            let asc = ascending(rank, &q);
            let mut bands = [Unknown, Medium, High, Unusable, Low];
            bands.sort_by(|&a, &b| {
                ultros_grid_core::metrics::compare_values(&value(a), &value(b), asc)
            });
            assert_eq!(bands, expected);
        }
    }

    #[test]
    fn trends_confidence_filters_by_localized_text_and_treats_unknown_as_missing() {
        let field = TRENDS
            .iter()
            .find(|f| f.column.key == "confidence")
            .unwrap();
        assert_eq!(field.column.value_kind(), ValueKind::Text);
        let missing = MetricFilter {
            op: FilterOp::Missing,
            value: String::new(),
        };
        for (locale, band, label, rank) in [
            (Locale::en, ConfidenceBand::Unusable, "Suspicious", Some(0.)),
            (Locale::de, ConfidenceBand::Low, "Niedrig", Some(1.)),
            (Locale::en, ConfidenceBand::Unknown, "—", None),
        ] {
            let data = i18n::data_for_locale(locale);
            let row = trend(band);
            assert_eq!(field.number(&row, locale, data), rank);
            assert_eq!(field.format_in(locale, data, &row), label);
            let value = (field.read)(&row, locale, data).filter_value_in(locale);
            let exact = MetricFilter {
                op: FilterOp::Eq,
                value: label.into(),
            };
            assert_eq!(exact.matches(&value, false), Some(rank.is_some()));
            assert_eq!(missing.matches(&value, false), Some(rank.is_none()));
        }
    }

    #[test]
    fn leve_item_metric_contains_both_localized_names_in_classic_order() {
        let data = i18n::data_for_locale(Locale::ja);
        let (delivery, quest, item) = data
            .craft_leves
            .values()
            .find_map(|delivery| {
                let quest = data.leves.get(&xiv_gen::LeveId(delivery.leve))?;
                let item = data.items.get(&xiv_gen::ItemId(delivery.item_0))?;
                (!quest.name.trim().is_empty() && !item.name.trim().is_empty())
                    .then_some((delivery, quest, item))
            })
            .unwrap();
        let row = PublicLeveRow {
            leve_id: delivery.leve,
            leve_name: "English quest".into(),
            item_id: delivery.item_0,
            item_name: "English item".into(),
            job: String::new(),
            level: 1,
            quantity_required: 1,
            hq: false,
            listing: None,
            average: None,
            daily_sales: None,
            price_fallback: false,
            gil_reward: 0,
            expected_item_reward_value: 0,
            total_revenue: 0,
            market_buy_cost: None,
            craft_batch_cost: None,
            best_cost: 0,
            best_method: "buy_nq",
            profit: 0,
            item_url: String::new(),
        };
        let read = item_extractor(LEVES, Locale::ja, data, |row| row.item_id);
        let value = read(&row);
        assert_eq!(
            value,
            GridValue::Text(format!("{} {}", quest.name, item.name))
        );
        for name in [&quest.name, &item.name] {
            let rule = MetricFilter {
                op: FilterOp::Contains,
                value: name.clone(),
            };
            assert_eq!(rule.matches(&value, false), Some(true));
        }
    }

    #[test]
    fn required_travel_is_a_known_status_but_never_a_numeric_saving() {
        let column = RECIPES
            .iter()
            .find(|f| f.column.key == "travel")
            .unwrap()
            .column;
        assert_eq!(column.value_kind(), ValueKind::Mixed);
        let status = Cell::Required.filter_value();
        let missing = Cell::Missing.filter_value();
        for (op, value, on_needed, on_missing) in [
            (FilterOp::Eq, "Needed", true, false),
            (FilterOp::Contains, "need", true, false),
            (FilterOp::Present, "", true, false),
            (FilterOp::Missing, "", false, true),
            (FilterOp::Range, "0,", false, false),
        ] {
            let rule = MetricFilter {
                op,
                value: value.into(),
            };
            assert!(rule.valid(column.value_kind()));
            assert_eq!(rule.matches(&status, false), Some(on_needed));
            assert_eq!(rule.matches(&missing, false), Some(on_missing));
        }
        assert!(Cell::Required.grid().is_unknown());
        assert_eq!(Cell::Integer(0).filter_value(), GridValue::Number(0.));
    }

    #[test]
    fn flip_finder_defaults_include_paired_place_columns_and_non_place_columns_stay_plain() {
        let quick = select(FLIPS, &Query::default()).unwrap();
        let quick_keys: Vec<_> = quick.iter().map(|c| c.key).collect();
        assert_eq!(
            quick_keys,
            ["cost", "price", "source", "dc", "daily_sales", "profit"]
        );
        let all = select(DEALS, &Query([("scan".into(), "all".into())].into())).unwrap();
        let all_keys: Vec<_> = all.iter().map(|c| c.key).collect();
        assert_eq!(
            all_keys,
            [
                "cost",
                "price",
                "profit",
                "profit_per_day",
                "roi",
                "daily_sales",
                "confidence",
                "source",
                "dc"
            ]
        );
        assert_eq!(
            quick
                .iter()
                .find(|c| c.key == "source")
                .unwrap()
                .toggle_pair(),
            Some("dc")
        );
        assert_eq!(
            quick.iter().find(|c| c.key == "dc").unwrap().toggle_pair(),
            Some("source")
        );
        // Scrips "source" is crafting job / Gathered, not a world.
        let scrip_source = SCRIPS
            .iter()
            .find(|f| f.column.key == "source")
            .unwrap()
            .column;
        assert_eq!(scrip_source.toggle_pair(), None);
        // Recipes expose listing_world <-> listing_dc as optional toggleable columns.
        let recipe_defaults: Vec<_> = select(RECIPES, &Query::default())
            .unwrap()
            .iter()
            .map(|c| c.key)
            .collect();
        assert_eq!(
            recipe_defaults,
            ["cost", "price", "daily_sales", "profit", "profit_per_day"]
        );
        assert_eq!(
            RECIPES
                .iter()
                .find(|f| f.column.key == "listing_world")
                .unwrap()
                .column
                .toggle_pair(),
            Some("listing_dc")
        );
        assert_eq!(
            RECIPES
                .iter()
                .find(|f| f.column.key == "listing_dc")
                .unwrap()
                .column
                .toggle_pair(),
            Some("listing_world")
        );
        // Shared market data columns pair market-world <-> market-datacenter.
        let market: Vec<_> = market_columns_in(Locale::en).collect();
        assert_eq!(
            market
                .iter()
                .find(|c| c.key == "market-world")
                .unwrap()
                .toggle_pair(),
            Some("market-datacenter")
        );
        assert_eq!(
            market
                .iter()
                .find(|c| c.key == "market-datacenter")
                .unwrap()
                .toggle_pair(),
            Some("market-world")
        );
    }
}
