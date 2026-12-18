//! A home visit prices one panel only. Each secondary read has its own
//! deadline so the search form and navigation remain usable during warmup.
use super::discovery::market_select;
use super::*;
use crate::web::{
    agent::decode_market_json,
    api::{BestDealsQuery, ResaleStatsDto},
};
use ::topcoat::{
    context::Cx,
    view::{View, ViewExt, component, view},
};
use tokio::time::{Duration, timeout};
use ultros_api_types::{
    market_heat::{HeatBand, MarketHeatResponse},
    market_pulse::MarketPulseDto,
    recent_sales::{RecentSales, Sales},
    sparklines::MoversResponse,
    websocket::FilterPredicate,
};
const BUDGET: Duration = Duration::from_millis(1100);

fn percentage(value: f32) -> String {
    if value.abs() < 0.05 {
        "0.0%".to_owned()
    } else {
        format!("{value:+.1}%")
    }
}

fn change_color(value: f32) -> &'static str {
    if value.abs() < 0.05 {
        "tc-dim"
    } else if value < 0.0 {
        "tc-loss"
    } else {
        "tc-gain"
    }
}

fn heat_label(category: u8) -> &'static str {
    match category {
        1 => "Weapons",
        2 => "Tools",
        3 => "Armor",
        4 => "Items",
        5 => "Housing",
        _ => "Other",
    }
}
fn heat_description(band: HeatBand) -> (&'static str, &'static str) {
    match band {
        HeatBand::Hot => ("Hot", "tc-gain"),
        HeatBand::Warm => ("Warm", "tc-gain"),
        HeatBand::Stable => ("Stable", "tc-dim"),
        HeatBand::Cool => ("Cool", "tc-loss"),
        HeatBand::NoData => ("No data", "tc-dim"),
    }
}

async fn rankings(state: &WebState, name: &str) -> Option<Vec<ResaleStatsDto>> {
    // Keep the same eligibility gates as the original Top Opportunities card.
    let parameters = BestDealsQuery {
        min_profit: Some(10_000),
        filter_sale: Some("Week".to_owned()),
        limit: Some(20),
        show_suspicious: Some(false),
        min_velocity: Some(0.2),
        min_buffer_sales: Some(2),
        max_roi: Some(5000.0),
    };
    let response = state
        .market_client
        .best_deals(name, &parameters)
        .await
        .ok()?;
    let mut rows = decode_market_json::<Vec<ResaleStatsDto>>(response)
        .await
        .ok()?;
    rows.retain(|row| {
        row.profit > 0 && row.return_on_investment > 0.0 && row.launder_suspicion <= 0.7
    });
    rows.truncate(5);
    Some(rows)
}

type Ticker = Vec<(i32, bool, Sales)>;

fn newest(rows: RecentSales) -> Ticker {
    // A market replica during a rolling release may not understand ticker
    // yet. The legacy response is grouped by item, not ordered by date.
    let mut ticks = rows
        .sales
        .into_iter()
        .filter_map(|row| Some((row.item_id, row.hq, row.sales.into_iter().next()?)))
        .collect::<Ticker>();
    let key =
        |(item, hq, sale): &(i32, bool, Sales)| (std::cmp::Reverse(sale.sale_date), *item, *hq);
    if ticks.len() > 8 {
        ticks.select_nth_unstable_by_key(8, key);
        ticks.truncate(8);
    }
    ticks.sort_unstable_by_key(key);
    ticks
}

async fn ticker(state: &WebState, world: &str) -> Option<Ticker> {
    let response = state
        .market_client
        .recent_sales(world, Some("ticker"), &HeaderMap::new())
        .await
        .ok()?;
    Some(newest(decode_market_json(response).await.ok()?))
}

