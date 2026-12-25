//! Translate a classic bookmark only when the requested controls have a
//! server equivalent. Original records remain in the classic namespace.
use super::*;
use ultros_grid_core::metrics::{FilterOp, MetricFilter, MetricFilters};

type Pair = (&'static str, &'static str);
// The second ID is the column in the server table. An empty ID denotes
// a classic-only default. Hiding it or selecting a subset is supported.
const FLIPS: &[Pair] = &[
    ("hq", "quality"),
    ("profit", "profit"),
    ("profit_per_day", "profit_per_day"),
    ("tax", "tax"),
    ("roi", "roi"),
    ("drift", "drift"),
    ("confidence", "confidence"),
    ("buy_price", "cost"),
    ("sale_estimate", "price"),
    ("world", "source"),
    ("datacenter", "dc"),
    ("trend", "market-trend-7"),
    ("sales_per_day", "daily_sales"),
    ("volume_30d", "volume_30d"),
    ("last_sold", "sold"),
];
const FLIP_FIXED: &[&str] = &["hq", "profit", "buy_price"];
const VENDOR: &[Pair] = &[
    ("hq", "quality"),
    ("world", "market-world"),
    ("listing", "listing"),
    ("tax", "tax"),
    ("vendor-price", "price"),
    ("profit", "profit"),
    ("margin", "roi"),
];
const RECIPES: &[Pair] = &[
    ("profit", "profit"),
    ("roi", "roi"),
    ("cost", "cost"),
    ("price", "price"),
    ("velocity", "daily_sales"),
    ("avg-price", "average"),
    ("confidence", "confidence"),
    ("last-sold", "last_sale"),
    ("volume", "units"),
    ("vwap", "vwap"),
    ("tax", "tax"),
    ("listing-world", "listing_world"),
    ("listing-dc", "listing_dc"),
    ("rev-listing-min", "list_price"),
    ("rev-sale-min", "min_price"),
    ("rev-sale-median", "median_price"),
    ("rev-sale-avg", "avg_price"),
    ("cost-listing-min", "list_cost"),
    ("cost-sale-min", "min_cost"),
    ("cost-sale-median", "median_cost"),
    ("cost-sale-avg", "avg_cost"),
    ("hop-gain", "travel"),
    ("hop-worlds", "trip_worlds"),
    ("profit-per-day", "profit_per_day"),
    ("trend", "market-trend-7"),
    ("drift", "market-drift-7"),
    ("volume-30d", "market-units-30"),
    ("vwap-30d", "market-vwap-30"),
    ("scope-vs-home", "scope_delta"),
    ("rev-gil", "rev_gil"),
    ("cost-gil", "cost_gil"),
];
const RECIPE_FIXED: &[&str] = &["profit", "roi", "cost", "price", "velocity", "avg-price"];
const VENTURES: &[Pair] = &[
    ("profit", "value"),
    ("unit-price", "price"),
    ("avg-price", "average"),
    ("daily-sales", "daily_sales"),
    ("level", "level"),
];
const LEVES: &[Pair] = &[
    ("profit", "profit"),
    ("revenue", "reward"),
    ("cost", "cost"),
    ("avg-price", "average"),
    ("daily-sales", "daily_sales"),
    ("level", "level"),
];
const PROJECTS: &[Pair] = &[
    ("profit", "profit"),
    ("roi", "roi"),
    ("cost", "cost"),
    ("market-price", "price"),
    ("daily-sales", "daily_sales"),
];
const SCRIPS: &[Pair] = &[
    ("market-ingredient", "market-subject"),
    ("cost-per-scrip", "efficiency"),
    ("scrip-amount", "amount"),
    ("cost", "cost"),
    ("scrip-type", "currency"),
];
const RESALE: &[Pair] = &[
    ("hq", "market-quality"),
    ("profit", "profit"),
    ("roi", "roi"),
    ("vendor-price", "cost"),
    ("market-price", "price"),
    ("sale-time", "sale_time"),
];
const TRENDS: &[Pair] = &[
    ("market-quality", "market-quality"),
    ("trend", "trend"),
    ("market-listing", "price"),
    ("vwap", "vwap"),
    ("pct", "pct_change"),
    ("sales-per-day", "sales_per_day"),
    ("units", "unit_volume"),
    ("sales", "sales_count"),
    ("confidence", "confidence"),
];

fn pairs(tool: &str) -> &'static [Pair] {
    match tool {
        "flip-finder" => FLIPS,
        "vendor-sell" => VENDOR,
        "recipe-analyzer" => RECIPES,
        "leve-analyzer" => LEVES,
        "venture-analyzer" => VENTURES,
        "fc-crafting-analyzer" => PROJECTS,
        "scrip-sources" => SCRIPS,
        "vendor-resale" => RESALE,
        "trends" => TRENDS,
        _ => &[],
    }
}

fn map_column(tool: &str, key: &str) -> Option<&'static str> {
    if key == "item" {
        return Some("item");
    }
    if let Some((_, key)) = pairs(tool).iter().find(|(id, _)| *id == key) {
        return (!key.is_empty()).then_some(*key);
    }
    report::columns().find(|(id, _)| *id == key).map(|c| c.0)
}

/// Use the same mapping in both directions. A server-only value is absent
/// from the classic link rather than being assigned to a different metric.
pub(super) fn classic_column(tool: &str, key: &str) -> Option<&'static str> {
    if key.is_empty() || pairs(tool).is_empty() {
        return None;
    }
    if key == "item" || key.starts_with("market-") && map_column(tool, key) == Some(key) {
        return map_column(tool, key);
    }
    pairs(tool).iter().find(|(_, id)| *id == key).map(|p| p.0)
}

