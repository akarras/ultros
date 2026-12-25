//! A home visit prices one panel only. Each secondary read has its own
//! deadline so the search form and navigation remain usable during warmup.
use super::discovery::market_options_html;
use super::shelf::Shelf;
use super::*;
use crate::web::{
    agent::decode_market_json,
    api::{BestDealsQuery, ResaleStatsDto},
};
use ::topcoat::{
    context::Cx,
    view::{View, ViewExt, component, view},
};
use std::sync::{Arc, LazyLock};
use tokio::time::{Duration, timeout};
use ultros_api_types::{
    market_heat::{HeatBand, MarketHeatResponse},
    market_pulse::MarketPulseDto,
    recent_sales::{RecentSales, Sales},
    sparklines::MoversResponse,
    trends::ConfidenceBand,
    websocket::FilterPredicate,
    world_helper::{AnySelector, WorldHelper},
};
use ultros_app::i18n::{Locale, td_string};
use ultros_calc::pricing::StatsIndex;
const BUDGET: Duration = Duration::from_millis(1100);

fn quality_in(locale: Locale, hq: bool) -> &'static str {
    if hq {
        td_string!(locale, lists_workspace_hq)
    } else {
        td_string!(locale, lists_workspace_nq)
    }
}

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

fn heat_label(locale: Locale, category: u8) -> &'static str {
    match category {
        1 => td_string!(locale, market_heat_cat_weapons),
        2 => td_string!(locale, market_heat_cat_tools),
        3 => td_string!(locale, market_heat_cat_armor),
        4 => td_string!(locale, market_heat_cat_items),
        5 => td_string!(locale, market_heat_cat_housing),
        _ => td_string!(locale, market_heat_cat_other),
    }
}
fn heat_description(locale: Locale, band: HeatBand) -> (&'static str, &'static str) {
    match band {
        HeatBand::Hot => (td_string!(locale, market_heat_band_hot), "tc-gain"),
        HeatBand::Warm => (td_string!(locale, market_heat_band_warm), "tc-gain"),
        HeatBand::Stable => (td_string!(locale, market_heat_band_stable), "tc-dim"),
        HeatBand::Cool => (td_string!(locale, market_heat_band_cool), "tc-loss"),
        HeatBand::NoData => (
            if locale == Locale::en {
                "No data"
            } else {
                td_string!(locale, market_heat_band_no_data)
            },
            "tc-dim",
        ),
    }
}

const MIN_PROFIT: i32 = 10_000;
const FLIP_ROWS: usize = 10;

/// A trade priced at what the item usually sells for.
#[derive(Clone)]
struct Flip {
    deal: ResaleStatsDto,
    sell: i32,
    profit: i32,
    daily_sales: f32,
}

impl Flip {
    /// The feed estimates a sale from the last few, so one lucky sale can put
    /// millions of gil on an item that usually goes for far less. The 30-day
    /// average is a ceiling on that estimate. Its sales rate has the same
    /// flaw, so `week` supplies the rate Flip Finder shows.
    fn new(deal: ResaleStatsDto, week: Option<&StatsIndex>) -> Option<Self> {
        if deal.launder_suspicion > 0.7 || deal.confidence_band == ConfidenceBand::Unusable {
            return None;
        }
        let sell = if deal.vwap_30d > 0 {
            deal.est_sale_price.min(deal.vwap_30d)
        } else {
            deal.est_sale_price
        };
        let profit = ultros_calc::analysis::flip_profit(sell, deal.buy_price, true);
        let daily_sales = week
            .and_then(|stats| stats.get(&(deal.item_id, deal.hq)))
            .map(|row| row.sales_per_day)
            .or(deal.velocity_per_day)
            .unwrap_or_default();
        (profit >= MIN_PROFIT).then_some(Self {
            deal,
            sell,
            profit,
            daily_sales,
        })
    }

    /// Gil per day from one listing. An item that sells every few days ties
    /// the money up for as long.
    fn daily(&self) -> f64 {
        f64::from(self.profit) * f64::from(self.daily_sales.min(1.0))
    }
}

fn best_flips(rows: Vec<ResaleStatsDto>, week: Option<&StatsIndex>) -> Vec<Flip> {
    let mut flips = rows
        .into_iter()
        .filter_map(|deal| Flip::new(deal, week))
        .collect::<Vec<_>>();
    flips.sort_by(|a, b| {
        b.daily()
            .total_cmp(&a.daily())
            .then_with(|| (a.deal.item_id, a.deal.hq).cmp(&(b.deal.item_id, b.deal.hq)))
    });
    flips.truncate(FLIP_ROWS);
    flips
}

/// One world's trades are the same for everyone who sells there. A week of
/// sales covers its whole market, so read that once for all of them.
static FLIPS: LazyLock<Shelf<Vec<Flip>>> = LazyLock::new(|| {
    Shelf::new(
        Duration::from_secs(45),
        Duration::from_secs(300),
        4 * 1024 * 1024,
    )
});

