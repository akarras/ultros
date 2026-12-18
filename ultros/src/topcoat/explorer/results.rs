//! The toolbar and filter form have already streamed when this work runs.
//! Catalog indices borrow the shared static ordering on unfiltered pages.
use super::*;
use std::borrow::Cow;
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
    pub sort: &'static str,
    pub dir: &'static str,
}

impl Report {
    pub(super) async fn render(self, state: &WebState, api: &SsrApi) -> Option<String> {
        let Self {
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
            sort,
            dir,
        } = self;
        let q = &query;
        let market = market.as_str();
        let customized = columns != COLUMNS;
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
                    prices_for_items(
                        state,
                        market,
                        ids.iter()
                            .map(|&i| CATALOG.items[i].item.key_id.0)
                            .collect(),
                    )
                    .await
                    .ok()?,
                )
            } else {
                None
            };
            Some(prices)
        };
        let (index, prices) = tokio::join!(index, get_prices);
        let index = index?;
        let warnings = index.warnings();
        let prices = prices?;
        let (count, page, rows, available) = if in_order && !listed && rules.is_empty() {
            let page = q.page(ids.len(), PER_PAGE);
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
                    page_ids
                        .iter()
                        .map(|&i| CATALOG.items[i].item.key_id.0)
                        .collect(),
                )
                .await
                .ok();
                let ok = fetched.is_some();
                (fetched, ok)
            };
            let rows = page_ids
                .iter()
                .map(|&i| {
                    let entry = &CATALOG.items[i];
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
                    let entry = &CATALOG.items[i];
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
            let page = q.page(count, PER_PAGE);
            rows.truncate(page * PER_PAGE);
            rows.drain(..(page - 1) * PER_PAGE);
            let available = if needs_prices {
                true
            } else {
                let page_prices =
                    prices_for_items(state, market, rows.iter().map(|row| row.item_id).collect())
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
        let history = traces::History::load(state, api, market, &columns, &subjects).await;
        use ::topcoat::{
            context::Cx,
            view::{ViewExt, view},
        };
        use traces::chart_cell;
        let cx = &Cx::new();
        let fragment = view! {
            if listed || !rules.is_empty() { <p class="tc-dim">(gil(count as u64))(if count==1{" result"}else{" results"})</p> }
                if !warnings.is_empty(){
                    <p class="tc-note" role="status">"Unavailable · "(warnings.join(", "))". Filters on these fields kept rows with unknown data. "<a (crate::topcoat::intent(cx, q.url(&[])))>"Retry"</a></p>
                }
            if history.unavailable {
                <p class="tc-note" role="status">"Some price history is temporarily unavailable. "<a (crate::topcoat::intent(cx, q.url(&[])))>"Retry charts"</a></p>
            }
                if !available {
                    <p class="tc-note">"Market prices are unavailable. " <a (crate::topcoat::intent(cx, q.url(&[])))>"Retry prices"</a></p>
                }
                if count == 0 {
                    <p class="tc-note" role="status">"No matching items. "
                        if filtered {
                            <a (crate::topcoat::intent(cx, filters::clear(q,market)))>"Clear filters"</a>" to keep browsing on "(market)"."
                        }else{
                            <a (crate::topcoat::intent(cx, format!("/items{}",filters::clear(q,market))))>"Browse all items on "(market)</a>
                        }
                    </p>
                } else {
                    <div id="tc-table-page" class="tc-scroll" style=(column_controls::pinned_width(&widths)) tabindex="0" role="region" aria-label="Item results"><table class=(if customized {"tc-compact tc-custom"}else{"tc-compact"}) aria-label=(format!("Items on {market}"))>
                        <thead><tr>
                            for (key,title) in std::iter::once(("name","Item")).chain(columns.iter().copied()) {
                                <th scope="col" data-width-key=(if key=="name"{"item"}else{key}) style=(widths.get(if key=="name"{"item"}else{key}).map(|px|format!("min-width:{px:.0}px")).unwrap_or_default()) aria-sort=(if key!=sort{"none"}else if dir=="desc"{"descending"}else{"ascending"})>
                                    if traces::is_chart(key) {
                                        <span title="Charts use only the current page">(title)</span>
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
                                <tr>
                                    <th scope="row" data-list-item=(row.item_id) data-list-quality=(list_quality(row.item_id,None))><div class="tc-list-choice"><a (crate::topcoat::intent(cx, format!("/item/{market}/{}",row.item_id)))>
                                        <img loading="lazy" alt="" width="28" height="28" src=(icon(row.item_id))>
                                        <span>(&row.item.name)<small>(item_category_name(row.item).unwrap_or("Other"))</small></span>
                                    </a><span class="tc-row-tools"><button (crate::topcoat::copy_action(cx,row.item_id))></button><button (crate::topcoat::add_action(cx,row.item_id))></button></span></div></th>
                                    for &(key,label) in &columns {
                                        if traces::is_chart(key) {
                                            chart_cell(key:key,label:label,trace:history.at(row.into(),key))
                                        } else if key.starts_with("market-")||key=="key"{
                                            let (text,class)=index.cell(row,key);
                                            <td class=(class) data-column=(label) data-field=(key)>(text)</td>
                                        } else if key=="ilvl" {
                                            <td data-column=(label)>(row.item.level_item)</td>
                                        } else if key=="lv" {
                                            <td data-column=(label)>(if has_equip_level(row.item){row.item.level_equip.to_string()}else{"—".into()})</td>
                                        } else if key=="world" {
                                            <td data-column=(label)>
                                                if let Some(best)=row.cheapest {
                                                    let world=world_name_by_id(&state.world_helper,best.world_id);
                                                    <a (crate::topcoat::intent(cx, format!("/item/{world}/{}?quality={}#listings",row.item_id,if best.hq{"hq"}else{"nq"})))
                                                        aria-label=(format!("{world} · Lowest {} listings for {}",quality(best.hq),row.item.name))>(world)</a>
                                                } else { "—" }
                                            </td>
                                        } else {
                                            if let Some(price)=unit_price(row,key) {
                                                let value=gil(price);
                                                let basis=if lowest==Some(price){"Lowest shown unit price"}else{"Unit price"};
                                                let target=match key {
                                                    "price"=>"quality=nq#listings",
                                                    "hq"=>"quality=hq#listings",
                                                    _=>"view=sources#tc-vendors",
                                                };
                                                <td data-column=(label)>
                                                    <a (crate::topcoat::intent(cx, format!("/item/{market}/{}?{target}",row.item_id)))
                                                        class=(if lowest==Some(price){"tc-gil tc-price"}else{"tc-gil"})
                                                        title=(basis)
                                                        aria-label=(if key=="vendor"{format!("{value} gil · {basis} · Find vendors for {}",row.item.name)}else{format!("{value} gil · {basis} · {label} listings for {} on {market}",row.item.name)})>(value)</a>
                                                </td>
                                            }
                                            else {<td data-column=(label) class="tc-dim">"—"</td>}
                                        }
                                    }
                                </tr>
                            }
                        </tbody>
                    </table></div>
                    table_pager(query: q, number: page, pages: count.div_ceil(PER_PAGE), label: "Results")
                }
        }.single().await.ok()?.render(cx);
        Some(fragment)
    }
}