pub(super) fn classic_filter_map(tool: &str, q: &Query) -> MetricFilters {
    let Ok(rules) = serde_json::from_str::<MetricFilters>(q.get("gf")) else {
        return MetricFilters::new();
    };
    let mut out = MetricFilters::new();
    for (key, filter) in rules {
        let id = match (tool, key.as_str()) {
            ("recipe-analyzer", "trip_stops") => Some("hop-worlds"),
            ("recipe-analyzer", "trip_worlds") => None, // A count, not a set of stops.
            ("recipe-analyzer", "daily_sales") => Some("daily-sales"),
            _ => classic_column(tool, &key),
        };
        if let Some(id) = id {
            out.insert(id.to_owned(), filter);
        }
    }
    out
}

#[cfg(test)]
fn classic_rules(tool: &str, q: &Query) -> Option<String> {
    let out = classic_filter_map(tool, q);
    if out.is_empty() {
        return None;
    }
    serde_json::to_string(&out).ok()
}

fn translate_columns(tool: &str, q: &mut Query) -> Option<()> {
    let known = pairs(tool);
    if known.is_empty() || !q.get("metrics").is_empty() {
        return None;
    }
    let mut schema = known.to_vec();
    for (key, _) in report::columns() {
        if !known.iter().any(|(id, _)| *id == key) {
            schema.push((key, key));
        }
    }
    let fixed = match tool {
        "recipe-analyzer" => RECIPE_FIXED,
        "flip-finder" => FLIP_FIXED,
        _ => &[],
    };
    let visible = |key: &str| match tool {
        "recipe-analyzer" => fixed.contains(&key) || key == "confidence",
        "flip-finder" => {
            key == "market-sale-median"
                || (known.iter().any(|(id, _)| *id == key) && !matches!(key, "tax" | "volume_30d"))
        }
        _ => known.iter().any(|(id, _)| *id == key) && !(tool == "trends" && key == "sales"),
    };
    let defaults = schema
        .iter()
        .filter(|c| visible(c.0))
        .map(|c| c.0)
        .collect::<Vec<_>>();
    let mut layout = fields::columns(q, &schema, &defaults, fixed, visible)?;
    let widths = fields::layout(q, &mut layout);
    let mut seen = std::collections::HashSet::new();
    if layout.is_empty()
        || layout
            .iter()
            .any(|(_, key)| key.is_empty() || !seen.insert(*key))
    {
        return None;
    }
    let widths = widths
        .into_iter()
        .filter_map(|(k, v)| Some(format!("{}.{v:.0}", map_column(tool, &k)?)))
        .collect::<Vec<_>>()
        .join(".");
    for key in [
        "cols",
        "show-cols",
        "hide-cols",
        "col-order",
        "col-widths",
        "l",
        "layout",
    ] {
        q.0.remove(key);
    }
    q.0.insert(
        "metrics".into(),
        layout.iter().map(|c| c.1).collect::<Vec<_>>().join(","),
    );
    if !widths.is_empty() {
        q.0.insert("col-widths".into(), widths);
    }
    Some(())
}

fn rename(q: &mut Query, from: &str, to: &str) -> Option<()> {
    if let Some(value) = q.0.remove(from)
        && q.0.insert(to.into(), value).is_some()
    {
        return None;
    }
    Some(())
}

fn flag(q: &mut Query, from: &str, to: &str, invert: bool) -> Option<()> {
    let Some(raw) = q.0.remove(from) else {
        return Some(());
    };
    let on = match raw.as_str() {
        "true" | "1" => true,
        "false" | "0" => false,
        _ => return None,
    };
    q.0.insert(to.into(), u8::from(on != invert).to_string())
        .is_none()
        .then_some(())
}

fn ranked(tool: &str, key: &str) -> Option<&'static str> {
    if let Some(id) = key.strip_prefix("grid:") {
        return map_column(tool, id);
    }
    match (tool, key) {
        ("scrip-sources", "amount") => Some("amount"),
        ("scrip-sources", "efficiency") => Some("efficiency"),
        ("trends", "price") => Some("price"),
        ("trends", "spd") => Some("sales_per_day"),
        ("fc-crafting-analyzer", "price") => Some("price"),
        ("fc-crafting-analyzer", "velocity") => Some("daily_sales"),
        ("flip-finder", "buy-price") => Some("cost"),
        ("flip-finder", "profit-per-day") => Some("profit_per_day"),
        ("flip-finder", "last-sold") => Some("sold"),
        ("flip-finder", "profit") => Some("profit"),
        ("flip-finder", "roi") => Some("roi"),
        _ => map_column(tool, key),
    }
}

