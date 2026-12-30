//! Per-unit purchases and workshop projects use the same output ranking.
//! Keep option-dependent sales samples off the default listing path.
use super::*;
use ultros_app::i18n::{Locale, td_string};

// Both tools price a single purchase against a known output. Rank the numeric
// results first so only the visible page needs labels and formatted amounts.
pub(super) struct Quote {
    pub item: i32,
    pub listing: Option<i32>,
    pub listing_world: Option<i32>,
    sequence: i32,
    pub hq: bool,
    pub cost: i32,
    pub price: i32,
    pub roi: i32,
    pub project: Option<Box<ultros_app::ProjectCost>>,
    pub daily_sales: Option<f32>,
    pub fallback: bool,
    pub tax: i32,
}

impl Quote {
    pub(super) fn order(&self) -> (i32, i32, bool) {
        if self.project.is_some() {
            (self.sequence, 0, false)
        } else {
            (self.item, 0, self.hq)
        }
    }

    pub fn profit(&self) -> i32 {
        self.price - self.cost
    }
}

fn project_batch(
    data: &'static xiv_gen::Data,
    project: &ultros_app::ProjectCost,
) -> Option<String> {
    // Workshop already deducted stock and excluded crystals. The preview
    // ranks just three lines, but even unpriced materials belong in the list.
    list_picker::batch_items(
        data,
        project
            .lines
            .iter()
            .map(|&(id, qty, _)| (id, qty, Some(false))),
    )
}

