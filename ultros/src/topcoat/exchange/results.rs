//! Stream the controls while retrieving prices, and chart only visible rows.
use super::*;
use ::topcoat::{
    context::Cx,
    view::{ViewExt, view},
};
use column_controls::table_pager_in;
use quotes::Row;
use report::Market;
use traces::chart_cell;
use ultros_api_types::trends::ConfidenceBand;
use ultros_app::{
    ExchangeQuote,
    i18n::{Locale, td_string},
};
use ultros_grid_core::metrics::{GridValue, compare_values};

const PAGE: usize = 40;

// Match MarketGrid's compare_confidence. Filters still use the text band.
fn confidence_key(band: Option<ConfidenceBand>) -> GridValue {
    match band {
        Some(ConfidenceBand::Unusable) => GridValue::Number(0.0),
        Some(ConfidenceBand::Low) => GridValue::Number(1.0),
        Some(ConfidenceBand::Medium) => GridValue::Number(2.0),
        Some(ConfidenceBand::High) => GridValue::Number(3.0),
        Some(ConfidenceBand::Unknown) | None => GridValue::Missing,
    }
}

impl Row {
    fn received(&self) -> i64 {
        i64::from(self.trades) * i64::from(self.offer.trade.receives)
    }
    fn rate(&self) -> Option<f64> {
        let t = &self.offer.trade;
        self.quote?.gil_per_token(t.currency, t.receives)
    }
    fn value(
        &self,
        snapshot: &Market,
        data: &'static xiv_gen::Data,
        key: &str,
        amount: i32,
    ) -> GridValue {
        let t = &self.offer.trade;
        let numeric = match key {
            "item" => return GridValue::Text(i18n::item_name_in(data, t.item).to_owned()),
            "shops" => return GridValue::Text(self.offer.shops.clone()),
            "number_received" => Some(self.received() as f64),
            "trades" => Some(f64::from(self.trades)),
            "cost" => Some(f64::from(t.currency)),
            "leftover" => Some(f64::from(amount as u32 % t.currency)),
            "price_per_item" => self.quote.map(|q| f64::from(q.unit)),
            "hours_between_sales" => self.quote.map(|q| f64::from(q.hours)),
            "total_profit" => self.quote.map(|q| q.revenue as f64),
            "rate" => self.rate(),
            _ => return snapshot.measure(self.subject, key),
        };
        numeric.map_or(GridValue::Missing, GridValue::Number)
    }
    fn cell(
        &self,
        snapshot: &Market,
        locale: Locale,
        key: &str,
        amount: i32,
    ) -> (String, &'static str) {
        let t = &self.offer.trade;
        match key {
            "shops" => (self.offer.shops.clone(), "tc-text"),
            "cost" => (
                format!(
                    "{} → {}",
                    i18n::gil_in(locale, t.currency),
                    i18n::gil_in(locale, t.receives)
                ),
                "",
            ),
            "number_received" => (i18n::gil_in(locale, self.received()), ""),
            "trades" => (i18n::gil_in(locale, self.trades), ""),
            "leftover" => (i18n::gil_in(locale, amount as u32 % t.currency), ""),
            "price_per_item" | "total_profit" | "hours_between_sales" | "rate" => {
                let Some(q) = self.quote else {
                    return ("—".to_string(), "tc-dim");
                };
                match key {
                    "price_per_item" => (i18n::gil_in(locale, q.unit), "tc-gil"),
                    "total_profit" => (i18n::gil_in(locale, q.revenue), "tc-gil tc-price"),
                    "hours_between_sales" => (i18n::gil_in(locale, q.hours), ""),
                    _ => (format!("{:.2}", self.rate().unwrap_or_default()), "tc-gil"),
                }
            }
            _ => snapshot.format(self.subject, key),
        }
    }
}

pub(super) struct Report {
    pub locale: Locale,
    pub data: &'static xiv_gen::Data,
    pub currency: i32,
    pub amount: i32,
    pub q: Query,
    pub rules: MetricFilters,
    pub world: String,
    pub days: u16,
    pub columns: Vec<Column>,
    pub widths: BTreeMap<String, f64>,
    pub sort: &'static str,
    pub asc: bool,
}

