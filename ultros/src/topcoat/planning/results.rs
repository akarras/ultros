use super::*;
use ::topcoat::{
    context::Cx,
    view::{View, ViewExt, component, view},
};
use planner::{Purchase, ShoppingPlan};

fn quality_in(locale: Locale, hq: bool) -> &'static str {
    if hq {
        td_string!(locale, lists_workspace_hq)
    } else {
        td_string!(locale, lists_workspace_nq)
    }
}

fn hops(locale: Locale, route: &ShoppingPlan) -> String {
    let is_en = locale == Locale::en;
    match (route.travel.dc_hops, route.travel.world_hops) {
        (0, 0) if route.worlds.is_empty() => {
            if is_en {
                "Home world".into()
            } else {
                td_string!(locale, recipe_planner_route_stay_home).to_owned()
            }
        }
        (0, 0) => {
            if is_en {
                "Purchased stops".into()
            } else {
                td_string!(locale, recipe_planner_route_no_new_travel).to_owned()
            }
        }
        (0, 1) => {
            if is_en {
                "1 world hop".into()
            } else {
                td_string!(locale, recipe_planner_route_world_hops, count = 1)
            }
        }
        (0, n) => {
            if is_en {
                format!("{n} world hops")
            } else {
                td_string!(locale, recipe_planner_route_world_hops, count = n)
            }
        }
        (d, w) => {
            if is_en {
                format!("{d} DC · {w} world hops")
            } else {
                td_string!(
                    locale,
                    recipe_planner_route_dc_and_world_hops,
                    dcs = d,
                    worlds = w
                )
            }
        }
    }
}

fn vendor_cost(p: &Purchase) -> i64 {
    p.cost - p.offers.iter().map(|o| o.quantity * o.price).sum::<i64>()
}

fn source_link(plan: &Plan, source: &str, selected: &ShoppingPlan) -> String {
    if (source == "buy") == plan.buy {
        return "#tc-plan-materials".into();
    }
    // The comparison is priced at the selected stops. Carry them into the
    // other source so a click can't silently switch to a different trip.
    plan.link(
        &[
            ("output-source", source),
            ("route", &links::write_route(&selected.worlds)),
            ("visits", ""),
            ("purchases", ""),
        ],
        "tc-plan-results",
    )
}

fn item_link(scope: &str, item: i32, hq: Option<bool>) -> String {
    let filter = match hq {
        Some(true) => "?quality=hq",
        Some(false) => "?quality=nq",
        None => "",
    };
    format!("/item/{scope}/{item}{filter}#listings")
}

fn step_link(plan: &Plan, step: &Material) -> String {
    let Some(id) = step.recipe.filter(|id| *id != plan.root.id) else {
        return "#tc-plan".into();
    };
    let query = plan.query.url(&[
        (
            "quantity",
            &step.remaining().clamp(1, MAX_UNITS).to_string(),
        ),
        (
            "output-hq",
            if plan.quality(step.item) == Some(true) {
                "true"
            } else {
                "false"
            },
        ),
        ("purchases", ""),
        ("project", ""),
        ("save", ""),
    ]);
    format!("/recipe/{id}{query}")
}

fn unavailable_link(plan: &Plan, item: i32, world: i32) -> String {
    let mut pairs = links::pair_set(Some(plan.query.get("unavailable").into()));
    if !pairs.remove(&(item, world)) {
        pairs.insert((item, world));
    }
    let list = links::write_pair_set(&pairs).unwrap_or_default();
    plan.link(
        &[("unavailable", &list), ("route", ""), ("visits", "")],
        "tc-stops",
    )
}

fn route_name(route: &ShoppingPlan, state: &WebState) -> String {
    route
        .worlds
        .iter()
        .map(|&id| world_name_by_id(&state.world_helper, id))
        .collect::<Vec<_>>()
        .join(" · ")
}