/// Normalize once on the GET path. The form, pager, stock calculation and
/// download then all post the same canonical keys. On any ambiguity, the
/// caller falls back with the original URI unchanged. `path_world` is the
/// world in the address path, if any, never the visitor's home world.
pub(super) fn translate(tool: &str, q: &mut Query, path_world: Option<&str>) -> Option<()> {
    // Classic Flip Finder keeps the selling world in the path and filters
    // where to buy with ?world=. Topcoat's own forms post the selling world
    // to /flip-finder without a path world, so a different ?world= beside
    // one can only be the classic buy filter.
    let already_full = tool == "flip-finder" && flips::full(q);
    let buy_world = tool == "flip-finder"
        && !already_full
        && path_world.is_some_and(|path| {
            let world = q.get("world");
            !world.is_empty() && !world.eq_ignore_ascii_case(path)
        });
    let layout = ["cols", "show-cols", "hide-cols", "col-order", "l", "layout"]
        .iter()
        .any(|&k| q.0.contains_key(k))
        || q.get("metrics").is_empty() && !q.get("col-widths").is_empty();
    let classic_bool = |key| matches!(q.get(key), "true" | "false");
    let classic = layout
        || tool == "trends"
            && ["min_sales", "min_price", "show_suspicious"]
                .iter()
                .any(|k| q.0.contains_key(*k))
        || tool == "recipe-analyzer" && (q.0.contains_key("sold") || classic_bool("subcrafts"))
        || matches!(tool, "recipe-analyzer" | "fc-crafting-analyzer") && classic_bool("on-hand")
        || matches!(tool, "vendor-resale" | "venture-analyzer" | "flip-finder")
            && classic_bool("tax")
        || tool == "flip-finder" && classic_bool("cross")
        || [
            "v",
            "sort",
            "listing-world",
            "listing-dc",
            "jobs",
            "complete-prices",
            "next-sale",
            "buy-scope",
            "market-scope",
            "require-hq",
            "shards-exclude",
            "filter-outliers",
            "hide-suspicious",
            "min-sales",
            "show-suspicious",
        ]
        .iter()
        .any(|&k| q.0.contains_key(k));
    let classic = classic
        || buy_world
        || tool == "flip-finder"
            && !already_full
            && [
                "name",
                "datacenter",
                "max-price",
                "min-buy",
                "ppd",
                "min-volume",
                "confidence",
                "drift",
                "cross",
                "revenue",
                "tax",
                "roi",
                "category",
                "last-sold",
            ]
            .iter()
            .any(|&key| q.0.contains_key(key));
    if !classic {
        return Some(());
    }
    if !matches!(q.get("v"), "" | "1")
        || tool == "flip-finder"
            && q.0.contains_key("scan")
            && (!already_full || q.0.contains_key("v"))
    {
        return None;
    }
    q.0.remove("v");
    if tool == "flip-finder" {
        q.0.insert("scan".into(), "all".into());
        flag(q, "cross", "cross", false)?;
        flag(q, "filter-outliers", "outliers", false)?;
        flag(q, "tax", "tax", false)?;
        flag(q, "show-suspicious", "suspicious", false)?;
        if !already_full {
            // The classic analyzer reads ?world= before ?datacenter=.
            if q.get("world").is_empty() {
                q.0.remove("world");
            } else {
                q.0.remove("datacenter");
            }
            for (from, to) in [("world", "source"), ("datacenter", "source")] {
                rename(q, from, to)?;
            }
        }
        for (from, to) in [
            ("name", "q"),
            ("next-sale", "next"),
            ("max-price", "max-cost"),
        ] {
            rename(q, from, to)?;
        }
    }
    if layout {
        translate_columns(tool, q)?;
    }
    if let Some(raw) = q.0.remove("sort")
        && !raw.is_empty()
    {
        let rank = ranked(tool, &raw)?;
        if q.0.insert("rank".into(), rank.into()).is_some() {
            return None;
        }
        if q.get("dir").is_empty()
            && tool == "vendor-sell"
            && matches!(rank, "tax" | "listing" | "market-world")
        {
            q.0.insert("dir".into(), "asc".into());
        }
    }
    if !q.get("gf").is_empty()
        || tool == "trends" && (q.0.contains_key("min_sales") || q.0.contains_key("min_price"))
        || tool == "vendor-resale" && !q.get("next-sale").is_empty()
        || tool == "recipe-analyzer"
            && (!q.get("listing-world").is_empty() || !q.get("listing-dc").is_empty())
    {
        let raw = q.0.remove("gf").unwrap_or_else(|| "{}".into());
        if raw.len() > 16_384 {
            return None;
        }
        let rules: MetricFilters = serde_json::from_str(&raw).ok()?;
        let mut translated = MetricFilters::new();
        for (key, filter) in rules {
            let id = match (tool, key.as_str()) {
                ("recipe-analyzer", "hop-worlds") => "trip_stops",
                ("recipe-analyzer", "daily-sales") => "daily_sales",
                _ => map_column(tool, &key)?,
            };
            if translated.insert(id.into(), filter).is_some() {
                return None;
            }
        }
        if tool == "trends" {
            for (alias, key) in [("min_sales", "sales_count"), ("min_price", "price")] {
                if let Some(raw) = q.0.remove(alias)
                    && !raw.is_empty()
                    && !translated.contains_key(key)
                {
                    translated.insert(
                        key.into(),
                        MetricFilter {
                            op: FilterOp::Gte,
                            value: raw.parse::<i64>().ok()?.to_string(),
                        },
                    );
                }
            }
        }
        if tool == "flip-finder" {
            // A grid predicate supersedes either (or both) aliases for the field.
            for (column, shortcut) in [
                ("profit", "profit"),
                ("profit_per_day", "ppd"),
                ("cost", "min-buy"),
                ("cost", "max-cost"),
                ("item", "q"),
                ("daily_sales", "vel"),
                ("drift", "drift"),
                ("volume_30d", "min-volume"),
                ("roi", "roi"),
                ("quality", "quality"),
                ("sold", "last-sold"),
            ] {
                if translated.contains_key(column) {
                    q.0.remove(shortcut);
                }
            }
        }
        if tool == "vendor-resale" {
            if let Some(value) = q.0.remove("next-sale")
                && !translated.contains_key("sale_time")
            {
                translated.insert(
                    "sale_time".into(),
                    MetricFilter {
                        op: FilterOp::Lt,
                        value: ultros_app::sale_interval(&value)?.to_string(),
                    },
                );
            }
            for key in ["profit", "roi"] {
                if translated.contains_key(key) {
                    q.0.remove(key);
                }
            }
        }
        if tool == "recipe-analyzer" {
            for (column, shortcut) in [
                ("profit", "profit"),
                ("roi", "roi"),
                ("daily_sales", "min-sales"),
            ] {
                if translated.contains_key(column) {
                    q.0.remove(shortcut);
                }
            }
            for key in ["listing-world", "listing-dc"] {
                if let Some(value) = q.0.remove(key)
                    && !value.is_empty()
                {
                    translated
                        .entry(map_column(tool, key)?.into())
                        .or_insert(MetricFilter {
                            op: FilterOp::Eq,
                            value,
                        });
                }
            }
        }
        q.0.insert("gf".into(), serde_json::to_string(&translated).ok()?);
    }
    if matches!(tool, "recipe-analyzer" | "leve-analyzer" | "scrip-sources") {
        rename(q, "buy-scope", "buy")?;
    }
    if tool == "recipe-analyzer" {
        rename(q, "min-sales", "vel")?;
        for (from, to, inverse) in [
            ("require-hq", "hq", false),
            ("shards-exclude", "crystals", true),
            ("subcrafts", "subcrafts", false),
            ("filter-outliers", "outliers", false),
            ("hide-suspicious", "suspicious", true),
            ("sold", "sold-only", false),
        ] {
            flag(q, from, to, inverse)?;
        }
    }
    // Classic prices these tools across the home region unless the
    // player chose a narrower market. Recent-sales samples stay at home.
    if signals::purchase_scope(tool) || tool == "venture-analyzer" {
        let key = if tool == "venture-analyzer" {
            "sell-scope"
        } else {
            "buy"
        };
        rename(q, "market-scope", key)?;
        let scope =
            q.0.entry(key.into())
                .or_insert_with(|| "region".into())
                .clone();
        if tool == "leve-analyzer" && q.0.contains_key("sell-scope") {
            return None;
        }
        if tool == "leve-analyzer" {
            q.0.insert(
                "sell-scope".into(),
                if scope == "connected" {
                    "region".into()
                } else {
                    scope
                },
            );
        }
    }
    if tool == "leve-analyzer" {
        flag(q, "filter-outliers", "outliers", false)?;
        for (k, v) in [("method", "market"), ("hq", "any")] {
            q.0.entry(k.into()).or_insert_with(|| v.into());
        }
    }
    if tool == "scrip-sources" {
        flag(q, "complete-prices", "partial", true)?;
        for (k, v) in [("partial", "1"), ("prices", "listings"), ("crystals", "1")] {
            q.0.entry(k.into()).or_insert_with(|| v.into());
        }
    }
    if tool == "vendor-sell" {
        // Clearing the suggested minimum in classic exposes losing rows.
        q.0.entry("profit".into()).or_default();
    }
    if tool == "fc-crafting-analyzer" {
        rename(q, "min-sales", "vel")?;
        flag(q, "shards-exclude", "crystals", true)?;
        flag(q, "complete-prices", "partial", true)?;
        q.0.entry("partial".into()).or_insert_with(|| "1".into());
        q.0.entry("profit".into()).or_default();
    }
    if matches!(tool, "recipe-analyzer" | "fc-crafting-analyzer") {
        flag(q, "on-hand", "on-hand", false)?;
    }
    if matches!(tool, "vendor-resale" | "venture-analyzer") {
        flag(q, "tax", "tax", false)?;
        flag(q, "show-suspicious", "suspicious", false)?;
    }
    if tool == "vendor-resale" {
        q.0.entry("rank".into()).or_insert_with(|| "roi".into());
        q.0.entry("suspicious".into()).or_insert_with(|| "1".into());
        // Classic can display losses when no minimum has been set.
        q.0.entry("profit".into()).or_default();
    }
    if tool == "venture-analyzer" {
        rename(q, "jobs", "retainer-job")?;
        flag(q, "filter-outliers", "outliers", false)?;
        for (k, v) in [("reward", "any"), ("tax", "0"), ("suspicious", "1")] {
            q.0.entry(k.into()).or_insert_with(|| v.into());
        }
    }
    if tool == "trends" {
        flag(q, "show_suspicious", "suspicious", false)?;
        q.0.entry("suspicious".into()).or_insert_with(|| "1".into());
    }
    Some(())
}

