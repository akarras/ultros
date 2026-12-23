//! A layout is just an ordered list of stable keys. The server validates the
//! list against this tool before doing any market work. Both CSV paths use
//! the same labels and cell text as the table.
use super::*;
use Kind::*;
use ultros_app::recipe_report::RecipeQuote;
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

    pub fn class(self, value: &str) -> &'static str {
        if matches!(value, "—" | "Needed") {
            return "";
        }
        match self.kind {
            Shared(_) if self.key == "market-listing-assessment" && value == "suspicious" => {
                "tc-loss"
            }
            Shared(_) if self.key == "market-listing-assessment" && value == "plausible" => {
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
    Scrip(String),
    Places(Vec<std::sync::Arc<(String, String)>>),
    Required,
    Missing,
}

impl Cell {
    // The Classic recipe grid exposes "needed" to filters when the
    // ingredients cannot all be bought at home. It has no numeric savings
    // in that case, so ranking still groups it with the unpriced rows.
    fn filter_value(self) -> GridValue {
        match self {
            Self::Required => GridValue::Text("needed".into()),
            other => other.grid(),
        }
    }

    fn grid(self) -> GridValue {
        match self {
            Self::Integer(n) => GridValue::Number(n as f64),
            Self::Decimal(n) => GridValue::Number(n),
            Self::Label(label) => GridValue::Text(label),
            // Saved filters can contain the full game name or the stable
            // query token. The compact table also accepts its short label.
            Self::Scrip(key) => {
                let mut names = Vec::with_capacity(3);
                if let Some(name) = ultros_game_sources::ScripType::from_filter_key(&key)
                    .and_then(|s| s.item_name())
                {
                    names.push(name.to_owned());
                }
                if let Some(label) = scrip_label(&key) {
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
    read: fn(&T) -> Cell,
    default: bool,
}

impl<T> Field<T> {
    /// The amount behind a cell, for ordering text such as "2h".
    pub fn number(&self, row: &T) -> Option<f64> {
        match (self.read)(row) {
            Cell::Integer(n) => Some(n as f64),
            Cell::Decimal(n) => Some(n).filter(|n| n.is_finite()),
            _ => None,
        }
    }

    pub fn format(&self, row: &T) -> String {
        match (self.column.kind, (self.read)(row)) {
            (Seconds, Cell::Decimal(n)) => {
                ultros_grid_core::units::format_input(Unit::Seconds, &n.to_string())
            }
            (Timestamp, Cell::Integer(n)) => i64::try_from(n)
                .ok()
                .and_then(|s| chrono::DateTime::from_timestamp(s, 0))
                .map_or_else(
                    || "—".into(),
                    |t| t.format("%Y-%m-%d %H:%M UTC").to_string(),
                ),
            (Percent, Cell::Integer(n)) => format!("{n}%"),
            (_, Cell::Integer(n)) => gil(n),
            (Percent, Cell::Decimal(n)) => format!("{n:.1}%"),
            (Change, Cell::Decimal(n)) => format!("{n:+.1}%"),
            (Rate, Cell::Decimal(n)) => format!("{n:.1}"),
            (_, Cell::Decimal(n)) => format!("{n:.2}"),
            (_, Cell::Label(label)) => label,
            (_, Cell::Scrip(key)) => scrip_label(&key).unwrap_or(&key).to_owned(),
            (_, Cell::Places(places)) if places.is_empty() => "No travel".into(),
            (_, Cell::Places(places)) => places
                .iter()
                .map(|p| format!("{} ({})", p.0, p.1))
                .collect::<Vec<_>>()
                .join(", "),
            (_, Cell::Required) => "Needed".into(),
            (_, Cell::Missing) => "—".into(),
        }
    }
}

const fn field<T>(
    key: &'static str,
    label: &'static str,
    kind: Kind,
    read: fn(&T) -> Cell,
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
    read: fn(&T) -> Cell,
) -> Field<T> {
    Field {
        column: Column { key, label, kind },
        read,
        default: true,
    }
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
    shown("cost", "Buy", Gil, |r| number(r.buy_price)),
    shown("price", "List at", Gil, |r| number(r.est_sale_price)),
    shown("source", "Buy on", Place("dc"), |r| {
        Cell::Label(r.buy_world.clone())
    }),
    shown("dc", "Buy DC", Place("source"), |r| {
        if r.buy_dc.is_empty() {
            Cell::Missing
        } else {
            Cell::Label(r.buy_dc.clone())
        }
    }),
    shown("daily_sales", "Sales/day", Velocity, |r| {
        r.velocity_per_day.map_or(Cell::Missing, decimal)
    }),
    shown("profit", "Net profit", Net, |r| number(r.profit)),
    field("roi", "Return", Percent, |r| decimal(r.roi_pct)),
    field("sales", "Recent sales", Number, |r| {
        number(r.recent_sales_count)
    }),
    field("vwap", "30d VWAP", Gil, |r| {
        optional((r.vwap_30d > 0).then_some(r.vwap_30d))
    }),
    field("sold", "Last sold", Text, |r| {
        Cell::Label(r.sold_within.clone())
    }),
    field("confidence", "Confidence", Text, |r| {
        Cell::Label(format!("{:?}", r.confidence_band))
    }),
    field("quality", "Quality", Text, |r| {
        Cell::Label(quality(r.hq).to_owned())
    }),
];

pub(super) const DEALS: &[Field<flips::Deal>] = &[
    shown("cost", "Buy", Gil, |r| number(r.data.inner.cheapest_price)),
    shown("price", "List at", Gil, |r| {
        number(r.data.inner.estimated_sale_price)
    }),
    shown("profit", "Profit", Net, |r| number(r.data.profit)),
    shown("profit_per_day", "Profit/day", Net, |r| {
        number(r.data.profit_per_day)
    }),
    shown("roi", "Return", Percent, |r| {
        number(r.data.return_on_investment)
    }),
    shown("daily_sales", "Sales/day", Velocity, |r| {
        r.daily_sales.map_or(Cell::Missing, decimal)
    }),
    shown("confidence", "Confidence", Text, |r| {
        Cell::Label(r.confidence.to_owned())
    }),
    shown("source", "Buy on", Place("dc"), |r| {
        Cell::Label(r.source.0.clone())
    }),
    shown("dc", "Buy DC", Place("source"), |r| {
        Cell::Label(r.source.1.clone())
    }),
    field("sales", "Recent sales", Number, |r| {
        number(r.data.inner.sale_summary.num_sold as u64)
    }),
    field("vwap", "30d VWAP", Gil, |r| optional(r.vwap)),
    field("sold", "Last sold", Seconds, |r| {
        r.data
            .inner
            .sale_summary
            .days_since_last_sale
            .map_or(Cell::Missing, |s| decimal(s.as_seconds_f64()))
    }),
    field("sale_time", "Avg sale time", Seconds, |r| {
        r.data
            .inner
            .sale_summary
            .avg_sale_duration
            .map_or(Cell::Missing, |s| decimal(s.as_seconds_f64()))
    }),
    field("quality", "Quality", Text, |r| {
        Cell::Label(quality(r.hq()).to_owned())
    }),
    field("tax", "5% sale tax", Gil, |r| number(r.tax())),
    field("drift", "Recent drift", Change, |r| {
        r.drift.map_or(Cell::Missing, decimal)
    }),
    field("volume_30d", "30d sales", Number, |r| optional(r.volume)),
    field("median", "Recent median", Gil, |r| {
        number(r.data.inner.sale_summary.median_price)
    }),
    field("average", "Recent mean", Gil, |r| {
        number(r.data.inner.sale_summary.avg_price)
    }),
    field("fallback", "Price fallback", Text, |r| {
        Cell::Label(if r.data.price_fallback { "Yes" } else { "No" }.into())
    }),
    field("flagged", "Flagged", Text, |r| {
        Cell::Label(
            if r.flagged {
                "Yes"
            } else if r.estimated {
                "Unknown"
            } else {
                "No"
            }
            .into(),
        )
    }),
];

pub(super) const RESALE: &[Field<PublicVendorResaleRow>] = &[
    shown("cost", "Vendor", Gil, |r| number(r.vendor_price)),
    shown("price", "Market", Gil, |r| number(r.market_price)),
    shown("daily_sales", "Sales/day", Velocity, |r| {
        decimal(r.daily_sales)
    }),
    shown("profit", "Net profit", Net, |r| number(r.profit)),
    field("roi", "Return", Percent, |r| number(r.roi_pct)),
    field("median", "Median sale", Gil, |r| {
        optional(r.median_sale_price)
    }),
    field("sale_time", "Avg sale time", Seconds, |r| {
        r.interval_secs.map_or(Cell::Missing, decimal)
    }),
    field("basis", "Price from", Text, |r| {
        Cell::Label(sale_basis(r.price_basis).to_owned())
    }),
    field("tax", "Tax", Gil, |r| {
        number(r.market_price - r.profit - r.vendor_price)
    }),
    field("sales", "Recent sales", Number, |r| {
        number(r.recent_sales_count as u64)
    }),
];

pub(super) const RECIPES: &[Field<RecipeQuote>] = &[
    shown("cost", "Craft cost", Gil, |r| number(r.crafting_cost)),
    shown("price", "Sell", Gil, |r| {
        optional(r.line.map(|l| l.revenue))
    }),
    shown("daily_sales", "Sales/day", Velocity, |r| {
        decimal(r.daily_sales)
    }),
    shown("profit", "Profit", Net, |r| {
        optional(r.line.map(|l| l.profit))
    }),
    field("roi", "Return", Percent, |r| {
        optional(r.line.map(|l| l.roi))
    }),
    field("profit_per_day", "Profit/day", Net, |r| {
        optional(r.profit_per_day)
    }),
    field("tax", "Tax", Gil, |r| optional(r.line.map(|l| l.tax))),
    field("sales", "Recent sales", Number, |r| {
        number(r.recent_sales_count as u64)
    }),
    field("yield", "Yield", Number, |r| number(r.yield_amount)),
    field("missing", "Unpriced inputs", Number, |r| number(r.missing)),
    field("job", "Job", Text, |r| Cell::Label(r.job.to_owned())),
    field("level", "Level", Number, |r| number(r.recipe_level)),
    field("quality", "Quality", Text, |r| {
        Cell::Label(quality(r.hq).to_owned())
    }),
    field("units", "7d units", Number, |r| optional(r.units)),
    field("average", "Recent mean", Gil, |r| optional(r.average)),
    field("last_sale", "7d last sold", Timestamp, |r| {
        optional(r.last_sold)
    }),
    field(
        "listing_world",
        "Cheapest world",
        Place("listing_dc"),
        |r| {
            r.location
                .as_ref()
                .map_or(Cell::Missing, |p| Cell::Label(p.0.clone()))
        },
    ),
    field("listing_dc", "Cheapest DC", Place("listing_world"), |r| {
        r.location
            .as_ref()
            .map_or(Cell::Missing, |p| Cell::Label(p.1.clone()))
    }),
    field("trip_stops", "Shopping stops", Text, |r| {
        r.travel_locations
            .clone()
            .map_or(Cell::Missing, Cell::Places)
    }),
    field("scope_delta", "Sell vs home", Gil, |r| {
        optional(r.scope_delta)
    }),
    field("rev_gil", "Output turnover", Gil, |r| {
        optional(r.revenue_volume)
    }),
    field("cost_gil", "Thinnest input", Gil, |r| {
        optional(r.ingredient_volume)
    }),
    field("trip_worlds", "Worlds to visit", Number, |r| {
        optional(r.travel_worlds.as_ref().map(|v| v.len() as u64))
    }),
    field("confidence", "Confidence", Text, |r| {
        Cell::Label(format!("{:?}", r.confidence))
    }),
    field("vwap", "7d VWAP", Gil, |r| {
        optional((r.vwap > 0).then_some(r.vwap))
    }),
    field("travel", "Trip savings", Gil, |r| {
        if r.travel_required {
            Cell::Required
        } else {
            optional(r.hop_saving)
        }
    }),
    field("list_cost", "Listing cost", Gil, |r| {
        optional(r.cost_alt[0])
    }),
    field("min_cost", "Lowest sale cost", Gil, |r| {
        optional(r.cost_alt[1])
    }),
    field("avg_cost", "Mean cost", Gil, |r| optional(r.cost_alt[3])),
    field("median_cost", "Median cost", Gil, |r| {
        optional(r.cost_alt[2])
    }),
    field("list_price", "Listing price", Gil, |r| {
        optional(r.rev_alt[0])
    }),
    field("min_price", "Lowest sale", Gil, |r| optional(r.rev_alt[1])),
    field("median_price", "Median sale", Gil, |r| {
        optional(r.rev_alt[2])
    }),
    field("avg_price", "Mean sale", Gil, |r| optional(r.rev_alt[3])),
];

pub(super) const LEVES: &[Field<PublicLeveRow>] = &[
    shown("qty", "Required", Number, |r| number(r.quantity_required)),
    shown("cost", "Cost", Gil, |r| number(r.best_cost)),
    shown("reward", "Reward¹", Gil, |r| number(r.total_revenue)),
    shown("profit", "Profit", Net, |r| number(r.profit)),
    field("gil", "Gil reward", Gil, |r| number(r.gil_reward)),
    field("items", "Item rewards", Gil, |r| {
        number(r.expected_item_reward_value)
    }),
    field("market", "Buy cost", Gil, |r| optional(r.market_buy_cost)),
    field("craft", "Craft batch", Gil, |r| {
        optional(r.craft_batch_cost)
    }),
    field("level", "Level", Number, |r| number(r.level)),
    field("job", "Job", Text, |r| Cell::Label(r.job.clone())),
    field("leve", "Leve", Text, |r| Cell::Label(r.leve_name.clone())),
    field("daily_sales", "Sales/day", Velocity, |r| {
        r.daily_sales.map_or(Cell::Missing, decimal)
    }),
    field("average", "Recent mean", Gil, |r| optional(r.average)),
    field("quality", "Quality", Text, |r| {
        Cell::Label(quality(r.hq).to_owned())
    }),
    field("method", "Acquire by", Text, |r| {
        Cell::Label(acquisition(r.best_method).into())
    }),
    field("fallback", "Listing fallback", Text, |r| {
        Cell::Label(if r.price_fallback { "Yes" } else { "No" }.into())
    }),
];

pub(super) const VENTURES: &[Field<PublicVentureRow>] = &[
    shown("qty", "Qty", Number, |r| number(r.quantity)),
    shown("price", "Unit price", Gil, |r| number(r.unit_price)),
    shown("daily_sales", "Sales/day", Velocity, |r| {
        if r.recent_sales_count == 0 {
            Cell::Missing
        } else {
            decimal(r.daily_sales)
        }
    }),
    shown("value", "Net value", Net, |r| number(r.total_value)),
    field("average", "Recent mean", Gil, |r| optional(r.average)),
    field("basis", "Price from", Text, |r| {
        Cell::Label(sale_basis(r.price_basis).to_owned())
    }),
    field("quality", "Quality", Text, |r| {
        Cell::Label(quality(r.hq).to_owned())
    }),
    field("sales", "Recent sales", Number, |r| {
        number(r.recent_sales_count as u64)
    }),
    field("level", "Level", Number, |r| number(r.level)),
    field("job", "Job", Text, |r| Cell::Label(r.job_category.clone())),
];

pub(super) const SCRIPS: &[Field<PublicScripRow>] = &[
    shown("source", "Source", Text, |r| {
        Cell::Label(
            r.job
                .unwrap_or(if r.acquisition == "gathered" {
                    "Gathered"
                } else {
                    "Crafted"
                })
                .to_owned(),
        )
    }),
    shown("cost", "Cost", Gil, |r| optional(r.craft_cost)),
    shown("amount", "Scrips", Number, |r| number(r.scrip_amount)),
    shown("efficiency", "Gil/scrip", Rate, |r| {
        r.gil_per_scrip.map_or(Cell::Missing, decimal)
    }),
    field("currency", "Currency", Text, |r| {
        Cell::Scrip(r.scrip_type.clone())
    }),
    field("missing", "Unpriced", Number, |r| {
        if r.recipe_id.is_some() {
            number(r.missing)
        } else {
            Cell::Missing
        }
    }),
    field("fallback", "Listing fallback", Text, |r| {
        if r.recipe_id.is_some() {
            Cell::Label(if r.fallback { "Yes" } else { "No" }.into())
        } else {
            Cell::Missing
        }
    }),
];

pub(super) const TRENDS: &[Field<PublicTrendRow>] = &[
    shown("price", "Current", Gil, |r| number(r.current_price)),
    shown("vwap", "VWAP", Gil, |r| number(r.vwap_window)),
    shown("sales_per_day", "Sales/day", Velocity, |r| {
        decimal(r.sales_per_day)
    }),
    shown("pct_change", "vs VWAP", Change, |r| {
        decimal(r.pct_change_window)
    }),
    // Supplied by the Trends response itself. It has no scalar extractor
    // and must stay out of the sort and filter menus.
    field("trend", "24h price", Chart, |_| Cell::Missing),
    field("unit_volume", "Units traded", Number, |r| {
        number(r.unit_volume_window)
    }),
    field("gil_volume", "Gil volume", Gil, |r| {
        number(r.gil_volume_window)
    }),
    field("sales_count", "Window sales", Number, |r| {
        number(r.sales_in_window)
    }),
    field("confidence", "Confidence", Text, |r| {
        Cell::Label(format!("{:?}", r.confidence_band))
    }),
    field("quality", "Quality", Text, |r| {
        Cell::Label(quality(r.hq).to_owned())
    }),
];

pub(super) const VENDOR: &[Field<Quote>] = &[
    shown("cost", "With tax", Gil, |r| number(r.cost)),
    shown("price", "NPC pays", Gil, |r| number(r.price)),
    shown("roi", "Return", Percent, |r| number(r.roi)),
    shown("profit", "Profit", Net, |r| number(r.profit())),
    field("listing", "Listed", Gil, |r| number(r.cost - r.tax)),
    field("tax", "Tax", Gil, |r| number(r.tax)),
    field("quality", "Quality", Text, |r| {
        Cell::Label(quality(r.hq).to_owned())
    }),
];

pub(super) const FC: &[Field<Quote>] = &[
    shown("cost", "Materials", Gil, |r| number(r.cost)),
    shown("price", "Market", Gil, |r| number(r.price)),
    shown("roi", "Return", Percent, |r| number(r.roi)),
    shown("profit", "Gross profit", Net, |r| number(r.profit())),
    field("inputs", "Materials used", Number, |r| {
        optional(r.project.as_ref().map(|p| p.inputs as u64))
    }),
    field("daily_sales", "Sales/day", Velocity, |r| {
        r.daily_sales.map_or(Cell::Missing, decimal)
    }),
    field("savings", "Stock savings", Gil, |r| {
        optional(r.project.as_ref().map(|p| p.saved))
    }),
    field("shard_cost", "Crystal value", Gil, |r| {
        optional(r.project.as_ref().map(|p| p.crystals))
    }),
    field("missing", "Unpriced", Number, |r| {
        optional(r.project.as_ref().map(|p| p.missing as u64))
    }),
    field("fallback", "Listing fallback", Text, |r| {
        Cell::Label(if r.fallback { "Yes" } else { "No" }.into())
    }),
];

pub(super) fn market_columns() -> impl Iterator<Item = Column> {
    report::columns().filter_map(|(key, label)| {
        // Distinguish the selected window from the tool's own fixed
        // samples and projections, including in exported headers.
        let label = match key {
            "market-scope" => "Market scope",
            "market-quality" => "Market quality",
            "market-sale-median" => "Median sale · window",
            "market-sale-min" => "Lowest sale · window",
            "market-sale-avg" => "Mean sale · window",
            "market-sales-per-day" => "Sales/day · window",
            _ => label,
        };
        let kind = if traces::is_chart(key) {
            Chart
        } else {
            Shared(ultros_app::market_report::field(key)?)
        };
        Some(Column { key, label, kind })
    })
}

pub(super) fn select<T>(fields: &[Field<T>], q: &Query) -> Option<Vec<Column>> {
    let keys = q.get("metrics");
    if keys.is_empty() {
        return Some(
            fields
                .iter()
                .filter(|f| f.default || f.column.is_chart())
                .map(|f| f.column)
                .collect(),
        );
    }
    let mut selected = Vec::new();
    for key in keys.split(',') {
        let column = fields
            .iter()
            .map(|f| f.column)
            .chain(market_columns())
            .find(|f| f.key == key)?;
        if selected.iter().any(|f: &Column| f.key == key) {
            return None;
        }
        selected.push(column);
    }
    Some(selected)
}

fn schema<T>(fields: &[Field<T>]) -> Vec<Column> {
    std::iter::once(ITEM)
        .chain(fields.iter().map(|f| f.column))
        .collect()
}

pub(super) fn columns(tool: &str) -> Vec<Column> {
    match tool {
        "flip-finder" => schema(FLIPS),
        "vendor-resale" => schema(RESALE),
        "recipe-analyzer" => schema(RECIPES),
        "leve-analyzer" => schema(LEVES),
        "venture-analyzer" => schema(VENTURES),
        "scrip-sources" => schema(SCRIPS),
        "trends" => schema(TRENDS),
        "vendor-sell" => schema(VENDOR),
        "fc-crafting-analyzer" => schema(FC),
        _ => Vec::new(),
    }
}

pub(super) fn menu(tool: &str, q: &Query) -> Vec<Column> {
    let mut schema = if tool == "flip-finder" && flips::full(q) {
        schema(DEALS)
    } else {
        columns(tool)
    };
    schema.retain(|column| !column.is_chart());
    if market::expanded(q) {
        schema.extend(market_columns().filter(|c| !traces::is_chart(c.key)));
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

pub(super) fn extra_sort(tool: &str, key: &str, q: &Query) -> Option<Column> {
    if tool == "flip-finder" && flips::full(q) {
        return menu(tool, q).into_iter().find(|column| column.key == key);
    }
    if sorts(tool).iter().any(|(id, _)| *id == key) {
        return None;
    }
    columns(tool)
        .into_iter()
        .chain(market_columns())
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

pub(super) fn grid<T: market::Reference>(
    fields: &'static [Field<T>],
    q: &market::Scan,
    tool: &str,
    id: fn(&T) -> i32,
) -> Option<GridQuery<T>> {
    let read = |key: &str, predicate: bool| -> Option<ValueExtractor<T>> {
        if key == "item" {
            return Some(std::sync::Arc::new(move |row| {
                GridValue::Text(item_name(id(row)).to_owned())
            }));
        }
        if key.starts_with("market-") {
            return q.extractor(key);
        }
        let field = fields
            .iter()
            .find(|f| f.column.key == key && !f.column.is_chart())?;
        Some(std::sync::Arc::new(move |row| {
            let cell = (field.read)(row);
            if predicate {
                cell.filter_value()
            } else {
                cell.grid()
            }
        }))
    };
    let mut grid = GridQuery::default();
    for (key, rule) in &q.rules {
        grid.predicates.push((read(key, true)?, rule.clone()));
    }
    let rank = active_rank(tool, q);
    if let Some(column) = extra_sort(tool, rank, q) {
        grid.rank = Some((read(column.key, false)?, ascending(rank, q)));
    }
    Some(grid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ultros_grid_core::metrics::{FilterOp, MetricFilter};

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
        assert_eq!(recipe_defaults, ["cost", "price", "daily_sales", "profit"]);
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
        let market: Vec<_> = market_columns().collect();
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