#[component]
async fn routes(
    cx: &Cx,
    plan: &Plan,
    state: &WebState,
    output: &work::Output,
    selected: &ShoppingPlan,
) -> ::topcoat::Result<impl View> {
    let locale = plan.locale;
    let is_en = locale == Locale::en;
    let crafting = output
        .craft_comparison
        .as_ref()
        .map(|p| (p.cost, p.missing));
    // The alternative is priced with today's listings. When buying finished
    // items the selected spend also includes any stacks already paid for.
    let buying = if plan.buy {
        Some((selected.cost, selected.missing))
    } else {
        output.finished.as_ref().map(|p| (p.cost, p.missing()))
    };
    let savings = match (crafting, buying) {
        (Some((make, 0)), Some((buy, 0))) => Some(buy - make),
        _ => None,
    };
    let plans = &output.cards.plans;
    let prev_basis = td_string!(locale, recipe_planner_route_basis_previous);
    let materials_tab = if plan.buy {
        if is_en {
            "Finished item"
        } else {
            td_string!(locale, lists_workspace_finished)
        }
    } else if is_en {
        "Materials"
    } else {
        td_string!(locale, recipe_breakdown_ingredients)
    };
    let itinerary_tab = if is_en {
        "Itinerary"
    } else {
        td_string!(locale, lists_shop_current_route)
    };
    let copy_steps_label = if is_en {
        "Copy steps"
    } else {
        td_string!(locale, api_docs_copy)
    };
    let choices = [
        (
            "craft",
            if is_en {
                "Craft item"
            } else {
                td_string!(locale, craft_choice_craft)
            },
            crafting,
        ),
        (
            "buy",
            if is_en {
                "Buy finished"
            } else {
                td_string!(locale, add_set_mode_buy_finished)
            },
            buying,
        ),
    ];
    Ok(view! {
        <section id="tc-trip" aria-label="Shopping options">
            <div class="tc-title">
                <h2>(if is_en{"Shopping in "}else{""})(&plan.scope)" · "(i18n::gil_in(locale, plan.quantity))" × "(quality_in(locale, plan.output_hq))</h2>
                <nav class="tc-controls" aria-label="Planner sections">
                    <a href="#tc-plan-materials">(materials_tab)</a>
                    <a href="#tc-stops">(itinerary_tab)</a>
                    <button type="button" class="tc-secondary" data-plan-copy="true" hidden="hidden">(copy_steps_label)</button>
                </nav>
            </div>
            <output class="tc-steps-feedback"></output>
            <div class="tc-plan-comparison">
                for (key,label,price) in choices{
                    <a aria-current=(((key=="buy")==plan.buy).to_string()) href=(source_link(plan,key,selected))>
                        (label)
                        if let Some((cost,missing))=price{
                            if missing==0 || cost>0{<strong class="tc-gil">(i18n::gil_in(locale, cost))</strong>}
                            if missing>0{
                                if is_en {
                                    <small class="tc-loss">"Short "(i18n::gil_in(locale, missing))" units"</small>
                                } else {
                                    <small class="tc-loss">(td_string!(locale, bulk_basket_short_by, count = i18n::gil_in(locale, missing)))</small>
                                }
                            }
                        }else{<small class="tc-loss">(if is_en{"No price"}else{td_string!(locale, craft_cost_missing)})</small>}
                    </a>
                }
                if let Some(amount)=savings{
                    if amount!=0{
                        if is_en {
                            <p>(if amount>0{"Crafting saves "}else{"Buying saves "})<strong class="tc-gil tc-gain">(i18n::gil_in(locale, amount.abs()))</strong>" at these stops."</p>
                        } else {
                            <p>(if amount>0{td_string!(locale, item_verdict_craft_saves)}else{td_string!(locale, item_verdict_buy_cheaper)})" "<strong class="tc-gil tc-gain">(i18n::gil_in(locale, amount.abs()))</strong></p>
                        }
                    }else{<p>(if is_en{"Same spend at these stops."}else{td_string!(locale, item_verdict_about_even)})</p>}
                }else{<p class="tc-dim">(if is_en{"A complete comparison needs enough stock on both sides."}else{td_string!(locale, list_shop_compare_missing)})</p>}
            </div>
            if selected.missing>0{
                if is_en {
                    <p role="status" class="tc-note tc-loss">"Short by "(i18n::gil_in(locale, selected.missing))" units. Totals cover available purchases only. "<a href="#tc-shortfall">"See missing items"</a></p>
                } else {
                    <p role="status" class="tc-note tc-loss">(td_string!(locale, bulk_basket_short_by, count = i18n::gil_in(locale, selected.missing)))" · "<a href="#tc-shortfall">(td_string!(locale, list_shop_missing, count = i18n::gil_in(locale, selected.missing)))</a></p>
                }
            }
            <dl class="tc-stats">
                <div><dt>(if selected.missing>0 {if is_en{"Partial spend"}else{td_string!(locale, lists_estimate_label)}}else if is_en{"Planned spend"}else{td_string!(locale, bulk_basket_col_total)})</dt><dd class="tc-gil">(i18n::gil_in(locale, selected.cost))</dd></div>
                <div><dt>(if is_en{"Per requested unit"}else{td_string!(locale, bulk_basket_col_unit)})</dt>
                    if selected.missing==0{<dd class="tc-gil">(i18n::gil_in(locale, per_unit(selected.cost,plan.quantity)))</dd>}else{<dd>"—"</dd>}
                </div>
                <div><dt>(if is_en{"Other worlds"}else{td_string!(locale, worlds)})</dt><dd>(selected.worlds.len())</dd></div>
                <div><dt>"Travel weight"</dt><dd class="tc-gil">(i18n::gil_in(locale, selected.effective.saturating_sub(selected.cost)))</dd></div>
            </dl>
            if plans.len()>1 || !plan.query.get("route").is_empty() || !plan.query.get("visits").is_empty(){
                <div class="tc-title">
                    <h3>(if is_en{"Choose a route"}else{td_string!(locale, recipe_planner_route_heading)})</h3>
                    if !plan.query.get("route").is_empty() || !plan.query.get("visits").is_empty(){
                        <a href=(plan.link(&[("route",""),("visits","")],"tc-trip"))>(if is_en{"Choose automatically"}else{td_string!(locale, recipe_planner_reset_defaults)})</a>
                    }
                </div>
                <nav class="tc-route-choices" aria-label="Choose a shopping route">
                    for (index,route) in plans.iter().enumerate(){
                        <a aria-current=((output.selected_index==Some(index)).to_string())
                            href=(plan.link(&[("route",&links::write_route(&route.worlds)),("visits","")],"tc-trip"))>
                            <span>(hops(locale, route))</span>
                            <strong class="tc-gil">(i18n::gil_in(locale, route.cost))</strong>
                            <small>(if route.worlds.is_empty(){plan.world.clone()}else{route_name(route,state)})</small>
                            if route.missing>0{<small class="tc-loss">(if is_en{format!("Missing {}", i18n::gil_in(locale, route.missing))}else{td_string!(locale, list_shop_missing, count = i18n::gil_in(locale, route.missing))})</small>}
                            else if output.cards.best_value==Some(index){<small class="tc-gain">(if is_en{"Best with travel"}else{td_string!(locale, recipe_planner_route_best_value)})</small>}
                            else if output.cards.cheapest==Some(index){<small class="tc-gain">(if is_en{"Lowest spend"}else{td_string!(locale, recipe_planner_route_cheapest)})</small>}
                            else if output.cards.pinned==Some(index){<small>(if is_en{"Pinned route"}else{td_string!(locale, recipe_planner_shared_route)})</small>}
                            if let Some(line)=planner::marginal_saving_line(plans,index){
                                if let planner::SavingLine::Saved(amount)=line{
                                    if is_en {
                                        <small>"Save "<span class="tc-gil">(i18n::gil_in(locale, amount))</span>" vs previous"</small>
                                    } else {
                                        <small>(td_string!(locale, recipe_planner_route_saved_vs, gil = i18n::gil_in(locale, amount), basis = prev_basis))</small>
                                    }
                                }else if let planner::SavingLine::Dearer(amount)=line{
                                    if is_en {
                                        <small><span class="tc-gil">(i18n::gil_in(locale, amount))</span>" more than previous"</small>
                                    } else {
                                        <small>(td_string!(locale, recipe_planner_route_dearer_than, gil = i18n::gil_in(locale, amount), basis = prev_basis))</small>
                                    }
                                }
                            }
                        </a>
                    }
                </nav>
            }
            if selected.approximate{<p class="tc-note">(if is_en{"Large order. The stack combination is an estimate."}else{td_string!(locale, bulk_basket_approximate)})</p>}
            <p class="tc-dim">(if is_en{"Whole stacks included. Unit cost rounds up. Travel weight ranks routes. Prices exclude taxes, teleport fees and the resale value of leftovers."}else{td_string!(locale, bulk_basket_whole_stacks)})</p>
        </section>
    })
}