async fn rankings(state: &WebState, name: &str) -> Option<Arc<Vec<Flip>>> {
    let (state, name) = (state.clone(), name.to_owned());
    FLIPS
        .get(name.clone(), move || async move {
            // The feed ranks by its own estimate, so take all of it before
            // ranking again.
            let parameters = BestDealsQuery {
                min_profit: Some(MIN_PROFIT),
                filter_sale: Some("Week".to_owned()),
                limit: Some(200),
                show_suspicious: Some(false),
                min_velocity: Some(0.2),
                min_buffer_sales: Some(2),
                max_roi: Some(5000.0),
            };
            let (deals, week) = tokio::join!(
                state.market_client.best_deals(&name, &parameters),
                analysis::recipes::stats(&state, &name, 7),
            );
            let deals = decode_market_json(deals.ok()?).await.ok()?;
            let flips = best_flips(deals, week.as_ref());
            let size = std::mem::size_of::<Flip>() * flips.len() + 64;
            Some((flips, size))
        })
        .await
}

/// The panel a reader asked for. An older link that only ranks movers still
/// opens them. `None` leaves the choice to what this market has to show.
fn chosen_panel(q: &Query) -> Option<&'static str> {
    match q.get("panel") {
        "sales" => Some("sales"),
        "flips" => Some("flips"),
        "" if q.get("direction").is_empty() => None,
        _ => Some("movers"),
    }
}

/// Where to buy, naming the data center when it takes a longer trip.
fn buy_place(worlds: &WorldHelper, selling: &str, world_id: i32) -> (String, Option<String>) {
    let home = worlds
        .lookup_world_by_name(selling)
        .and_then(|w| w.as_world().map(|w| w.datacenter_id));
    let datacenter = worlds
        .lookup_selector(AnySelector::World(world_id))
        .and_then(|w| w.as_world().map(|w| w.datacenter_id))
        .filter(|dc| Some(*dc) != home)
        .and_then(|dc| worlds.lookup_selector(AnySelector::Datacenter(dc)))
        .map(|dc| dc.get_name().to_owned());
    (world_name_by_id(worlds, world_id), datacenter)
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
    locale: Locale,
    world: &str,
    ticks: Ticker,
    signed_in: bool,
) -> ::topcoat::Result<impl View> {
    let data = i18n::data_for_locale(locale);
    let empty_msg = if locale == Locale::en {
        "No recent sales for this market."
    } else {
        td_string!(locale, item_compare_no_recent_sales)
    };
    Ok(view! {
        <div id="tc-ticker" data-world=(world)>
            if ticks.is_empty(){
                <p class="tc-note">(empty_msg)</p>
            }else{
                <ol>
                    for (item,hq,sale) in ticks {
                        <li>
                            <a (browse_link(cx, signed_in, format!("/item/{world}/{item}?quality={}&view=sales",if hq{"hq"}else{"nq"})))>
                                <img src=(icon(item)) alt="" width="30" height="30">
                                <span>(i18n::item_name_in(data, item))<small>" · "(quality_in(locale, hq))</small></span>
                            </a>
                            <span class="tc-gil">(i18n::gil_in(locale, sale.price_per_unit))</span>
                            <time datetime=(sale.sale_date.format("%Y-%m-%dT%H:%M:%SZ").to_string())>
                                (i18n::format_date_short_naive(locale, sale.sale_date))
                            </time>
                        </li>
                    }
                </ol>
            }
        </div>
    })
}

#[allow(dead_code)]
pub(super) async fn recent(state: &WebState, market: &str, signed_in: bool) -> Option<String> {
    recent_in(state, market, signed_in, Locale::en).await
}

