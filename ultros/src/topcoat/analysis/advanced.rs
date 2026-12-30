//! Translate only controls with the same meaning in the interactive grid.
//! In particular a recent-sale count is not the recipe grid's daily rate.
use super::*;
use ultros_grid_core::metrics::{FilterOp, MetricFilter, MetricFilters};

fn token<'a>(tool: &str, rank: &'a str) -> Option<&'a str> {
    match (tool, rank) {
        ("recipe-analyzer", "profit_per_day") => Some("profit-per-day"),
        // The native comparator counts stops. The grid metric is a set of names.
        ("recipe-analyzer", "trip_worlds") => Some("hop-worlds"),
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

fn classic_sort(tool: &str, rank: &str) -> Option<String> {
    token(tool, rank)
        .map(str::to_owned)
        .or_else(|| legacy::classic_column(tool, rank).map(|key| format!("grid:{key}")))
}

/// vendor_sell_line charges ceil(5% of listing) and saturates at i32::MAX.
/// An inclusive spending limit therefore admits listings up to floor(100L/105).
fn listing_limit(limit: u32) -> Option<String> {
    (limit < i32::MAX as u32).then(|| (u64::from(limit) * 100 / 105).to_string())
}

/// Classic can only filter gross venture revenue. Topcoat's net value is
/// floor(19 * gross / 20), so map both endpoints through the first gross
/// value meeting a given net minimum. One net value can span two gross values.
fn gross_venture_filter(rule: &MetricFilter) -> Option<MetricFilter> {
    fn first(net: f64) -> i128 {
        (u128::from(net as u64) * 20).div_ceil(19) as i128
    }
    let (min, max) = match rule.op {
        FilterOp::Missing | FilterOp::Present => return Some(rule.clone()),
        FilterOp::Eq | FilterOp::Ne => (Some(rule.value.as_str()), Some(rule.value.as_str())),
        _ => rule.range_sides()?,
    };
    let lower = min
        .map(|s| s.parse::<f64>())
        .transpose()
        .ok()?
        .map(|n| first(n.ceil()));
    let upper = max.map(|s| s.parse::<f64>()).transpose().ok()?.map(|n| {
        first(if rule.op == FilterOp::Lt {
            n.ceil()
        } else {
            n.floor() + 1.0
        }) - 1
    });
    if rule.op == FilterOp::Ne {
        // A single Classic rule cannot exclude two distinct gross amounts.
        let (lo, hi) = (lower?, upper?);
        return (lo >= hi).then(|| MetricFilter {
            op: FilterOp::Ne,
            value: if lo == hi { lo } else { -1 }.to_string(),
        });
    }
    Some(MetricFilter::range(
        lower.map(|n| n.to_string()),
        upper.map(|n| n.to_string()),
    ))
}

/// Describe changes to the rows or the ordering before leaving the report.
/// Use the same effective defaults as the pricing and ranking passes.
pub(super) fn notice_in(
    locale: Locale,
    tool: &str,
    q: &Query,
    rules: &MetricFilters,
    href: &str,
) -> Option<String> {
    let en = locale == Locale::en;
    let mut changes = Vec::new();
    let mut note = |when, label: &'static str, translated: &'static str| {
        if when {
            changes.push(if en { label } else { translated });
        }
    };
    match tool {
        "venture-analyzer" => {
            note(
                q.get("tax") != "0",
                "before tax",
                td_string!(locale, analyzer_pre_tax),
            );
            note(
                q.get("reward") != "any",
                "cheaper of NQ and HQ",
                td_string!(locale, market_cheapest_quality),
            );
            note(
                !show_suspicious(q),
                "flagged prices included",
                td_string!(locale, vendor_resale_suspicious_chip),
            );
        }
        "leve-analyzer" => {
            let buy = match signals::market_scope(q, tool) {
                "connected" => "region",
                scope => scope,
            };
            let sell = match q.get("sell-scope") {
                "" => "world",
                scope => scope,
            };
            note(
                q.get("method") != "market",
                "buy only",
                td_string!(locale, craft_choice_buy),
            );
            note(
                q.get("hq") != "any",
                "cheaper of NQ and HQ, base gil reward",
                td_string!(locale, market_cheapest_quality),
            );
            note(
                buy != sell,
                "rewards priced in the buying area",
                td_string!(locale, analyzer_price_scope),
            );
        }
        "recipe-analyzer" => {
            note(
                !q.get("min-level").is_empty() || !q.get("max-level").is_empty(),
                "no recipe level range",
                td_string!(locale, level),
            );
            note(
                q.get("all-levels") == "1",
                "saved crafter levels applied",
                td_string!(locale, crafter_levels_title),
            );
            note(
                q.get("sales").parse::<u32>().is_ok_and(|n| n > 0),
                "no recent sales minimum",
                td_string!(locale, market_stat_sales),
            );
            note(
                q.get("partial") != "1",
                "partial estimates included",
                td_string!(locale, lists_estimate_incomplete),
            );
        }
        "scrip-sources" => {
            note(
                q.get("prices") != "listings",
                "market listings only",
                td_string!(locale, market_listing_basis),
            );
            note(
                q.get("crystals") != "1",
                "crystals included",
                td_string!(locale, job_set_detail_materials_crystals),
            );
            note(
                q.get("subcrafts") == "1",
                "no subcrafts",
                td_string!(locale, recipe_analyzer_filter_subcrafts_label),
            );
            note(
                q.get("scrip").ends_with("Gatherers"),
                "crafting turn-ins only",
                td_string!(locale, scrip_sources_gatherers_unsupported_body),
            );
        }
        "vendor-resale" => {
            note(
                q.get("vel").parse::<f32>().is_ok_and(|n| n > 0.0),
                "no sales per day minimum",
                td_string!(locale, analyzer_filter_velocity_min_label),
            );
        }
        "flip-finder" => {
            note(
                !flips::full(q),
                "full market scan",
                td_string!(locale, grid_view_unrestricted),
            );
        }
        _ => {}
    }
    let search = q.get("q").trim();
    note(
        rules.iter().any(|(key, rule)| match (tool, key.as_str()) {
            ("venture-analyzer", "value") if q.get("tax") != "0" => {
                gross_venture_filter(rule).is_none()
            }
            ("recipe-analyzer", "trip_stops") => false,
            ("recipe-analyzer", "trip_worlds") => true,
            ("flip-finder", "sold") => !flips::full(q),
            _ => legacy::classic_column(tool, key).is_none(),
        }),
        "some column filters unavailable",
        td_string!(locale, grid_query_filter),
    );
    note(
        q.get("metrics")
            .split(',')
            .any(|key| !key.is_empty() && legacy::classic_column(tool, key).is_none()),
        "some columns unavailable",
        td_string!(locale, analyzer_columns_button),
    );
    if classic_sort(tool, active_rank(tool, q)).is_none() {
        let (label, translated) = match tool {
            "flip-finder" => (
                "sorted by profit per day",
                td_string!(locale, analyzer_col_profit_per_day),
            ),
            "trends" => (
                "sorted by units traded",
                td_string!(locale, market_history_units_traded),
            ),
            "vendor-resale" => ("sorted by ROI", td_string!(locale, roi)),
            "scrip-sources" => (
                "sorted by gil per scrip",
                td_string!(locale, topcoat_sort_by),
            ),
            "venture-analyzer" => ("sorted by total value", td_string!(locale, profit)),
            _ => ("sorted by profit", td_string!(locale, profit)),
        };
        note(true, label, translated);
    }
    let restorable = href.contains("#tc-back=");
    note(
        !restorable,
        "view too long to restore automatically",
        td_string!(locale, topcoat_view_too_long),
    );
    // TableFilter matches separate words and also checks English names.
    // Classic has a single predicate on the displayed item name.
    if !search.is_empty() && rules.contains_key("item") {
        changes.push(
            [
                "only the item column filter applies",
                "アイテム列のフィルターのみ適用",
                "Nur der Filter der Gegenstandsspalte gilt",
                "Seul le filtre de la colonne Objet s’applique",
                "아이템 열 필터만 적용",
                "仅应用物品列筛选条件",
                "僅套用物品欄篩選條件",
            ][i18n::locale_index(locale)],
        );
    } else if !search.is_empty() && (!en || search.contains(char::is_whitespace)) {
        changes.push(
            [
                "item search matches one phrase in the displayed language",
                "表示言語で検索語をひとまとまりとして照合",
                "Die Gegenstandssuche sucht die ganze Wortgruppe in der Anzeigesprache",
                "La recherche utilise une seule expression dans la langue affichée",
                "표시 언어로 검색어 전체가 일치하는 아이템 검색",
                "使用当前显示语言按完整短语搜索物品",
                "使用目前顯示語言按完整片語搜尋物品",
            ][i18n::locale_index(locale)],
        );
    }
    if changes.is_empty() {
        return None;
    }
    let heading = [
        "Changes in Classic",
        "クラシックで変わる項目",
        "Änderungen in Classic",
        "Changements dans Classic",
        "클래식에서 달라지는 항목",
        "经典版中的变化",
        "經典版中的變化",
    ][i18n::locale_index(locale)];
    let back = if restorable {
        [
            "Return to Beta before editing to keep this view.",
            "この表示を保つには編集前にベータ版に戻ってください。",
            "Vor dem Bearbeiten zur Beta zurückkehren, um diese Ansicht zu behalten.",
            "Revenez à la bêta avant toute modification pour garder cette vue.",
            "이 보기를 유지하려면 편집 전에 베타로 돌아가세요.",
            "如需保留此视图，请在编辑前返回测试版。",
            "如需保留此檢視，請在編輯前返回測試版。",
        ]
    } else {
        [
            "Use your browser’s Back button to restore this view.",
            "ブラウザーの戻るボタンでこの表示に戻れます。",
            "Mit der Zurück-Taste des Browsers zu dieser Ansicht zurückkehren.",
            "Utilisez le bouton Retour du navigateur pour retrouver cette vue.",
            "브라우저의 뒤로 가기 버튼으로 이 보기를 복원하세요.",
            "请使用浏览器的后退按钮还原此视图。",
            "請使用瀏覽器的上一頁按鈕還原此檢視。",
        ]
    };
    let back = back[i18n::locale_index(locale)];
    Some(format!("{heading} · {} · {back}", changes.join(" · ")))
}

/// Classic's resolve_filters skips shortcuts on a column already in gf.
/// Topcoat applies both, so intersect their inclusive numeric bounds. Keep
/// the explicit predicate when it cannot be combined in a single range.
fn add_bounds(rules: &mut MetricFilters, column: &str, min: Option<String>, max: Option<String>) {
    let Some(rule) = rules.get_mut(column) else {
        rules.insert(column.into(), MetricFilter::range(min, max));
        return;
    };
    let number = |s: &str| s.parse::<f64>().unwrap_or(f64::NAN);
    if rule.op == FilterOp::Lt && min.is_some() {
        // Adding a floor needs an inclusive range. Use the preceding value
        // for fractional rates and the preceding integer for discrete fields.
        let upper = number(&rule.value).next_down();
        if !upper.is_finite() {
            return;
        }
        let upper = match column {
            "profit" | "level" | "margin" | "buy_price" => upper.floor(),
            _ => upper,
        };
        *rule = MetricFilter::range(None, Some(upper.to_string()));
    }
    let Some((low, high)) = rule.range_sides() else {
        return;
    };
    let min = min.filter(|s| low.is_none_or(|l| number(s) > number(l)));
    let max = max.filter(|s| high.is_none_or(|h| number(s) < number(h)));
    if min.is_some() || max.is_some() {
        *rule = MetricFilter::range(
            min.or_else(|| low.map(str::to_owned)),
            max.or_else(|| high.map(str::to_owned)),
        );
    }
}

fn profit_floor<'a>(tool: &str, q: &'a Query) -> &'a str {
    // An explicit profit= allows losses, while omission means profitable rows.
    if matches!(
        tool,
        "vendor-sell" | "vendor-resale" | "fc-crafting-analyzer"
    ) && !q.0.contains_key("profit")
    {
        "1"
    } else {
        q.get("profit")
    }
}

