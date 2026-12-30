//! Catalog pages stream their toolbar first and borrow the static ordering
//! when unfiltered. Gear pages stream the sets first and own the remainder.
use super::*;
use std::borrow::Cow;
use ultros_app::i18n::{Locale, td_string};
use ultros_grid_core::metrics::MetricFilters;

fn unit_price(row: &ExplorerRow, key: &str) -> Option<i64> {
    match key {
        "price" => row.nq.map(i64::from),
        "hq" if row.item.can_be_hq => row.hq.map(i64::from),
        "vendor" => row.vendor.map(i64::from),
        _ => None,
    }
}

pub(super) struct Report {
    pub locale: Locale,
    pub data: &'static xiv_gen::Data,
    pub entries: Cow<'static, [Entry]>,
    pub query: Query,
    pub market: String,
    pub filtered: bool,
    pub ids: Cow<'static, [usize]>,
    pub columns: Vec<Column>,
    pub widths: BTreeMap<String, f64>,
    pub rules: MetricFilters,
    pub days: u16,
    pub listed: bool,
    pub max_price: Option<i32>,
    pub sorts: SortAvailability,
    pub sort: &'static str,
    pub dir: &'static str,
}

impl Report {
    pub(super) async fn render(self, state: &WebState, api: &SsrApi) -> Option<String> {
        let Self {
            locale,
            data,
            entries,
            query,
            market,
            filtered,
            ids,
            columns,
            widths,
            rules,
            days,
            listed,
            max_price,
            sorts,
            sort,
            dir,
        } = self;
        let is_en = locale == Locale::en;
        let q = &query;
        let market = market.as_str();
        let one_world = sorts.single_world;
        let customized = columns != default_columns(locale);
        let page_for = |count| q.page_for(q.grid_page_key(), count, PER_PAGE);
        let market_id = |&i: &usize| {
            let item = entries[i].item;
            (item.item_search_category > 0).then_some(item.key_id.0)
        };
        let in_order = matches!((sort, dir), ("ilvl", "desc") | ("key", "asc"));
        let market_sort = ultros_app::market_report::field(sort).is_some();
        let keys = columns
            .iter()
            .map(|c| c.0)
            .chain(rules.keys().map(String::as_str))
            .chain([sort])
            .collect::<Vec<_>>();
        let needs_prices =
            listed || metrics::needs_prices(sort) || rules.keys().any(|k| metrics::needs_prices(k));
        let index = metrics::Market::load(state, market, days, keys.into_iter());
        let get_prices = async {
            let prices = if needs_prices {
                Some(
                    prices_for_items(state, market, ids.iter().filter_map(market_id).collect())
                        .await
                        .ok()?,
                )
            } else {
                None
            };
            Some(prices)
        };
        let (index, prices) = tokio::join!(index, get_prices);
        let index = index?.with_locale(locale);
        let warnings = index.warnings();
        let prices = prices?;
        let (count, page, rows, available) = if in_order && !listed && rules.is_empty() {
            let page = page_for(ids.len());
            let page_ids = ids
                .iter()
                .skip((page - 1) * PER_PAGE)
                .take(PER_PAGE)
                .copied()
                .collect::<Vec<_>>();
            let (page_prices, available) = if needs_prices {
                (prices, true)
            } else {
                let fetched = prices_for_items(
                    state,
                    market,
                    page_ids.iter().filter_map(market_id).collect(),
                )
                .await
                .ok();
                let ok = fetched.is_some();
                (fetched, ok)
            };
            let rows = page_ids
                .iter()
                .map(|&i| {
                    let entry = &entries[i];
                    ExplorerRow::build(
                        entry.item.key_id.0,
                        entry.item,
                        page_prices.as_ref(),
                        entry.vendor,
                    )
                })
                .collect::<Vec<_>>();
            (ids.len(), page, rows, available)
        } else {
            let mut rows = ids
                .iter()
                .map(|&i| {
                    let entry = &entries[i];
                    ExplorerRow::build(
                        entry.item.key_id.0,
                        entry.item,
                        prices.as_ref(),
                        entry.vendor,
                    )
                })
                .filter(|row| {
                    !listed
                        || row
                            .cheapest
                            .is_some_and(|c| max_price.is_none_or(|max| c.price <= max))
                })
                .collect::<Vec<_>>();
            if !rules.is_empty() {
                rows.retain(|row| index.matches(row, &rules));
            }
            if market_sort {
                rows = index.sort(rows, sort, dir == "asc");
            } else if !in_order {
                order_explorer_rows(&mut rows, sort, dir, |id| {
                    Some(world_name_by_id(&state.world_helper, id))
                })?;
            }
            let count = rows.len();
            let page = page_for(count);
            rows.truncate(page * PER_PAGE);
            rows.drain(..(page - 1) * PER_PAGE);
            let available = if needs_prices {
                true
            } else {
                let page_prices = prices_for_items(
                    state,
                    market,
                    rows.iter()
                        .filter(|row| row.item.item_search_category > 0)
                        .map(|row| row.item_id)
                        .collect(),
                )
                .await
                .ok();
                for row in &mut rows {
                    *row =
                        ExplorerRow::build(row.item_id, row.item, page_prices.as_ref(), row.vendor);
                }
                page_prices.is_some()
            };
            (count, page, rows, available)
        };
        let subjects = rows.iter().map(report::Subject::from).collect::<Vec<_>>();
        let history =
            traces::History::load_in(locale, state, api, market, &columns, &subjects).await;
        use ::topcoat::{
            context::Cx,
            view::{ViewExt, view},
        };
        use column_controls::table_pager_in;
        use traces::chart_cell;
        let other_cat = if is_en {
            "Other"
        } else {
            td_string!(locale, market_heat_cat_other)
        };
        let item_col = td_string!(locale, item);
        let not_marketable = if is_en {
            "Not marketable"
        } else {
            td_string!(locale, list_item_row_unavailable_on_market)
        };
        let result_count = if is_en {
            format!(
                "{}{}",
                i18n::gil_in(locale, count as u64),
                if count == 1 { " result" } else { " results" }
            )
        } else {
            td_string!(
                locale,
                vendor_resale_results_count,
                n = i18n::gil_in(locale, count as u64)
            )
        };
        let retry_label = td_string!(locale, connected_regions_retry);
        let clear_filters_label = if is_en {
            "Clear filters"
        } else {
            td_string!(locale, cart_clear_filters)
        };
        let region_aria = if is_en {
            "Item results"
        } else {
            td_string!(locale, search_results)
        };
        let table_aria = if is_en {
            format!("Items on {market}")
        } else {
            format!(
                "{} · {market}",
                td_string!(locale, item_explorer_title_main)
            )
        };
        let pager_label = if is_en {
            "Results"
        } else {
            td_string!(locale, search_results)
        };
        let hq_label = td_string!(locale, lists_workspace_hq);
        let nq_label = td_string!(locale, lists_workspace_nq);
        let gil_unit = td_string!(locale, grid_unit_gil);
        let unit_price_label = if is_en {
            "Unit price"
        } else {
            td_string!(locale, cart_listing_unit_price)
        };
        let lowest_price_label = if is_en {
            "Lowest shown unit price"
        } else {
            td_string!(locale, market_listing_basis)
        };
        let cx = &Cx::new();
        let fragment = view! {
            if listed || !rules.is_empty() { <p class="tc-dim">(result_count)</p> }
                if !warnings.is_empty(){
                    if is_en {
                        <p class="tc-note" role="status">"Unavailable · "(warnings.join(", "))". Filters on these fields kept rows with unknown data. "<a (crate::topcoat::intent(cx, q.url(&[])))>"Retry"</a></p>
                    } else {
                        <p class="tc-note" role="status">(td_string!(locale, grid_query_partial))" · "(warnings.join(", "))" "<a (crate::topcoat::intent(cx, q.url(&[])))>(retry_label)</a></p>
                    }
                }
            if history.unavailable {
                if is_en {
                    <p class="tc-note" role="status">"Some price history is temporarily unavailable. "<a (crate::topcoat::intent(cx, q.url(&[])))>"Retry charts"</a></p>
                } else {
                    <p class="tc-note" role="status">(td_string!(locale, market_history_unavailable))" "<a (crate::topcoat::intent(cx, q.url(&[])))>(retry_label)</a></p>
                }
            }
                if !available {
                    if is_en {
                        <p class="tc-note">"Market prices are unavailable. " <a (crate::topcoat::intent(cx, q.url(&[])))>"Retry prices"</a></p>
                    } else {
                        <p class="tc-note">(td_string!(locale, guest_workspace_prices_failed))" "<a (crate::topcoat::intent(cx, q.url(&[])))>(retry_label)</a></p>
                    }
                }
                if count == 0 {
                    <p class="tc-note" role="status">
                        (if is_en { "No matching items. " } else { td_string!(locale, lists_workspace_no_items) })
                        if !is_en { " " }
                        if filtered {
                            <a (crate::topcoat::intent(cx, filters::clear(q,market)))>(clear_filters_label)</a>
                            if is_en { " to keep browsing on "(market)"." }
                        }else if q.grid_page_key() == "items-page" {
                            <a (crate::topcoat::intent(cx, q.nav(format!("/items?world={market}"))))>(td_string!(locale, item_explorer_title_main))</a>
                        }else{
                            <a (crate::topcoat::intent(cx, q.nav(format!("/items{}",filters::clear(q,market)))))>
                                if is_en { "Browse all items on "(market) } else { (td_string!(locale, item_explorer_title_main))" · "(market) }
                            </a>
                        }
                    </p>
                } else {
                    <div id="tc-table-page" class="tc-scroll" style=(column_controls::pinned_width(&widths)) tabindex="0" role="region" aria-label=(region_aria)><table class=(if customized {"tc-compact tc-custom"}else{"tc-compact"}) data-one-world=(one_world.to_string()) aria-label=(table_aria)>
                        <thead><tr>
                            for (key,title) in std::iter::once(("name", item_col)).chain(columns.iter().copied()) {
                                <th scope="col" data-width-key=(if key=="name"{"item"}else{key}) style=(widths.get(if key=="name"{"item"}else{key}).map(|px|format!("min-width:{px:.0}px")).unwrap_or_default()) aria-sort=(if key!=sort{"none"}else if dir=="desc"{"descending"}else{"ascending"})>
                                    if traces::is_chart(key) {
                                        <span title=(if is_en { "Charts use only the current page" } else { title })>(title)</span>
                                    } else if !sorts.has(key) {
                                        <span>(title)</span>
                                    } else {
                                    <a (crate::topcoat::intent(cx, sort_url(q,key,sort,dir)))>(title)
                                        if key==sort {<span aria-hidden="true">(if dir=="desc"{" ↓"}else{" ↑"})</span>}
                                    </a>
                                    }
                                </th>
                            }
                        </tr></thead>
                        <tbody>
                            for row in &rows {
                                let lowest=columns.iter().filter_map(|(key,_)|unit_price(row,key)).min();
                                let row_name = i18n::item_name_in(data, row.item_id);
                                <tr>
                                    <th scope="row" data-list-item=(row.item_id) data-list-quality=(list_quality(row.item_id,None))><div class="tc-list-choice"><a (crate::topcoat::intent(cx, q.nav(format!("/item/{market}/{}",row.item_id))))>
                                        <img loading="lazy" alt="" width="28" height="28" src=(icon(row.item_id))>
                                        <span>(row_name)<small>(i18n::item_category_name_in(data, row.item).unwrap_or(other_cat))
                                            if row.item.item_search_category <= 0 { " · "(not_marketable) }
                                        </small></span>
                                    </a><span class="tc-row-tools"><button (crate::topcoat::copy_action_in(cx, locale, data, row.item_id))></button><button (crate::topcoat::add_action_in(cx, locale, data, row.item_id))></button></span></div></th>
                                    for &(key,label) in &columns {
                                        if traces::is_chart(key) {
                                            chart_cell(key:key,label:label,trace:history.at(row.into(),key))
                                        } else if key.starts_with("market-")||key=="key"{
                                            let (text,class)=index.cell(row,key);
                                            <td class=(class) data-column=(label) data-field=(key)>(text)</td>
                                        } else if key=="ilvl" {
                                            <td data-column=(label)>(row.item.level_item)</td>
                                        } else if key=="lv" {
                                            if has_equip_level(row.item) {<td data-column=(label)>(row.item.level_equip)</td>}
                                            else {<td data-column=(label) class="tc-dim">"—"</td>}
                                        } else if key=="world" {
                                            <td data-column=(label)>
                                                if let Some(best)=row.cheapest {
                                                    let world=world_name_by_id(&state.world_helper,best.world_id);
                                                    let q_str = if best.hq { hq_label } else { nq_label };
                                                    let world_aria = if is_en {
                                                        format!("{world} · Lowest {q_str} listings for {row_name}")
                                                    } else {
                                                        format!("{world} · {q_str} · {row_name}")
                                                    };
                                                    <a (crate::topcoat::intent(cx, q.nav(format!("/item/{world}/{}?quality={}#listings",row.item_id,if best.hq{"hq"}else{"nq"}))))
                                                        aria-label=(world_aria)>(world)</a>
                                                } else { "—" }
                                            </td>
                                        } else {
                                            if let Some(price)=unit_price(row,key) {
                                                let value=i18n::gil_in(locale, price);
                                                let basis=if lowest==Some(price){lowest_price_label}else{unit_price_label};
                                                let target=match key {
                                                    "price"=>"quality=nq#listings",
                                                    "hq"=>"quality=hq#listings",
                                                    _=>"view=sources#tc-vendors",
                                                };
                                                let price_aria = if is_en {
                                                    if key=="vendor" {
                                                        format!("{value} gil · {basis} · Find vendors for {row_name}")
                                                    } else {
                                                        format!("{value} gil · {basis} · {label} listings for {row_name} on {market}")
                                                    }
                                                } else {
                                                    format!("{value} {gil_unit} · {label} · {row_name}")
                                                };
                                                <td data-column=(label)>
                                                    <a (crate::topcoat::intent(cx, q.nav(format!("/item/{market}/{}?{target}",row.item_id))))
                                                        class=(if lowest==Some(price){"tc-gil tc-price"}else{"tc-gil"})
                                                        title=(basis)
                                                        aria-label=(price_aria)>(value)</a>
                                                </td>
                                            }
                                            else {<td data-column=(label) class="tc-dim">"—"</td>}
                                        }
                                    }
                                </tr>
                            }
                        </tbody>
                    </table></div>
                    table_pager_in(locale: locale, query: q, number: page, pages: count.div_ceil(PER_PAGE), label: pager_label)
                }
        }.single().await.ok()?.render(cx);
        Some(fragment)
    }
}
