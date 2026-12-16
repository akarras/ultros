//! Price choices shared by the reports that price from one sales window.
//! The listing is always a separate observation from a modelled price.
use super::*;
use ::topcoat::{
    context::Cx,
    view::{View, component, view},
};
use std::sync::Arc;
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

fn reward_scope(q: &Query) -> &'static str {
    match q.get("sell-scope") {
        "region" => "Regional rewards",
        "datacenter" => "DC rewards",
        _ => "Home rewards",
    }
}

pub(super) fn label(q: &Query, tool: &str) -> String {
    let title = |key: &str| {
        recipes::SIGNALS
            .iter()
            .find(|(k, _)| *k == q.get(key))
            .map_or("Lowest listing", |(_, t)| *t)
    };
    let mut parts = Vec::new();
    if ["revenue", "cost-basis"]
        .iter()
        .any(|key| q.get(key).starts_with("sale-"))
    {
        parts.push(format!("{}d", market::days(q, tool)));
    }
    if tool == "scrip-sources" {
        parts.push(format!("Materials · {}", title("cost-basis")));
    } else if tool == "leve-analyzer" {
        parts.push(format!(
            "{} · {}",
            match q.get("method") {
                "market" => "Buy only",
                "craft" => "Craft only",
                _ => "Buy or craft",
            },
            title("cost-basis")
        ));
        parts.push(format!("Rewards · {}", title("revenue")));
        parts.push(reward_scope(q).into());
    } else if tool == "fc-crafting-analyzer" {
        parts.push(format!("Materials · {}", title("cost-basis")));
        parts.push(format!("Output · {}", title("revenue")));
    } else {
        parts.push(title("revenue").to_owned());
        if tool == "venture-analyzer" {
            parts.push(reward_scope(q).into());
        }
    }
    if q.get("partial") == "1" {
        parts.push("Including partial estimates".into());
    }
    parts.join(" · ")
}

#[component]
pub(super) async fn controls(cx: &Cx, q: &Query, tool: &str) -> ::topcoat::Result<impl View> {
    let has_sale =
        q.get("revenue").starts_with("sale-") || q.get("cost-basis").starts_with("sale-");
    let days = market::days(q, tool);
    Ok(view! {
        <details id="tc-model" open=(has_sale || q.get("outliers")=="1" || q.get("reward")=="any")>
            <summary>"Pricing"<span>(label(q,tool))</span></summary>
            <div class="tc-controls">
                if matches!(tool,"fc-crafting-analyzer"|"leve-analyzer"|"scrip-sources") {
                    <label>(if tool=="leve-analyzer"{"Turn-in cost"}else{"Materials"})<select name="cost-basis">
                        for &(value,title) in recipes::SIGNALS {
                            <option value=(value) selected=(q.get("cost-basis")==value)>(title)</option>
                        }
                    </select></label>
                }
                if tool=="fc-crafting-analyzer" {
                    <label>"Crystals"<select name="crystals">
                        <option value="0">"Exclude"</option>
                        <option value="1" selected=(q.get("crystals")=="1")>"Include"</option>
                    </select></label>
                }
                if matches!(tool,"fc-crafting-analyzer"|"scrip-sources") {
                    <label class="tc-toggle"><input type="checkbox" name="partial" value="1" checked=(q.get("partial")=="1")>"Include partial estimates"</label>
                }
                if tool=="leve-analyzer" {
                    <label>"Acquire by"<select name="method">
                        <option value="best">"Buy or craft"</option>
                        <option value="market" selected=(q.get("method")=="market")>"Buy only"</option>
                        <option value="craft" selected=(q.get("method")=="craft")>"Craft only"</option>
                    </select></label>
                }
                if tool!="scrip-sources" {
                <label>(if tool=="leve-analyzer"{"Item rewards"}else{"Sell price"})<select name="revenue">
                    for &(value,title) in recipes::SIGNALS {
                        <option value=(value) selected=(q.get("revenue")==value)>(title)</option>
                    }
                </select></label>
                }
                <label>"Sale window"<select name="window">
                    for n in [1u16,7,30,90] {
                        <option value=(n) selected=(days==n)>(n)(if n==1{" day"}else{" days"})</option>
                    }
                </select></label>
                if matches!(tool,"venture-analyzer"|"leve-analyzer"){
                    <label>"Value rewards in"<select name="sell-scope">
                        for (key,label) in [("world","World"),("datacenter","Data center"),("region","Region")] {
                            <option value=(key) selected=(q.get("sell-scope")==key)>(label)</option>
                        }
                    </select></label>
                }
                if tool=="venture-analyzer" {
                    <label>"Reward comparison"<select name="reward">
                        <option value="nq">"NQ rewards"</option>
                        <option value="any" selected=(q.get("reward")=="any")>"Cheaper quality"</option>
                    </select></label>
                }
                if matches!(tool,"venture-analyzer"|"leve-analyzer"){
                    <label class="tc-toggle"><input type="checkbox" name="outliers" value="1" checked=(q.get("outliers")=="1")>"Filter sales outliers"</label>
                }
                <button>"Apply pricing"</button>
            </div>
            if q.get("buy")=="connected" {
                <p>"Travel adds current listings from the selected regions. Historical prices stay in your home region."</p>
            }
            if tool=="leve-analyzer" {<p>"Turn-ins and ingredients use the buying area. Only HQ doubles gil on eligible items. Full tools uses the same area for purchases and rewards."</p>}
            if matches!(tool,"venture-analyzer"|"leve-analyzer"){<p>"Reward prices use your chosen market. Recent sales and sales per day always use your home world."</p>}
            <p>"If a sale price is missing, the estimate uses the lowest listing for that quality. Listing columns always show actual offers."</p>
        </details>
    })
}

fn categories() -> &'static [(i32, &'static str)] {
    static OPTIONS: std::sync::LazyLock<Vec<(i32, &'static str)>> =
        std::sync::LazyLock::new(|| {
            let mut items = xiv_gen_db::data()
                .item_search_categorys
                .iter()
                .filter(|(id, cat)| id.0 > 0 && !cat.name.is_empty())
                .map(|(id, cat)| (id.0, cat.name.as_str()))
                .collect::<Vec<_>>();
            items.sort_unstable_by_key(|(id, name)| (*name, *id));
            items
        });
    &OPTIONS
}

pub(super) fn category_name(raw: &str) -> Option<&'static str> {
    let id = raw.parse::<i32>().ok()?;
    categories()
        .iter()
        .find(|(k, _)| *k == id)
        .map(|(_, name)| *name)
}

#[component]
pub(super) async fn category_control(cx: &Cx, q: &Query) -> ::topcoat::Result<impl View> {
    let current = q.get("category").parse::<i32>().ok();
    Ok(view! {
        <label>"Category"<select name="category">
            <option value="">"Any category"</option>
            for &(id,name) in categories() {
                <option value=(id) selected=(Some(id)==current)>(name)</option>
            }
        </select></label>
    })
}
