//! Price choices shared by the reports that price from one sales window.
//! The listing is always a separate observation from a modelled price.
use super::*;
use ::topcoat::{
    context::Cx,
    view::{View, component, view},
};
use std::sync::{Arc, OnceLock};
use ultros_app::i18n::{Locale, td_string};
use ultros_calc::{formula::PriceSignal, pricing::StatsIndex};

pub(super) fn supports(tool: &str) -> bool {
    matches!(
        tool,
        "vendor-resale"
            | "venture-analyzer"
            | "fc-crafting-analyzer"
            | "leve-analyzer"
            | "scrip-sources"
    )
}

/// Scans that can include listings from direct travel partners. The
/// matching sales history always belongs to the selected home market.
pub(super) fn purchase_scope(tool: &str) -> bool {
    matches!(
        tool,
        "scrip-sources" | "leve-analyzer" | "vendor-sell" | "fc-crafting-analyzer"
    )
}

/// The listing, research columns and price charts follow one area. Sales
/// velocity is still measured on the selected home world.
pub(super) fn market_scope(q: &Query, tool: &str) -> &'static str {
    match tool {
        _ if purchase_scope(tool) => match q.get("buy") {
            "world" => "world",
            "datacenter" => "datacenter",
            "connected" => "connected",
            "region" => "region",
            _ if matches!(tool, "scrip-sources" | "leve-analyzer") => "datacenter",
            _ => "world",
        },
        "venture-analyzer" => match q.get("sell-scope") {
            "region" => "region",
            "datacenter" => "datacenter",
            _ => "world",
        },
        _ => "world",
    }
}

pub(super) fn market_name<'a>(state: &'a WebState, world: &'a str, scope: &str) -> Option<&'a str> {
    if !matches!(scope, "datacenter" | "region" | "connected") {
        return Some(world);
    }
    let zones = &state.world_helper;
    let selected = zones.lookup_world_by_name(world)?;
    if matches!(scope, "region" | "connected") {
        Some(zones.get_region(selected).name.as_str())
    } else {
        Some(
            zones
                .get_datacenters(&selected)
                .into_iter()
                .next()?
                .name
                .as_str(),
        )
    }
}

/// A direct export must reject the same unreachable travel scope as the
/// screen. Falling back to the home region would silently change costs.
pub(super) fn travel_options(
    state: &WebState,
    world: &str,
    tool: &str,
    q: &Query,
) -> Option<Vec<&'static str>> {
    let partners = if purchase_scope(tool) {
        ultros_app::partner_regions(market_name(state, world, "region")?)
    } else {
        Vec::new()
    };
    (q.get("buy") != "connected" || !partners.is_empty()).then_some(partners)
}

pub(super) async fn selected_stats(
    state: &WebState,
    world: &str,
    q: &market::Scan,
    tool: &str,
) -> Option<Arc<StatsIndex>> {
    let days = market::days(q, tool);
    if let Some(cached) = q
        .snapshot
        .as_ref()
        .filter(|m| m.name == world)
        .and_then(|m| m.sales(days))
    {
        return cached;
    }
    let _permit = crate::web::agent::shared_heavy_semaphore()
        .clone()
        .acquire_owned()
        .await
        .ok()?;
    recipes::stats(state, world, days).await.map(Arc::new)
}

pub(super) async fn prepare(
    state: &WebState,
    world: &str,
    q: &market::Scan,
    tool: &str,
    filters: &mut TableFilter,
) -> Option<()> {
    if (!supports(tool) && tool != "vendor-sell")
        || (tool == "scrip-sources" && q.get("scrip").ends_with("Gatherers"))
    {
        return Some(());
    }
    let model = &mut filters.model;
    if q.get("buy") == "connected" {
        let home = market_name(state, world, "region")?;
        for region in ultros_app::partner_regions(home) {
            if q.get(region) != "false" {
                let other = state.world_helper.lookup_world_by_name(region)?;
                model
                    .purchase_partners
                    .push(crate::web::agent::db_selector(&other));
            }
        }
    }
    model.need_sample = tool == "leve-analyzer"
        && (q.needs("average") || q.needs("daily_sales") || filters.min_velocity.is_some());
    model.need_craft = q.needs("craft");
    // Workshop output follows the selected market. A connected scan
    // widens material listings only, leaving its sales and output local.
    let sell = market_name(
        state,
        world,
        if tool == "fc-crafting-analyzer" {
            market_scope(q, tool)
        } else {
            q.get("sell-scope")
        },
    )?;
    if sell != world {
        let place = state.world_helper.lookup_world_by_name(sell)?;
        model.revenue_market = Some(crate::web::agent::db_selector(&place));
    }
    if model.revenue != PriceSignal::ListingMin {
        model.stats = Some(selected_stats(state, sell, q, tool).await?);
    }
    if model.cost != PriceSignal::ListingMin {
        let buy = market_name(state, world, market_scope(q, tool))?;
        model.cost_stats = if sell == buy
            && let Some(index) = &model.stats
        {
            Some(index.clone())
        } else {
            Some(selected_stats(state, buy, q, tool).await?)
        };
    }
    Some(())
}