/// Carry Topcoat's shortcut filters into Classic's `gf` payload whenever the
/// Classic grid exposes a metric with the same meaning.
fn classic_filters(tool: &str, q: &Query) -> Option<String> {
    let mut rules = legacy::classic_filter_map(tool, q);
    let floor = profit_floor(tool, q);
    if !floor.is_empty() && rules.contains_key("profit") {
        add_bounds(&mut rules, "profit", Some(floor.into()), None);
    }
    if tool == "venture-analyzer" && q.get("tax") != "0" {
        // The gross threshold can exceed the i32 alias limit. The grid uses
        // the same i64 revenue as the Classic calculation.
        let net = rules.remove("profit").or_else(|| {
            (!q.get("profit").is_empty())
                .then(|| MetricFilter::range(Some(q.get("profit").into()), None))
        });
        if let Some(gross) = net.as_ref().and_then(gross_venture_filter) {
            rules.insert("profit".into(), gross);
        }
    }
    // Quick picks uses a text bucket. Classic measures seconds since a sale.
    if tool == "flip-finder" && !flips::full(q) {
        rules.remove("last_sold");
    }
    let item = q.get("q").trim();
    if tool != "flip-finder" && !item.is_empty() {
        rules.entry("item".into()).or_insert_with(|| MetricFilter {
            op: FilterOp::Contains,
            value: item.to_owned(),
        });
    }
    if tool == "vendor-sell" {
        if let Some(max) = q.get("max-cost").parse().ok().and_then(listing_limit) {
            add_bounds(&mut rules, "listing", None, Some(max));
        }
    } else if !q.get("max-cost").is_empty() {
        let column = match tool {
            "recipe-analyzer" | "fc-crafting-analyzer" | "leve-analyzer" | "scrip-sources" => {
                Some("cost")
            }
            "vendor-resale" => Some("vendor-price"),
            _ => None,
        };
        if let Some(column) = column {
            add_bounds(&mut rules, column, None, Some(q.get("max-cost").to_owned()));
        }
    }
    if matches!(tool, "leve-analyzer" | "venture-analyzer") {
        let min = (!q.get("min-level").is_empty()).then(|| q.get("min-level").to_owned());
        let max = (!q.get("max-level").is_empty()).then(|| q.get("max-level").to_owned());
        if min.is_some() || max.is_some() {
            add_bounds(&mut rules, "level", min, max);
        }
    }
    if let Ok(min) = q.get("vel").parse::<f32>() {
        let column = match tool {
            // Zero also admits ventures without recent sales in Topcoat.
            "venture-analyzer" if min == 0.0 => None,
            "leve-analyzer" | "venture-analyzer" => Some("daily-sales"),
            "trends" => Some("sales-per-day"),
            "recipe-analyzer" if min > 0.0 && rules.contains_key("daily-sales") => {
                Some("daily-sales")
            }
            "fc-crafting-analyzer" if rules.contains_key("daily-sales") => Some("daily-sales"),
            "flip-finder" if rules.contains_key("sales_per_day") => Some("sales_per_day"),
            _ => None,
        };
        if let Some(column) = column {
            add_bounds(&mut rules, column, Some(f64::from(min).to_string()), None);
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
            // Both grids always report HQ or NQ. A conflicting rule leaves
            // no possible quality, which Classic can express as Missing.
            let excluded = rules.get(column).is_some_and(|rule| {
                rule.matches(&GridValue::Text(quality.into()), false) == Some(false)
            });
            let rule = if excluded {
                MetricFilter {
                    op: FilterOp::Missing,
                    value: String::new(),
                }
            } else {
                MetricFilter {
                    op: FilterOp::Eq,
                    value: quality.into(),
                }
            };
            rules.insert(column.into(), rule);
        }
    }
    if tool == "vendor-sell" && !q.get("roi").is_empty() {
        add_bounds(&mut rules, "margin", Some(q.get("roi").to_owned()), None);
    }
    let min = (!q.get("roi").is_empty()).then(|| q.get("roi").to_owned());
    let max = q
        .get("max-roi")
        .parse::<f32>()
        .ok()
        .map(|v| f64::from(v).to_string());
    if max.is_some() || min.is_some() && rules.contains_key("roi") {
        add_bounds(&mut rules, "roi", min, max);
    }
    if tool == "flip-finder" {
        let min = q.get("min-buy").parse::<u32>().ok();
        let max = q.get("max-cost").parse::<u32>().ok();
        // Classic's min-buy alias parses i32. A larger valid Topcoat floor
        // must exclude every listing instead of being silently ignored.
        if min.is_some_and(|n| n > i32::MAX as u32)
            || (min.is_some() || max.is_some()) && rules.contains_key("buy_price")
        {
            add_bounds(
                &mut rules,
                "buy_price",
                min.map(|n| n.to_string()),
                max.map(|n| n.to_string()),
            );
        }
    }
    (!rules.is_empty())
        .then(|| serde_json::to_string(&rules).ok())
        .flatten()
}

