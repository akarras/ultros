//! The toolbar and filter form have already streamed when this work runs.
//! Catalog indices borrow the shared static ordering on unfiltered pages.
use super::*;
use std::borrow::Cow;
use ultros_grid_core::metrics::MetricFilters;

pub(super) struct Report {
    pub query: Query,
    pub market: String,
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
        let build = |&i: &usize| {
            let entry = &CATALOG.items[i];
            ExplorerRow::build(
                entry.item.key_id.0,
                entry.item,
                prices.as_ref(),
                entry.vendor,
            )
        };
        let (count, page, mut rows) = if in_order && !listed && rules.is_empty() {
            let page = q.page(ids.len(), PER_PAGE);
            let rows = ids
                .iter()
                .skip((page - 1) * PER_PAGE)
                .take(PER_PAGE)
                .map(build)
                .collect::<Vec<_>>();
            (ids.len(), page, rows)
        } else {
            let mut rows = ids
                .iter()
                .map(build)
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
            (count, page, rows)
        };
        let available = if needs_prices {
            true
        } else {
            let page_prices =
                prices_for_items(state, market, rows.iter().map(|row| row.item_id).collect())
                    .await
                    .ok();
            for row in &mut rows {
                *row = ExplorerRow::build(row.item_id, row.item, page_prices.as_ref(), row.vendor);
            }
            page_prices.is_some()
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
                    <p class="tc-note" role="status">"Unavailable · "(warnings.join(", "))". Filters on these fields kept rows with unknown data. "<a href=(q.url(&[]))>"Retry"</a></p>
                }
            if history.unavailable {
                <p class="tc-note" role="status">"Some price history is temporarily unavailable. "<a href=(q.url(&[]))>"Retry charts"</a></p>
            }
                if !available {
                    <p class="tc-note">"Market prices are unavailable. " <a href=(q.url(&[]))>"Retry prices"</a></p>
                }
                if count == 0 {
                    <p class="tc-note">"No matching items. Try a shorter name or remove a filter."</p>
                } else {
                    <div id="tc-table-page" class="tc-scroll" style=(column_controls::pinned_width(&widths)) tabindex="0" role="region" aria-label="Item results"><table class=(if customized {"tc-compact tc-custom"}else{"tc-compact"}) aria-label=(format!("Items on {market}"))>
                        <thead><tr>
                            for (key,title) in std::iter::once(("name","Item")).chain(columns.iter().copied()) {
                                <th scope="col" data-width-key=(if key=="name"{"item"}else{key}) style=(widths.get(if key=="name"{"item"}else{key}).map(|px|format!("min-width:{px:.0}px")).unwrap_or_default()) aria-sort=(if key!=sort{"none"}else if dir=="desc"{"descending"}else{"ascending"})>
                                    if traces::is_chart(key) {
                                        <span title="Charts use only the current page">(title)</span>
                                    } else {
                                    <a href=(sort_url(q,key,sort,dir))>(title)
                                        if key==sort {<span aria-hidden="true">(if dir=="desc"{" ↓"}else{" ↑"})</span>}
                                    </a>
                                    }
                                </th>
                            }
                        </tr></thead>
                        <tbody>
                            for row in &rows {
                                <tr>
                                    <th scope="row" data-list-item=(row.item_id) data-list-quality=(list_quality(row.item_id,None))><a href=(format!("/item/{market}/{}",row.item_id))>
                                        <img loading="lazy" alt="" src=(icon(row.item_id))>
                                        <span>(&row.item.name)<small>(item_category_name(row.item).unwrap_or("Other"))</small></span>
                                    </a></th>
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
                                                    <a href=(format!("/item/{}/{}", world_name_by_id(&state.world_helper,best.world_id),row.item_id))>(world_name_by_id(&state.world_helper,best.world_id))</a>
                                                } else { "—" }
                                            </td>
                                        } else {
                                            let price=match key {
                                                "price"=>row.nq.map(gil),
                                                "hq"=>row.hq.filter(|_|row.item.can_be_hq).map(gil),
                                                _=>row.vendor.map(gil),
                                            };
                                            if let Some(value)=price { <td data-column=(label) class="tc-gil">(value)</td> }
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