fn reward_scope_in(locale: Locale, q: &Query) -> &'static str {
    if locale == Locale::en {
        return match q.get("sell-scope") {
            "region" => "Regional rewards",
            "datacenter" => "DC rewards",
            _ => "Home rewards",
        };
    }
    match q.get("sell-scope") {
        "region" => td_string!(locale, analyzer_scope_region),
        "datacenter" => td_string!(locale, analyzer_scope_datacenter),
        _ => td_string!(locale, analyzer_scope_world),
    }
}

pub(super) fn label_in(locale: Locale, q: &Query, tool: &str) -> String {
    let is_en = locale == Locale::en;
    let title = |key: &str| recipes::signal_label_in(locale, q.get(key));
    let mut parts = Vec::new();
    if ["revenue", "cost-basis"]
        .iter()
        .any(|key| q.get(key).starts_with("sale-"))
    {
        let days = market::days(q, tool);
        parts.push(if is_en {
            format!("{days}d")
        } else {
            td_string!(locale, market_window_days, days = days)
        });
    }
    let materials_label = if is_en {
        "Materials"
    } else {
        td_string!(locale, recipe_breakdown_ingredients)
    };
    if tool == "scrip-sources" {
        parts.push(format!("{materials_label} · {}", title("cost-basis")));
    } else if tool == "leve-analyzer" {
        let method = if is_en {
            match q.get("method") {
                "market" => "Buy only".to_owned(),
                "craft" => "Craft only".to_owned(),
                _ => "Buy or craft".to_owned(),
            }
        } else {
            match q.get("method") {
                "market" => td_string!(locale, craft_choice_buy).to_owned(),
                "craft" => td_string!(locale, craft_choice_craft).to_owned(),
                _ => format!(
                    "{} / {}",
                    td_string!(locale, craft_choice_buy),
                    td_string!(locale, craft_choice_craft)
                ),
            }
        };
        parts.push(format!("{method} · {}", title("cost-basis")));
        let rewards_label = if is_en {
            "Rewards"
        } else {
            td_string!(locale, calculation_reward_value)
        };
        parts.push(format!("{rewards_label} · {}", title("revenue")));
        parts.push(reward_scope_in(locale, q).into());
    } else if tool == "fc-crafting-analyzer" {
        let output_label = if is_en {
            "Output"
        } else {
            td_string!(locale, recipe_analyzer_revenue_label)
        };
        parts.push(format!("{materials_label} · {}", title("cost-basis")));
        parts.push(format!("{output_label} · {}", title("revenue")));
    } else {
        parts.push(title("revenue").to_owned());
        if tool == "venture-analyzer" {
            parts.push(reward_scope_in(locale, q).into());
        }
    }
    if q.get("partial") == "1" {
        parts.push(
            if is_en {
                "Including partial estimates"
            } else {
                td_string!(locale, lists_estimate_incomplete)
            }
            .into(),
        );
    }
    parts.join(" · ")
}