pub(super) fn url(tool: &str, world: &str, q: &Query) -> String {
    let mut path = format!("/{tool}");
    if !world.is_empty() {
        path.push('/');
        // The browser percent-encodes localized worlds in both pathname and
        // hash. Budget the serialized bytes that restore() actually sees.
        path.extend(form_urlencoded::byte_serialize(world.as_bytes()));
    }
    path.push('?');
    let mut params = form_urlencoded::Serializer::new(String::new());
    params.append_pair("full", "1");
    params.append_pair("v", "1");
    let rank = active_rank(tool, q);
    if let Some(sort) = classic_sort(tool, rank) {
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
    let floor = profit_floor(tool, q);
    if !floor.is_empty() && (tool != "venture-analyzer" || q.get("tax") == "0") {
        params.append_pair("profit", floor);
    }
    for key in [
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
            if tool == "flip-finder" && key == "last-sold" && value.trim().parse::<u64>().is_ok() {
                // Topcoat reads bare numbers as days. The Flip Finder alias
                // in Classic uses humantime and needs a unit.
                params.append_pair(key, &format!("{}d", value.trim()));
            } else {
                params.append_pair(key, value);
            }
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
                    "Month" if flips::full(q) => Some("30d"),
                    "Month" => Some("28d"), // SoldWithin::Month is four weeks.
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
    // Only the browser needs this state. A fragment keeps it out of requests,
    // Classic's saved views and its last-view cookie. Bind it to this exact
    // Classic URL so an edited view, even after reload, wins over the snapshot.
    // Both queries use form_urlencoded, which escapes the '!' separator.
    let native = q.url(&[("world", ""), ("full", ""), ("lang", ""), ("rank", rank)]);
    if path.len() + native.len() + "#tc-back=".len() <= 8192 {
        let end = path.len();
        path.push_str("#tc-back=");
        path.extend_from_within(..end);
        path.push('!');
        path.push_str(&native[1..]);
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(raw: &str) -> Query {
        Query::parse(&format!("/?{raw}").parse().unwrap())
    }

    fn vendor_classic_filters(raw: &str) -> MetricFilters {
        let tool = "vendor-sell";
        let mut q = query(raw);
        normalize_view(tool, &mut q, Some("Gilgamesh")).unwrap();
        let specs = columns::specs(&columns::menu(tool, &q));
        let applied = fields::Filters::read(&q, &specs, &[]).unwrap();
        assert!(applied.problem.is_none());
        assert!(supports(tool, &applied.query));
        let href = url(tool, "Gilgamesh", &applied.query);
        let (classic, fragment) = href.split_once("#tc-back=").unwrap();
        let restored = query(fragment.split_once('!').unwrap().1);
        assert_eq!(restored.get("gf"), applied.query.get("gf"));
        let classic = Query::parse(&classic.parse().unwrap());
        serde_json::from_str(classic.get("gf")).unwrap()
    }

    #[test]
    fn vendor_profit_combines_a_floor_with_a_strict_column_cutoff() {
        for (floor, cutoff, expected) in [
            (50, "100", "50,99"),
            (50, "100.5", "50,100"),
            (-20, "-10", "-20,-11"),
            (50, "50", "50,49"),
        ] {
            let filters = vendor_classic_filters(&format!(
                "buy=world&profit={floor}&field=profit&op=lt&bound={cutoff}"
            ));
            let rule = &filters["profit"];
            assert_eq!(rule.op, FilterOp::Range);
            assert_eq!(rule.value, expected);
            let cutoff = cutoff.parse::<f64>().unwrap();
            for profit in -25..=105 {
                assert_eq!(
                    rule.matches(&GridValue::Number(f64::from(profit)), false),
                    Some(profit >= floor && f64::from(profit) < cutoff)
                );
            }
        }
    }

    #[test]
    fn strict_cutoffs_preserve_fractional_rates_and_tighter_listing_caps() {
        let mut q = query("min-level=10&vel=1.5");
        q.0.insert(
            "gf".into(),
            r#"{"daily_sales":{"op":"lt","value":"2.5"}}"#.into(),
        );
        let filters: MetricFilters =
            serde_json::from_str(&classic_filters("leve-analyzer", &q).unwrap()).unwrap();
        for rate in [1.0, 1.5, 2.25, 2.5_f64.next_down(), 2.5] {
            assert_eq!(
                filters["daily-sales"].matches(&GridValue::Number(rate), false),
                Some((1.5..2.5).contains(&rate))
            );
        }
        let filters = vendor_classic_filters("max-cost=105&field=listing&op=lt&bound=150");
        assert_eq!(
            filters["listing"],
            MetricFilter::range(None, Some("100".into()))
        );
    }

    #[test]
    fn vendor_quality_shortcut_intersects_compatible_and_conflicting_column_rules() {
        for (input, hq, nq) in [
            ("quality=hq&field=quality&op=contains&bound=Q", true, false),
            ("quality=nq&field=quality&op=present", false, true),
            ("quality=hq&field=quality&op=eq&bound=NQ", false, false),
            ("quality=nq&field=quality&op=ne&bound=NQ", false, false),
        ] {
            let filters = vendor_classic_filters(input);
            for (label, expected) in [("HQ", hq), ("NQ", nq)] {
                assert_eq!(
                    filters["hq"].matches(&GridValue::Text(label.into()), false),
                    Some(expected),
                    "{input}: {label}"
                );
            }
        }
    }

    #[test]
    fn vendor_limit_inverts_purchase_tax_at_rounding_and_saturation_boundaries() {
        for cap in [
            0,
            1,
            2,
            20,
            21,
            22,
            23,
            105,
            106,
            107,
            500,
            i32::MAX as u32 - 1,
        ] {
            let listing = listing_limit(cap).unwrap().parse::<i32>().unwrap();
            let cost = |n| ultros_calc::formula::vendor_sell_line(n, 100).cost as u32;
            assert!(cost(listing) <= cap && cost(listing + 1) > cap);
        }
        assert_eq!(listing_limit(i32::MAX as u32), None);
        assert_eq!(listing_limit(u32::MAX), None);
    }

    #[test]
    fn venture_thresholds_match_net_gil_at_tax_boundaries() {
        use crate::web::agent::analyzers::post_tax_price_i64;
        use ultros_grid_core::metrics::GridValue;

        for (op, value) in [
            (FilterOp::Eq, "19"),
            (FilterOp::Ne, "20"),
            (FilterOp::Range, "17.1,38"),
            (FilterOp::Gte, "19"),
            (FilterOp::Lte, "19"),
            (FilterOp::Lt, "19"),
        ] {
            let original = MetricFilter {
                op,
                value: value.into(),
            };
            let converted = gross_venture_filter(&original).unwrap();
            for gross in 0..=100 {
                let net = post_tax_price_i64(gross, true);
                assert_eq!(
                    converted.matches(&GridValue::Number(gross as f64), false),
                    original.matches(&GridValue::Number(net as f64), false),
                    "{op:?} {value} at {gross}"
                );
            }
        }
        let href = url(
            "venture-analyzer",
            "Gilgamesh",
            &query("profit=10000&vel=0"),
        );
        let classic = Query::parse(&href.parse().unwrap());
        assert!(classic.get("profit").is_empty());
        let filters: MetricFilters = serde_json::from_str(classic.get("gf")).unwrap();
        assert_eq!(filters["profit"].value, "10527,");
        assert!(!filters.contains_key("daily-sales"));
        let mut q = query("reward=any&suspicious=1");
        q.0.insert("gf".into(), r#"{"value":{"op":"ne","value":"19"}}"#.into());
        let href = url("venture-analyzer", "Gilgamesh", &q);
        assert!(classic_filters("venture-analyzer", &q).is_none());
        let rules = serde_json::from_str(q.get("gf")).unwrap();
        let notice = notice_in(Locale::en, "venture-analyzer", &q, &rules, &href).unwrap();
        assert!(notice.contains("column filters unavailable"));
    }

    #[test]
    fn preserve_implicit_profit_minimum_and_explicit_losses() {
        for tool in ["vendor-resale", "vendor-sell", "fc-crafting-analyzer"] {
            for (raw, expected) in [
                ("", "1"),
                ("profit=", ""),
                ("profit=0", "0"),
                ("profit=-5", "-5"),
            ] {
                let href = url(tool, "Gilgamesh", &query(raw));
                let mut classic = Query::parse(&href.parse().unwrap());
                assert_eq!(classic.get("profit"), expected);
                legacy::translate(tool, &mut classic, Some("Gilgamesh")).unwrap();
                assert_eq!(classic.0.get("profit").map(String::as_str), Some(expected));
            }
        }
    }

    #[test]
    fn classic_intersects_shortcuts_with_explicit_ranges_and_returns_the_original_rules() {
        for (tool, raw, rules, expected) in [
            (
                "leve-analyzer",
                "rank=level&min-level=20&max-level=80&vel=1.5&max-cost=500",
                r#"{"level":{"op":"gte","value":"55"},"daily_sales":{"op":"lte","value":"5"},"cost":{"op":"range","value":"40,600"}}"#,
                &[
                    ("level", "55,80"),
                    ("daily-sales", "1.5,5"),
                    ("cost", "40,500"),
                ][..],
            ),
            (
                "venture-analyzer",
                "rank=value&profit=19&tax=1",
                r#"{"value":{"op":"lte","value":"19"}}"#,
                &[("profit", "20,21")][..],
            ),
            (
                "flip-finder",
                "scan=all&rank=roi&min-buy=2147483648&roi=12&max-roi=150",
                r#"{"roi":{"op":"range","value":"10,100"}}"#,
                &[("roi", "12,100"), ("buy_price", "2147483648,")][..],
            ),
            (
                "vendor-sell",
                "rank=cost&max-cost=105&roi=15",
                r#"{"listing":{"op":"gte","value":"20"},"profit":{"op":"lte","value":"500"},"roi":{"op":"lte","value":"25"}}"#,
                &[
                    ("listing", "20,100"),
                    ("profit", "1,500"),
                    ("margin", "15,25"),
                ][..],
            ),
        ] {
            let mut q = query(raw);
            q.0.insert("gf".into(), rules.into());
            assert!(supports(tool, &q), "{tool}");
            let href = url(tool, "Gilgamesh", &q);
            let (classic, fragment) = href.split_once("#tc-back=").unwrap();
            let mut projected = Query::parse(&classic.parse().unwrap());
            let filters: MetricFilters = serde_json::from_str(projected.get("gf")).unwrap();
            for &(column, value) in expected {
                assert_eq!(filters[column].value, value, "{tool} {column}");
            }
            legacy::translate(tool, &mut projected, Some("Gilgamesh")).unwrap();
            assert!(supports(tool, &projected), "{tool}");
            let mut restored = query(fragment.split_once('!').unwrap().1);
            normalize_view(tool, &mut restored, Some("Gilgamesh")).unwrap();
            assert_eq!(restored.0, q.0, "{tool}");
        }
    }

    #[test]
    fn classic_sale_age_uses_explicit_units_and_never_compares_seconds_with_a_bucket() {
        for (raw, expected) in [
            ("scan=all&last-sold=3", "3d"),
            ("scan=all&sold=Month", "30d"),
            ("sold=Month", "28d"),
        ] {
            let href = url("flip-finder", "Gilgamesh", &query(raw));
            assert_eq!(
                Query::parse(&href.parse().unwrap()).get("last-sold"),
                expected
            );
        }
        let mut q = query("rank=profit");
        q.0.insert("gf".into(), r#"{"sold":{"op":"eq","value":"Week"}}"#.into());
        assert_eq!(classic_filters("flip-finder", &q), None);
    }

    #[test]
    fn return_query_preserves_native_controls_only_on_the_same_classic_view() {
        for (tool, raw, warning) in [
            (
                "venture-analyzer",
                "sell-scope=region&reward=nq&tax=1&suspicious=0&rank=qty&dir=asc",
                "before tax",
            ),
            (
                "leve-analyzer",
                "buy=region&sell-scope=world&method=craft&hq=1&rank=gil",
                "rewards priced",
            ),
            (
                "recipe-analyzer",
                "min-level=30&max-level=80&all-levels=1&sales=5&vel=2&rank=level",
                "level range",
            ),
            (
                "scrip-sources",
                "prices=mixed&crystals=0&subcrafts=1&rank=cost",
                "no subcrafts",
            ),
            (
                "vendor-resale",
                "vel=0.25&rank=daily_sales&tax=0",
                "sales per day",
            ),
            ("vendor-sell", "q=Ore+Iron&rank=profit", "one phrase"),
            (
                "flip-finder",
                "scan=all&rank=best&source=Jenova&tax=0&roi=30&max-roi=200&page=2",
                "profit per day",
            ),
            ("trends", "rank=gil_volume&dir=asc", "units traded"),
        ] {
            let q = query(raw);
            assert!(supports(tool, &q));
            let href = url(tool, "Gilgamesh", &q);
            let (classic, fragment) = href.split_once("#tc-back=").unwrap();
            let (guard, native) = fragment.split_once('!').unwrap();
            assert_eq!(guard, classic);
            let mut restored = query(native);
            normalize_view(tool, &mut restored, Some("Gilgamesh")).unwrap();
            assert_eq!(q.0, restored.0, "{tool}");
            let notice = notice_in(Locale::en, tool, &q, &MetricFilters::new(), &href).unwrap();
            assert!(notice.contains(warning), "{tool}: {notice}");
        }
    }

    #[test]
    fn return_state_is_bounded_and_values_cannot_inject_a_second_query_or_fragment() {
        let mut q = query("world=Gilgamesh&lang=fr&rank=level");
        let text = "Ore!#&full=1&world=Faerie+%20";
        q.0.insert("q".into(), text.into());
        let href = url("recipe-analyzer", "Gilgamesh", &q);
        let (guard, native) = href.split_once('!').unwrap();
        assert_eq!(guard.matches('#').count(), 1);
        let native = query(native);
        assert_eq!(native.get("q"), text);
        assert!(native.supports(&["rank", "q"]));
        assert!(
            ["full", "world", "lang"]
                .iter()
                .all(|k| !native.0.contains_key(*k))
        );
        q.0.insert("col-widths".into(), "x".repeat(8192));
        let large = url("recipe-analyzer", "Gilgamesh", &q);
        assert!(!large.contains('#'));
        assert!(
            notice_in(
                Locale::en,
                "recipe-analyzer",
                &q,
                &MetricFilters::new(),
                &large
            )
            .unwrap()
            .contains("Back button")
        );
    }

    #[test]
    fn localized_world_counts_escaped_bytes_and_warns_even_for_supported_controls() {
        let tool = "vendor-sell";
        let mut q = query("lang=ja&rank=cost&max-cost=5");
        let href = url(tool, "红玉海", &q);
        assert!(href.starts_with("/vendor-sell/%E7%BA%A2%E7%8E%89%E6%B5%B7?"));
        let (classic, snapshot) = href.split_once("#tc-back=").unwrap();
        assert_eq!(snapshot.split_once('!').unwrap().0, classic);
        assert_eq!(Query::parse(&classic.parse().unwrap()).get("lang"), "ja");

        // Leading zeroes are valid and don't change the projected listing cap.
        let padding = 8192 - (href.len() - classic.len());
        q.0.insert("max-cost".into(), format!("{}5", "0".repeat(padding)));
        assert!(supports(tool, &q));
        let exact = url(tool, "红玉海", &q);
        assert_eq!(exact.len() - classic.len(), 8192);
        assert!(notice_in(Locale::ja, tool, &q, &MetricFilters::new(), &exact).is_none());

        q.0.get_mut("max-cost").unwrap().insert(0, '0');
        let oversized = url(tool, "红玉海", &q);
        assert_eq!(oversized, classic);
        let warning = notice_in(Locale::ja, tool, &q, &MetricFilters::new(), &oversized).unwrap();
        assert!(warning.contains("戻る"));
    }

    #[test]
    fn matching_classic_controls_need_no_warning() {
        for (tool, raw) in [
            (
                "leve-analyzer",
                "method=market&hq=any&buy=region&sell-scope=region&min-level=25&max-level=70&vel=1",
            ),
            (
                "venture-analyzer",
                "tax=0&suspicious=1&reward=any&sell-scope=region&vel=2",
            ),
            (
                "recipe-analyzer",
                "partial=1&rank=trip_worlds&vel=0.5&sell-scope=region&buy=world",
            ),
            ("scrip-sources", "prices=listings&crystals=1&buy=world"),
            ("vendor-sell", "max-cost=500&roi=15&rank=cost"),
        ] {
            let q = query(raw);
            let href = url(tool, "Gilgamesh", &q);
            assert_eq!(
                notice_in(Locale::en, tool, &q, &MetricFilters::new(), &href),
                None,
                "{tool}"
            );
        }
    }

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
                "q=Ore&min-level=80&max-level=100&vel=3.5&profit=10000&tax=0&retainer-job=MIN,BTN&rank=daily_sales",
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
                    ("listing", FilterOp::Range, ",476"),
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
            // Classic has neither a recipe level metric nor a resale velocity metric.
            if tool == "recipe-analyzer" {
                assert!(!gf.contains_key("level"));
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
        let note = notice_in(Locale::en, "recipe-analyzer", &q, &parse_gf(&q), &href).unwrap();
        assert!(note.contains("only the item column filter applies"));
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