struct Line<'a> {
    m: &'a Material,
    qty: i64,
    options: Vec<&'static xiv_gen::Recipe>,
    bought: Option<&'a Purchase>,
    explicit: Option<i64>,
    hq: &'static str,
    market: String,
}
fn material_rows<'a>(
    plan: &Plan,
    items: &'a [Material],
    selected: &'a ShoppingPlan,
) -> Vec<Line<'a>> {
    let manual = links::pairs(Some(plan.query.get("owned").into()));
    items
        .iter()
        .filter(|m| m.item != plan.root.output || plan.buy)
        .map(|m| {
            let bought = selected.purchases.get(&m.item);
            let mut options = if plan.buy {
                Vec::new()
            } else {
                recipes_by_output()
                    .get(&ItemId(m.item))
                    .cloned()
                    .unwrap_or_default()
            };
            options.sort_by_key(|r| r.key_id.0);
            Line {
                m,
                bought,
                options,
                qty: if m.recipe.is_none() { m.remaining() } else { 0 },
                explicit: manual.get(&m.item).copied(),
                hq: list_quality(m.item, plan.quality(m.item)),
                market: item_link(&plan.scope, m.item, plan.quality(m.item)),
            }
        })
        .collect()
}

#[component]
async fn materials(
    cx: &Cx,
    plan: &Plan,
    items: &[Material],
    selected: &ShoppingPlan,
) -> ::topcoat::Result<impl View> {
    let locale = plan.locale;
    let is_en = locale == Locale::en;
    let data = i18n::data_for_locale(locale);
    let lines = material_rows(plan, items, selected);
    let manual = lines.iter().any(|line| line.explicit.is_some());
    let query = plan.query.url(&[("save", ""), ("project", "")]);
    let choices = links::pairs(Some(plan.query.get("craft").into()));
    let heading = if plan.buy {
        if is_en {
            "Finished item"
        } else {
            td_string!(locale, lists_workspace_finished)
        }
    } else if is_en {
        "Materials"
    } else {
        td_string!(locale, recipe_breakdown_ingredients)
    };
    let batch_btn = if plan.buy {
        if is_en {
            "Add finished item"
        } else {
            td_string!(locale, add_to_list_tooltip)
        }
    } else if is_en {
        "Add missing materials"
    } else {
        td_string!(locale, job_set_detail_add_materials_button)
    };
    let headers = [
        td_string!(locale, item),
        td_string!(locale, lists_workspace_needed),
        td_string!(locale, lists_workspace_owned),
        "Source",
        if is_en {
            "Buy / craft"
        } else {
            td_string!(locale, lists_workspace_shop)
        },
        "Extra",
        if is_en {
            "Spend"
        } else {
            td_string!(locale, recipe_breakdown_col_total)
        },
    ];
    let buy_word = td_string!(locale, craft_choice_buy);
    let craft_word = td_string!(locale, craft_choice_craft);
    let market_word = td_string!(locale, recipe_breakdown_source_market);
    let shop_word = if is_en {
        "NPC shop"
    } else {
        td_string!(locale, recipe_breakdown_source_vendor)
    };
    let owned_word = td_string!(locale, lists_workspace_owned);
    let update_mats_label = if is_en {
        "Update materials"
    } else {
        td_string!(locale, recipe_planner_retry)
    };
    Ok(view! {
        <section id="tc-plan-materials">
            <div class="tc-title">
                <h2>(heading)</h2>
                if !plan.buy && !choices.is_empty(){<a href=(plan.link(&[("craft","")],"tc-plan-materials"))>"Buy all intermediates"</a>}
            </div>
            if lines.is_empty(){<p class="tc-note">(if is_en{"No purchases required with these options."}else{td_string!(locale, list_shop_nothing_left)})</p>}
            else{
                <form method="post" action=(format!("/market-beta/recipe/{}/adjust{query}",plan.root.id))>
                    <button type="button" class="tc-view-button tc-list-batch" aria-haspopup="dialog">(batch_btn)</button>
                    <div class="tc-scroll" role="region" aria-label="Materials and costs" tabindex="0">
                        <table data-list-batch="true" id="tc-plan-table" role="table">
                            <thead role="rowgroup"><tr role="row">
                                for label in headers{<th role="columnheader" scope="col">(label)</th>}
                            </tr></thead>
                            <tbody role="rowgroup">
                                for row in &lines{
                                    let row_name = i18n::item_name_in(data, row.m.item);
                                    let owned_aria = if is_en {
                                        format!("Owned {row_name} in this shared plan")
                                    } else {
                                        td_string!(locale, on_hand_quantity_for_aria, item = row_name)
                                    };
                                    <tr data-material=(row.m.item) role="row">
                                        if row.qty>0{
                                            <th role="rowheader" scope="row" data-list-item=(row.m.item) data-list-quantity=(row.qty) data-list-quality=(row.hq)>
                                                <div class="tc-list-choice"><a href=(&row.market)><img width="25" height="25" loading="lazy" src=(icon(row.m.item)) alt="">(row_name)</a><button (crate::topcoat::add_action_in(cx, locale, data, row.m.item))></button></div>
                                            </th>
                                        }else{
                                            <th role="rowheader" scope="row"><a href=(&row.market)><img width="25" height="25" loading="lazy" src=(icon(row.m.item)) alt="">(row_name)</a></th>
                                        }
                                        <td role="cell" data-label="Needed">(i18n::gil_in(locale, row.m.needed))</td>
                                        <td role="cell" data-label="Owned">
                                            if plan.buy{"—"}else{
                                                <input aria-label=(owned_aria)
                                                    type="number" min="0" max="1000000000" name=(format!("qty_{}",row.m.item))
                                                    value=(row.explicit.map(|n|n.to_string()).unwrap_or_default()) placeholder=(i18n::gil_in(locale, row.m.owned))>
                                            }
                                        </td>
                                        <td role="cell" data-label="Source">
                                            if !row.options.is_empty(){
                                                <select name=(format!("make_{}",row.m.item)) aria-label=(format!("Source for {row_name}"))>
                                                    <option value="0" selected=(row.m.recipe.is_none())>(buy_word)
                                                        if let Some(p)=row.bought{
                                                            " · "(if p.vendor_quantity==0{market_word}else if p.offers.is_empty(){shop_word}else{"Shop + market"})
                                                        }
                                                    </option>
                                                    for recipe in &row.options{
                                                        let (_, job_name) = i18n::craft_type_info_in(data, recipe.craft_type);
                                                        let job_label = if job_name.is_empty() { "Recipe" } else { job_name };
                                                        <option value=(recipe.key_id.0) selected=(row.m.recipe==Some(recipe.key_id.0))>
                                                            (craft_word)" · "(job_label)" #"(recipe.key_id.0)
                                                        </option>
                                                    }
                                                </select>
                                            }else if row.m.remaining()==0{(owned_word)}
                                            else if row.bought.is_some_and(|p|p.vendor_quantity>0){
                                                (if row.bought.is_some_and(|p|!p.offers.is_empty()) {"Shop + market"}else{shop_word})
                                            }else{(market_word)}
                                        </td>
                                        if row.m.recipe.is_some(){
                                            <td role="cell" data-label="Crafts">(i18n::gil_in(locale, row.m.crafts))<span class="tc-plan-suffix">(if is_en { if row.m.crafts==1{" craft"}else{" crafts"} } else { "" })</span></td>
                                            <td role="cell" data-label="Extra">(i18n::gil_in(locale, row.m.surplus))</td><td role="cell" data-label="Spend">"—"</td>
                                        }else if let Some(p)=row.bought{
                                            <td role="cell" data-label="Buy">(i18n::gil_in(locale, p.quantity)) if p.missing()>0{<small class="tc-loss">(if is_en{format!("Short {}", i18n::gil_in(locale, p.missing()))}else{td_string!(locale, bulk_basket_short_by, count = i18n::gil_in(locale, p.missing()))})</small>}</td>
                                            <td role="cell" data-label="Extra">(i18n::gil_in(locale, (p.quantity-row.qty).max(0)))</td>
                                            <td role="cell" data-label="Spend"><span class="tc-price tc-gil">(i18n::gil_in(locale, p.cost))</span></td>
                                        }else{
                                            <td role="cell" data-label="Buy">"—"</td><td role="cell" data-label="Extra">"—"</td><td role="cell" data-label="Spend">"—"</td>
                                        }
                                    </tr>
                                }
                            </tbody>
                        </table>
                    </div>
                    if !plan.buy{
                        <div class="tc-controls tc-material-controls">
                            <button type="submit">(update_mats_label)</button>
                            if manual{<a href=(plan.link(&[("owned","")],"tc-plan-materials"))>(if is_en{"Clear allocations"}else{td_string!(locale, cart_bulk_reset_owned)})</a>}
                            <span class="tc-dim">"Owned amounts entered here are shared in plan links. Clear a field to use your private stock instead."</span>
                        </div>
                        plan_draft(locale:locale,action:update_mats_label)
                    }
                </form>
            }
        </section>
    })
}