pub(super) async fn quotes(
    state: &WebState,
    q: &market::Scan,
    world: &str,
    vendor: bool,
    stock: Option<Stock>,
    window: ResultWindow,
    filters: TableFilter,
) -> Option<Table> {
    use crate::web::agent::{
        analyzers::{include_partners, purchase_board},
        db_selector, vendor_price_map,
    };
    let market = signals::market_name(state, world, q.get("buy"))?;
    let scope = state.world_helper.lookup_world_by_name(market)?;
    let show_source = vendor && market != world;
    let worlds = state.world_helper.clone();
    let needs_rates = !vendor && (filters.min_velocity.is_some() || q.needs("daily_sales"));
    let selector = db_selector(&scope);
    let _permit = crate::web::agent::shared_heavy_semaphore()
        .clone()
        .acquire_owned()
        .await
        .ok()?;
    let selection = (!vendor).then(ultros_app::Workshop::price_items);
    let (prices, sales) = tokio::join!(purchase_board(state, &selector, selection), async {
        if needs_rates {
            snapshot_world_sales_by_item(state, world).await.ok()
        } else {
            Some(Default::default())
        }
    });
    let mut prices = prices.ok()?;
    // Preserve the home board only when a project needs two different
    // sets of prices. Buying abroad never changes the output valuation.
    let partners = &filters.model.purchase_partners;
    let local = (!vendor && !partners.is_empty()).then(|| prices.clone());
    include_partners(state, &mut prices, partners, selection)
        .await
        .ok()?;
    let sales = sales?;
    let q = q.clone();
    tokio::task::spawn_blocking(move || {
        let q = &q;
        let locale = q.locale;
        let loc_data = q.data;
        let is_en = locale == Locale::en;
        let data = xiv_gen_db::data();
        let mut quotes = Vec::new();
        if vendor {
            for (key, listing) in &prices.map {
                let Some(item) = data.items.get(&xiv_gen::ItemId(key.item_id)) else {
                    continue;
                };
                if item.item_search_category == 0
                    || filters
                        .category
                        .is_some_and(|c| c != item.item_search_category)
                    || item.price_low == 0
                    || listing.price <= 0
                    || !filters.matches_item(key.item_id)
                    || filters.quality.is_some_and(|hq| hq != key.hq)
                {
                    continue;
                }
                let line =
                    ultros_calc::formula::vendor_sell_line(listing.price, item.price_low as i32);
                quotes.push(Quote {
                    item: key.item_id,
                    hq: key.hq,
                    listing: Some(listing.price),
                    listing_world: Some(listing.world_id),
                    sequence: 0,
                    cost: line.cost,
                    price: line.vendor_price,
                    roi: line.margin,
                    daily_sales: None,
                    project: None,
                    fallback: false,
                    tax: line.tax,
                });
            }
        } else {
            let outputs = local.as_ref().unwrap_or(&prices);
            let workshop = ultros_app::Workshop {
                prices: &prices,
                stats: filters.model.cost_stats.as_deref(),
                signal: q.get("cost-basis").parse().unwrap_or_default(),
                vendors: vendor_price_map(),
                inventory: stock.as_ref(),
                include_crystals: q.get("crystals") == "1",
            };
            for sequence in data.company_craft_sequences.values() {
                let item = sequence.result_item;
                if item == 0 || !filters.matches_item(item) {
                    continue;
                }
                let Some(revenue) = ultros_app::market_report::resolve_price(
                    outputs,
                    filters.model.stats.as_deref(),
                    item,
                    None,
                    filters.model.revenue,
                ) else {
                    continue;
                };
                let daily_sales = if needs_rates {
                    let stats = sample_sales(&sales, item, false);
                    (stats.total_sales > 0).then_some(stats.daily_sales)
                } else {
                    None
                };
                if filters
                    .min_velocity
                    .is_some_and(|min| daily_sales.is_none_or(|rate| rate < min))
                {
                    continue;
                }
                let project = workshop.estimate(sequence, data);
                if project.missing > 0 && q.get("partial") != "1" {
                    continue;
                }
                let listings = outputs.find_matching_listings(item);
                let listing = if revenue.hq { listings.hq } else { listings.lq };
                let price = revenue.price;
                let cost = project.cost;
                let roi = if cost > 0 {
                    (f64::from(price - cost) / f64::from(cost) * 100.) as i32
                } else {
                    0
                };
                quotes.push(Quote {
                    item,
                    listing: listing.map(|l| l.price),
                    listing_world: listing.map(|l| l.world_id),
                    sequence: sequence.key_id.0,
                    price,
                    cost,
                    roi,
                    hq: revenue.hq,
                    fallback: revenue.fallback || project.fallback,
                    project: Some(Box::new(project)),
                    daily_sales,
                    tax: 0,
                });
            }
        }
        let minimum = if !q.0.contains_key("profit") {
            Some(1)
        } else {
            q.get("profit").parse::<i32>().ok()
        };
        let roi = q.get("roi").parse::<i32>().ok();
        quotes.retain(|r| {
            filters.matches_cost(i64::from(r.cost))
                && minimum.is_none_or(|n| r.profit() >= n)
                && roi.is_none_or(|v| r.roi >= v)
        });
        let (offset, limit) = window.bounds(Some(SIZE));
        let fields = if vendor { columns::VENDOR } else { columns::FC };
        let tool = if vendor {
            "vendor-sell"
        } else {
            "fc-crafting-analyzer"
        };
        let grid = columns::grid(fields, q, tool, |r| r.item)?;
        let rank = active_rank(tool, q);
        let asc = ascending(rank, q);
        let secondary = grid.rank.is_some();
        let (quotes, total, _) = grid.page_for(
            quotes,
            offset,
            limit,
            None::<fn(&Quote) -> bool>,
            |r| u8::from(r.project.as_ref().is_some_and(|p| p.missing > 0)),
            |a, b| {
                let metric = if secondary {
                    std::cmp::Ordering::Equal
                } else {
                    match rank {
                        "cost" => a.cost.cmp(&b.cost),
                        "roi" => a.roi.cmp(&b.roi),
                        "price" => a.price.cmp(&b.price),
                        _ => a.profit().cmp(&b.profit()),
                    }
                };
                let order = if asc { metric } else { metric.reverse() };
                // QueryGrid applies the direction to the metric only, then
                // breaks ties by the stable row key on either sort direction.
                order.then_with(|| a.order().cmp(&b.order()))
            },
        );
        render_rows(quotes, total, q, tool, fields, |r, values| Row {
            item: r.item,
            hq: Some(r.hq),
            list_quantity: None,
            warning: partial_warning_in(locale, r.project.as_ref().map_or(0, |p| p.missing)),
            meta: {
                let mut quality = quality_in(locale, r.hq).to_owned();
                if r.fallback {
                    quality.push_str(if is_en {
                        " · Listing fallback"
                    } else {
                        td_string!(locale, market_listing_fallback_badge)
                    });
                }
                quality
            },
            values,
            detail: if let Some(p) = &r.project {
                let mut note = if is_en {
                    format!(
                        "{} materials · {} gil saved from stock · Crystals {} · Before sale tax",
                        p.inputs,
                        gil(p.saved),
                        if q.get("crystals") == "1" {
                            "included"
                        } else {
                            "excluded"
                        }
                    )
                } else {
                    format!(
                        "{} {} · {} {} · {} · {}",
                        p.inputs,
                        td_string!(locale, recipe_breakdown_ingredients),
                        i18n::gil_in(locale, p.saved),
                        td_string!(locale, related_recipe_on_hand_saved),
                        if q.get("crystals") == "1" {
                            td_string!(locale, lists_workspace_crystals)
                        } else {
                            td_string!(locale, recipe_breakdown_crystals_excluded)
                        },
                        td_string!(locale, analyzer_pre_tax)
                    )
                };
                if p.missing > 0 {
                    if is_en {
                        note.push_str(&format!(
                            " · {} materials unpriced. Actual profit may be lower.",
                            p.missing
                        ));
                    } else {
                        note.push_str(&format!(
                            " · {}",
                            td_string!(locale, analyzer_cost_unpriced, n = p.missing)
                        ));
                    }
                }
                let mut lines = p.lines.clone();
                lines.sort_unstable_by_key(|(id, n, unit)| {
                    (std::cmp::Reverse(i64::from(*n) * i64::from(*unit)), *id)
                });
                for (id, n, price) in lines.into_iter().take(3) {
                    let name = i18n::item_name_in(loc_data, id);
                    if is_en {
                        let unit = if price > 0 {
                            format!("{} gil", gil(price))
                        } else {
                            "no price".into()
                        };
                        note.push_str(&format!(" · {n} × {name} at {unit}"));
                    } else {
                        let unit = if price > 0 {
                            let formatted = i18n::gil_in(locale, price);
                            td_string!(locale, lists_workspace_gil, price = formatted.as_str())
                        } else {
                            td_string!(locale, recipe_breakdown_source_unpriced).to_owned()
                        };
                        note.push_str(&format!(" · {n} × {name} ({unit})"));
                    }
                }
                note
            } else if is_en {
                format!(
                    "{} gil listed + {} tax. Sell to an NPC for {} gil per unit.",
                    gil(r.cost - r.tax),
                    gil(r.tax),
                    gil(r.price)
                )
            } else {
                let listed = i18n::gil_in(locale, r.cost - r.tax);
                let tax_amt = i18n::gil_in(locale, r.tax);
                let npc = i18n::gil_in(locale, r.price);
                format!(
                    "{}: {} · {}: {} · {}: {}",
                    td_string!(locale, vendor_sell_col_listing),
                    td_string!(locale, lists_workspace_gil, price = listed.as_str()),
                    td_string!(locale, vendor_sell_col_tax),
                    tax_amt,
                    td_string!(locale, vendor_sell_col_vendor_price),
                    td_string!(locale, lists_workspace_gil, price = npc.as_str())
                )
            },
            trace: None,
            batch: if q.export {
                None
            } else {
                r.project
                    .as_deref()
                    .and_then(|p| project_batch(loc_data, p))
            },
            listing_world: r.listing_world.filter(|_| show_source).and_then(|id| {
                worlds
                    .lookup_selector(ultros_api_types::world_helper::AnySelector::World(id))
                    .map(|w| w.get_name().to_owned())
            }),
            action: None,
        })
    })
    .await
    .ok()?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use ultros_api_types::cheapest_listings::CheapestListingsMap;

    #[test]
    fn workshop_batch_keeps_every_shortfall_even_without_prices() {
        let data = xiv_gen_db::data();
        let prices = CheapestListingsMap {
            map: HashMap::new(),
        };
        let vendors = HashMap::new();
        let mut workshop = ultros_app::Workshop {
            prices: &prices,
            stats: None,
            signal: Default::default(),
            vendors: &vendors,
            inventory: None,
            include_crystals: false,
        };
        let (sequence, full) = data
            .company_craft_sequences
            .values()
            .filter(|s| s.result_item > 0)
            .map(|s| (s, workshop.estimate(s, data)))
            .find(|(_, p)| p.lines.len() >= 5 && p.lines[0].1 > 1)
            .expect("workshop project with several supplies");
        let (partial, amount, _) = full.lines[0];
        let (covered, required, _) = full.lines[1];
        let stock = HashMap::from([(partial, amount - 1), (covered, required)]);
        workshop.inventory = Some(&stock);
        let quote = workshop.estimate(sequence, data);
        let packed = project_batch(data, &quote).unwrap();
        let rows: Vec<(i32, i32, String, String)> = serde_json::from_str(&packed).unwrap();
        let expected = full
            .lines
            .iter()
            .filter(|&&(id, _, _)| id != covered)
            .map(|&(id, qty, _)| (id, if id == partial { 1 } else { qty }))
            .collect::<Vec<_>>();
        assert!(expected.len() > 3);
        assert_eq!(quote.missing, expected.len());
        assert_eq!(
            rows.iter().map(|r| (r.0, r.1)).collect::<Vec<_>>(),
            expected
        );
        assert_eq!(workshop.estimate(sequence, data).lines, quote.lines);

        let all = full.lines.iter().map(|&(id, qty, _)| (id, qty)).collect();
        workshop.inventory = Some(&all);
        assert!(project_batch(data, &workshop.estimate(sequence, data)).is_none());
    }
}