pub(super) struct StartingView {
    pub label: String,
    pub query: String,
    pub description: String,
}

/// The links and captions are independent of the viewer and world. Build
/// them once per locale from the same queries and metric filters as the linked pages.
#[cfg(test)]
pub(super) fn starting_views(tool: &str) -> &'static [StartingView] {
    starting_views_in(tool, ultros_app::i18n::Locale::en)
}

pub(super) fn starting_views_in(
    tool: &str,
    locale: ultros_app::i18n::Locale,
) -> &'static [StartingView] {
    use std::sync::OnceLock;
    static VIEWS: [OnceLock<BTreeMap<&'static str, Vec<StartingView>>>; 7] =
        [const { OnceLock::new() }; 7];
    let map = VIEWS[i18n::locale_index(locale)].get_or_init(|| {
        TOOLS
            .into_iter()
            .map(|(tool, _)| {
                let views = ultros_app::workspace::analyzer_presets(tool, locale)
                    .into_iter()
                    .filter_map(|(label, query)| {
                        let mut q = Query::parse(&format!("/{tool}{query}").parse().ok()?);
                        translate(tool, &mut q, None)?;
                        let specs = columns::specs(&columns::menu_in(locale, tool, &q));
                        let filters = fields::Filters::read_in(locale, &q, &specs, &[])?;
                        if filters.problem.is_some() || !supports(tool, &filters.query) {
                            return None;
                        }
                        let mut description = filter_summary_in(locale, tool, &filters.query);
                        for (_, limit) in applied_limits_in(locale, tool, &filters.query) {
                            description.push_str(" · ");
                            description.push_str(&limit);
                        }
                        for (name, _) in filters.chips_in(locale, &specs) {
                            description.push_str(" · ");
                            description.push_str(&name);
                        }
                        Some(StartingView {
                            label,
                            query,
                            description,
                        })
                    })
                    .collect();
                (tool, views)
            })
            .collect()
    });
    map.get(tool).map(Vec::as_slice).unwrap_or_default()
}