#[component]
async fn itinerary(
    cx: &Cx,
    plan: &Plan,
    items: &[Material],
    selected: &ShoppingPlan,
    state: &WebState,
    high_quality: &BTreeSet<(i32, i64)>,
) -> ::topcoat::Result<impl View> {
    let locale = plan.locale;
    let is_en = locale == Locale::en;
    let data = i18n::data_for_locale(locale);
    let mut stops = planner::itinerary(selected).into_iter().collect::<Vec<_>>();
    stops.sort_by_key(|(world, _)| (*world != plan.home, *world));
    let unavailable = links::pair_set(Some(plan.query.get("unavailable").into()));
    let vendor = selected
        .purchases
        .iter()
        .filter(|(_, p)| p.vendor_quantity > 0)
        .collect::<Vec<_>>();
    let name = |id| world_name_by_id(&state.world_helper, id);
    let crafts = items
        .iter()
        .rev()
        .filter(|m| m.recipe.is_some() && m.crafts > 0)
        .collect::<Vec<_>>();
    let heading = if is_en {
        "Shopping itinerary"
    } else {
        td_string!(locale, lists_shop_current_route)
    };
    let replan_label = if is_en {
        "Replan remaining stops"
    } else {
        td_string!(locale, list_shop_replan)
    };
    let clear_purchases_label = if is_en {
        "Clear purchases"
    } else {
        td_string!(locale, cart_reset_progress)
    };
    let excluded_label = if is_en {
        "Excluded stops"
    } else {
        td_string!(locale, recipe_planner_reported_unavailable)
    };
    let home_badge = format!(" · {}", td_string!(locale, home));
    let unavail_label = if is_en {
        "Unavailable"
    } else {
        td_string!(locale, recipe_planner_not_here)
    };
    let npc_shops_heading = if is_en {
        "NPC shops"
    } else {
        td_string!(locale, related_vendor_sources_title)
    };
    let vendor_suffix = if is_en {
        " · Vendors".to_owned()
    } else {
        format!(" · {}", td_string!(locale, item_explorer_vendor))
    };
    let hq_suffix = format!(" {}", quality_in(locale, true));
    let still_needed_heading = if is_en {
        "Still needed"
    } else {
        td_string!(locale, lists_workspace_needed)
    };
    let craft_order_heading = if is_en {
        "Craft in this order"
    } else {
        td_string!(locale, craft_steps_section_title)
    };
    Ok(view! {
        <section id="tc-stops">
            <div class="tc-title">
                <h2>(heading)</h2>
                if !stops.is_empty() || flag(&plan.query,"purchases",false) {
                    <div class="tc-controls">
                        <button id="tc-refresh-stops" type="button" hidden="hidden">(replan_label)</button>
                        <button id="tc-unlock" type="button" hidden="hidden">(clear_purchases_label)</button>
                    </div>
                }
            </div>
            <p class="tc-dim" id="tc-purchase-message" role="status"></p>
            <p id="tc-paid-balance" hidden="hidden" data-total=(selected.cost)>
                "Paid "<strong class="tc-gil"></strong>" · Still to spend "<strong class="tc-gil"></strong>
            </p>
            if !unavailable.is_empty(){
                <div class="tc-controls">
                    <span>(excluded_label)</span>
                    for (item,world) in unavailable{
                        <a href=(unavailable_link(plan,item,world))>"Restore "(i18n::item_name_in(data, item))" · "(name(world))</a>
                    }
                </div>
            }
            for (world,offers) in &stops{
                <div class="tc-stop">
                    <div class="tc-title">
                        <h3>(name(*world)) if *world==plan.home{(&home_badge)}</h3>
                        <strong class="tc-gil">(i18n::gil_in(locale, offers.iter().map(|(_,o)|o.price*o.quantity).sum::<i64>()))</strong>
                    </div>
                    <ul>
                        for (item,o) in offers{
                            let item_label = i18n::item_name_in(data, *item);
                            let world_label = name(*world);
                            let is_hq = high_quality.contains(&(*item,o.id));
                            let cb_aria = if is_en {
                                format!("Bought {} × {item_label}{} at {} gil on {world_label}", o.quantity, if is_hq { " HQ" } else { "" }, o.price)
                            } else {
                                format!("{} {} × {item_label}", td_string!(locale, list_shop_bought), o.quantity)
                            };
                            let omit_aria = if is_en {
                                format!("Unavailable · Exclude {item_label} on {world_label}")
                            } else {
                                format!("{unavail_label} · {item_label} · {world_label}")
                            };
                            <li data-stop=(*world) data-item=(*item) data-quantity=(o.quantity) data-price=(o.price) data-listing=(o.id) data-hq=(is_hq.to_string())>
                                <input type="checkbox" hidden="hidden" aria-label=(cb_aria)>
                                <a href=(item_link(&world_label,*item,Some(is_hq)))>(item_label) if is_hq{(&hq_suffix)}</a>
                                <span>(i18n::gil_in(locale, o.quantity))" × "<span class="tc-gil">(i18n::gil_in(locale, o.price))</span></span>
                                <strong class="tc-gil">(i18n::gil_in(locale, o.price*o.quantity))</strong>
                                <a class="tc-omit-stop" aria-label=(omit_aria)
                                    href=(unavailable_link(plan,*item,*world))>(unavail_label)</a>
                            </li>
                        }
                    </ul>
                </div>
            }
            if !vendor.is_empty(){
                <div class="tc-stop">
                    <div class="tc-title">
                        <h3>(npc_shops_heading)</h3>
                        <strong class="tc-gil">(i18n::gil_in(locale, vendor.iter().map(|(_,p)|vendor_cost(p)).sum::<i64>()))</strong>
                    </div>
                    <ul>
                        for (item,p) in vendor{
                            <li>
                                <a href=(format!("/item/{}/{}?view=sources#tc-vendors",plan.scope,item))>(i18n::item_name_in(data, *item))(&vendor_suffix)</a>
                                <span>(i18n::gil_in(locale, p.vendor_quantity))" × "<span class="tc-gil">(i18n::gil_in(locale, vendor_cost(p)/p.vendor_quantity))</span></span>
                                <strong class="tc-gil">(i18n::gil_in(locale, vendor_cost(p)))</strong>
                            </li>
                        }
                    </ul>
                </div>
            }else if stops.is_empty() && selected.missing==0{
                <p>(if is_en{"No shopping stops needed."}else{td_string!(locale, list_shop_nothing_left)})</p>
            }
            if selected.missing>0{
                <div class="tc-stop" id="tc-shortfall">
                    <h3>(still_needed_heading)</h3>
                    <ul>
                        for (item,p) in selected.purchases.iter().filter(|(_,p)|p.missing()>0) {
                            <li><a href=(item_link(&plan.scope,*item,plan.quality(*item)))>(i18n::item_name_in(data, *item))</a><span class="tc-loss">(if is_en{format!("{} missing", i18n::gil_in(locale, p.missing()))}else{td_string!(locale, list_shop_missing, count = i18n::gil_in(locale, p.missing()))})</span></li>
                        }
                    </ul>
                </div>
            }
            if !crafts.is_empty(){
                <h3>(craft_order_heading)</h3>
                <ol class="tc-craft-order">
                    for m in crafts{
                        <li>
                            <a href=(step_link(plan,m))>(i18n::item_name_in(data, m.item))</a>
                            if is_en {
                                " · "(i18n::gil_in(locale, m.crafts))(if m.crafts==1{" craft"}else{" crafts"})
                                if m.surplus>0{" · "(i18n::gil_in(locale, m.surplus))" left over"}
                                if m.remaining()>MAX_UNITS{" · plan up to "(i18n::gil_in(locale, MAX_UNITS))" units at a time"}
                            } else {
                                " · "(td_string!(locale, craft_target_yield_note, crafts = i18n::gil_in(locale, m.crafts), surplus = i18n::gil_in(locale, m.surplus)))
                            }
                        </li>
                    }
                </ol>
            }
        </section>
    })
}

pub(super) async fn render(
    plan: &Plan,
    items: &[Material],
    output: &work::Output,
    state: &WebState,
    high_quality: &BTreeSet<(i32, i64)>,
) -> Option<String> {
    let selected = output.cards.plans.get(output.selected_index?)?;
    let cx = &Cx::new();
    Some(
        view! {
            <div id="tc-plan-results">
                routes(plan:plan,state:state,output:output,selected:selected)
                materials(plan:plan,items:items,selected:selected)
                itinerary(plan:plan,items:items,selected:selected,state:state,high_quality:high_quality)
            </div>
        }
        .single()
        .await
        .ok()?
        .render(cx),
    )
}