#[component]
async fn trades(cx: &Cx, world: &str, ticks: Ticker) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <div id="tc-ticker" data-world=(world)>
            if ticks.is_empty(){
                <p class="tc-note">"No recent sales for this market."</p>
            }else{
                <ol>
                    for (item,hq,sale) in ticks {
                        <li>
                            <a (crate::topcoat::intent(cx, format!("/item/{world}/{item}?quality={}&view=sales",if hq{"hq"}else{"nq"})))>
                                <img src=(icon(item)) alt="" width="30" height="30">
                                <span>(item_name(item))<small>" · "(quality(hq))</small></span>
                            </a>
                            <span class="tc-gil">(gil(sale.price_per_unit))</span>
                            <time datetime=(sale.sale_date.format("%Y-%m-%dT%H:%M:%SZ").to_string())>
                                (sale.sale_date.format("%b %-d · %H:%M").to_string())
                            </time>
                        </li>
                    }
                </ol>
            }
        </div>
    })
}

pub(super) async fn recent(state: &WebState, market: &str) -> Option<String> {
    let scope = state.world_helper.lookup_world_by_name(market)?;
    let name = scope.get_name();
    let rows = timeout(BUDGET, ticker(state, name)).await.ok()??;
    let cx = &Cx::new();
    Some(
        view! {trades(world:name,ticks:rows)}
            .single()
            .await
            .ok()?
            .render(cx),
    )
}