/// Column IDs are now canonical. GridLayout clips width values to its
/// finite pixel range before they are used in a style attribute.
pub(super) fn widths(q: &Query, cols: &[Column]) -> std::collections::BTreeMap<String, f64> {
    if q.get("col-widths").is_empty() {
        return Default::default();
    }
    let mut columns = cols.iter().map(|c| (c.key, c.label)).collect::<Vec<_>>();
    fields::layout(q, &mut columns)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn read(tool: &str, input: &str) -> Option<Query> {
        let mut q = Query::parse(&format!("/?{input}").parse().unwrap());
        translate(tool, &mut q, None)?;
        supports(tool, &q).then_some(q)
    }
    #[test]
    fn recipe_warnings_match_classic_defaults_and_round_trip() {
        let tool = "recipe-analyzer";
        for (input, show) in [
            ("", false),
            ("v=1", false),
            ("v=1&hide-suspicious=false", true),
            ("v=1&hide-suspicious=true", false),
            ("suspicious=1", true),
            ("suspicious=0", false),
        ] {
            let q = read(tool, input).unwrap();
            assert_eq!(table_filter(tool, &q).show_suspicious, show, "{input}");
            let full = advanced::url(tool, "Gilgamesh", &q);
            let classic = Query::parse(&full.parse().unwrap());
            assert_eq!(
                classic.get("hide-suspicious"),
                (!show).to_string(),
                "{input}"
            );
        }
        for other in ["vendor-resale", "venture-analyzer", "flip-finder"] {
            let q = Query::parse(&"/".parse().unwrap());
            assert!(!table_filter(other, &q).show_suspicious);
        }
    }

    #[test]
    fn every_shared_preset_is_an_explicit_supported_view() {
        let mut count = 0;
        for (tool, _) in TOOLS {
            let presets =
                ultros_app::workspace::analyzer_presets(tool, ultros_app::i18n::Locale::en);
            assert!(!presets.is_empty());
            assert_eq!(starting_views(tool).len(), presets.len(), "{tool}");
            for (label, query) in presets {
                let mut q = Query::parse(&format!("/{tool}/Gilgamesh{query}").parse().unwrap());
                assert_eq!(q.get("v"), "1");
                translate(tool, &mut q, Some("Gilgamesh"))
                    .unwrap_or_else(|| panic!("{tool} {label} {query}"));
                let columns = columns::menu(tool, &q);
                let fields = columns::specs(&columns);
                let applied = fields::Filters::read(&q, &fields, &[])
                    .unwrap_or_else(|| panic!("{tool} {label} {query}"));
                assert!(
                    applied.problem.is_none() && supports(tool, &applied.query),
                    "{tool} {label} {query}: {:?}",
                    applied.query.0
                );
                count += 1;
            }
        }
        assert_eq!(count, 28);
    }
    #[test]
    fn trend_aliases_use_exact_window_sales_and_observed_price() {
        let q = read(
            "trends",
            "min_price=250&min_sales=5&sort=spd&show_suspicious=false",
        )
        .unwrap();
        assert_eq!(q.get("rank"), "sales_per_day");
        assert_eq!(q.get("suspicious"), "0");
        let filters: MetricFilters = serde_json::from_str(q.get("gf")).unwrap();
        assert_eq!(filters["sales_count"].value, "5");
        assert_eq!(filters["price"].value, "250");
        let explicit=read("trends","v=1&min_sales=40&gf=%7B%22sales%22%3A%7B%22op%22%3A%22lte%22%2C%22value%22%3A%2210%22%7D%7D").unwrap();
        let filters: MetricFilters = serde_json::from_str(explicit.get("gf")).unwrap();
        assert_eq!(filters["sales_count"].value, "10");
    }
    #[test]
    fn flip_views_keep_buy_filters_separate_from_the_sell_world() {
        let q = read("flip-finder","v=1&world=Cactuar&cross=true&Oceania=false&next-sale=7d&last-sold=2d&cols=roi,world,sale_estimate&tax=false&min-buy=500&max-price=5000&ppd=50&sort=profit-per-day").unwrap();
        for (k, v) in [
            ("world", ""),
            ("source", "Cactuar"),
            ("next", "7d"),
            ("last-sold", "2d"),
            ("cross", "1"),
            ("tax", "0"),
            ("min-buy", "500"),
            ("max-cost", "5000"),
            ("ppd", "50"),
            ("rank", "profit_per_day"),
            ("metrics", "quality,profit,roi,cost,price,source"),
        ] {
            assert_eq!(q.get(k), v, "{k}");
        }
        assert!(read("flip-finder", "v=1&scan=all&world=Leviathan").is_none());
        assert!(read("flip-finder", "scan=all&drift=NaN").is_none());
    }

    #[test]
    fn vendor_layout_translates_order_width_and_default_direction() {
        let q=read("vendor-sell","v=1&cols=profit,margin,listing,vendor-price&sort=listing&col-order=margin.profit&col-widths=vendor-price.155.item.320").unwrap();
        assert_eq!(q.get("metrics"), "roi,profit,listing,price");
        assert_eq!(q.get("rank"), "listing");
        assert_eq!(q.get("dir"), "asc");
        let sizes = widths(&q, &columns::select(columns::VENDOR, &q).unwrap());
        assert_eq!(sizes["price"], 155.);
        assert_eq!(sizes["item"], 320.);
        assert_eq!(q.get("v"), "");
        assert!(!q.0.contains_key("col-order"));
    }
    #[test]
    fn recipe_view_keeps_fixed_columns_and_economics() {
        let q=read("recipe-analyzer","v=1&cols=profit-per-day,rev-sale-median&buy-scope=region&sell-scope=datacenter&require-hq=true&shards-exclude=true&min-sales=3.5&hide-suspicious=false&sort=grid:market-sale-median&dir=desc").unwrap();
        assert_eq!(
            q.get("metrics"),
            "profit,roi,cost,price,daily_sales,average,median_price,profit_per_day"
        );
        assert_eq!(q.get("buy"), "region");
        assert_eq!(q.get("sell-scope"), "datacenter");
        assert_eq!(q.get("hq"), "1");
        assert_eq!(q.get("crystals"), "0");
        assert_eq!(q.get("vel"), "3.5");
        assert_eq!(q.get("suspicious"), "1");
        assert_eq!(q.get("rank"), "market-sale-median");
    }
    #[test]
    fn classic_travel_status_is_retained_in_both_directions() {
        let tool = "recipe-analyzer";
        let gf = r#"{"hop-gain":{"op":"eq","value":"needed"}}"#;
        let query = form_urlencoded::Serializer::new(String::new())
            .append_pair("v", "1")
            .append_pair("gf", gf)
            .finish();
        let q = read(tool, &query).unwrap();
        let rules: MetricFilters = serde_json::from_str(q.get("gf")).unwrap();
        assert_eq!(rules["travel"].value, "needed");
        assert_eq!(classic_rules(tool, &q).as_deref(), Some(gf));
    }
    #[test]
    fn recipe_locations_and_predicates_retain_their_own_scopes() {
        let gf=form_urlencoded::Serializer::new(String::new()).append_pair("gf",r#"{"listing-world":{"op":"eq","value":"Balmung"},"daily-sales":{"op":"gte","value":"0.5"},"hop-worlds":{"op":"contains","value":"Aether"}}"#).finish();
        let q=read("recipe-analyzer",&format!("sell-scope=region&cols=listing-world,listing-dc,last-sold,market-world&listing-world=Cactuar&listing-dc=Aether&min-sales=2&{gf}")).unwrap();
        assert_eq!(
            q.get("metrics"),
            "profit,roi,cost,price,daily_sales,average,last_sale,listing_world,listing_dc,market-world"
        );
        assert!(q.get("vel").is_empty());
        let rules: MetricFilters = serde_json::from_str(q.get("gf")).unwrap();
        assert_eq!(rules["listing_world"].value, "Balmung");
        assert_eq!(rules["listing_dc"].value, "Aether");
        assert_eq!(rules["daily_sales"].value, "0.5");
        assert_eq!(rules["trip_stops"].value, "Aether");
    }
    #[test]
    fn classic_market_scope_round_trips_without_changing_home_sales() {
        for tool in [
            "leve-analyzer",
            "scrip-sources",
            "venture-analyzer",
            "vendor-sell",
            "fc-crafting-analyzer",
        ] {
            let q = read(tool, "v=1").unwrap();
            assert_eq!(signals::market_scope(&q, tool), "region");
            for area in ["world", "datacenter", "region"] {
                let view = read(tool, &format!("v=1&market-scope={area}")).unwrap();
                assert_eq!(signals::market_scope(&view, tool), area);
                if tool == "leve-analyzer" {
                    assert_eq!(view.get("sell-scope"), area);
                }
                let href = advanced::url(tool, "Gilgamesh", &view);
                let query = Query::parse(&href.parse().unwrap());
                assert_eq!(query.get("market-scope"), area);
                assert!(query.get("sell-scope").is_empty());
            }
            let connected = read(tool, "market-scope=connected&Oceania=false");
            if tool == "venture-analyzer" {
                assert!(connected.is_none());
            } else {
                let q = connected.unwrap();
                assert_eq!(q.get("buy"), "connected");
                if tool == "leve-analyzer" {
                    assert_eq!(q.get("sell-scope"), "region");
                }
                let classic = advanced::url(tool, "Gilgamesh", &q);
                assert!(
                    classic.contains("market-scope=connected") && classic.contains("Oceania=false")
                );
                assert!(read(tool, "market-scope=connected&Oceania=maybe").is_none());
            }
        }
        assert!(read("leve-analyzer", "market-scope=region&buy=world").is_none());
        assert!(read("venture-analyzer", "market-scope=world&sell-scope=region").is_none());
    }
    #[test]
    fn classic_sale_intervals_and_venture_assumptions_are_explicit() {
        let q = read(
            "vendor-resale",
            "v=1&next-sale=7d&roi=100&profit=1000&sort=profit&show-suspicious=false",
        )
        .unwrap();
        assert_eq!(q.get("suspicious"), "0");
        let rules: MetricFilters = serde_json::from_str(q.get("gf")).unwrap();
        assert_eq!(rules["sale_time"].op, FilterOp::Lt);
        assert_eq!(rules["sale_time"].value, "604800");
        let v = read(
            "venture-analyzer",
            "v=1&jobs=BTN,MIN&sort=avg-price&revenue=sale-avg&filter-outliers=true",
        )
        .unwrap();
        for (k, want) in [
            ("tax", "0"),
            ("reward", "any"),
            ("suspicious", "1"),
            ("outliers", "1"),
            ("rank", "average"),
            ("retainer-job", "BTN,MIN"),
        ] {
            assert_eq!(v.get(k), want);
        }
    }
    #[test]
    fn trend_chart_and_price_difference_have_independent_visibility() {
        let view = read("trends", "v=1&cols=trend,vwap").unwrap();
        assert_eq!(view.get("metrics"), "trend,vwap");
        let hidden = read("trends", "hide-cols=trend").unwrap();
        let fields = hidden.get("metrics").split(',').collect::<Vec<_>>();
        assert!(fields.contains(&"pct_change"));
        assert!(!fields.contains(&"trend"));
        assert_eq!(classic_column("trends", "trend"), Some("trend"));
    }

    #[test]
    fn a_classic_buy_world_beside_the_path_world_is_not_the_selling_world() {
        let path = |input: &str, world: Option<&str>| {
            let mut q = Query::parse(&format!("/?{input}").parse().unwrap());
            translate("flip-finder", &mut q, world).map(|()| q)
        };
        // Classic: sell on Gilgamesh (path), buy on Jenova (query).
        let q = path("world=Jenova", Some("Gilgamesh")).unwrap();
        assert_eq!(q.get("world"), "");
        assert_eq!(q.get("source"), "Jenova");
        assert_eq!(q.get("scan"), "all");
        assert!(supports("flip-finder", &q));
        // Topcoat's own form posts the selling world without a path world.
        let q = path("world=Jenova", None).unwrap();
        assert_eq!(q.get("world"), "Jenova");
        assert_eq!(q.get("source"), "");
        // The same world in both places is still just the selling world.
        let q = path("world=gilgamesh", Some("Gilgamesh")).unwrap();
        assert_eq!(q.get("world"), "gilgamesh");
        assert_eq!(q.get("scan"), "");
        // All trades already names the buying world in ?source=.
        let q = path("scan=all&world=Jenova", Some("Gilgamesh")).unwrap();
        assert_eq!(q.get("world"), "Jenova");
    }

    #[test]
    fn a_classic_world_filter_wins_over_its_datacenter_filter() {
        let q = read("flip-finder", "v=1&world=Jenova&datacenter=Aether").unwrap();
        assert_eq!(q.get("source"), "Jenova");
        assert_eq!(q.get("datacenter"), "");
        let q = read("flip-finder", "v=1&world=&datacenter=Aether").unwrap();
        assert_eq!(q.get("source"), "Aether");
    }

    #[test]
    fn classic_only_columns_and_conflicts_fall_back_without_losing_filters() {
        assert!(read("venture-analyzer", "show-cols=market-sellers").is_some());
        assert!(
            read(
                "venture-analyzer",
                "hide-cols=avg-price&show-cols=market-sale-median"
            )
            .is_some()
        );
        for raw in [
            "cols=profit,level",
            "v=2",
            "cols=profit&metrics=profit",
            "sort=velocity&rank=price",
            "buy=world&buy-scope=region",
            "require-hq=unknown",
            "v=1&gf=bad",
            "sell-scope=region&cols=listing-continent",
        ] {
            assert!(read("recipe-analyzer", raw).is_none(), "{raw}");
        }
    }

    #[test]
    fn classic_urls_without_version_marker_translate_and_validate() {
        type Case = (&'static str, &'static str, &'static [Pair]);
        let cases: &[Case] = &[
            // Flip Finder All-Trades params without v=1
            ("flip-finder", "roi=50", &[("scan", "all"), ("roi", "50")]),
            (
                "flip-finder",
                "category=48",
                &[("scan", "all"), ("category", "48")],
            ),
            (
                "flip-finder",
                "last-sold=7d",
                &[("scan", "all"), ("last-sold", "7d")],
            ),
            (
                "flip-finder",
                "roi=50&category=48&last-sold=7d",
                &[
                    ("scan", "all"),
                    ("roi", "50"),
                    ("category", "48"),
                    ("last-sold", "7d"),
                ],
            ),
            // Recipe Analyzer classic flags without v=1
            (
                "recipe-analyzer",
                "sold=true",
                &[("sold-only", "1"), ("sold", "")],
            ),
            (
                "recipe-analyzer",
                "sold=false",
                &[("sold-only", "0"), ("sold", "")],
            ),
            ("recipe-analyzer", "subcrafts=true", &[("subcrafts", "1")]),
            ("recipe-analyzer", "subcrafts=false", &[("subcrafts", "0")]),
            ("recipe-analyzer", "on-hand=true", &[("on-hand", "1")]),
            ("recipe-analyzer", "on-hand=false", &[("on-hand", "0")]),
            (
                "recipe-analyzer",
                "sold=true&subcrafts=true&on-hand=true",
                &[("sold-only", "1"), ("subcrafts", "1"), ("on-hand", "1")],
            ),
            // FC Crafting on-hand boolean without v=1
            (
                "fc-crafting-analyzer",
                "on-hand=true",
                &[
                    ("on-hand", "1"),
                    ("buy", "region"),
                    ("partial", "1"),
                    ("profit", ""),
                ],
            ),
            (
                "fc-crafting-analyzer",
                "on-hand=false",
                &[
                    ("on-hand", "0"),
                    ("buy", "region"),
                    ("partial", "1"),
                    ("profit", ""),
                ],
            ),
            // Vendor Resale & Venture Analyzer tax boolean without v=1
            (
                "vendor-resale",
                "tax=true",
                &[
                    ("tax", "1"),
                    ("rank", "roi"),
                    ("suspicious", "1"),
                    ("profit", ""),
                ],
            ),
            (
                "vendor-resale",
                "tax=false",
                &[
                    ("tax", "0"),
                    ("rank", "roi"),
                    ("suspicious", "1"),
                    ("profit", ""),
                ],
            ),
            (
                "venture-analyzer",
                "tax=true",
                &[
                    ("tax", "1"),
                    ("sell-scope", "region"),
                    ("reward", "any"),
                    ("suspicious", "1"),
                ],
            ),
            (
                "venture-analyzer",
                "tax=false",
                &[
                    ("tax", "0"),
                    ("sell-scope", "region"),
                    ("reward", "any"),
                    ("suspicious", "1"),
                ],
            ),
            // Flip Finder scan=all combined with classic layout or sort params
            (
                "flip-finder",
                "scan=all&sort=profit-per-day",
                &[("scan", "all"), ("rank", "profit_per_day"), ("sort", "")],
            ),
            (
                "flip-finder",
                "scan=all&cols=roi,world,sale_estimate",
                &[
                    ("scan", "all"),
                    ("metrics", "quality,profit,roi,cost,price,source"),
                    ("cols", ""),
                ],
            ),
            (
                "flip-finder",
                "scan=all&hide-cols=drift&col-widths=buy_price.140",
                &[("scan", "all"), ("col-widths", "cost.140")],
            ),
            (
                "flip-finder",
                "scan=all&world=Gilgamesh&sort=buy-price&cols=roi,world",
                &[
                    ("scan", "all"),
                    ("world", "Gilgamesh"),
                    ("source", ""),
                    ("rank", "cost"),
                    ("metrics", "quality,profit,roi,cost,source"),
                ],
            ),
            (
                "flip-finder",
                "scan=all&world=Gilgamesh&source=Cactuar&sort=last-sold",
                &[
                    ("scan", "all"),
                    ("world", "Gilgamesh"),
                    ("source", "Cactuar"),
                    ("rank", "sold"),
                ],
            ),
            (
                "flip-finder",
                "scan=all&tax=false&cross=true",
                &[("scan", "all"), ("tax", "0"), ("cross", "1")],
            ),
        ];

        for &(tool, input, expected) in cases {
            let mut q = Query::parse(&format!("/?{input}").parse().unwrap());
            assert!(
                translate(tool, &mut q, Some("Gilgamesh")).is_some(),
                "translate failed for {tool}?{input}"
            );
            assert!(
                supports(tool, &q),
                "supports failed for {tool}?{input} -> {:?}",
                q.0
            );
            for &(key, want) in expected {
                assert_eq!(q.get(key), want, "{tool}?{input}: key {key}");
            }
        }
    }

    #[test]
    fn native_topcoat_flags_stay_untouched_and_ambiguous_mixes_decline() {
        // Native Topcoat 0/1 flags and Quick Picks sold bucket must not trigger classic defaults.
        let quick = read("flip-finder", "sold=Day").unwrap();
        assert_eq!(quick.get("scan"), "");
        assert_eq!(quick.get("sold"), "Day");

        let recipe_gf = form_urlencoded::Serializer::new(String::new())
            .append_pair("subcrafts", "1")
            .append_pair("on-hand", "1")
            .append_pair("gf", r#"{"daily_sales":{"op":"range","value":"2,"}}"#)
            .finish();
        let recipe = read("recipe-analyzer", &recipe_gf).unwrap();
        assert_eq!(recipe.get("subcrafts"), "1");
        assert_eq!(recipe.get("on-hand"), "1");

        let fc = read("fc-crafting-analyzer", "on-hand=1").unwrap();
        assert_eq!(fc.get("buy"), "");
        assert_eq!(fc.get("partial"), "");

        let resale = read("vendor-resale", "tax=0").unwrap();
        assert_eq!(resale.get("suspicious"), "");
        assert!(!resale.0.contains_key("profit"));

        let venture = read("venture-analyzer", "tax=1").unwrap();
        assert_eq!(venture.get("sell-scope"), "");
        assert_eq!(venture.get("reward"), "");
        assert_eq!(venture.get("suspicious"), "");

        // Conflicting, ambiguous, or invalid inputs must still decline conversion.
        for (tool, raw) in [
            ("flip-finder", "v=1&scan=all"),
            ("flip-finder", "v=1&scan=all&world=Leviathan"),
            ("flip-finder", "v=1&scan=all&cols=roi"),
            ("flip-finder", "scan=quick&sort=profit"),
            ("flip-finder", "scan=all&sort=profit&rank=roi"),
            ("flip-finder", "scan=all&cols=roi&metrics=profit"),
            ("flip-finder", "scan=all&cols=roi,unknown"),
            ("flip-finder", "scan=all&sort=unknown"),
            ("flip-finder", "scan=all&name=ore&q=ingot"),
            ("flip-finder", "scan=all&max-price=100&max-cost=200"),
            ("flip-finder", "scan=all&next-sale=1d&next=2d"),
            ("flip-finder", "scan=all&filter-outliers=true&outliers=0"),
            ("flip-finder", "scan=all&datacenter=Aether&sort=profit"),
            ("flip-finder", "roi=-5"),
            ("flip-finder", "last-sold=bogus"),
            ("flip-finder", "category=999999"),
            ("recipe-analyzer", "sold=true&sold-only=0"),
            ("recipe-analyzer", "sold=true&sold-only=1"),
            ("recipe-analyzer", "sold=maybe"),
            ("recipe-analyzer", "subcrafts=maybe"),
            ("recipe-analyzer", "on-hand=maybe"),
            ("recipe-analyzer", "subcrafts=true&sort=velocity&rank=price"),
            ("recipe-analyzer", "tax=true"),
            ("fc-crafting-analyzer", "on-hand=maybe"),
            ("vendor-resale", "tax=maybe"),
            ("venture-analyzer", "tax=maybe"),
        ] {
            assert!(
                read(tool, raw).is_none(),
                "expected decline for {tool}?{raw}"
            );
        }
    }

    #[test]
    fn starting_views_in_localizes_preset_titles_for_japanese() {
        use ultros_app::i18n::Locale;
        for (tool, _) in TOOLS {
            let en = starting_views_in(tool, Locale::en);
            let ja = starting_views_in(tool, Locale::ja);
            assert_eq!(en.len(), ja.len(), "{tool}");
            assert!(!ja.is_empty(), "{tool}");
            assert_eq!(en[0].label, "Recommended");
            assert_eq!(ja[0].label, "おすすめ");
            assert_eq!(en[0].query, ja[0].query);
        }
        let en_recipes = starting_views_in("recipe-analyzer", Locale::en);
        let ja_recipes = starting_views_in("recipe-analyzer", Locale::ja);
        assert_ne!(en_recipes[0].description, ja_recipes[0].description);
    }
}
