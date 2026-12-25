//! Translate only controls with the same meaning in the interactive grid.
//! In particular a recent-sale count is not the recipe grid's daily rate.
use super::*;

fn token<'a>(tool: &str, rank: &'a str) -> Option<&'a str> {
    match (tool, rank) {
        ("recipe-analyzer", "profit_per_day") => Some("profit-per-day"),
        ("recipe-analyzer" | "fc-crafting-analyzer", "daily_sales") => Some("velocity"),
        ("recipe-analyzer", "units") => Some("volume"),
        ("recipe-analyzer" | "fc-crafting-analyzer", "roi" | "cost" | "price") => Some(rank),
        ("flip-finder", "cost") => Some("buy-price"),
        ("flip-finder", "profit_per_day") => Some("profit-per-day"),
        ("flip-finder", "sold") => Some("last-sold"),
        ("flip-finder", "tax" | "drift") => Some(rank),
        ("flip-finder" | "vendor-resale", "roi") => Some(rank),
        ("vendor-resale", "cost") | ("vendor-sell", "price") => Some("vendor-price"),
        ("vendor-resale", "price") => Some("market-price"),
        ("vendor-sell", "roi") => Some("margin"),
        ("vendor-sell", "cost") => Some("listing"),
        ("vendor-sell", "listing" | "tax") => Some(rank),
        ("leve-analyzer", "reward") => Some("revenue"),
        ("leve-analyzer", "cost") | ("leve-analyzer" | "venture-analyzer", "level") => Some(rank),
        ("venture-analyzer", "price") => Some("unit-price"),
        ("leve-analyzer" | "venture-analyzer", "average") => Some("avg-price"),
        ("vendor-resale", "sale_time") => Some("sale-time"),
        ("venture-analyzer", "value") | (_, "profit") => Some("profit"),
        ("leve-analyzer" | "venture-analyzer", "daily_sales") => Some("daily-sales"),
        ("scrip-sources", "amount" | "cost" | "efficiency") => Some(rank),
        ("trends", "unit_volume") => Some("units"),
        ("trends", "pct_change") => Some("pct"),
        ("trends", "sales_per_day") => Some("spd"),
        ("trends", "price" | "vwap") => Some(rank),
        _ => None,
    }
}

/// Carry Topcoat's shortcut filters into Classic's `gf` payload whenever the
/// Classic grid exposes a metric with the same meaning. Explicit `gf` rules
/// always keep precedence over shortcut filters.
fn classic_filters(tool: &str, q: &Query) -> Option<String> {
    use ultros_grid_core::metrics::{FilterOp, MetricFilter};

    let mut rules = legacy::classic_filter_map(tool, q);
    let item = q.get("q").trim();
    if tool != "flip-finder" && !item.is_empty() {
        rules.entry("item".into()).or_insert_with(|| MetricFilter {
            op: FilterOp::Contains,
            value: item.to_owned(),
        });
    }
    if !q.get("max-cost").is_empty() {
        let column = match tool {
            "recipe-analyzer" | "fc-crafting-analyzer" | "leve-analyzer" | "scrip-sources" => {
                Some("cost")
            }
            "vendor-resale" => Some("vendor-price"),
            _ => None,
        };
        if let Some(column) = column {
            rules
                .entry(column.into())
                .or_insert_with(|| MetricFilter::range(None, Some(q.get("max-cost").to_owned())));
        }
    }
    if matches!(tool, "leve-analyzer" | "venture-analyzer") {
        let min = (!q.get("min-level").is_empty()).then(|| q.get("min-level").to_owned());
        let max = (!q.get("max-level").is_empty()).then(|| q.get("max-level").to_owned());
        if min.is_some() || max.is_some() {
            rules
                .entry("level".into())
                .or_insert_with(|| MetricFilter::range(min, max));
        }
    }
    if !q.get("vel").is_empty() {
        let column = match tool {
            "leve-analyzer" | "venture-analyzer" => Some("daily-sales"),
            "trends" => Some("sales-per-day"),
            _ => None,
        };
        if let Some(column) = column {
            rules
                .entry(column.into())
                .or_insert_with(|| MetricFilter::range(Some(q.get("vel").to_owned()), None));
        }
    }
    if let Some(quality) = match q.get("quality") {
        "hq" => Some("HQ"),
        "nq" => Some("NQ"),
        _ => None,
    } {
        let column = match tool {
            "vendor-sell" => Some("hq"),
            "trends" => Some("market-quality"),
            _ => None,
        };
        if let Some(column) = column {
            rules.entry(column.into()).or_insert_with(|| MetricFilter {
                op: FilterOp::Eq,
                value: quality.into(),
            });
        }
    }
    if tool == "vendor-sell" && !q.get("roi").is_empty() {
        rules
            .entry("margin".into())
            .or_insert_with(|| MetricFilter::range(Some(q.get("roi").to_owned()), None));
    }
    if tool == "flip-finder" && !q.get("max-roi").is_empty() {
        let min = (!q.get("roi").is_empty()).then(|| q.get("roi").to_owned());
        rules
            .entry("roi".into())
            .or_insert_with(|| MetricFilter::range(min, Some(q.get("max-roi").to_owned())));
    }
    (!rules.is_empty())
        .then(|| serde_json::to_string(&rules).ok())
        .flatten()
}

