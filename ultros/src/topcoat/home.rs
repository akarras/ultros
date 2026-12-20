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
    world_helper::WorldHelper,
};
const BUDGET: Duration = Duration::from_millis(1100);

/// Prefetch policy for Topcoat `Browse` links rendered on Home.
///
/// Guests receive short-lived `private, max-age=10` runtime snapshots and
/// benefit from hover/focus/touch preloading (`Intent`). Signed-in accounts
/// receive `private, no-store` responses that Topcoat discards from its
/// prefetch cache, so skip speculative hover POSTs (`Never`) while keeping
/// in-place navigation on click.
fn browse_prefetch_mode(signed_in: bool) -> ::topcoat::runtime::PrefetchMode {
    if signed_in {
        ::topcoat::runtime::PrefetchMode::Never
    } else {
        ::topcoat::runtime::PrefetchMode::Intent
    }
}

fn browse_link(
    cx: &Cx,
    signed_in: bool,
    href: impl ::topcoat::view::AttributeValueViewParts,
) -> ::topcoat::view::Attributes {
    ::topcoat::runtime::link_attrs(cx, href, browse_prefetch_mode(signed_in))
}

/// Optional `data-topcoat-link` value for Home's primary shortcut cards.
///
/// `/list` is a document-only (non-`Browse`) route: omitting `data-topcoat-link`
/// preserves direct GET navigation and avoids a wasted Topcoat runtime POST
/// that falls back to a full reload (`204 No Content`).
fn shortcut_link_mode(key: &str, signed_in: bool) -> Option<&'static str> {
    if key == "list" {
        None
    } else if signed_in {
        Some("never")
    } else {
        Some("intent")
    }
}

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
async fn trades(
    cx: &Cx,
    world: &str,
    ticks: Ticker,
    signed_in: bool,
) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <div id="tc-ticker" data-world=(world)>
            if ticks.is_empty(){
                <p class="tc-note">"No recent sales for this market."</p>
            }else{
                <ol>
                    for (item,hq,sale) in ticks {
                        <li>
                            <a (browse_link(cx, signed_in, format!("/item/{world}/{item}?quality={}&view=sales",if hq{"hq"}else{"nq"})))>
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

pub(super) async fn recent(state: &WebState, market: &str, signed_in: bool) -> Option<String> {
    let scope = state.world_helper.lookup_world_by_name(market)?;
    let name = scope.get_name();
    let rows = timeout(BUDGET, ticker(state, name)).await.ok()??;
    let cx = &Cx::new();
    Some(
        view! {trades(world:name,ticks:rows,signed_in:signed_in)}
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

#[component]
async fn home_navs(
    cx: &Cx,
    name: &str,
    trading_world: Option<&str>,
    signed_in: bool,
) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <nav class="tc-shortcuts" aria-label="Market shortcuts">
            for (key,title,caption,art) in [("items","Item explorer","Compare item prices",5057),("flip-finder","Flip Finder","Compare worlds",1),("recipe-analyzer","Recipe Analyzer","Estimate crafting margins",2),("list","Shopping lists","Plan a purchase",4803)] {
                let target = match key {
                    "items" if !name.is_empty() => format!("/items?world={name}"),
                    "items" | "list" => format!("/{key}"),
                    _ => trading_world.map_or_else(||format!("/{key}"),|w|format!("/{key}/{w}")),
                };
                <a href=(target) data-topcoat-link=(shortcut_link_mode(key, signed_in))>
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
                <a (browse_link(cx, signed_in, target))>(label)</a>
            }
        </nav>
    })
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
    let signed_in = site.user.is_some();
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
            home_navs(name:name,trading_world:trading_world,signed_in:signed_in)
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
            activity(
                &api,
                &state,
                market.as_deref(),
                direction,
                &query,
                signed_in,
            )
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
    signed_in: bool,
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
    render_activity(
        &state.world_helper,
        ActivityRender {
            world,
            has_scope: scope.is_some(),
            single,
            direction,
            panel,
            q,
            subscription: &subscription,
            signed_in,
            pulse: pulse.ok().flatten(),
            heat: heat.ok().flatten(),
            movers: movers.ok().flatten(),
            opportunities: opportunities.ok().flatten(),
            sales: sales.ok().flatten(),
        },
    )
    .await
}

struct ActivityRender<'a> {
    world: Option<&'a str>,
    has_scope: bool,
    single: bool,
    direction: &'a str,
    panel: &'a str,
    q: &'a Query,
    subscription: &'a str,
    signed_in: bool,
    pulse: Option<MarketPulseDto>,
    heat: Option<MarketHeatResponse>,
    movers: Option<MoversResponse>,
    opportunities: Option<Vec<ResaleStatsDto>>,
    sales: Option<Ticker>,
}