#[allow(dead_code)]
pub(super) async fn recent_in(
    state: &WebState,
    market: &str,
    signed_in: bool,
    locale: Locale,
) -> Option<String> {
    let scope = state.world_helper.lookup_world_by_name(market)?;
    let name = scope.get_name();
    let rows = timeout(BUDGET, ticker(state, name)).await.ok()??;
    let cx = &Cx::new();
    Some(
        view! {trades(locale:locale,world:name,ticks:rows,signed_in:signed_in)}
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
    locale: Locale,
    name: &str,
    trading_world: Option<&str>,
    signed_in: bool,
) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let shortcuts_aria = if is_en {
        "Market shortcuts"
    } else {
        td_string!(locale, home_features_title)
    };
    let tools_aria = if is_en {
        "More market tools"
    } else {
        td_string!(locale, social_card_tool_eyebrow)
    };
    let shortcuts = [
        (
            "items",
            if is_en {
                "Item explorer"
            } else {
                td_string!(locale, item_explorer)
            },
            if is_en {
                "Compare item prices"
            } else {
                td_string!(locale, item_explorer_desc)
            },
            5057,
        ),
        (
            "flip-finder",
            td_string!(locale, flip_finder),
            if is_en {
                "Compare worlds"
            } else {
                td_string!(locale, flip_finder_desc)
            },
            1,
        ),
        (
            "recipe-analyzer",
            if is_en {
                "Recipe Analyzer"
            } else {
                td_string!(locale, recipe_analyzer)
            },
            if is_en {
                "Estimate crafting margins"
            } else {
                td_string!(locale, recipe_analyzer_desc)
            },
            2,
        ),
        (
            "list",
            if is_en {
                "Shopping lists"
            } else {
                td_string!(locale, lists)
            },
            if is_en {
                "Plan a purchase"
            } else {
                td_string!(locale, social_card_home_subtitle)
            },
            4803,
        ),
    ];
    let tools = [
        ("trends", td_string!(locale, market_trends)),
        ("scrip-sources", td_string!(locale, scrip_sources)),
        ("leve-analyzer", td_string!(locale, leve_analyzer)),
        ("venture-analyzer", td_string!(locale, venture_analyzer)),
        ("vendor-resale", td_string!(locale, vendor_resale)),
        ("fc-crafting-analyzer", td_string!(locale, fc_crafting)),
        ("currency-exchange", td_string!(locale, currency_exchange)),
    ];
    Ok(view! {
        <nav class="tc-shortcuts" aria-label=(shortcuts_aria)>
            for (key,title,caption,art) in shortcuts {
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
        <nav class="tc-links tc-home-tools" aria-label=(tools_aria)>
            for (key, label) in tools {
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
        "volume" => "volume",
        // Units would lead with crystals that sell for 50 gil.
        _ => "gil",
    };
    let name = world.unwrap_or_default();
    let signed_in = site.user.is_some();
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let heading = if is_en {
        "Market overview"
    } else {
        td_string!(locale, market_analysis)
    };
    let update_label = if is_en {
        "Update"
    } else {
        td_string!(locale, refresh)
    };
    let update_aria = if is_en {
        "Update market"
    } else {
        td_string!(locale, refresh)
    };
    let setup_label = if is_en {
        "Set up Ultros →".to_owned()
    } else {
        format!("{} →", td_string!(locale, welcome_page_title))
    };
    let market_options = market_options_html(&site.state.world_helper, name, false);
    let cx = &Cx::new();
    let content = view! {
        <section id="tc-home" data-settled=(site.home.is_some().to_string())>
            <div class="tc-title">
                <div><h1>(heading)</h1></div>
                <form method="get" data-tc-browse="true" class="tc-bar" id="tc-home-market">
                    if !q.get("lang").is_empty(){<input type="hidden" name="lang" value=(q.get("lang"))>}
                    if !q.get("panel").is_empty(){<input type="hidden" name="panel" value=(q.get("panel"))>}
                    if !q.get("direction").is_empty(){<input type="hidden" name="direction" value=(direction)>}
                    <label class="tc-pill"><span>(td_string!(locale, topcoat_price_scope))</span><select name="world" data-place="true" autocomplete="off" required="required">
                        if name.is_empty() {<option value="">(td_string!(locale, region_menu_no_zone))</option>}
                        (::topcoat::view::Unescaped::new_unchecked(market_options))
                    </select></label>
                    <button type="submit" class="tc-bar-go" aria-label=(update_aria)>(update_label)</button>
                    if site.home.is_none(){ <a href="/welcome">(setup_label)</a> }
                </form>
            </div>
            home_navs(locale:locale,name:name,trading_world:trading_world,signed_in:signed_in)
        </section>
    }.single().await.ok()?.render(cx);
    let page_title = if is_en {
        "FFXIV Market Board".to_owned()
    } else {
        td_string!(locale, social_card_eyebrow).to_owned()
    };
    let page_desc = if is_en {
        "Find market prices, sales, crafting costs and trading opportunities across FFXIV worlds."
            .to_owned()
    } else {
        td_string!(locale, social_card_home_description).to_owned()
    };
    let mut page = site.page(page_title, page_desc, content);
    let api = site.api.clone();
    let state = site.state.clone();
    let market = world.map(str::to_owned);
    let query = q.clone();
    let unavailable_html = if is_en {
        "<p>Market activity is unavailable.</p>".to_owned()
    } else {
        format!("<p>{}</p>", td_string!(locale, market_pulse_load_failed))
    };
    page.deferred = Some(
        async move {
            activity(
                &api,
                &state,
                locale,
                market.as_deref(),
                direction,
                &query,
                signed_in,
            )
            .await
            .unwrap_or(unavailable_html)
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
    locale: Locale,
    world: Option<&str>,
    direction: &str,
    q: &Query,
    signed_in: bool,
) -> Option<String> {
    let name = world.unwrap_or_default();
    let scope = world.and_then(|w| state.world_helper.lookup_world_by_name(w));
    let single = scope.as_ref().is_some_and(|s| s.as_world().is_some());
    // Trades worth making come first where there are any. Profit needs one
    // world to sell on, so wider markets open on what is moving.
    let chosen = chosen_panel(q).or((!single).then_some("movers"));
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
            if !matches!(chosen, None | Some("movers")) {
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
            if !single || !matches!(chosen, None | Some("flips")) {
                return None;
            }
            rankings(state, world?).await
        }),
        timeout(BUDGET, async {
            if chosen != Some("sales") {
                return None;
            }
            ticker(state, world?).await
        }),
    );
    let opportunities = opportunities.ok().flatten();
    let panel = chosen.unwrap_or(if opportunities.as_ref().is_some_and(|f| !f.is_empty()) {
        "flips"
    } else {
        "movers"
    });
    render_activity(
        &state.world_helper,
        ActivityRender {
            locale,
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
            opportunities,
            sales: sales.ok().flatten(),
        },
    )
    .await
}

struct ActivityRender<'a> {
    locale: Locale,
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
    opportunities: Option<Arc<Vec<Flip>>>,
    sales: Option<Ticker>,
}

async fn render_activity(world_helper: &WorldHelper, data: ActivityRender<'_>) -> Option<String> {
    let ActivityRender {
        locale,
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
    let is_en = locale == Locale::en;
    let game_data = i18n::data_for_locale(locale);
    let name = world.unwrap_or_default();
    let unavailable = if is_en {
        "Unavailable"
    } else {
        td_string!(locale, no_data)
    };
    let vs_prior = if is_en {
        " vs prior 24h".to_owned()
    } else {
        format!(" {}", td_string!(locale, market_pulse_vs_yesterday))
    };
    let heat_title = td_string!(locale, market_heat_title);
    let heat_sub = if is_en {
        "24 hours"
    } else {
        td_string!(locale, market_heat_subtitle)
    };
    let heat_note = if is_en {
        "Prices are weighted by the volume sold. Each bar shows the category’s share of gil traded across these categories."
    } else {
        td_string!(locale, market_history_weighted_by_units)
    };
    let tabs_aria = if is_en {
        "Market activity"
    } else {
        td_string!(locale, market_analysis)
    };
    let tabs = [
        (
            "flips",
            if is_en {
                "Opportunities"
            } else {
                td_string!(locale, top_opportunities_title)
            },
        ),
        (
            "movers",
            if is_en {
                "Movers"
            } else {
                td_string!(locale, market_movers_title)
            },
        ),
        (
            "sales",
            if is_en {
                "Live sales"
            } else {
                td_string!(locale, sale_history)
            },
        ),
    ];
    let retry_label = if is_en {
        "Try again"
    } else {
        td_string!(locale, connected_regions_retry)
    };
    let cx = &Cx::new();
    // The headings again, as captions on a phone.
    let titles = [
        td_string!(locale, item),
        td_string!(locale, item_compare_buy_on),
        td_string!(locale, top_opportunities_buy),
        if is_en {
            "List at"
        } else {
            td_string!(locale, top_opportunities_sell)
        },
        if is_en {
            "Sales / day"
        } else {
            td_string!(locale, analyzer_col_sales_per_day)
        },
        if is_en {
            "Net profit"
        } else {
            td_string!(locale, profit)
        },
    ];
    let secondary=view! {
        <section id="tc-activity">
            if let Some(p)=pulse {
                <dl class="tc-stats">
                    for (label,amount,delta,currency) in [
                        (if is_en{"Gil traded · 24h"}else{td_string!(locale, market_pulse_gil_volume)},p.gil_volume_today,p.gil_volume_delta_pct(),true),
                        (if is_en{"Transactions · 24h"}else{td_string!(locale, market_pulse_sales_24h)},p.sales_today,p.sales_delta_pct(),false),
                        (if is_en{"Units sold · 24h"}else{td_string!(locale, market_pulse_unit_volume)},p.unit_volume_today,p.unit_volume_delta_pct(),false)
                    ] {
                        <div><dt>(label)</dt><dd class=(if currency && !p.sales_unavailable{"tc-gil"}else{""})>(if p.sales_unavailable{unavailable.to_owned()}else{i18n::gil_in(locale, amount)})</dd>
                            if let Some(change)=delta {
                                <dd class="tc-delta"><span class=(change_color(change))>(percentage(change))</span>(&vs_prior)</dd>
                            }
                        </div>
                    }
                    // A count that did not arrive says nothing. Leave its place to the rest.
                    if !p.listings_unavailable {
                        <div><dt>(if is_en{"Active listings"}else{td_string!(locale, market_pulse_active_listings)})</dt><dd>(i18n::gil_in(locale, p.active_listings))</dd></div>
                    }
                </dl>
            } else if world.is_some() {
                if is_en {
                    <p class="tc-note">"Daily totals are unavailable for " (name) ". You can still look up current listings."</p>
                } else {
                    <p class="tc-note">(td_string!(locale, market_pulse_load_failed))</p>
                }
            } else {
                if is_en {
                    <p class="tc-note">"Choose a market above to see recent trades. " <a href="/settings">"Save a home world"</a>" to use it across all tools."</p>
                } else {
                    <p class="tc-note">(td_string!(locale, choose_a_world_to_get_started))" "<a href="/settings">(td_string!(locale, home_world))</a></p>
                }
            }
            if let Some(h)=heat.filter(|h|h.categories.iter().any(|c|c.band!=HeatBand::NoData)) {
                <details id="tc-heat">
                    <summary>
                        <span>(heat_title)<small>(heat_sub)</small></span>
                        for category in &h.categories {
                            let (label,color)=heat_description(locale, category.band);
                            <span>
                                (heat_label(locale, category.category_id))
                                if category.band==HeatBand::NoData {
                                    <small class=(color)>(label)</small>
                                }else{
                                    <small class=(color)>(percentage(category.avg_pct_change_24h))</small>
                                }
                            </span>
                        }
                    </summary>
                    <p class="tc-dim">(heat_note)</p>
                    <div class="tc-heat-grid">
                        let total=h.categories.iter().map(|c|u128::from(c.gil_volume_24h)).sum::<u128>();
                        for category in &h.categories {
                            let (label,color)=heat_description(locale, category.band);
                            let share=if total==0 {0.0}else{category.gil_volume_24h as f64*100.0/total as f64};
                            let cat_name = heat_label(locale, category.category_id);
                            let meter_aria = if is_en {
                                format!("{cat_name} share of gil traded")
                            } else {
                                format!("{cat_name} · {}", td_string!(locale, market_stat_gil))
                            };
                            <span>(cat_name)</span>
                            <span class=(color)>(label)</span>
                            <meter min="0" max="100" value=(format!("{share:.3}")) aria-label=(meter_aria)></meter>
                            <span>(format!("{share:.1}%"))</span>
                            <span class="tc-gil">(i18n::gil_in(locale, category.gil_volume_24h))</span>
                        }
                    </div>
                </details>
            }
            <nav id="tc-activity-tabs" class="tc-tabs tc-dashboard" aria-label=(tabs_aria)>
                for (key,title) in tabs {
                    <a aria-current=((panel==key).to_string()) (browse_link(cx, signed_in, format!("{}#tc-activity-tabs",q.url(&[("panel",key)]))))>(title)</a>
                }
            </nav>
            if panel=="sales" {
                <div class="tc-title">
                    <h2>(if is_en{"Latest sales"}else{td_string!(locale, sale_history)})" · "(name)</h2>
                    <div class="tc-controls">
                        if has_scope {
                            <span id="tc-live-status">"Snapshot"</span>
                            <button id="tc-live-toggle" data-feed=(subscription) data-world=(name) hidden="hidden" type="button">(td_string!(locale, gil_action_pause))</button>
                        }
                        <a (browse_link(cx, signed_in, format!("{}#tc-activity-tabs",q.url(&[]))))>(td_string!(locale, refresh))</a>
                    </div>
                </div>
                if is_en {
                    <p class="tc-dim">"Latest sale per item and quality · unit prices · UTC"</p>
                } else {
                    <p class="tc-dim">(td_string!(locale, unit_price))" · UTC"</p>
                }
                if let Some(ticks)=sales {
                    trades(locale:locale,world:name,ticks:ticks,signed_in:signed_in)
                }else{
                    <div id="tc-ticker" data-world=(name)><p class="tc-note">(if is_en{"Sales are unavailable right now."}else{td_string!(locale, market_history_unavailable)})</p></div>
                }
            } else if panel=="flips" && !single {
                if is_en {
                    <p class="tc-note">"Profit depends on where you sell. "<a href="#tc-home-market">"Choose a single world"</a>" to see its top opportunities."</p>
                } else {
                    <p class="tc-note"><a href="#tc-home-market">(td_string!(locale, item_verdict_sell_pick_world))</a></p>
                }
            } else if panel=="flips" {
                <div class="tc-title">
                    <h2>(if is_en{"Top opportunities"}else{td_string!(locale, top_opportunities_title)})" · "(name)</h2>
                    <a (browse_link(cx, signed_in, format!("/flip-finder/{name}")))>(td_string!(locale, open_flip_finder))" →"</a>
                </div>
                <p class="tc-dim">(td_string!(locale, topcoat_flips_basis))</p>
                if let Some(deals)=opportunities {
                    if deals.is_empty(){
                        <p class="tc-note">(if is_en{"No flips met the price and sales filters. Try a lower minimum in Flip Finder."}else{td_string!(locale, top_deals_empty_title)})</p>
                    }else{
                        <div class="tc-scroll">
                            <table id="tc-opportunities" class="tc-compact">
                                <thead><tr>
                                    for title in titles {
                                        <th scope="col">(title)</th>
                                    }
                                </tr></thead>
                                <tbody>
                                for Flip{deal,sell,profit,daily_sales} in deals.iter() {
                                    let (buy,far)=buy_place(world_helper,name,deal.world_id);
                                    let url=format!("/item/{name}/{}?quality={}&compare-buy-from={buy}#tc-trade",deal.item_id,if deal.hq{"hq"}else{"nq"});
                                    <tr>
                                        <th scope="row"><a (browse_link(cx, signed_in, url))><img src=(icon(deal.item_id)) width="28" height="28" alt="">
                                            (i18n::item_name_in(game_data, deal.item_id))" "<span class="tc-grade" data-hq=(if deal.hq{"true"}else{"false"})>(quality_in(locale, deal.hq))</span></a></th>
                                        <td data-column=(titles[1])><a (browse_link(cx, signed_in, format!("/item/{buy}/{}",deal.item_id)))>(buy)</a>if let Some(dc)=far {<small class="tc-dim">" "(dc)</small>}</td>
                                        <td class="tc-gil" data-column=(titles[2])>(i18n::gil_in(locale, deal.buy_price))</td>
                                        <td class="tc-gil" data-column=(titles[3])>(i18n::gil_in(locale, *sell))</td>
                                        <td data-column=(titles[4])>(format!("{daily_sales:.1}"))</td>
                                        <td data-column=(titles[5]) class="tc-gain tc-gil">(i18n::gil_in(locale, *profit))</td>
                                    </tr>
                                }
                                </tbody>
                            </table>
                        </div>
                    }
                }else{
                    <p class="tc-note">(if is_en{"Opportunities are unavailable right now. "}else{td_string!(locale, top_opportunities_error)}) if !is_en{" "}<a (browse_link(cx, signed_in, q.url(&[])))>(retry_label)</a></p>
                }
            }else{
                let rank_aria = if is_en {
                    "Rank movers"
                } else {
                    td_string!(locale, market_movers_title)
                };
                <div class="tc-title"><h2>(if is_en{"24h movers"}else{td_string!(locale, market_movers_title)}) if !name.is_empty(){" · "(name)}</h2>
                    <nav class="tc-tabs" aria-label=(rank_aria)>
                        for (key,label) in [
                            ("gil", td_string!(locale, market_movers_gil)),
                            ("volume", td_string!(locale, market_movers_units)),
                            ("rising", td_string!(locale, market_movers_rising)),
                            ("falling", td_string!(locale, market_movers_falling)),
                        ] {
                            <a (browse_link(cx, signed_in, format!("{}#tc-activity-tabs",q.url(&[("direction",key)])))) aria-current=((key==direction).to_string())>(label)</a>
                        }
                    </nav>
                </div>
                if movers.is_none() && !name.is_empty() {
                    <p class="tc-note">(if is_en{"Movers are temporarily unavailable. "}else{td_string!(locale, market_pulse_load_failed)}) if !is_en{" "}<a (browse_link(cx, signed_in, q.url(&[])))>(retry_label)</a></p>
                }else if let Some(list)=movers.filter(|m|!m.items.is_empty()) {
                    let (price_label,price_basis)=if single {
                        (
                            if is_en{"Sale avg."}else{td_string!(locale, market_stat_sale_avg)},
                            if is_en{"Average gil per unit in the latest hour with sales. Change compares the first and last active hours."}else{td_string!(locale, market_stat_sale_avg)},
                        )
                    } else {
                        (
                            if is_en{"12h median"}else{td_string!(locale, market_stat_sale_median)},
                            if is_en{"Median hourly sale price in the last 12 hours. Change compares the two 12-hour periods."}else{td_string!(locale, market_stat_sale_median)},
                        )
                    };
                    let col_item = td_string!(locale, market_movers_col_item);
                    let col_trend = td_string!(locale, analyzer_col_spark);
                    let col_change = if is_en { "24h change" } else { td_string!(locale, market_movers_col_change) };
                    let col_units = td_string!(locale, market_movers_units);
                    let col_gil = td_string!(locale, market_stat_gil);
                    <div class="tc-scroll"><table class="tc-compact" id="tc-movers">
                        <thead><tr><th scope="col">(col_item)</th><th scope="col" title=(price_basis)>(price_label)</th><th scope="col">(col_trend)</th><th scope="col">(col_change)</th><th scope="col">(col_units)</th><th scope="col">(col_gil)</th></tr></thead>
                        <tbody>
                            for row in list.items {
                                let url=format!("/item/{name}/{}?quality={}",row.item_id,if row.hq{"hq"}else{"nq"});
                                let points=sparkline(&row.sparkline);
                                let color=change_color(row.pct_change_24h);
                                let row_item = i18n::item_name_in(game_data, row.item_id);
                                let row_quality = quality_in(locale, row.hq);
                                let spark_aria = if is_en {
                                    format!("Open price history for {row_item} {row_quality} on {name}")
                                } else {
                                    format!("{row_item} {row_quality} · {name}")
                                };
                                <tr><th scope="row"><a (browse_link(cx, signed_in, &url))><img loading="lazy" width="28" height="28" alt="" src=(icon(row.item_id))>(row_item) " " <span class="tc-grade" data-hq=(if row.hq{"true"}else{"false"})>(row_quality)</span></a></th>
                                <td data-column=(price_label) class="tc-gil">(i18n::gil_in(locale, row.price_now))</td>
                                <td data-column="Trend">if !points.is_empty() {
                                    <a (browse_link(cx, signed_in, format!("{url}#market-history"))) class=(color)
                                        aria-label=(spark_aria)>
                                        <svg class="tc-spark" viewBox="0 0 120 28" aria-hidden="true"><polyline points=(points) fill="none" stroke="currentColor" stroke-width="1.8"></polyline></svg>
                                    </a>
                                }else{"—"}</td>
                                <td data-column=(col_change) class=(color)>(percentage(row.pct_change_24h))</td>
                                <td data-column=(col_units)>(i18n::gil_in(locale, row.volume_24h))</td><td data-column=(td_string!(locale, market_movers_gil)) class="tc-gil">(i18n::gil_in(locale, row.gil_volume_24h))</td></tr>
                            }
                        </tbody>
                    </table></div>
                } else {
                    <p class="tc-note">(if name.is_empty() {if is_en{"Select a world to rank its most active items."}else{td_string!(locale, choose_a_world_to_get_started)}} else if is_en {"No 24-hour ranking is available for this market."} else {td_string!(locale, market_movers_no_data)})</p>
                    <h2>(if is_en{"Browse crafting materials"}else{td_string!(locale, job_set_detail_materials_heading)})</h2>
                    <div class="tc-links">
                        for id in [2,3,4,5,6,7,5056,5057]{
                            <a class="tc-material" (browse_link(cx, signed_in, if name.is_empty(){format!("/item/{id}")}else{format!("/item/{name}/{id}")}))><img src=(icon(id)) width="26" height="26" alt="">(i18n::item_name_in(game_data, id))</a>
                        }
                    </div>
                }
            }
            <div id="tc-recents" data-lang=(leptos_i18n::Locale::as_str(locale)) data-version=(xiv_gen_db::pack_version(leptos_i18n::Locale::as_str(locale))) data-block=(crate::web::static_files::ITEM_NAME_BLOCK) data-market=(name)></div>
        </section>
    }.single().await.ok()?.render(cx);
    Some(secondary)
}

/// Shared Market Heat band for Market Trends and Home.
#[allow(dead_code)]
pub(super) async fn heat_band_html(api: &SsrApi, world: &str) -> String {
    heat_band_html_in(api, world, Locale::en).await
}

#[allow(dead_code)]
pub(super) async fn heat_band_html_in(api: &SsrApi, world: &str, locale: Locale) -> String {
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
    let is_en = locale == Locale::en;
    let heat_title = td_string!(locale, market_heat_title);
    let heat_sub = if is_en {
        "24 hours"
    } else {
        td_string!(locale, market_heat_subtitle)
    };
    let heat_note = if is_en {
        "Prices are weighted by the volume sold. Each bar shows the category’s share of gil traded across these categories."
    } else {
        td_string!(locale, market_history_weighted_by_units)
    };
    let total = h
        .categories
        .iter()
        .map(|c| u128::from(c.gil_volume_24h))
        .sum::<u128>();
    let render = async {
        Some(markup! {
            <details id="tc-heat">
                <summary>
                    <span>(heat_title)<small>(heat_sub)</small></span>
                    for category in &h.categories {
                        let (label, color) = heat_description(locale, category.band);
                        <span>
                            (heat_label(locale, category.category_id))
                            if category.band == HeatBand::NoData {
                                <small class=(color)>(label)</small>
                            } else {
                                <small class=(color)>(percentage(category.avg_pct_change_24h))</small>
                            }
                        </span>
                    }
                </summary>
                <p class="tc-dim">(heat_note)</p>
                <div class="tc-heat-grid">
                    for category in &h.categories {
                        let (label, color) = heat_description(locale, category.band);
                        let share = if total == 0 { 0.0 } else { category.gil_volume_24h as f64 * 100.0 / total as f64 };
                        let cat_name = heat_label(locale, category.category_id);
                        let meter_aria = if is_en {
                            format!("{cat_name} share of gil traded")
                        } else {
                            format!("{cat_name} · {}", td_string!(locale, market_stat_gil))
                        };
                        <span>(cat_name)</span>
                        <span class=(color)>(label)</span>
                        <meter min="0" max="100" value=(format!("{share:.3}")) aria-label=(meter_aria)></meter>
                        <span>(format!("{share:.1}%"))</span>
                        <span class="tc-gil">(i18n::gil_in(locale, category.gil_volume_24h))</span>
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
                    home_navs(locale:Locale::en,name:name,trading_world:trading_world,signed_in:signed_in)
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

    fn deal(item_id: i32) -> ResaleStatsDto {
        ResaleStatsDto {
            profit: 25_000,
            item_id,
            hq: true,
            sold_within: "Week".into(),
            return_on_investment: 50.0,
            buy_price: 50_000,
            est_sale_price: 100_000,
            world_id: 73,
            confidence_band: ConfidenceBand::High,
            vwap_30d: 100_000,
            sample_size_30d: 25,
            launder_suspicion: 0.0,
            velocity_per_day: Some(1.0),
            buffer_sale_count: 5,
            recent_price_low: 48_000,
            recent_price_high: 82_000,
        }
    }

    #[test]
    fn one_lucky_sale_does_not_make_a_trade() {
        // Five million once, on an item that usually sells for 60,000.
        let mut lucky = deal(1);
        lucky.est_sale_price = 5_000_000;
        lucky.vwap_30d = 60_000;
        assert!(best_flips(vec![lucky.clone()], None).is_empty());

        lucky.vwap_30d = 100_000;
        let mut unknown = deal(2);
        unknown.vwap_30d = 0;
        let found = best_flips(vec![lucky, unknown, deal(3)], None);
        assert_eq!(found.len(), 3);
        assert!(
            found
                .iter()
                .all(|f| (f.sell, f.profit) == (100_000, 45_000))
        );
    }

    #[test]
    fn untrusted_prices_stay_off_home() {
        let mut unusable = deal(1);
        unusable.confidence_band = ConfidenceBand::Unusable;
        let mut laundered = deal(2);
        laundered.launder_suspicion = 0.9;
        assert!(best_flips(vec![unusable, laundered], None).is_empty());
    }

    #[test]
    fn trades_that_sell_come_before_bigger_ones_that_wait() {
        let mut slow = deal(1);
        slow.est_sale_price = 200_000;
        slow.vwap_30d = 200_000;
        slow.velocity_per_day = Some(0.2);
        let mut busy = deal(2);
        busy.velocity_per_day = Some(30.0);
        let order = |rows, week: Option<&StatsIndex>| {
            best_flips(rows, week)
                .iter()
                .map(|f| f.deal.item_id)
                .collect::<Vec<_>>()
        };
        // Past one sale a day, a faster item does not beat a better one.
        let mut better = deal(3);
        better.vwap_30d = 110_000;
        better.est_sale_price = 110_000;
        assert_eq!(
            order(vec![slow.clone(), busy.clone(), better.clone()], None),
            [3, 2, 1]
        );

        // Six sales in an afternoon are not eighteen a day.
        let week = StatsIndex::from([(
            (2, true),
            ultros_api_types::sale_stats::ItemSaleStats {
                item_id: 2,
                hq: true,
                sales_per_day: 0.1,
                ..Default::default()
            },
        )]);
        assert_eq!(order(vec![slow, busy, better], Some(&week)), [3, 1, 2]);
    }

    #[test]
    fn a_plain_address_leaves_the_panel_to_the_market() {
        let panel = |uri: &str| chosen_panel(&Query::parse(&uri.parse().unwrap()));
        assert_eq!(panel("/"), None);
        assert_eq!(panel("/?world=Gilgamesh"), None);
        assert_eq!(panel("/?panel=flips"), Some("flips"));
        assert_eq!(panel("/?panel=sales"), Some("sales"));
        assert_eq!(panel("/?panel=movers"), Some("movers"));
        assert_eq!(panel("/?direction=rising"), Some("movers"));
    }

    #[test]
    fn only_a_longer_trip_names_the_data_center() {
        let mut data = WorldData {
            regions: vec![Region {
                id: 1,
                name: "North-America".into(),
                datacenters: Vec::new(),
            }],
        };
        for (id, name, world_id, world) in [
            (2, "Aether", 63, "Gilgamesh"),
            (3, "Crystal", 91, "Balmung"),
        ] {
            data.regions[0].datacenters.push(Datacenter {
                id,
                region_id: 1,
                name: name.into(),
                worlds: vec![World {
                    id: world_id,
                    datacenter_id: id,
                    name: world.into(),
                }],
            });
        }
        let worlds = WorldHelper::new(data);
        assert_eq!(
            buy_place(&worlds, "Gilgamesh", 63),
            ("Gilgamesh".into(), None)
        );
        assert_eq!(
            buy_place(&worlds, "Gilgamesh", 91),
            ("Balmung".into(), Some("Crystal".into()))
        );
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
                    locale: Locale::en,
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
                    locale: Locale::en,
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
                    locale: Locale::en,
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
                    opportunities: Some(Arc::new(best_flips(vec![sample_deal.clone()], None))),
                    sales: None,
                },
            )
            .await
            .unwrap();
            let flip_anchors = extract_anchors(&html_flips);
            assert!(
                flip_anchors
                    .iter()
                    .any(|(href, _)| href == "/flip-finder/Gilgamesh")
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
                    locale: Locale::en,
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
                    locale: Locale::en,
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

    #[tokio::test]
    async fn home_panels_localize_item_names_dates_and_labels_for_japanese() {
        let worlds = test_worlds();
        let ja_data = i18n::data_for_locale(Locale::ja);
        let ja_shard = i18n::item_name_in(ja_data, 2);
        let ja_5057 = i18n::item_name_in(ja_data, 5057);
        assert_ne!(ja_shard, "Fire Shard");
        assert_ne!(
            ja_5057,
            i18n::item_name_in(i18n::data_for_locale(Locale::en), 5057)
        );

        let cx = &Cx::new();
        let nav_html = view! {
            home_navs(locale:Locale::ja,name:"Gilgamesh",trading_world:Some("Gilgamesh"),signed_in:false)
        }
        .single()
        .await
        .unwrap()
        .render(cx);
        assert!(
            nav_html.contains(td_string!(Locale::ja, market_trends)),
            "{nav_html}"
        );
        assert!(
            nav_html.contains(td_string!(Locale::ja, item_explorer)),
            "{nav_html}"
        );

        let q_sales = Query::parse(&"/?world=Gilgamesh&panel=sales&lang=ja".parse().unwrap());
        let sample_sale = Sales {
            price_per_unit: 1200,
            sale_date: NaiveDate::from_ymd_opt(2026, 12, 18)
                .unwrap()
                .and_hms_opt(12, 30, 0)
                .unwrap(),
        };
        let sales_html = render_activity(
            &worlds,
            ActivityRender {
                locale: Locale::ja,
                world: Some("Gilgamesh"),
                has_scope: true,
                single: true,
                direction: "volume",
                panel: "sales",
                q: &q_sales,
                subscription: "null",
                signed_in: false,
                pulse: None,
                heat: None,
                movers: None,
                opportunities: None,
                sales: Some(vec![(5057, true, sample_sale)]),
            },
        )
        .await
        .unwrap();
        assert!(sales_html.contains(ja_5057), "{sales_html}");
        assert!(sales_html.contains("12/18 12:30"), "{sales_html}");
        assert!(!sales_html.contains("Dec 18"), "{sales_html}");

        let q_empty = Query::parse(&"/?lang=ja".parse().unwrap());
        let fallback_html = render_activity(
            &worlds,
            ActivityRender {
                locale: Locale::ja,
                world: None,
                has_scope: false,
                single: false,
                direction: "volume",
                panel: "movers",
                q: &q_empty,
                subscription: "null",
                signed_in: false,
                pulse: None,
                heat: None,
                movers: None,
                opportunities: None,
                sales: None,
            },
        )
        .await
        .unwrap();
        assert!(fallback_html.contains(ja_shard), "{fallback_html}");
    }
}