pub(super) fn url(tool: &str, world: &str, q: &Query) -> String {
    let mut path = format!("/{tool}");
    if !world.is_empty() {
        path.push('/');
        path.push_str(world);
    }
    path.push('?');
    let mut params = form_urlencoded::Serializer::new(String::new());
    params.append_pair("full", "1");
    params.append_pair("v", "1");
    let rank = active_rank(tool, q);
    if let Some(sort) = token(tool, rank)
        .map(str::to_owned)
        .or_else(|| legacy::classic_column(tool, rank).map(|key| format!("grid:{key}")))
    {
        params.append_pair("sort", &sort);
        params.append_pair("dir", if ascending(rank, q) { "asc" } else { "desc" });
    }
    if let Some(filters) = classic_filters(tool, q) {
        params.append_pair("gf", &filters);
    }
    let columns = q
        .get("metrics")
        .split(',')
        .filter_map(|k| legacy::classic_column(tool, k))
        .collect::<Vec<_>>();
    if !columns.is_empty() {
        params.append_pair("cols", &columns.join(","));
        params.append_pair("col-order", &format!("item.{}", columns.join(".")));
        if !q.get("col-widths").is_empty() {
            let schema = columns::menu(tool, q);
            let widths = legacy::widths(q, &schema)
                .into_iter()
                .filter_map(|(key, n)| {
                    Some(format!("{}.{n:.0}", legacy::classic_column(tool, &key)?))
                })
                .collect::<Vec<_>>();
            if !widths.is_empty() {
                params.append_pair("col-widths", &widths.join("."));
            }
        }
    }
    if let Some((code, name)) = crate::web::agent::normalize_crafter_job(q.get("job")) {
        params.append_pair(
            "job",
            if matches!(tool, "recipe-analyzer" | "leve-analyzer") {
                code
            } else {
                name
            },
        );
    }
    for key in [
        "profit",
        "category",
        "roi",
        "scrip",
        "cost-basis",
        "revenue",
        "last-sold",
        "window",
    ] {
        let value = q.get(key);
        if !value.is_empty()
            && !(tool == "vendor-sell" && key == "roi")
            && !(tool == "flip-finder" && key == "roi" && !q.get("max-roi").is_empty())
        {
            params.append_pair(key, value);
        }
    }
    if tool == "recipe-analyzer" && !q.get("sell-scope").is_empty() {
        params.append_pair("sell-scope", q.get("sell-scope"));
    }
    if signals::purchase_scope(tool) || tool == "venture-analyzer" {
        params.append_pair("market-scope", signals::market_scope(q, tool));
        for &region in ultros_app::CONNECTED_REGIONS {
            if q.get(region) == "false" {
                params.append_pair(region, "false");
            }
        }
    }
    if matches!(tool, "scrip-sources" | "venture-analyzer")
        && !q.get("item").is_empty()
        && q.get("page").is_empty()
    {
        params.append_pair("item", q.get("item"));
    }
    if matches!(tool, "vendor-resale" | "flip-finder") {
        if !q.get("sales").is_empty() {
            params.append_pair("sales", q.get("sales"));
        }
        params.append_pair("tax", if q.get("tax") == "0" { "false" } else { "true" });
        params.append_pair(
            "show-suspicious",
            if q.get("suspicious") == "1" {
                "true"
            } else {
                "false"
            },
        );
    }
    if matches!(tool, "recipe-analyzer" | "fc-crafting-analyzer") {
        params.append_pair(
            "on-hand",
            if q.get("on-hand") == "1" {
                "true"
            } else {
                "false"
            },
        );
    }
    match tool {
        "recipe-analyzer" => {
            if !q.get("vel").is_empty() {
                params.append_pair("min-sales", q.get("vel"));
            }
            if !q.get("buy").is_empty() {
                params.append_pair("buy-scope", q.get("buy"));
            }
            for (key, enabled) in [
                ("subcrafts", q.get("subcrafts") == "1"),
                ("shards-exclude", q.get("crystals") != "1"),
                ("require-hq", q.get("hq") == "1"),
                ("filter-outliers", q.get("outliers") == "1"),
                ("hide-suspicious", !show_suspicious(q)),
                ("sold", q.get("sold-only") == "1"),
            ] {
                params.append_pair(key, if enabled { "true" } else { "false" });
            }
        }
        "fc-crafting-analyzer" => {
            if !q.get("vel").is_empty() {
                params.append_pair("min-sales", q.get("vel"));
            }
            params.append_pair(
                "complete-prices",
                if q.get("partial") == "1" {
                    "false"
                } else {
                    "true"
                },
            );
            params.append_pair(
                "shards-exclude",
                if q.get("crystals") == "1" {
                    "false"
                } else {
                    "true"
                },
            );
        }
        "scrip-sources" => {
            params.append_pair(
                "complete-prices",
                if q.get("partial") == "1" {
                    "false"
                } else {
                    "true"
                },
            );
        }
        "leve-analyzer" | "venture-analyzer" => {
            if !q.get("retainer-job").is_empty() {
                params.append_pair("jobs", q.get("retainer-job"));
            }
            params.append_pair(
                "filter-outliers",
                if q.get("outliers") == "1" {
                    "true"
                } else {
                    "false"
                },
            );
        }
        "flip-finder" => {
            for (key, alias) in [
                ("q", "name"),
                ("vel", "vel"),
                ("max-cost", "max-price"),
                ("quality", "quality"),
                ("source", "world"),
                ("min-buy", "min-buy"),
                ("ppd", "ppd"),
                ("drift", "drift"),
                ("min-volume", "min-volume"),
                ("confidence", "confidence"),
                ("next", "next-sale"),
            ] {
                if !q.get(key).is_empty() {
                    params.append_pair(alias, q.get(key));
                }
            }
            if flips::full(q) {
                for (key, alias) in [("outliers", "filter-outliers"), ("cross", "cross")] {
                    params.append_pair(alias, if q.get(key) == "1" { "true" } else { "false" });
                }
                for &region in ultros_app::CONNECTED_REGIONS {
                    if q.get(region) == "false" {
                        params.append_pair(region, "false");
                    }
                }
            }
            if q.get("last-sold").is_empty()
                && let Some(days) = match q.get("sold") {
                    "Day" => Some("1d"),
                    "Week" => Some("7d"),
                    "Month" => Some("1M"),
                    _ => None,
                }
            {
                params.append_pair("last-sold", days);
            }
        }
        "trends" => {
            params.append_pair(
                "show_suspicious",
                if q.get("suspicious") == "1" {
                    "true"
                } else {
                    "false"
                },
            );
        }
        _ => {}
    }
    if !q.get("lang").is_empty() {
        params.append_pair("lang", q.get("lang"));
    }
    path.push_str(&params.finish());
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carry_pricing_without_reinterpreting_counts_or_layout_keys() {
        let q=Query::parse(&"/?metrics=tax,profit&sales=10&vel=2.5&hq=1&crystals=1&buy=world&cost-basis=sale-avg&revenue=sale-median&window=30&rank=profit_per_day&dir=asc&job=Blacksmith".parse().unwrap());
        let link = url("recipe-analyzer", "Gilgamesh", &q);
        assert!(link.starts_with("/recipe-analyzer/Gilgamesh?full=1"));
        let classic = Query::parse(&link.parse().unwrap());
        for (key, value) in [
            ("min-sales", "2.5"),
            ("sales", ""),
            ("metrics", ""),
            ("buy-scope", "world"),
            ("shards-exclude", "false"),
            ("require-hq", "true"),
            ("cost-basis", "sale-avg"),
            ("window", "30"),
            ("sort", "profit-per-day"),
            ("dir", "asc"),
            ("job", "BSM"),
        ] {
            assert_eq!(classic.get(key), value, "{key}");
        }
    }

    #[test]
    fn full_link_recovers_classic_filters_sort_and_layout() {
        let mut query = Query::parse(&"/?v=1&cols=listing-world,rev-sale-median&col-order=rev-sale-median.listing-world&col-widths=rev-sale-median.180&listing-world=Faerie&sort=grid:market-sale-median&dir=asc".parse().unwrap());
        legacy::translate("recipe-analyzer", &mut query, None).unwrap();
        let full = url("recipe-analyzer", "Gilgamesh", &query);
        let mut classic = Query::parse(&full.parse().unwrap());
        assert_eq!(classic.get("full"), "1");
        assert_eq!(classic.get("sort"), "grid:market-sale-median");
        assert!(classic.get("cols").contains("rev-sale-median"));
        assert!(classic.get("col-widths").contains("rev-sale-median.180"));
        assert!(classic.get("gf").contains("listing-world"));
        legacy::translate("recipe-analyzer", &mut classic, None).unwrap();
        for key in ["metrics", "gf", "rank", "dir", "col-widths"] {
            assert_eq!(query.get(key), classic.get(key), "{key}");
        }
    }

    #[test]
    fn trends_sorts_map_to_classic_tokens_and_round_trip() {
        for (rank, expected_sort) in [
            ("unit_volume", "units"),
            ("pct_change", "pct"),
            ("sales_per_day", "spd"),
            ("price", "price"),
            ("vwap", "vwap"),
            ("sales_count", "grid:sales"),
            ("confidence", "grid:confidence"),
        ] {
            for dir in ["desc", "asc"] {
                let q = Query::parse(&format!("/?rank={rank}&dir={dir}").parse().unwrap());
                assert!(supports("trends", &q), "{rank} {dir}");
                let href = url("trends", "Gilgamesh", &q);
                let mut classic = Query::parse(&href.parse().unwrap());
                assert_eq!(classic.get("sort"), expected_sort, "{rank} {dir}");
                assert_eq!(classic.get("dir"), dir, "{rank} {dir}");
                legacy::translate("trends", &mut classic, Some("Gilgamesh")).unwrap();
                assert!(
                    supports("trends", &classic),
                    "{rank} {dir} -> {:?}",
                    classic.0
                );
                assert_eq!(classic.get("rank"), rank, "{rank} {dir}");
                assert_eq!(classic.get("dir"), dir, "{rank} {dir}");
            }
        }
        // Classic Trends has no gil_volume metric, so the server-only default omits sort.
        for input in ["", "rank=gil_volume"] {
            let q = Query::parse(&format!("/?{input}").parse().unwrap());
            let href = url("trends", "Gilgamesh", &q);
            let classic = Query::parse(&href.parse().unwrap());
            assert_eq!(classic.get("sort"), "", "{input}");
            assert_eq!(classic.get("dir"), "", "{input}");
        }
    }

    #[test]
    fn topcoat_filters_preserve_supported_classic_controls_and_round_trip() {
        use ultros_grid_core::metrics::{FilterOp, MetricFilter, MetricFilters};

        let parse_gf =
            |q: &Query| -> MetricFilters { serde_json::from_str(q.get("gf")).unwrap_or_default() };

        type Param = (&'static str, &'static str);
        type Rule = (&'static str, FilterOp, &'static str);
        type Case = (
            &'static str,
            &'static str,
            &'static [Param],
            &'static [Rule],
            &'static [&'static str],
        );

        let cases: &[Case] = &[
            (
                "trends",
                "q=Materia&vel=5&quality=hq&category=48&window=7&suspicious=0&rank=sales_per_day&dir=asc",
                &[
                    ("sort", "spd"),
                    ("dir", "asc"),
                    ("category", "48"),
                    ("window", "7"),
                    ("show_suspicious", "false"),
                ],
                &[
                    ("item", FilterOp::Contains, "Materia"),
                    ("sales-per-day", FilterOp::Range, "5,"),
                    ("market-quality", FilterOp::Eq, "HQ"),
                ],
                &["vel", "quality", "q"],
            ),
            (
                "recipe-analyzer",
                "q=Ingot&max-cost=5000&min-level=50&max-level=90&vel=1.5&profit=1000&job=BSM",
                &[("profit", "1000"), ("min-sales", "1.5"), ("job", "BSM")],
                &[
                    ("item", FilterOp::Contains, "Ingot"),
                    ("cost", FilterOp::Range, ",5000"),
                ],
                &["min-level", "max-level", "max-cost", "q"],
            ),
            (
                "fc-crafting-analyzer",
                "q=Submersible&max-cost=200000&vel=0.5&profit=50000&roi=20&on-hand=1",
                &[
                    ("profit", "50000"),
                    ("roi", "20"),
                    ("min-sales", "0.5"),
                    ("on-hand", "true"),
                ],
                &[
                    ("item", FilterOp::Contains, "Submersible"),
                    ("cost", FilterOp::Range, ",200000"),
                ],
                &["max-cost", "q"],
            ),
            (
                "leve-analyzer",
                "q=Cookie&max-cost=2000&min-level=70&max-level=80&vel=2&profit=5000&job=CUL",
                &[("profit", "5000"), ("job", "CUL")],
                &[
                    ("item", FilterOp::Contains, "Cookie"),
                    ("cost", FilterOp::Range, ",2000"),
                    ("level", FilterOp::Range, "70,80"),
                    ("daily-sales", FilterOp::Range, "2,"),
                ],
                &["min-level", "max-level", "max-cost", "vel", "q"],
            ),
            (
                "leve-analyzer",
                "min-level=80",
                &[],
                &[("level", FilterOp::Range, "80,")],
                &["min-level"],
            ),
            (
                "venture-analyzer",
                "q=Ore&min-level=80&max-level=100&vel=3.5&profit=10000&retainer-job=MIN,BTN&rank=daily_sales",
                &[
                    ("sort", "daily-sales"),
                    ("profit", "10000"),
                    ("jobs", "MIN,BTN"),
                ],
                &[
                    ("item", FilterOp::Contains, "Ore"),
                    ("level", FilterOp::Range, "80,100"),
                    ("daily-sales", FilterOp::Range, "3.5,"),
                ],
                &[
                    "min-level",
                    "max-level",
                    "vel",
                    "q",
                    "tax",
                    "show-suspicious",
                ],
            ),
            (
                "vendor-resale",
                "q=Dye&max-cost=500&vel=2&profit=1000&roi=100&sales=5&tax=0&suspicious=1",
                &[
                    ("profit", "1000"),
                    ("roi", "100"),
                    ("sales", "5"),
                    ("tax", "false"),
                    ("show-suspicious", "true"),
                ],
                &[
                    ("item", FilterOp::Contains, "Dye"),
                    ("vendor-price", FilterOp::Range, ",500"),
                ],
                &["max-cost", "vel", "q"],
            ),
            (
                "vendor-sell",
                "q=Ring&quality=nq&roi=25&max-cost=500&profit=100&category=48&buy=region",
                &[
                    ("profit", "100"),
                    ("category", "48"),
                    ("market-scope", "region"),
                ],
                &[
                    ("item", FilterOp::Contains, "Ring"),
                    ("hq", FilterOp::Eq, "NQ"),
                    ("margin", FilterOp::Range, "25,"),
                ],
                &["roi", "quality", "max-cost", "q"],
            ),
            (
                "scrip-sources",
                "q=Rarefied&max-cost=10000&scrip=OrangeCrafters&job=CUL&buy=region",
                &[
                    ("scrip", "OrangeCrafters"),
                    ("job", "Culinarian"),
                    ("market-scope", "region"),
                ],
                &[
                    ("item", FilterOp::Contains, "Rarefied"),
                    ("cost", FilterOp::Range, ",10000"),
                ],
                &["max-cost", "q"],
            ),
            (
                "flip-finder",
                "q=Iron&max-cost=5000&vel=1&quality=hq&max-roi=300&sold=Week",
                &[
                    ("name", "Iron"),
                    ("max-price", "5000"),
                    ("vel", "1"),
                    ("quality", "hq"),
                    ("last-sold", "7d"),
                ],
                &[("roi", FilterOp::Range, ",300")],
                &["max-roi", "roi", "sold", "q"],
            ),
            (
                "flip-finder",
                "scan=all&roi=50&max-roi=300&q=Iron&source=Cactuar&tax=0&last-sold=2d&sold=Week",
                &[
                    ("name", "Iron"),
                    ("world", "Cactuar"),
                    ("tax", "false"),
                    ("last-sold", "2d"),
                ],
                &[("roi", FilterOp::Range, "50,300")],
                &["roi", "max-roi", "sold"],
            ),
        ];

        for &(tool, input, params, expected_gf, forbidden_params) in cases {
            let q = Query::parse(&format!("/?{input}").parse().unwrap());
            assert!(supports(tool, &q), "input invalid: {tool}?{input}");
            let href = url(tool, "Gilgamesh", &q);
            let mut classic = Query::parse(&href.parse().unwrap());
            for &(k, v) in params {
                assert_eq!(classic.get(k), v, "{tool}?{input}: param {k}");
            }
            for &k in forbidden_params {
                assert_eq!(
                    classic.get(k),
                    "",
                    "{tool}?{input}: unexpected param {k} in {href}"
                );
            }
            let gf = parse_gf(&classic);
            assert_eq!(
                gf.len(),
                expected_gf.len(),
                "{tool}?{input}: gf keys {:?} in {href}",
                gf.keys().collect::<Vec<_>>()
            );
            for &(col, op, val) in expected_gf {
                assert_eq!(
                    gf.get(col),
                    Some(&MetricFilter {
                        op,
                        value: val.to_owned()
                    }),
                    "{tool}?{input}: gf[{col}]"
                );
            }
            // Verify Classic never receives unsupported columns in gf (e.g. level on recipe-analyzer,
            // listing on vendor-sell for max-cost, daily-sales on vendor-resale).
            if tool == "recipe-analyzer" {
                assert!(!gf.contains_key("level"));
            }
            if tool == "vendor-sell" {
                assert!(!gf.contains_key("listing"));
            }
            if tool == "vendor-resale" {
                assert!(!gf.contains_key("daily-sales"));
            }
            // Round-trip back into Topcoat: every Classic handoff link must translate cleanly.
            legacy::translate(tool, &mut classic, Some("Gilgamesh"))
                .unwrap_or_else(|| panic!("round-trip translate failed for {tool}: {href}"));
            assert!(
                supports(tool, &classic),
                "round-trip supports failed for {tool}: {href} -> {:?}",
                classic.0
            );
        }

        // Explicit gf rules keep precedence over Topcoat shortcut filters.
        let explicit = form_urlencoded::Serializer::new(String::new())
            .append_pair("q", "Ore")
            .append_pair("max-cost", "5000")
            .append_pair(
                "gf",
                r#"{"item":{"op":"eq","value":"Iron Ingot"},"cost":{"op":"range","value":"100,200"}}"#,
            )
            .finish();
        let q = Query::parse(&format!("/?{explicit}").parse().unwrap());
        let href = url("recipe-analyzer", "Gilgamesh", &q);
        let classic = Query::parse(&href.parse().unwrap());
        let gf = parse_gf(&classic);
        assert_eq!(
            gf["item"],
            MetricFilter {
                op: FilterOp::Eq,
                value: "Iron Ingot".into(),
            }
        );
        assert_eq!(
            gf["cost"],
            MetricFilter {
                op: FilterOp::Range,
                value: "100,200".into(),
            }
        );
    }
}