async fn render_activity(world_helper: &WorldHelper, data: ActivityRender<'_>) -> Option<String> {
    let ActivityRender {
        world,
        has_scope,
        single,
        direction,
        panel,
        q,
        subscription,
        signed_in,
        pulse,
        heat,
        movers,
        opportunities,
        sales,
    } = data;
    let name = world.unwrap_or_default();
    let cx = &Cx::new();
    let secondary=view! {
        <section id="tc-activity">
            if let Some(p)=pulse {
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
            if let Some(h)=heat.filter(|h|h.categories.iter().any(|c|c.band!=HeatBand::NoData)) {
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
                    <a aria-current=((panel==key).to_string()) (browse_link(cx, signed_in, format!("{}#tc-activity-tabs",q.url(&[("panel",if key=="movers"{""}else{key})]))))>(title)</a>
                }
            </nav>
            if panel=="sales" {
                <div class="tc-title">
                    <h2>"Latest sales · "(name)</h2>
                    <div class="tc-controls">
                        if has_scope {
                            <span id="tc-live-status">"Snapshot"</span>
                            <button id="tc-live-toggle" data-feed=(subscription) data-world=(name) hidden="hidden" type="button">"Pause"</button>
                        }
                        <a (browse_link(cx, signed_in, format!("{}#tc-activity-tabs",q.url(&[]))))>"Refresh"</a>
                    </div>
                </div>
                <p class="tc-dim">"Latest sale per item and quality · unit prices · UTC"</p>
                if let Some(ticks)=sales {
                    trades(world:name,ticks:ticks,signed_in:signed_in)
                }else{
                    <div id="tc-ticker" data-world=(name)><p class="tc-note">"Sales are unavailable right now."</p></div>
                }
            } else if panel=="flips" && !single {
                <p class="tc-note">"Profit depends on where you sell. "<a href="#tc-home-market">"Choose a single world"</a>" to see its top opportunities."</p>
            } else if panel=="flips" {
                <div class="tc-title">
                    <h2>"Top opportunities · "(name)</h2>
                    <a (browse_link(cx, signed_in, format!("/flip-finder/{name}?profit=10000&vel=0.2&sales=2&sold=Week&max-roi=5000&rank=profit")))>"Open Flip Finder →"</a>
                </div>
                <p class="tc-dim">"Estimated profit after 5% tax · 10,000 gil minimum · sold in the past week"</p>
                if let Some(deals)=opportunities {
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
                                    let buy=world_name_by_id(world_helper,deal.world_id);
                                    let url=format!("/item/{name}/{}?quality={}&compare-buy-from={buy}#tc-trade",deal.item_id,if deal.hq{"hq"}else{"nq"});
                                    <tr>
                                        <th scope="row"><a (browse_link(cx, signed_in, url))><img src=(icon(deal.item_id)) width="28" height="28" alt="">
                                            (item_name(deal.item_id))" "<span class="tc-grade" data-hq=(if deal.hq{"true"}else{"false"})>(quality(deal.hq))</span></a></th>
                                        <td data-column="Buy on"><a (browse_link(cx, signed_in, format!("/item/{buy}/{}",deal.item_id)))>(buy)</a></td>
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
                    <p class="tc-note">"Opportunities are unavailable right now. "<a (browse_link(cx, signed_in, q.url(&[])))>"Try again"</a></p>
                }
            }else{
                <div class="tc-title"><h2>"24h movers" if !name.is_empty(){" · "(name)}</h2>
                    <nav class="tc-tabs" aria-label="Rank movers">
                        for (key,label) in [("volume","Units"),("gil","Gil"),("rising","Rising"),("falling","Falling")] {
                            <a (browse_link(cx, signed_in, format!("{}#tc-activity-tabs",q.url(&[("direction",key)])))) aria-current=((key==direction).to_string())>(label)</a>
                        }
                    </nav>
                </div>
                if movers.is_none() && !name.is_empty() {
                    <p class="tc-note">"Movers are temporarily unavailable. "<a (browse_link(cx, signed_in, q.url(&[])))>"Try again"</a></p>
                }else if let Some(list)=movers.filter(|m|!m.items.is_empty()) {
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
                                <tr><th scope="row"><a (browse_link(cx, signed_in, &url))><img loading="lazy" width="28" height="28" alt="" src=(icon(row.item_id))>(item_name(row.item_id)) " " <span class="tc-grade" data-hq=(if row.hq{"true"}else{"false"})>(quality(row.hq))</span></a></th>
                                <td data-column=(price_label) class="tc-gil">(gil(row.price_now))</td>
                                <td data-column="Trend">if !points.is_empty() {
                                    <a (browse_link(cx, signed_in, format!("{url}#market-history"))) class=(color)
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
                            <a class="tc-material" (browse_link(cx, signed_in, if name.is_empty(){format!("/item/{id}")}else{format!("/item/{name}/{id}")}))><img src=(icon(id)) width="26" height="26" alt="">(item_name(id))</a>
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

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use ultros_api_types::{
        sparklines::MoverItem,
        trends::ConfidenceBand,
        world::{Datacenter, Region, World, WorldData},
    };

    fn test_worlds() -> WorldHelper {
        WorldHelper::new(WorldData {
            regions: vec![Region {
                id: 1,
                name: "North-America".into(),
                datacenters: vec![Datacenter {
                    id: 2,
                    region_id: 1,
                    name: "Aether".into(),
                    worlds: vec![
                        World {
                            id: 73,
                            datacenter_id: 2,
                            name: "Adamantoise".into(),
                        },
                        World {
                            id: 63,
                            datacenter_id: 2,
                            name: "Gilgamesh".into(),
                        },
                    ],
                }],
            }],
        })
    }

    fn attr_value<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
        let needle = format!(r#"{name}=""#);
        let start = tag.find(&needle)? + needle.len();
        let end = tag[start..].find('"')?;
        Some(&tag[start..start + end])
    }

    fn extract_anchors(html: &str) -> Vec<(String, Option<String>)> {
        let mut anchors = Vec::new();
        let mut rest = html;
        while let Some(pos) = rest.find("<a") {
            let after = &rest[pos + 2..];
            if !after.starts_with([' ', '>']) {
                rest = after;
                continue;
            }
            let end = after.find('>').expect("unclosed <a> tag");
            let tag = &after[..end];
            if let Some(href) = attr_value(tag, "href") {
                let link_mode = attr_value(tag, "data-topcoat-link").map(str::to_owned);
                anchors.push((href.replace("&amp;", "&"), link_mode));
            }
            rest = &after[end + 1..];
        }
        anchors
    }

    fn is_browse_href(href: &str) -> bool {
        let path = href
            .split('#')
            .next()
            .unwrap_or("")
            .split('?')
            .next()
            .unwrap_or("");
        if path.is_empty() || path == "/" {
            return super::routes::runtime_paths().any(|route| route == "/");
        }
        let segments: Vec<&str> = path.trim_matches('/').split('/').collect();
        super::routes::runtime_paths().any(|route| {
            let route_segments: Vec<&str> = route.trim_matches('/').split('/').collect();
            route != "/"
                && route_segments.len() == segments.len()
                && route_segments
                    .iter()
                    .zip(&segments)
                    .all(|(pat, actual)| pat.starts_with('{') || pat == actual)
        })
    }

    #[test]
    fn link_helpers_enforce_auth_and_browse_policy() {
        assert_eq!(
            browse_prefetch_mode(false),
            ::topcoat::runtime::PrefetchMode::Intent
        );
        assert_eq!(
            browse_prefetch_mode(true),
            ::topcoat::runtime::PrefetchMode::Never
        );
        assert_eq!(shortcut_link_mode("items", false), Some("intent"));
        assert_eq!(shortcut_link_mode("items", true), Some("never"));
        assert_eq!(shortcut_link_mode("flip-finder", false), Some("intent"));
        assert_eq!(shortcut_link_mode("flip-finder", true), Some("never"));
        assert_eq!(shortcut_link_mode("recipe-analyzer", false), Some("intent"));
        assert_eq!(shortcut_link_mode("recipe-analyzer", true), Some("never"));
        assert_eq!(shortcut_link_mode("list", false), None);
        assert_eq!(shortcut_link_mode("list", true), None);
    }

    #[tokio::test]
    async fn home_shortcuts_and_tools_use_intent_for_guests_never_for_signed_in_and_omit_list() {
        for (name, trading_world) in [("Gilgamesh", Some("Gilgamesh")), ("", None)] {
            for (signed_in, expected_browse) in [(false, "intent"), (true, "never")] {
                let cx = &Cx::new();
                let html = view! {
                    home_navs(name:name,trading_world:trading_world,signed_in:signed_in)
                }
                .single()
                .await
                .unwrap()
                .render(cx);
                let anchors = extract_anchors(&html);
                assert_eq!(anchors.len(), 11, "{anchors:?}");
                for (href, mode) in &anchors {
                    if href == "/list" {
                        assert_eq!(
                            mode.as_deref(),
                            None,
                            "/list is not a Browse route and must omit data-topcoat-link"
                        );
                    } else {
                        assert!(
                            is_browse_href(href),
                            "expected {href} to target a registered Browse route"
                        );
                        assert_eq!(
                            mode.as_deref(),
                            Some(expected_browse),
                            "unexpected data-topcoat-link for {href} (signed_in={signed_in})"
                        );
                    }
                }
                if signed_in {
                    assert!(
                        !html.contains(r#"data-topcoat-link="intent""#),
                        "signed-in home nav must not emit speculative intent links: {html}"
                    );
                }
            }
        }
    }

    #[tokio::test]
    async fn activity_panels_respect_auth_policy_and_preserve_non_browse_links() {
        let worlds = test_worlds();
        let sample_sale = Sales {
            price_per_unit: 1200,
            sale_date: NaiveDate::from_ymd_opt(2026, 12, 18)
                .unwrap()
                .and_hms_opt(12, 30, 0)
                .unwrap(),
        };
        let sample_mover = MoversResponse {
            world_id: 63,
            direction: "volume".into(),
            items: vec![MoverItem {
                item_id: 5057,
                hq: true,
                world_id: 63,
                price_now: 2500,
                pct_change_24h: 12.5,
                volume_24h: 400,
                gil_volume_24h: 1_000_000,
                sparkline: vec![2000, 2200, 2500],
            }],
        };
        let sample_deal = ResaleStatsDto {
            profit: 25_000,
            item_id: 5057,
            hq: true,
            sold_within: "Week".into(),
            return_on_investment: 50.0,
            buy_price: 50_000,
            est_sale_price: 78_947,
            world_id: 73,
            confidence_band: ConfidenceBand::High,
            vwap_30d: 75_000,
            sample_size_30d: 25,
            launder_suspicion: 0.0,
            velocity_per_day: Some(3.5),
            buffer_sale_count: 5,
            recent_price_low: 48_000,
            recent_price_high: 82_000,
        };

        for (signed_in, expected_browse) in [(false, "intent"), (true, "never")] {
            // 1. No world selected: `/settings` must omit `data-topcoat-link`, while tabs & material links use expected mode.
            let q_empty = Query::parse(&"/".parse().unwrap());
            let html_no_world = render_activity(
                &worlds,
                ActivityRender {
                    world: None,
                    has_scope: false,
                    single: false,
                    direction: "volume",
                    panel: "movers",
                    q: &q_empty,
                    subscription: "null",
                    signed_in,
                    pulse: None,
                    heat: None,
                    movers: None,
                    opportunities: None,
                    sales: None,
                },
            )
            .await
            .unwrap();
            let anchors = extract_anchors(&html_no_world);
            assert!(
                anchors
                    .iter()
                    .any(|(href, mode)| href == "/settings" && mode.is_none()),
                "/settings must omit data-topcoat-link: {anchors:?}"
            );
            for (href, mode) in &anchors {
                if href == "/settings" {
                    assert_eq!(mode.as_deref(), None);
                } else {
                    assert!(is_browse_href(href), "{href}");
                    assert_eq!(mode.as_deref(), Some(expected_browse), "{href}");
                }
            }

            // 2. Movers panel with sparkline + rank tabs.
            let q_movers = Query::parse(&"/?world=Gilgamesh".parse().unwrap());
            let html_movers = render_activity(
                &worlds,
                ActivityRender {
                    world: Some("Gilgamesh"),
                    has_scope: true,
                    single: true,
                    direction: "volume",
                    panel: "movers",
                    q: &q_movers,
                    subscription: "null",
                    signed_in,
                    pulse: None,
                    heat: None,
                    movers: Some(sample_mover.clone()),
                    opportunities: None,
                    sales: None,
                },
            )
            .await
            .unwrap();
            let mover_anchors = extract_anchors(&html_movers);
            assert!(
                mover_anchors
                    .iter()
                    .any(|(href, _)| href.ends_with("#market-history"))
            );
            for (href, mode) in &mover_anchors {
                assert!(is_browse_href(href), "{href}");
                assert_eq!(mode.as_deref(), Some(expected_browse), "{href}");
            }

            // 3. Opportunities (flips) panel on a single world.
            let q_flips = Query::parse(&"/?world=Gilgamesh&panel=flips".parse().unwrap());
            let html_flips = render_activity(
                &worlds,
                ActivityRender {
                    world: Some("Gilgamesh"),
                    has_scope: true,
                    single: true,
                    direction: "volume",
                    panel: "flips",
                    q: &q_flips,
                    subscription: "null",
                    signed_in,
                    pulse: None,
                    heat: None,
                    movers: None,
                    opportunities: Some(vec![sample_deal.clone()]),
                    sales: None,
                },
            )
            .await
            .unwrap();
            let flip_anchors = extract_anchors(&html_flips);
            assert!(
                flip_anchors
                    .iter()
                    .any(|(href, _)| href.starts_with("/flip-finder/Gilgamesh?"))
            );
            assert!(
                flip_anchors
                    .iter()
                    .any(|(href, _)| href == "/item/Adamantoise/5057")
            );
            for (href, mode) in &flip_anchors {
                assert!(is_browse_href(href), "{href}");
                assert_eq!(mode.as_deref(), Some(expected_browse), "{href}");
            }

            // 4. Opportunities panel on a DC: `#tc-home-market` anchor must omit `data-topcoat-link`.
            let q_dc = Query::parse(&"/?world=Aether&panel=flips".parse().unwrap());
            let html_dc = render_activity(
                &worlds,
                ActivityRender {
                    world: Some("Aether"),
                    has_scope: true,
                    single: false,
                    direction: "volume",
                    panel: "flips",
                    q: &q_dc,
                    subscription: "null",
                    signed_in,
                    pulse: None,
                    heat: None,
                    movers: None,
                    opportunities: None,
                    sales: None,
                },
            )
            .await
            .unwrap();
            let dc_anchors = extract_anchors(&html_dc);
            assert!(
                dc_anchors
                    .iter()
                    .any(|(href, mode)| href == "#tc-home-market" && mode.is_none()),
                "#tc-home-market must omit data-topcoat-link: {dc_anchors:?}"
            );

            // 5. Live sales panel & `trades` ticker rows.
            let q_sales = Query::parse(&"/?world=Gilgamesh&panel=sales".parse().unwrap());
            let html_sales = render_activity(
                &worlds,
                ActivityRender {
                    world: Some("Gilgamesh"),
                    has_scope: true,
                    single: true,
                    direction: "volume",
                    panel: "sales",
                    q: &q_sales,
                    subscription: "null",
                    signed_in,
                    pulse: None,
                    heat: None,
                    movers: None,
                    opportunities: None,
                    sales: Some(vec![(5057, true, sample_sale.clone())]),
                },
            )
            .await
            .unwrap();
            let sales_anchors = extract_anchors(&html_sales);
            assert!(
                sales_anchors
                    .iter()
                    .any(|(href, _)| href == "/item/Gilgamesh/5057?quality=hq&view=sales")
            );
            for (href, mode) in &sales_anchors {
                assert!(is_browse_href(href), "{href}");
                assert_eq!(mode.as_deref(), Some(expected_browse), "{href}");
            }

            if signed_in {
                for html in [
                    &html_no_world,
                    &html_movers,
                    &html_flips,
                    &html_dc,
                    &html_sales,
                ] {
                    assert!(
                        !html.contains(r#"data-topcoat-link="intent""#),
                        "signed-in activity panel must not emit speculative intent links: {html}"
                    );
                }
            }
        }
    }
}