impl Report {
    pub(super) async fn render(self, state: &WebState, api: &SsrApi) -> Option<String> {
        let Self {
            locale,
            data,
            currency,
            amount,
            q,
            rules,
            world,
            days,
            columns,
            widths,
            sort,
            asc,
        } = self;
        let is_en = locale == Locale::en;
        let market = world.as_str();
        let keys = columns
            .iter()
            .map(|c| c.0)
            .chain(rules.keys().map(String::as_str))
            .chain([sort]);
        let (rows, snapshot) = tokio::join!(
            quotes::load(state, market, currency, amount, locale),
            Market::load(state, market, days, keys)
        );
        let snapshot = snapshot?.with_locale(locale);
        let warnings = snapshot.warnings();
        let mut rows = rows?;
        let total = rows.len();
        let priced = rows.iter().filter(|r| r.quote.is_some()).count();
        let q = &q;
        let show = q.get("show");
        rows.retain(|row| {
            ExchangeQuote::visible(show, row.quote.is_some(), row.trades > 0)
                && rules.iter().all(|(key, filter)| {
                    filter.matches(&row.value(&snapshot, data, key, amount), false) != Some(false)
                })
        });
        let count = rows.len();
        let page = q.page(count, PAGE);
        // Like Classic, keep the native revenue order if the requested
        // market feed failed. Confidence always uses the seven-day sample.
        let key = if snapshot.unavailable(sort) {
            "total_profit"
        } else {
            sort
        };
        let confidence = if key == "market-confidence" {
            snapshot.sales(7).flatten()
        } else {
            None
        };
        let mut sorted = rows
            .into_iter()
            .map(|row| {
                let value = if let Some(index) = &confidence {
                    confidence_key(
                        index
                            .get(&(row.subject.item_id, row.subject.hq))
                            .map(|s| s.confidence),
                    )
                } else {
                    row.value(&snapshot, data, key, amount)
                };
                (value, row)
            })
            .collect::<Vec<_>>();
        sorted.sort_unstable_by(|(left, a), (right, b)| {
            compare_values(left, right, asc).then_with(|| a.offer.trade.cmp(&b.offer.trade))
        });
        let selected = sorted
            .into_iter()
            .skip((page - 1) * PAGE)
            .take(PAGE)
            .map(|(_, row)| row)
            .collect::<Vec<_>>();
        let subjects = selected.iter().map(|row| row.subject).collect::<Vec<_>>();
        let history =
            traces::History::load_in(locale, state, api, market, &columns, &subjects).await;
        let has_shops = columns.iter().any(|c| c.0 == "shops");
        let has_cost = columns.iter().any(|c| c.0 == "cost");
        let market_columns = columns.iter().any(|c| c.0.starts_with("market-"));
        let offer_heading = if is_en {
            format!(
                "{}{} · {market}",
                i18n::gil_in(locale, count as u64),
                if count == 1 { " offer" } else { " offers" }
            )
        } else {
            format!(
                "{} · {market}",
                td_string!(
                    locale,
                    currency_exchange_trade_count,
                    n = i18n::gil_in(locale, count as u64)
                )
            )
        };
        let priced_summary = if is_en {
            format!("{priced} of {total} priced · gross before tax & extra costs")
        } else {
            td_string!(
                locale,
                scrip_sources_coverage_badge,
                priced = priced,
                total = total
            )
        };
        let reward_col = if is_en {
            "Reward"
        } else {
            td_string!(locale, currency_exchange_table_item)
        };
        let region_aria = if is_en {
            "Exchange offers"
        } else {
            td_string!(locale, currency_exchange_title)
        };
        let table_aria = if is_en {
            format!("Exchange offers on {market}")
        } else {
            format!("{} · {market}", td_string!(locale, currency_exchange_title))
        };
        let pager_label = if is_en {
            "Exchange pages"
        } else {
            td_string!(locale, currency_exchange_title)
        };
        let days_window = if is_en {
            format!("{days}d")
        } else {
            td_string!(locale, market_window_days, days = days)
        };
        let retry_label = td_string!(locale, connected_regions_retry);
        let see_all_label = if is_en {
            "See all offers"
        } else {
            td_string!(locale, currency_exchange_full_results)
        };
        let needed_label = td_string!(locale, lists_workspace_needed);
        let vendor_label = td_string!(locale, search_type_npc);
        let cx = &Cx::new();
        let html=view!{
            <div id="tc-exchange-results">
                <div class="tc-title">
                    <h2>(offer_heading)</h2>
                    <span class="tc-dim">(priced_summary)</span>
                </div>
                if market_columns {
                    if is_en {
                        <p class="tc-market-scope tc-dim">"Market columns use NQ sales on "(market)" · "(days)"d unless marked. Lowest listing is the raw asking price."</p>
                    } else {
                        <p class="tc-market-scope tc-dim">(td_string!(locale, sale_history))" · "(market)" · "(&days_window)</p>
                    }
                }
                if !warnings.is_empty() || history.unavailable {
                    if is_en {
                        <p class="tc-note" role="status">"Some market data is unavailable. Filters kept rows with unknown statistics. "<a (crate::topcoat::intent(cx, q.url(&[])))>"Retry"</a></p>
                    } else {
                        <p class="tc-note" role="status">
                            (td_string!(locale, grid_query_partial))
                            if !warnings.is_empty() { " · "(warnings.join(", ")) }
                            " "<a (crate::topcoat::intent(cx, q.url(&[])))>(retry_label)</a>
                        </p>
                    }
                }
                if count==0 {
                    <p class="tc-note">
                        if is_en {
                            if priced==0 && show!="all" {"No recent sales to price these rewards. "}
                            else {"No offers match these filters. "}
                        } else {
                            if priced==0 && show!="all" {(td_string!(locale, item_verdict_no_recent_sales))" "}
                            else {(td_string!(locale, currency_exchange_no_matches))" "}
                        }
                        <a (crate::topcoat::intent(cx, q.url(&[("gf",""),("page",""),("show","all")])))>(see_all_label)</a>
                    </p>
                } else {
                    <div id="tc-table-page" class="tc-scroll" style=(column_controls::pinned_width(&widths)) tabindex="0" role="region" aria-label=(region_aria)>
                        <table class="tc-compact tc-custom" aria-label=(table_aria)>
                            <thead><tr>
                                for (key,title) in std::iter::once(("item", reward_col)).chain(columns.iter().copied()){
                                    <th scope="col" data-width-key=(key) style=(widths.get(key).map(|px|format!("min-width:{px:.0}px")).unwrap_or_default()) aria-sort=(if key!=sort{"none"}else if asc{"ascending"}else{"descending"})>
                                        if traces::is_chart(key){<span title=(if is_en { "Charts use only the current page" } else { title })>(title)</span>}
                                        else{
                                            <a (crate::topcoat::intent(cx, sort_link(q,sort,asc,key)))>(title)
                                                if key==sort {<span aria-hidden="true">(if asc{" ↑"}else{" ↓"})</span>}
                                            </a>
                                        }
                                    </th>
                                }
                            </tr></thead>
                            <tbody>
                                for row in &selected {
                                    let offer=row.offer;
                                    let t=&offer.trade;
                                    <tr>
                                        <th scope="row" data-list-item=(t.item) data-list-quality=(list_quality(t.item,Some(false))) data-list-quantity=(t.receives)>
                                            <div class="tc-list-choice"><a (crate::topcoat::intent(cx, q.nav(format!("/item/{market}/{}?quality=nq",t.item))))>
                                                <img alt="" width="28" height="28" src=(icon(t.item)) loading="lazy">
                                                <span>(i18n::item_name_in(data, t.item))
                                                    if !has_cost { " ×"(i18n::gil_in(locale, t.receives)) }
                                                    if row.trades==0 {
                                                        if is_en {
                                                            <small class="tc-loss">"Needs "(i18n::gil_in(locale, t.currency))" per trade"</small>
                                                        } else {
                                                            <small class="tc-loss">(needed_label)" "(i18n::gil_in(locale, t.currency))</small>
                                                        }
                                                    }
                                                    if !has_shops && offer.vendors.is_empty() && !offer.shops.is_empty(){<small>(&offer.shops)</small>}
                                                </span>
                                            </a><span class="tc-row-tools"><button (crate::topcoat::copy_action_in(cx, locale, data, t.item))></button><button (crate::topcoat::add_action_in(cx, locale, data, t.item))></button></span></div>
                                            for &(item,n) in &t.extras {
                                                if is_en {
                                                    <div class="tc-extra">"Also pay "<a (crate::topcoat::intent(cx, q.nav(format!("/item/{market}/{item}"))))>(i18n::gil_in(locale, n))" × "(i18n::item_name_in(data, item))</a>" per trade"</div>
                                                } else {
                                                    <div class="tc-extra">(td_string!(locale, related_exchange_costs))" "<a (crate::topcoat::intent(cx, q.nav(format!("/item/{market}/{item}"))))>(i18n::gil_in(locale, n))" × "(i18n::item_name_in(data, item))</a></div>
                                                }
                                            }
                                            for &(item,n) in &t.bonus {
                                                if is_en {
                                                    <div class="tc-extra">"Also get "<a (crate::topcoat::intent(cx, q.nav(format!("/item/{market}/{item}"))))>(i18n::gil_in(locale, n))" × "(i18n::item_name_in(data, item))</a>" per trade"</div>
                                                } else {
                                                    <div class="tc-extra">"+ "<a (crate::topcoat::intent(cx, q.nav(format!("/item/{market}/{item}"))))>(i18n::gil_in(locale, n))" × "(i18n::item_name_in(data, item))</a></div>
                                                }
                                            }
                                            if !offer.vendors.is_empty() {
                                                <details class="tc-exchange-shops">
                                                    <summary>
                                                        if has_shops || offer.shops.is_empty() {
                                                            if is_en {
                                                                (offer.vendors.len())(if offer.vendors.len()==1{" vendor"}else{" vendors"})
                                                            } else {
                                                                (vendor_label)" · "(offer.vendors.len())
                                                            }
                                                        }
                                                        else {(&offer.shops)}
                                                    </summary>
                                                    for &(npc,name) in &offer.vendors{
                                                        <a (crate::topcoat::intent(cx, q.nav(format!("/npc/{npc}"))))>(name)" →"</a>
                                                    }
                                                </details>
                                            }
                                        </th>
                                        for &(key,label) in &columns {
                                            if traces::is_chart(key) {
                                                chart_cell(key:key,label:label,trace:history.at(row.subject,key))
                                            } else {
                                                let (value,class)=row.cell(&snapshot,locale,key,amount);
                                                <td class=(class) data-column=(label) data-field=(key)>(value)</td>
                                            }
                                        }
                                    </tr>
                                }
                            </tbody>
                        </table>
                    </div>
                    table_pager_in(locale: locale, query: q, number: page, pages: count.div_ceil(PAGE), label: pager_label)
                }
            </div>
        }.single().await.ok()?.render(cx);
        Some(html)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confidence_sorts_by_strength_and_keeps_unknown_last() {
        use ConfidenceBand::*;
        for (asc, expected) in [
            (true, [Unusable, Low, Medium, High, Unknown]),
            (false, [High, Medium, Low, Unusable, Unknown]),
        ] {
            let mut bands = [Medium, Unknown, Low, High, Unusable];
            bands.sort_by(|a, b| {
                compare_values(&confidence_key(Some(*a)), &confidence_key(Some(*b)), asc)
            });
            assert_eq!(bands, expected);
        }
        assert_eq!(confidence_key(None), GridValue::Missing);
    }
}