#[component]
pub(super) async fn controls(
    cx: &Cx,
    locale: Locale,
    q: &Query,
    tool: &str,
) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let days = market::days(q, tool);
    let cost_label = if tool == "leve-analyzer" {
        if is_en {
            "Turn-in cost"
        } else {
            td_string!(locale, market_turn_in_cost)
        }
    } else if is_en {
        "Materials"
    } else {
        td_string!(locale, recipe_breakdown_ingredients)
    };
    let crystals_label = if is_en {
        "Crystals"
    } else {
        td_string!(locale, job_set_detail_materials_crystals)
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
    let subcrafts_label = if is_en {
        "Subcrafts"
    } else {
        td_string!(locale, recipe_analyzer_filter_subcrafts_label)
    };
    let sale_tax_label = if is_en {
        "Sale tax"
    } else {
        td_string!(locale, vendor_resale_tax_calculation_title)
    };
    let tax_include_label = if is_en {
        "Include 5%"
    } else {
        td_string!(locale, analyzer_tax_enabled)
    };
    let summary = label_in(locale, q, tool);
    let partial_label = if is_en {
        "Include partial estimates"
    } else {
        td_string!(locale, lists_estimate_incomplete)
    };
    let acquire_label = if is_en {
        "Acquire by"
    } else {
        td_string!(locale, endpoints_method_label)
    };
    let buy_or_craft = if is_en {
        "Buy or craft".to_owned()
    } else {
        format!(
            "{} / {}",
            td_string!(locale, craft_choice_buy),
            td_string!(locale, craft_choice_craft)
        )
    };
    let buy_only = if is_en {
        "Buy only"
    } else {
        td_string!(locale, craft_choice_buy)
    };
    let craft_only = if is_en {
        "Craft only"
    } else {
        td_string!(locale, craft_choice_craft)
    };
    let revenue_label = if tool == "leve-analyzer" {
        if is_en {
            "Item rewards"
        } else {
            td_string!(locale, calculation_reward_value)
        }
    } else if is_en {
        "Sell price"
    } else {
        td_string!(locale, recipe_analyzer_revenue_label)
    };
    let window_label = if is_en {
        "Sale window"
    } else {
        td_string!(locale, trends_window_label)
    };
    let rewards_in_label = if is_en {
        "Value rewards in"
    } else {
        td_string!(locale, analyzer_price_scope)
    };
    let world_label = if is_en {
        "World"
    } else {
        td_string!(locale, analyzer_scope_world)
    };
    let dc_label = if is_en {
        "Data center"
    } else {
        td_string!(locale, analyzer_scope_datacenter)
    };
    let region_label = if is_en {
        "Region"
    } else {
        td_string!(locale, analyzer_scope_region)
    };
    let reward_cmp_label = if is_en {
        "Reward comparison"
    } else {
        td_string!(locale, lists_workspace_quality)
    };
    let nq_rewards = if is_en {
        "NQ rewards"
    } else {
        td_string!(locale, lists_workspace_nq)
    };
    let cheaper_quality = if is_en {
        "Cheaper quality"
    } else {
        td_string!(locale, market_cheapest_quality)
    };
    let outliers_label = if is_en {
        "Filter sales outliers"
    } else {
        td_string!(locale, filter_outliers)
    };
    let connected_note = if is_en {
        "Travel adds current listings from the selected regions. Historical prices stay in your home region."
    } else {
        td_string!(locale, connected_regions_enable_help)
    };
    let leve_note = if is_en {
        "Turn-ins and ingredients use the buying area. Only HQ doubles gil on eligible items. Classic uses the same area for purchases and rewards."
    } else {
        td_string!(locale, leve_analyzer_tool_context)
    };
    let reward_note = if is_en {
        "Reward prices use your chosen market. Recent sales and sales per day always use your home world."
    } else {
        td_string!(locale, venture_analyzer_tool_context)
    };
    let fallback_note = if is_en {
        "If a sale price is missing, the estimate uses the lowest listing for that quality. Listing columns always show actual offers."
    } else {
        td_string!(locale, market_fallback_note)
    };
    Ok(view! {
        <details id="tc-model" class="tc-panel" name="tc-panel">
            <summary title=(&summary)>(td_string!(locale, topcoat_pricing))<span class="tc-panel-hint">(&summary)</span></summary>
            <div class="tc-panel-body">
            <div class="tc-controls">
                if matches!(tool,"fc-crafting-analyzer"|"leve-analyzer"|"scrip-sources") {
                    <label>(cost_label)<select name="cost-basis">
                        for &(value, _) in recipes::SIGNALS {
                            <option value=(value) selected=(q.get("cost-basis")==value)>(recipes::signal_label_in(locale, value))</option>
                        }
                    </select></label>
                }
                if matches!(tool,"fc-crafting-analyzer"|"scrip-sources") {
                    <label>(crystals_label)<select name="crystals">
                        <option value="0">(exclude_label)</option>
                        <option value="1" selected=(q.get("crystals")=="1")>(include_label)</option>
                    </select></label>
                }
                if tool=="scrip-sources" {
                    <label>(subcrafts_label)<select name="subcrafts">
                        <option value="0">(exclude_label)</option>
                        <option value="1" selected=(q.get("subcrafts")=="1")>(include_label)</option>
                    </select></label>
                }
                if matches!(tool,"fc-crafting-analyzer"|"scrip-sources") {
                    <label class="tc-toggle"><input type="checkbox" name="partial" value="1" checked=(q.get("partial")=="1")>(partial_label)</label>
                }
                if tool=="leve-analyzer" {
                    <label>(acquire_label)<select name="method">
                        <option value="best">(buy_or_craft)</option>
                        <option value="market" selected=(q.get("method")=="market")>(buy_only)</option>
                        <option value="craft" selected=(q.get("method")=="craft")>(craft_only)</option>
                    </select></label>
                }
                if tool!="scrip-sources" {
                <label>(revenue_label)<select name="revenue">
                    for &(value, _) in recipes::SIGNALS {
                        <option value=(value) selected=(q.get("revenue")==value)>(recipes::signal_label_in(locale, value))</option>
                    }
                </select></label>
                }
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
                if matches!(tool,"venture-analyzer"|"leve-analyzer"){
                    <label>(rewards_in_label)<select name="sell-scope">
                        for (key,label) in [("world", world_label), ("datacenter", dc_label), ("region", region_label)] {
                            <option value=(key) selected=(q.get("sell-scope")==key)>(label)</option>
                        }
                    </select></label>
                }
                if tool=="venture-analyzer" {
                    <label>(reward_cmp_label)<select name="reward">
                        <option value="nq">(nq_rewards)</option>
                        <option value="any" selected=(q.get("reward")=="any")>(cheaper_quality)</option>
                    </select></label>
                }
                if matches!(tool,"venture-analyzer"|"vendor-resale") {
                    <label>(sale_tax_label)<select name="tax">
                        <option value="1">(tax_include_label)</option><option value="0" selected=(q.get("tax")=="0")>(exclude_label)</option>
                    </select></label>
                }
                if matches!(tool,"venture-analyzer"|"leve-analyzer"){
                    <label class="tc-toggle"><input type="checkbox" name="outliers" value="1" checked=(q.get("outliers")=="1")>(outliers_label)</label>
                }
            </div>
            if q.get("buy")=="connected" {
                <p>(connected_note)</p>
            }
            if tool=="leve-analyzer" {<p>(leve_note)</p>}
            if matches!(tool,"venture-analyzer"|"leve-analyzer"){<p>(reward_note)</p>}
            <p>(fallback_note)</p>
            panel_actions(locale:locale,clear:None,columns:false)
            </div>
        </details>
    })
}