pub(super) fn sparkline(values: &[u32]) -> String {
    let mut prices = values.iter().copied().filter(|p| *p > 0);
    let Some(first) = prices.next() else {
        return String::new();
    };
    let Some(second) = prices.next() else {
        return String::new();
    };
    let (low, high) = prices.fold(
        (first.min(second), first.max(second)),
        |(low, high), price| (low.min(price), high.max(price)),
    );
    let width = values.len() - 1;
    values
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, v)| *v > 0)
        .map(|(i, v)| {
            let y = if low == high {
                14
            } else {
                26 - 24 * u64::from(v - low) / u64::from(high - low)
            };
            format!("{},{y}", i * 120 / width)
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) async fn home(site: &Site<'_>, zone: &str) -> Option<Page> {
    let q = &site.query;
    if !matches!(q.get("panel"), "" | "movers" | "sales" | "flips") {
        return None;
    }
    let scope = site
        .state
        .world_helper
        .lookup_world_by_name(if q.get("world").is_empty() {
            site.home.unwrap_or(zone)
        } else {
            q.get("world")
        });
    let world = scope.as_ref().map(|w| w.get_name());
    let trading_world = scope
        .as_ref()
        .and_then(|w| w.as_world())
        .map(|w| w.name.as_str())
        .or(site.home);
    let direction = match q.get("direction") {
        "rising" => "rising",
        "falling" => "falling",
        "gil" => "gil",
        _ => "volume",
    };
    let name = world.unwrap_or_default();
    let cx = &Cx::new();
    let content = view! {
        <section id="tc-home">
            <div class="tc-title">
                <div><small>"FINAL FANTASY XIV"</small><h1>"Market overview" if !name.is_empty() {<span class="tc-home-world">" · "(name)</span>}</h1></div>
                <form method="get" data-tc-browse="true" class="tc-controls" id="tc-home-market">
                    if !q.get("lang").is_empty(){<input type="hidden" name="lang" value=(q.get("lang"))>}
                    if matches!(q.get("panel"), "sales"|"flips"){<input type="hidden" name="panel" value=(q.get("panel"))>}
                    if !q.get("direction").is_empty(){<input type="hidden" name="direction" value=(direction)>}
                    market_select(site:site,market:name)
                    <button aria-label="Update market">"Update"</button>
                    if site.home.is_none(){ <a href="/welcome">"Set up Ultros →"</a> }
                </form>
            </div>
            <nav class="tc-shortcuts" aria-label="Market shortcuts">
                for (key,title,caption,art) in [("items","Item explorer","Compare item prices",5057),("flip-finder","Flip Finder","Compare worlds",1),("recipe-analyzer","Recipe Analyzer","Estimate crafting margins",2),("list","Shopping lists","Plan a purchase",4803)] {
                    let target = match key {
                        "items" if !name.is_empty() => format!("/items?world={name}"),
                        "items" | "list" => format!("/{key}"),
                        _ => trading_world.map_or_else(||format!("/{key}"),|w|format!("/{key}/{w}")),
                    };
                    <a href=(target) data-topcoat-link=(if key=="list" {None} else {Some("intent")})>
                        <img alt="" width="36" height="36" src=(if art==1{"/static/images/gil.webp".into()}else{icon(art)})>
                        <strong>(title)<span aria-hidden="true">"\u{a0}→"</span></strong><span>(caption)</span>
                    </a>
                }
            </nav>
            <nav class="tc-links tc-home-tools" aria-label="More market tools">
                for (key, label) in [
                    ("trends", "Market Trends"),
                    ("scrip-sources", "Scrip Sources"),
                    ("leve-analyzer", "Leves"),
                    ("venture-analyzer", "Ventures"),
                    ("vendor-resale", "Vendor Resale"),
                    ("fc-crafting-analyzer", "FC Crafting"),
                    ("currency-exchange", "Currency Exchange"),
                ] {
                    let target = if key == "currency-exchange" {
                        format!("/{key}")
                    } else {
                        trading_world.map_or_else(|| format!("/{key}"), |w| format!("/{key}/{w}"))
                    };
                    <a (crate::topcoat::intent(cx, target))>(label)</a>
                }
            </nav>
        </section>
    }.single().await.ok()?.render(cx);
    let mut page = site.page(
        "FFXIV Market Board".into(),
        "Find market prices, sales, crafting costs and trading opportunities across FFXIV worlds."
            .into(),
        content,
    );
    let api = site.api.clone();
    let state = site.state.clone();
    let market = world.map(str::to_owned);
    let query = q.clone();
    page.deferred = Some(
        async move {
            activity(&api, &state, market.as_deref(), direction, &query)
                .await
                .unwrap_or_else(|| "<p>Market activity is unavailable.</p>".into())
        }
        .boxed()
        .shared(),
    );
    page.placement = Placement::Home;
    Some(page)
}

// A timeout on one feed must not discard the other feed or delay navigation.
async fn activity(
    api: &SsrApi,
    state: &WebState,
    world: Option<&str>,
    direction: &str,
    q: &Query,
) -> Option<String> {
    let name = world.unwrap_or_default();
    let scope = world.and_then(|w| state.world_helper.lookup_world_by_name(w));
    let single = scope.as_ref().is_some_and(|s| s.as_world().is_some());
    let panel = match q.get("panel") {
        "sales" => "sales",
        "flips" => "flips",
        _ => "movers",
    };
    let filter = scope.as_ref().map(|s| FilterPredicate::World(s.into()));
    let subscription = serde_json::to_string(&filter).ok()?;
    let (pulse, heat, movers, opportunities, sales) = tokio::join!(
        timeout(BUDGET, async {
            public_get::<MarketPulseDto>(api, &format!("/api/v1/market_pulse/{}", world?)).await
        }),
        timeout(BUDGET, async {
            if !single {
                return None;
            }
            public_get::<MarketHeatResponse>(api, &format!("/api/v1/market_heat/{name}")).await
        }),
        timeout(BUDGET, async {
            if panel != "movers" {
                return None;
            }
            let response = state
                .market_client
                .movers(world?, Some(direction), Some(15), &HeaderMap::new())
                .await
                .ok()?;
            decode_market_json::<MoversResponse>(response).await.ok()
        }),
        timeout(BUDGET, async {
            if panel != "flips" || !single {
                return None;
            }
            rankings(state, world?).await
        }),
        timeout(BUDGET, async {
            if panel != "sales" {
                return None;
            }
            ticker(state, world?).await
        }),
    );
    let cx = &Cx::new();
    let secondary=view! {
        <section id="tc-activity">
            if let Ok(Some(p))=pulse {
                <dl class="tc-stats">
                    for (label,amount,delta,currency) in [
                        ("Gil traded · 24h",p.gil_volume_today,p.gil_volume_delta_pct(),true),
                        ("Transactions · 24h",p.sales_today,p.sales_delta_pct(),false),
                        ("Units sold · 24h",p.unit_volume_today,p.unit_volume_delta_pct(),false)
                    ] {
                        <div><dt>(label)</dt><dd class=(if currency && !p.sales_unavailable{"tc-gil"}else{""})>(if p.sales_unavailable{"Unavailable".to_owned()}else{gil(amount)})</dd>
                            if let Some(change)=delta {
                                <dd class="tc-delta"><span class=(change_color(change))>(percentage(change))</span>" vs prior 24h"</dd>
                            }
                        </div>
                    }
                    <div><dt>"Active listings"</dt><dd>(if p.listings_unavailable{"Unavailable".to_owned()}else{gil(p.active_listings)})</dd></div>
                </dl>
            } else if world.is_some() {
                <p class="tc-note">"Daily totals are unavailable for " (name) ". You can still look up current listings."</p>
            } else {
                <p class="tc-note">"Choose a market above to see recent trades. " <a href="/settings">"Save a home world"</a>" to use it across all tools."</p>
            }
            if let Some(h)=heat.ok().flatten().filter(|h|h.categories.iter().any(|c|c.band!=HeatBand::NoData)) {
                <details id="tc-heat">
                    <summary>
                        <span>"Market heat"<small>"24 hours"</small></span>
                        for category in &h.categories {
                            let (label,color)=heat_description(category.band);
                            <span>
                                (heat_label(category.category_id))
                                if category.band==HeatBand::NoData {
                                    <small class=(color)>(label)</small>
                                }else{
                                    <small class=(color)>(percentage(category.avg_pct_change_24h))</small>
                                }
                            </span>
                        }
                    </summary>
                    <p class="tc-dim">"Prices are weighted by the volume sold. Each bar shows the category’s share of gil traded across these categories."</p>
                    <div class="tc-heat-grid">
                        let total=h.categories.iter().map(|c|u128::from(c.gil_volume_24h)).sum::<u128>();
                        for category in &h.categories {
                            let (label,color)=heat_description(category.band);
                            let share=if total==0 {0.0}else{category.gil_volume_24h as f64*100.0/total as f64};
                            <span>(heat_label(category.category_id))</span>
                            <span class=(color)>(label)</span>
                            <meter min="0" max="100" value=(format!("{share:.3}")) aria-label=(format!("{} share of gil traded",heat_label(category.category_id)))></meter>
                            <span>(format!("{share:.1}%"))</span>
                            <span class="tc-gil">(gil(category.gil_volume_24h))</span>
                        }
                    </div>
                </details>
            }
            <nav id="tc-activity-tabs" class="tc-tabs tc-dashboard" aria-label="Market activity">
                for (key,title) in [("movers","Movers"),("flips","Opportunities"),("sales","Live sales")] {
                    <a aria-current=((panel==key).to_string()) (crate::topcoat::intent(cx, format!("{}#tc-activity-tabs",q.url(&[("panel",if key=="movers"{""}else{key})]))))>(title)</a>
                }
            </nav>
            if panel=="sales" {
                <div class="tc-title">
                    <h2>"Latest sales · "(name)</h2>
                    <div class="tc-controls">
                        if scope.is_some() {
                            <span id="tc-live-status">"Snapshot"</span>
                            <button id="tc-live-toggle" data-feed=(subscription) data-world=(name) hidden="hidden" type="button">"Pause"</button>
                        }
                        <a (crate::topcoat::intent(cx, format!("{}#tc-activity-tabs",q.url(&[]))))>"Refresh"</a>
                    </div>
                </div>
                <p class="tc-dim">"Latest sale per item and quality · unit prices · UTC"</p>
                if let Ok(Some(ticks))=sales {
                    trades(world:name,ticks:ticks)
                }else{
                    <div id="tc-ticker" data-world=(name)><p class="tc-note">"Sales are unavailable right now."</p></div>
                }
            } else if panel=="flips" && !single {
                <p class="tc-note">"Profit depends on where you sell. "<a href="#tc-home-market">"Choose a single world"</a>" to see its top opportunities."</p>
            } else if panel=="flips" {
                <div class="tc-title">
                    <h2>"Top opportunities · "(name)</h2>
                    <a (crate::topcoat::intent(cx, format!("/flip-finder/{name}?profit=10000&vel=0.2&sales=2&sold=Week&max-roi=5000&rank=profit")))>"Open Flip Finder →"</a>
                </div>
                <p class="tc-dim">"Estimated profit after 5% tax · 10,000 gil minimum · sold in the past week"</p>
                if let Ok(Some(deals))=opportunities {
                    if deals.is_empty(){
                        <p class="tc-note">"No flips met the price and sales filters. Try a lower minimum in Flip Finder."</p>
                    }else{
                        <div class="tc-scroll">
                            <table id="tc-opportunities" class="tc-compact">
                                <thead><tr>
                                    for title in ["Item","Buy on","Buy","List at","Sales / day","30d average","ROI","Net profit"]{
                                        <th scope="col">(title)</th>
                                    }
                                </tr></thead>
                                <tbody>
                                for deal in deals {
                                    let buy=world_name_by_id(&state.world_helper,deal.world_id);
                                    let url=format!("/item/{name}/{}?quality={}&compare-buy-from={buy}#tc-trade",deal.item_id,if deal.hq{"hq"}else{"nq"});
                                    <tr>
                                        <th scope="row"><a (crate::topcoat::intent(cx, url))><img src=(icon(deal.item_id)) width="28" height="28" alt="">
                                            (item_name(deal.item_id))" "<span class="tc-grade" data-hq=(if deal.hq{"true"}else{"false"})>(quality(deal.hq))</span></a></th>
                                        <td data-column="Buy on"><a (crate::topcoat::intent(cx, format!("/item/{buy}/{}",deal.item_id)))>(buy)</a></td>
                                        <td class="tc-gil" data-column="Buy">(gil(deal.buy_price))</td>
                                        <td class="tc-gil" data-column="List at">(gil(deal.est_sale_price))</td>
                                        <td data-column="Sales / day">(deal.velocity_per_day.map(|v|format!("{v:.1}")).unwrap_or_else(||"—".into()))</td>
                                        if deal.vwap_30d>0{
                                            <td data-column="30d average" class="tc-gil">(gil(deal.vwap_30d))</td>
                                        }else{
                                            <td data-column="30d average">"—"</td>
                                        }
                                        <td data-column="ROI">(format!("{:.1}%",deal.return_on_investment))</td>
                                        <td data-column="Net profit" class="tc-gain tc-gil">(gil(deal.profit))</td>
                                    </tr>
                                }
                                </tbody>
                            </table>
                        </div>
                    }
                }else{
                    <p class="tc-note">"Opportunities are unavailable right now. "<a (crate::topcoat::intent(cx, q.url(&[])))>"Try again"</a></p>
                }
            }else{
                <div class="tc-title"><h2>"24h movers" if !name.is_empty(){" · "(name)}</h2>
                    <nav class="tc-tabs" aria-label="Rank movers">
                        for (key,label) in [("volume","Units"),("gil","Gil"),("rising","Rising"),("falling","Falling")] {
                            <a (crate::topcoat::intent(cx, format!("{}#tc-activity-tabs",q.url(&[("direction",key)])))) aria-current=((key==direction).to_string())>(label)</a>
                        }
                    </nav>
                </div>
                if movers.as_ref().ok().and_then(|m|m.as_ref()).is_none() && !name.is_empty() {
                    <p class="tc-note">"Movers are temporarily unavailable. "<a (crate::topcoat::intent(cx, q.url(&[])))>"Try again"</a></p>
                }else if let Some(list)=movers.ok().flatten().filter(|m|!m.items.is_empty()) {
                    let (price_label,price_basis)=if single {
                        ("Sale avg.","Average gil per unit in the latest hour with sales. Change compares the first and last active hours.")
                    } else {
                        ("12h median","Median hourly sale price in the last 12 hours. Change compares the two 12-hour periods.")
                    };
                    <div class="tc-scroll"><table class="tc-compact" id="tc-movers">
                        <thead><tr><th scope="col">"Item"</th><th scope="col" title=(price_basis)>(price_label)</th><th scope="col">"Trend"</th><th scope="col">"24h change"</th><th scope="col">"Units"</th><th scope="col">"Gil traded"</th></tr></thead>
                        <tbody>
                            for row in list.items {
                                let url=format!("/item/{name}/{}?quality={}",row.item_id,if row.hq{"hq"}else{"nq"});
                                let points=sparkline(&row.sparkline);
                                let color=change_color(row.pct_change_24h);
                                <tr><th scope="row"><a (crate::topcoat::intent(cx, &url))><img loading="lazy" width="28" height="28" alt="" src=(icon(row.item_id))>(item_name(row.item_id)) " " <span class="tc-grade" data-hq=(if row.hq{"true"}else{"false"})>(quality(row.hq))</span></a></th>
                                <td data-column=(price_label) class="tc-gil">(gil(row.price_now))</td>
                                <td data-column="Trend">if !points.is_empty() {
                                    <a (crate::topcoat::intent(cx, format!("{url}#market-history"))) class=(color)
                                        aria-label=(format!("Open price history for {} {} on {name}",item_name(row.item_id),quality(row.hq)))>
                                        <svg class="tc-spark" viewBox="0 0 120 28" aria-hidden="true"><polyline points=(points) fill="none" stroke="currentColor" stroke-width="1.8"></polyline></svg>
                                    </a>
                                }else{"—"}</td>
                                <td data-column="24h change" class=(color)>(percentage(row.pct_change_24h))</td>
                                <td data-column="Units">(gil(row.volume_24h))</td><td data-column="Gil traded" class="tc-gil">(gil(row.gil_volume_24h))</td></tr>
                            }
                        </tbody>
                    </table></div>
                } else {
                    <p class="tc-note">(if name.is_empty() {"Select a world to rank its most active items."} else {"No 24-hour ranking is available for this market."})</p>
                    <h2>"Browse crafting materials"</h2>
                    <div class="tc-links">
                        for id in [2,3,4,5,6,7,5056,5057]{
                            <a class="tc-material" (crate::topcoat::intent(cx, if name.is_empty(){format!("/item/{id}")}else{format!("/item/{name}/{id}")}))><img src=(icon(id)) width="26" height="26" alt="">(item_name(id))</a>
                        }
                    </div>
                }
            }
            <div id="tc-recents" data-version=(xiv_gen_db::pack_version("en")) data-block=(crate::web::static_files::ITEM_NAME_BLOCK) data-market=(name)></div>
        </section>
    }.single().await.ok()?.render(cx);
    Some(secondary)
}

/// Shared Market Heat band for Market Trends and Home.
pub(super) async fn heat_band_html(api: &SsrApi, world: &str) -> String {
    let Ok(Some(h)) = timeout(
        BUDGET,
        public_get::<MarketHeatResponse>(api, &format!("/api/v1/market_heat/{world}")),
    )
    .await
    else {
        return String::new();
    };
    if !h.categories.iter().any(|c| c.band != HeatBand::NoData) {
        return String::new();
    }
    let total = h
        .categories
        .iter()
        .map(|c| u128::from(c.gil_volume_24h))
        .sum::<u128>();
    let render = async {
        Some(markup! {
            <details id="tc-heat">
                <summary>
                    <span>"Market heat"<small>"24 hours"</small></span>
                    for category in &h.categories {
                        let (label, color) = heat_description(category.band);
                        <span>
                            (heat_label(category.category_id))
                            if category.band == HeatBand::NoData {
                                <small class=(color)>(label)</small>
                            } else {
                                <small class=(color)>(percentage(category.avg_pct_change_24h))</small>
                            }
                        </span>
                    }
                </summary>
                <p class="tc-dim">"Prices are weighted by the volume sold. Each bar shows the category’s share of gil traded across these categories."</p>
                <div class="tc-heat-grid">
                    for category in &h.categories {
                        let (label, color) = heat_description(category.band);
                        let share = if total == 0 { 0.0 } else { category.gil_volume_24h as f64 * 100.0 / total as f64 };
                        <span>(heat_label(category.category_id))</span>
                        <span class=(color)>(label)</span>
                        <meter min="0" max="100" value=(format!("{share:.3}")) aria-label=(format!("{} share of gil traded", heat_label(category.category_id)))></meter>
                        <span>(format!("{share:.1}%"))</span>
                        <span class="tc-gil">(gil(category.gil_volume_24h))</span>
                    }
                </div>
            </details>
        })
    };
    render.await.unwrap_or_default()
}
