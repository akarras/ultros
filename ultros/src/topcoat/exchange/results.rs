//! Stream the controls while retrieving prices, and chart only visible rows.
use super::*;
use ::topcoat::{
    context::Cx,
    view::{ViewExt, view},
};
use quotes::Row;
use report::Market;
use traces::chart_cell;
use ultros_grid_core::metrics::{GridValue, compare_values};

const PAGE: usize = 40;

impl Row {
    fn received(&self) -> i64 {
        i64::from(self.trades) * i64::from(self.offer.trade.receives)
    }
    fn rate(&self) -> Option<f64> {
        let t = &self.offer.trade;
        Some(f64::from(self.quote?.unit) * f64::from(t.receives) / f64::from(t.currency))
    }
    fn value(&self, snapshot: &Market, key: &str, amount: i32) -> GridValue {
        let t = &self.offer.trade;
        let numeric = match key {
            "item" => return GridValue::Text(item_name(t.item).to_owned()),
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
    fn cell(&self, snapshot: &Market, key: &str, amount: i32) -> (String, &'static str) {
        let t = &self.offer.trade;
        match key {
            "shops" => (self.offer.shops.clone(), "tc-text"),
            "cost" => (format!("{} → {}", gil(t.currency), gil(t.receives)), ""),
            "number_received" => (gil(self.received()), ""),
            "trades" => (gil(self.trades), ""),
            "leftover" => (gil(amount as u32 % t.currency), ""),
            "price_per_item" | "total_profit" | "hours_between_sales" | "rate" => {
                let Some(q) = self.quote else {
                    return ("—".to_string(), "tc-dim");
                };
                match key {
                    "price_per_item" => (gil(q.unit), "tc-gil"),
                    "total_profit" => (gil(q.revenue), "tc-gil tc-price"),
                    "hours_between_sales" => (gil(q.hours), ""),
                    _ => (format!("{:.2}", self.rate().unwrap_or_default()), "tc-gil"),
                }
            }
            _ => snapshot.format(self.subject, key),
        }
    }
}

pub(super) struct Report {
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
        let market = world.as_str();
        let keys = columns
            .iter()
            .map(|c| c.0)
            .chain(rules.keys().map(String::as_str))
            .chain([sort]);
        let (rows, snapshot) = tokio::join!(
            quotes::load(state, market, currency, amount),
            Market::load(state, market, days, keys)
        );
        let snapshot = snapshot?;
        let warnings = snapshot.warnings();
        let mut rows = rows?;
        let total = rows.len();
        let priced = rows.iter().filter(|r| r.quote.is_some()).count();
        let q = &q;
        let show = q.get("show");
        rows.retain(|row| {
            (show == "all" || (row.quote.is_some() && (show != "affordable" || row.trades > 0)))
                && rules.iter().all(|(key, filter)| {
                    filter.matches(&row.value(&snapshot, key, amount), false) != Some(false)
                })
        });
        let count = rows.len();
        let page = q.page(count, PAGE);
        let mut sorted = rows
            .into_iter()
            .map(|row| (row.value(&snapshot, sort, amount), row))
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
        let history = traces::History::load(state, api, market, &columns, &subjects).await;
        let has_shops = columns.iter().any(|c| c.0 == "shops");
        let market_columns = columns.iter().any(|c| c.0.starts_with("market-"));
        let cx = &Cx::new();
        let html=view!{
            <div id="tc-exchange-results">
                <div class="tc-title">
                    <h2>(gil(count as u64))(if count==1{" offer"}else{" offers"})" · "(market)</h2>
                    <span class="tc-dim">(priced)" of "(total)" priced · gross before tax & extra costs"</span>
                </div>
                if market_columns {
                    <p class="tc-market-scope tc-dim">"Market columns use NQ sales on "(market)" · "(days)"d unless marked. Lowest listing is the raw asking price."</p>
                }
                if !warnings.is_empty() || history.unavailable {
                    <p class="tc-note" role="status">"Some market data is unavailable. Filters kept rows with unknown statistics. "<a (crate::topcoat::intent(cx, q.url(&[])))>"Retry"</a></p>
                }
                if count==0 {
                    <p class="tc-note">
                        if priced==0 && show!="all" {"No recent sales to price these rewards. "}
                        else {"No offers match these filters. "}
                        <a (crate::topcoat::intent(cx, q.url(&[("gf",""),("page",""),("show","all")])))>"See all offers"</a>
                    </p>
                } else {
                    <div id="tc-table-page" class="tc-scroll" style=(column_controls::pinned_width(&widths)) tabindex="0" role="region" aria-label="Exchange offers">
                        <table class="tc-compact tc-custom" aria-label=(format!("Exchange offers on {market}"))>
                            <thead><tr>
                                for (key,title) in std::iter::once(("item","Reward")).chain(columns.iter().copied()){
                                    <th scope="col" data-width-key=(key) style=(widths.get(key).map(|px|format!("min-width:{px:.0}px")).unwrap_or_default()) aria-sort=(if key!=sort{"none"}else if asc{"ascending"}else{"descending"})>
                                        if traces::is_chart(key){<span title="Charts use only the current page">(title)</span>}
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
                                            <div class="tc-list-choice"><a (crate::topcoat::intent(cx, format!("/item/{market}/{}?quality=nq",t.item)))>
                                                <img alt="" width="28" height="28" src=(icon(t.item)) loading="lazy">
                                                <span>(item_name(t.item))
                                                    if row.trades==0 { <small class="tc-loss">"Needs "(gil(t.currency))" per trade"</small> }
                                                    if !has_shops && offer.vendors.is_empty() && !offer.shops.is_empty(){<small>(&offer.shops)</small>}
                                                </span>
                                            </a><span class="tc-row-tools"><button (crate::topcoat::copy_action(cx,t.item))></button><button (crate::topcoat::add_action(cx,t.item))></button></span></div>
                                            for &(item,n) in &t.extras {
                                                <div class="tc-extra">"Also pay "<a (crate::topcoat::intent(cx, format!("/item/{market}/{item}")))>(gil(n))" × "(item_name(item))</a>" per trade"</div>
                                            }
                                            for &(item,n) in &t.bonus {
                                                <div class="tc-extra">"Also get "<a (crate::topcoat::intent(cx, format!("/item/{market}/{item}")))>(gil(n))" × "(item_name(item))</a>" per trade"</div>
                                            }
                                            if !offer.vendors.is_empty() {
                                                <details class="tc-exchange-shops">
                                                    <summary>
                                                        if has_shops || offer.shops.is_empty() {(offer.vendors.len())(if offer.vendors.len()==1{" vendor"}else{" vendors"})}
                                                        else {(&offer.shops)}
                                                    </summary>
                                                    for &(npc,name) in &offer.vendors{
                                                        <a (crate::topcoat::intent(cx, format!("/npc/{npc}")))>(name)" →"</a>
                                                    }
                                                </details>
                                            }
                                        </th>
                                        for &(key,label) in &columns {
                                            if traces::is_chart(key) {
                                                chart_cell(key:key,label:label,trace:history.at(row.subject,key))
                                            } else {
                                                let (value,class)=row.cell(&snapshot,key,amount);
                                                <td class=(class) data-column=(label) data-field=(key)>(value)</td>
                                            }
                                        }
                                    </tr>
                                }
                            </tbody>
                        </table>
                    </div>
                    table_pager(query: q, number: page, pages: count.div_ceil(PAGE), label: "Exchange pages")
                }
            </div>
        }.single().await.ok()?.render(cx);
        Some(html)
    }
}