fn categories_in(locale: Locale) -> &'static [(i32, &'static str)] {
    static OPTIONS: [OnceLock<Vec<(i32, &'static str)>>; 7] = [const { OnceLock::new() }; 7];
    OPTIONS[i18n::locale_index(locale)].get_or_init(|| {
        let data = i18n::data_for_locale(locale);
        let en = xiv_gen_db::data();
        let mut items = en
            .item_search_categorys
            .iter()
            .filter(|(id, cat)| id.0 > 0 && !cat.name.is_empty())
            .map(|(id, en_cat)| {
                let name = data
                    .item_search_categorys
                    .get(id)
                    .map(|c| c.name.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(en_cat.name.as_str());
                (id.0, name)
            })
            .collect::<Vec<_>>();
        items.sort_unstable_by_key(|(id, name)| (*name, *id));
        items
    })
}

pub(super) fn category_name(raw: &str) -> Option<&'static str> {
    category_name_in(Locale::en, raw)
}

pub(super) fn category_name_in(locale: Locale, raw: &str) -> Option<&'static str> {
    let id = raw.parse::<i32>().ok()?;
    categories_in(locale)
        .iter()
        .find(|(k, _)| *k == id)
        .map(|(_, name)| *name)
}

#[component]
pub(super) async fn category_control(
    cx: &Cx,
    locale: Locale,
    q: &Query,
) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let cat_label = if is_en {
        "Category"
    } else {
        td_string!(locale, filter_category_label)
    };
    let any_cat = if is_en {
        "Any category"
    } else {
        td_string!(locale, all_categories)
    };
    let current = q.get("category").parse::<i32>().ok();
    Ok(view! {
        <label>(cat_label)<select name="category">
            <option value="">(any_cat)</option>
            for &(id,name) in categories_in(locale) {
                <option value=(id) selected=(Some(id)==current)>(name)</option>
            }
        </select></label>
    })
}
