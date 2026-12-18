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
        ("leve-analyzer", "reward") => Some("revenue"),
        ("leve-analyzer", "cost") | ("leve-analyzer" | "venture-analyzer", "level") => Some(rank),
        ("venture-analyzer", "price") => Some("unit-price"),
        ("leve-analyzer" | "venture-analyzer", "average") => Some("avg-price"),
        ("vendor-resale", "sale_time") => Some("sale-time"),
        ("venture-analyzer", "value") | (_, "profit") => Some("profit"),
        ("leve-analyzer" | "venture-analyzer", "daily_sales") => Some("daily-sales"),
        ("scrip-sources", "amount" | "cost" | "efficiency") => Some(rank),
        _ => None,
    }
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
    if let Some(filters) = legacy::classic_rules(tool, q) {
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
        if !value.is_empty() && !(tool == "vendor-sell" && key == "roi") {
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
                ("hide-suspicious", !show_suspicious(tool, q)),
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
            if let Some(days) = match q.get("sold") {
                "Day" => Some("1d"),
                "Week" => Some("7d"),
                "Month" => Some("1M"),
                _ => None,
            } {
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
}
