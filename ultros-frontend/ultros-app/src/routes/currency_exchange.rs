use crate::analyzer_kit::calculation::{Calculation, CalculationStrip, CalculationTerm};
use crate::columnar_wire::columnar_resource;
use crate::components::app_link::AppLink;
use crate::components::term_badge::TermRole;
use crate::components::virtual_grid::{metrics::with_units, units::Unit};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use crate::analyzer_kit::filters::register_filters;
use crate::analyzer_kit::market::{MarketGrid, MarketSubject, use_market_data};
use crate::api::get_cheapest_listings;
use crate::api::get_recent_sales_for_world;
use crate::components::ad::{Ad, slots as ad_slots};
use crate::components::control_bar::ControlBar;
use crate::components::icon::Icon;
use crate::components::item_actions::ItemActions;
use crate::components::item_icon::ItemIcon;
use crate::components::meta::MetaCanonical;
use crate::components::meta::MetaDescription;
use crate::components::meta::MetaTitle;
use crate::components::skeleton::{SkeletonCell, SkeletonColumn, TableSkeleton};
use crate::components::sort_header::{SortColumn, SortDir, SortHeader, cmp_none_last};
use crate::components::tool_help::ToolHeader;
use crate::components::virtual_grid::metrics::{FilterOp, GridMetric, GridValue};
use crate::components::virtual_grid::query_grid::MetricSortHeader;
use crate::components::virtual_grid::registry::{FilterAlias, column_query};
use crate::components::virtual_grid::saved_views::{GridSavedViews, provide_grid_saved_views};
use crate::components::virtual_grid::{ColumnFilter, GridColumn};
use crate::components::world_picker::WorldOnlyPicker;
use crate::error::AppError;
use crate::game_sources::exchange::Trade;
use crate::global_state::home_world::use_home_world;
use crate::global_state::xiv_data::{resolve_item_id, tracked_data};
use crate::i18n::*;
use crate::query_defaults::{filter_query_signal, seed_analyzer_default_view};
use crate::routes::not_found::NotFound;
use chrono::TimeDelta;
use chrono::Utc;
use itertools::Itertools;
use leptos::either::Either;
use leptos::prelude::*;
use leptos::reactive::wrappers::write::IntoSignalSetter;
use leptos_router::components::Outlet;
use leptos_router::hooks::*;

use crate::query_defaults::query_signal;
#[cfg(test)]
use leptos_router::params::ParamsMap;
#[cfg(test)]
use ultros_api_types::cheapest_listings::CheapestListingItem;
use ultros_api_types::icon_size::IconSize;
#[cfg(test)]
use ultros_api_types::recent_sales::SaleData;
use ultros_api_types::world::World;
use ultros_api_types::world_helper::WorldHelper;
use xiv_gen::{ItemId, ItemUiCategoryId, SpecialShop, SpecialShopEntry};

#[component]
fn ItemAmount(
    id: i32,
    name: &'static str,
    amount: u32,
    #[prop(optional)] reward_market: Option<Signal<String>>,
) -> impl IntoView {
    let i18n = use_i18n();
    let href = move || match reward_market.map(|scope| scope.get()) {
        Some(world) if !world.is_empty() => {
            crate::routes::item_view_scope::item_href(&world, id, "quality=nq")
        }
        _ => format!("/item/{id}"),
    };
    view! {
        <div class="flex flex-row items-center gap-1 min-w-0">
            <AppLink attr:class="flex flex-row gap-1 min-w-0" href=href>
                <ItemIcon item_id=id icon_size=IconSize::Small />
                <span class="truncate" title=name>{name}</span>
            </AppLink>
            <div>{t!(i18n, currency_exchange_quantity_x)} {amount}</div>
            <ItemActions item_id=id item_name=name quantity=i32::try_from(amount).unwrap_or(i32::MAX) />
        </div>
    }
}

#[derive(Clone, PartialEq)]
struct Offer {
    key: Arc<Trade>,
    currency_name: &'static str,
    reward_name: &'static str,
    shops: Arc<[&'static str]>,
}

fn group_offers(
    data: &'static xiv_gen::Data,
    currency: ItemId,
    entries: impl IntoIterator<Item = (SpecialShopEntry, &'static str)>,
) -> Vec<Offer> {
    let Some(token) = data.items.get(&currency) else {
        return Vec::new();
    };
    let mut groups = BTreeMap::<Trade, BTreeSet<&str>>::new();
    for (entry, shop) in entries {
        if !entry.cost.iter().any(|&(id, n)| id == currency && n > 0) {
            continue;
        }
        let Some(key) = Trade::from_entry(&entry, currency.0, |id| {
            data.items
                .get(&id)
                .is_some_and(|i| i.item_search_category > 0)
        }) else {
            continue;
        };
        let shops = groups.entry(key).or_default();
        if !shop.is_empty() {
            shops.insert(shop);
        }
    }
    groups
        .into_iter()
        .map(|(key, shops)| Offer {
            currency_name: &token.name,
            reward_name: &data.items[&ItemId(key.item)].name,
            key: Arc::new(key),
            shops: shops.into_iter().collect(),
        })
        .collect()
}

/// Keep native exchange revenue and recent-sale cadence independent of the
/// selectable market-history window.
fn compute_prices(
    offers: &[Offer],
    sales: Option<&ultros_api_types::recent_sales::RecentSales>,
    listings: Option<&ultros_api_types::cheapest_listings::CheapestListings>,
    quantity: i32,
    show: &str,
    now: chrono::NaiveDateTime,
) -> Option<Vec<CurrencyTrade>> {
    let amount = quantity.max(0) as u32;
    let sales: HashMap<_, _> = sales?
        .sales
        .iter()
        .filter(|sale| !sale.hq)
        .map(|sale| (sale.item_id, &sale.sales))
        .collect();
    let world_listings: HashMap<_, _> = listings?
        .cheapest_listings
        .iter()
        .filter(|listing| !listing.hq)
        .map(|listing| (listing.item_id, listing.cheapest_price))
        .collect();
    let rows = offers
        .iter()
        .filter_map(|offer| {
            let key = &offer.key;
            let trades = amount.checked_div(key.currency)?;
            let listing_price = world_listings.get(&key.item).copied();
            let quote = sales.get(&key.item).and_then(|sample| {
                exchange_quote(
                    quantity,
                    key.currency,
                    key.receives,
                    sample,
                    listing_price,
                    now,
                )
            });
            if !ExchangeQuote::visible(show, quote.is_some(), trades > 0) {
                return None;
            }
            Some(CurrencyTrade {
                offer: offer.clone(),
                listing_price,
                trades,
                leftover: amount % key.currency,
                number_received: i64::from(trades) * i64::from(key.receives),
                quote,
            })
        })
        .collect::<Vec<_>>();
    Some(rows)
}

/// Gross resale for one marketable reward. Both renderers use the same
/// recent-sale sample, excluding any additional rewards and exchange costs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExchangeQuote {
    pub total: i64,
    pub unit: i32,
    pub revenue: i64,
    pub hours: i16,
}

impl ExchangeQuote {
    pub fn visible(show: &str, priced: bool, affordable: bool) -> bool {
        show == "all" || (priced && (show != "affordable" || affordable))
    }

    /// A per-trade rate is meaningful even when the balance buys nothing.
    pub fn gil_per_token(self, cost: u32, receives: u32) -> Option<f64> {
        (cost != 0).then(|| f64::from(self.unit) * f64::from(receives) / f64::from(cost))
    }
}

pub fn exchange_quote(
    amount: i32,
    cost: u32,
    receives: u32,
    sales: &[ultros_api_types::recent_sales::Sales],
    listing: Option<i32>,
    now: chrono::NaiveDateTime,
) -> Option<ExchangeQuote> {
    let recent = sales.first()?;
    if recent.sale_date < now - TimeDelta::days(60) {
        return None;
    }
    let sale = recent.price_per_unit;
    let unit = listing.map_or(sale, |l| l.saturating_sub(1).min(sale));
    let trades = (amount.max(0) as u32).checked_div(cost)?;
    let total = i64::from(trades) * i64::from(receives);
    let step = (now - sales.last()?.sale_date) / i32::try_from(sales.len()).ok()?;
    Some(ExchangeQuote {
        total,
        unit,
        revenue: i64::from(unit).checked_mul(total)?,
        hours: i16::try_from(step.num_hours().max(0)).unwrap_or(i16::MAX),
    })
}

/// Existing optional-column IDs are part of saved exchange links.
const COL_PRICE_PER_ITEM: &str = "price_per_item";
const COL_SHOPS: &str = "shops";
const COL_COST: &str = "cost";
const COL_HOURS: &str = "hours_between_sales";
const COL_TRADES: &str = "trades";
const COL_LEFTOVER: &str = "leftover";
const COL_RATE: &str = "rate";

fn exchange_filter_aliases() -> Vec<FilterAlias> {
    [
        ("price_per_item_min", COL_PRICE_PER_ITEM, FilterOp::Gte),
        ("price_per_item_max", COL_PRICE_PER_ITEM, FilterOp::Lte),
        ("number_received_min", "number_received", FilterOp::Gte),
        ("number_received_max", "number_received", FilterOp::Lte),
        ("total_profit_min", "total_profit", FilterOp::Gte),
        ("total_profit_max", "total_profit", FilterOp::Lte),
        ("hours_between_sales_min", COL_HOURS, FilterOp::Gte),
        ("hours_between_sales_max", COL_HOURS, FilterOp::Lte),
    ]
    .into_iter()
    .map(|(key, column, op)| FilterAlias::integer(key, column, op))
    .collect()
}

fn exchange_metrics() -> Vec<GridMetric<CurrencyTrade>> {
    vec![
        GridMetric::text("item", |t: &CurrencyTrade| {
            GridValue::Text(t.offer.reward_name.to_owned())
        }),
        GridMetric::text(COL_SHOPS, |t: &CurrencyTrade| {
            GridValue::Text(t.offer.shops.join(" · "))
        }),
        GridMetric::number(COL_COST, |t: &CurrencyTrade| {
            GridValue::Number(f64::from(t.offer.key.currency))
        }),
        GridMetric::number(COL_PRICE_PER_ITEM, |t: &CurrencyTrade| {
            t.quote
                .map_or(GridValue::Missing, |q| GridValue::Number(f64::from(q.unit)))
        }),
        GridMetric::number("number_received", |t: &CurrencyTrade| {
            GridValue::Number(t.number_received as f64)
        }),
        GridMetric::number("total_profit", |t: &CurrencyTrade| {
            t.quote
                .map_or(GridValue::Missing, |q| GridValue::Number(q.revenue as f64))
        }),
        GridMetric::number(COL_HOURS, |t: &CurrencyTrade| {
            t.quote.map_or(GridValue::Missing, |q| {
                GridValue::Number(f64::from(q.hours))
            })
        }),
        GridMetric::number(COL_TRADES, |t: &CurrencyTrade| {
            GridValue::Number(f64::from(t.trades))
        }),
        GridMetric::number(COL_LEFTOVER, |t: &CurrencyTrade| {
            GridValue::Number(f64::from(t.leftover))
        }),
        GridMetric::number(COL_RATE, |t: &CurrencyTrade| {
            t.rate().map_or(GridValue::Missing, GridValue::Number)
        }),
    ]
}
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum SortMode {
    Profit,
    PricePerItem,
    QtyReceived,
    HoursBetweenSales,
}

impl std::fmt::Display for SortMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.token())
    }
}

impl SortMode {
    fn token(self) -> &'static str {
        match self {
            SortMode::Profit => "profit",
            SortMode::PricePerItem => "price",
            SortMode::QtyReceived => "qty",
            SortMode::HoursBetweenSales => "hours",
        }
    }
}

impl std::str::FromStr for SortMode {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "profit" => Ok(SortMode::Profit),
            "price" => Ok(SortMode::PricePerItem),
            "qty" => Ok(SortMode::QtyReceived),
            "hours" => Ok(SortMode::HoursBetweenSales),
            _ => Err(()),
        }
    }
}

impl SortColumn for SortMode {
    fn fallback() -> Self {
        SortMode::Profit
    }
    /// Hours-between-sales reads best-first ascending — descending would
    /// put the slowest sellers on top. Everything else is best-first
    /// descending, the kit default.
    fn default_dir(self) -> SortDir {
        match self {
            SortMode::HoursBetweenSales => SortDir::Asc,
            _ => SortDir::Desc,
        }
    }
}

fn sort_trades(rows: &mut [CurrencyTrade], mode: SortMode, dir: SortDir) {
    let key = |t: &CurrencyTrade| match mode {
        SortMode::Profit => t.quote.map(|q| q.revenue),
        SortMode::PricePerItem => t.quote.map(|q| i64::from(q.unit)),
        SortMode::QtyReceived => Some(t.number_received),
        SortMode::HoursBetweenSales => t.quote.map(|q| i64::from(q.hours)),
    };
    rows.sort_by(|a, b| cmp_none_last(key(a), key(b), dir, Ord::cmp));
}

#[cfg(test)]
fn is_in_range(value: i32, field_label: &str, query_map: &ParamsMap) -> bool {
    let max = query_map
        .get(&format!("{field_label}_max"))
        .and_then(|p| p.parse::<i32>().ok());
    let min = query_map
        .get(&format!("{field_label}_min"))
        .and_then(|p| p.parse::<i32>().ok());

    // Inclusive on both ends: the chips read "Profit ≥ 5000" / "Profit ≤ 5000",
    // and every other tool in the app (analyzer, recipe/fc analyzers) filters
    // with `>= min` / `<= max`. The pre-kit exclusive bounds silently dropped
    // the row sitting exactly on the number the user typed.
    match (min, max) {
        (None, None) => true,
        (None, Some(max)) => value <= max,
        (Some(min), None) => value >= min,
        (Some(min), Some(max)) => (min..=max).contains(&value),
    }
}

/// A local URL choice wins over the home-world preference. Broader scopes must
/// not reach the recent-sales API, which only keeps samples for single worlds.
fn exchange_world(
    worlds: Option<&WorldHelper>,
    requested: Option<&str>,
    home: Option<World>,
) -> Option<World> {
    requested
        .and_then(|name| worlds?.lookup_world_by_name(name)?.as_world().cloned())
        .or(home)
}

/// The first failure from the two feeds the exchange grid is priced from.
///
/// Call it inside the grid's `<Suspense>`. The grid's `rows` memo is created
/// outside that boundary, so its own reads never hold the boundary open; the
/// reads here do. Both feeds must be read every time: when only `sales` was,
/// a world whose sales answered first streamed an empty grid, and the browser,
/// holding both feeds, then failed to hydrate it.
fn price_feed_error<S, L, C>(
    sales: &ArcResource<Result<S, AppError>, C>,
    listings: &ArcResource<Result<L, AppError>, C>,
) -> Option<String>
where
    S: Send + Sync + 'static,
    L: Send + Sync + 'static,
    C: Send + Sync + 'static,
{
    fn error<T>(result: &Option<Result<T, AppError>>) -> Option<String> {
        result.as_ref()?.as_ref().err().map(ToString::to_string)
    }
    let sales = sales.with(error);
    let listings = listings.with(error);
    sales.or(listings)
}

/// Gates the exchange-item page on the `:id` route param naming a real item —
/// same "fake item 0 page at 200" bug as `ItemView`, see
/// `crate::routes::item_view::ItemView`.
#[component]
pub fn ExchangeItem() -> impl IntoView {
    let params = use_params_map();
    let item_id_valid =
        Memo::new(move |_| params.with(|p| resolve_item_id(p.get_str("id"))).is_some());

    view! {
        <Show when=move || item_id_valid.get() fallback=|| view! { <NotFound /> }.into_any()>
            <ExchangeItemContent />
        </Show>
    }
}

#[component]
fn ExchangeItemContent() -> impl IntoView {
    let i18n = use_i18n();
    seed_analyzer_default_view("currency-exchange");
    let params = use_params_map();
    let (home_world, _) = use_home_world();
    // Recent-sale cadence is backed by the world's bounded recent-sale sample;
    // that API cannot aggregate DCs/regions. Pick locally without changing home.
    let (world_query, set_world_query) = query_signal::<String>("world");
    let worlds = crate::global_state::use_world_helper().ok();
    let selected_world = Memo::new(move |_| {
        exchange_world(
            worlds.as_deref(),
            world_query.get().as_deref(),
            home_world.get(),
        )
    });
    let set_selected_world = (move |world: Option<World>| {
        set_world_query.set(world.map(|world| world.name));
    })
    .into_signal_setter();
    // `filter_query_signal`, not a plain `query_signal`: this box is typed into
    // a digit at a time, and the router default (replace: false, scroll: true)
    // would push a history entry and yank the window to the top per keystroke —
    // the same bug this rebuild fixed for the filter chips.
    let (currency_quantity, set_currency_quantity) = filter_query_signal::<i32>("currency_amount");
    let sales = columnar_resource(
        move || selected_world.get(),
        move |world| async move {
            let world = world.ok_or(AppError::ParamMissing)?;
            get_recent_sales_for_world(&world.name).await
        },
    );

    let world_cheapest_listings = columnar_resource(
        move || selected_world.get(),
        move |world| async move {
            let world = world.ok_or(AppError::ParamMissing)?;
            get_cheapest_listings(&world.name).await
        },
    );
    let data = tracked_data();
    let item_id = move || {
        ItemId(
            params
                .get()
                .get("id")
                .and_then(|p| p.parse::<i32>().ok())
                .unwrap_or_default(),
        )
    };
    let item = move || data.items.get(&item_id());
    let currency_quantity = Memo::new(move |_| {
        if let Some(quantity) = currency_quantity() {
            return quantity.max(0);
        }
        let Some(item) = item() else {
            return 0;
        };
        item.stack_size as i32
    });
    // Only a currency or locale change needs to regroup the static trades.
    let shop_data = Memo::new(move |_| {
        let currency = item_id();
        let data = tracked_data();
        let entries = data
            .special_shops
            .values()
            .filter(|shop| item_cost_iter(shop).any(|id| id == currency))
            .flat_map(|shop| shop.entries().map(move |entry| (entry, shop.name.as_str())));
        group_offers(data, currency, entries)
    });

    let (sort_param, _) = query_signal::<String>("sort");
    let (dir_param, _) = query_signal::<String>("dir");
    let (show, _) = query_signal::<String>("show");
    let sort_mode = Memo::new(move |_| sort_param().and_then(|s| s.parse::<SortMode>().ok()));
    let sort_dir = Memo::new(move |_| dir_param().and_then(|s| s.parse::<SortDir>().ok()));
    let market = use_market_data(Signal::derive(move || {
        selected_world.get().map(|w| w.name).unwrap_or_default()
    }));
    let filters = register_filters(
        exchange_filter_aliases(),
        Signal::derive(move || {
            let mut mode = ColumnFilter::new("show", t_string!(i18n, options).to_string(), false);
            mode.options = if i18n.get_locale() == Locale::en {
                vec![
                    ("all", "All offers".into()),
                    ("affordable", "Within budget".into()),
                ]
            } else {
                vec![
                    (
                        "all",
                        t_string!(i18n, currency_exchange_full_results).to_string(),
                    ),
                    (
                        "affordable",
                        t_string!(i18n, analyzer_maximum_budget).to_string(),
                    ),
                ]
            };
            vec![mode]
        }),
    );
    provide_grid_saved_views("currency-exchange-grid");
    let calculation = Calculation::provide(
        filters,
        vec![
            CalculationTerm::fixed(
                TermRole::Result,
                t_string!(i18n, calculation_currency_return).to_string(),
                Some("total_profit"),
            ),
            CalculationTerm::fixed(
                TermRole::Value,
                t_string!(i18n, calculation_price_per_item).to_string(),
                Some(COL_PRICE_PER_ITEM),
            ),
            CalculationTerm::fixed(
                TermRole::Multiply,
                t_string!(i18n, currency_exchange_table_qty_recv).to_string(),
                Some("number_received"),
            ),
        ],
        None,
    );
    let item_name = move || item().map(|i| i.name.as_str()).unwrap_or_default();
    let column_label = move |id| -> String {
        match id {
            "item" => t_string!(i18n, currency_exchange_table_item).to_string(),
            "number_received" => t_string!(i18n, currency_exchange_table_qty_recv).to_string(),
            "total_profit" => t_string!(i18n, currency_exchange_table_profit).to_string(),
            COL_PRICE_PER_ITEM => {
                t_string!(i18n, currency_exchange_table_price_per_item).to_string()
            }
            COL_SHOPS => t_string!(i18n, currency_exchange_table_shops).to_string(),
            COL_COST => t_string!(i18n, currency_exchange_table_cost).to_string(),
            COL_HOURS => t_string!(i18n, currency_exchange_table_hours_per_sale).to_string(),
            COL_TRADES if i18n.get_locale() == Locale::en => "Trades".into(),
            COL_LEFTOVER if i18n.get_locale() == Locale::en => "Unspent".into(),
            COL_RATE if i18n.get_locale() == Locale::en => "Gil per token".into(),
            COL_TRADES => t_string!(i18n, gil_cat_trade).to_string(),
            COL_LEFTOVER => t_string!(i18n, list_view_remaining).to_string(),
            COL_RATE => t_string!(i18n, calculation_price_per_item).to_string(),
            _ => String::new(),
        }
    };
    let column_sort = |id| match id {
        "number_received" => Some(SortMode::QtyReceived),
        "total_profit" => Some(SortMode::Profit),
        COL_PRICE_PER_ITEM => Some(SortMode::PricePerItem),
        COL_HOURS => Some(SortMode::HoursBetweenSales),
        _ => None,
    };
    let query = crate::components::app_link::use_location_or_default().query;
    let columns = Signal::derive(move || {
        // Legacy cols links always retain the two totals. A custom exchange
        // view can explicitly hide either one and restore it from the picker.
        let hidden = |key| {
            query.with(|q| {
                let selection = column_query(q);
                selection.cols.is_none() && !selection.visible(key, true)
            })
        };
        [
            ("item", 320.0, false),
            ("number_received", 130.0, hidden("number_received")),
            ("total_profit", 130.0, hidden("total_profit")),
            (COL_PRICE_PER_ITEM, 150.0, true),
            (COL_SHOPS, 240.0, true),
            (COL_COST, 320.0, true),
            (COL_HOURS, 180.0, true),
            (COL_TRADES, 120.0, true),
            (COL_LEFTOVER, 130.0, true),
            (COL_RATE, 150.0, true),
        ]
        .into_iter()
        .map(|(id, width, optional)| {
            let visible = !matches!(id, COL_TRADES | COL_LEFTOVER | COL_RATE);
            let column = GridColumn::new(id, column_label(id), width, optional, visible);
            let column = if matches!(id, "item" | COL_COST) {
                column.fixed_width()
            } else {
                column
            };
            if let Some(mode) = column_sort(id) {
                column
                    .native_sort(mode.token(), mode.default_dir() == SortDir::Asc)
                    .sorted(
                        sort_mode.get().unwrap_or_else(SortMode::fallback) == mode,
                        sort_dir.get().unwrap_or_else(|| mode.default_dir()) == SortDir::Asc,
                    )
            } else {
                column.native_sort(id, matches!(id, "item" | COL_SHOPS | COL_COST))
            }
        })
        .collect::<Vec<_>>()
    });
    // Create derived signals to access resources, avoiding ownership issues in view closures.
    let sales_2 = sales.clone();
    let s_getter_2 = Signal::derive(move || sales_2.get());

    let listings_2 = world_cheapest_listings.clone();
    let l_getter_2 = Signal::derive(move || listings_2.get());

    // Keep the grid mounted when quantity or market resources change so the
    // shared filter registry never points at a disposed grid owner.
    let rows = Memo::new(move |_| {
        let sales = s_getter_2.get();
        let listings = l_getter_2.get();
        let mut rows = shop_data
            .with(|offers| {
                compute_prices(
                    offers,
                    sales.as_ref().and_then(|r| r.as_ref().ok()),
                    listings.as_ref().and_then(|r| r.as_ref().ok()),
                    currency_quantity.get(),
                    show.get().as_deref().unwrap_or_default(),
                    Utc::now().naive_utc(),
                )
            })
            .unwrap_or_default();
        let mode = sort_mode.get().unwrap_or_else(SortMode::fallback);
        sort_trades(
            &mut rows,
            mode,
            sort_dir.get().unwrap_or_else(|| mode.default_dir()),
        );
        rows
    });
    view! {
        <div class="flex flex-col gap-4">
            <MetaCanonical href=move || format!("https://ultros.app/currency-exchange/{}", item_id().0) />
            <MetaTitle title=move || t_string!(i18n, currency_exchange_meta_title).replace("%item%", item_name()) />
            <MetaDescription text=move || {
                t_string!(i18n, currency_exchange_meta_desc).replace("%item%", item_name())
            } />
            <ToolHeader
                title=format!("{} — {}", item_name(), t_string!(i18n, currency_exchange_title))
                summary=t_string!(i18n, currency_exchange_tool_summary).to_string()
                context=t_string!(i18n, currency_exchange_tool_context).to_string()
                help_href="/help"
                help_body=t_string!(i18n, currency_exchange_tool_help).to_string()
            >
                <label class="text-sm text-[color:var(--color-text-muted)]">{t!(i18n, world)}</label>
                <WorldOnlyPicker current_world=selected_world.into() set_current_world=set_selected_world />
                <label for="currency-quantity" class="text-sm text-[color:var(--color-text-muted)]">
                    {t!(i18n, currency_exchange_how_many)}
                </label>
                <input
                    id="currency-quantity"
                    class="input w-24"
                    inputmode="numeric"
                    prop:value=currency_quantity
                    on:input=move |e| {
                        if let Ok(p) = event_target_value(&e).parse() {
                            set_currency_quantity.set(Some(p));
                        }
                    }
                />
            </ToolHeader>
            <CalculationStrip calculation window=market.window />
            <ControlBar
                sticky=false
                actions=move || view! { <GridSavedViews id="currency-exchange-grid" /> }.into_any()
                summary=move || {
                    view! {
                        <span class="text-sm font-semibold text-[color:var(--color-text)] whitespace-nowrap truncate">
                            {move || t!(i18n, currency_exchange_trade_count, n = move || filters.row_count())}
                        </span>
                    }
                    .into_any()
                }
                empty_label=Signal::derive(move || {
                    t_string!(i18n, currency_exchange_no_filters_hint).to_string()
                })
            />
            <div>
                <Show when=move || selected_world.get().is_none()>
                    <p role="status" class="p-4 text-[color:var(--color-text-muted)]">
                        {t!(i18n, analyzer_columns_exchange_choose_world)}
                    </p>
                </Show>
                // The toolbar registry keeps signals owned by this grid. Keep
                // the grid mounted as the home world changes; disposing it
                // would leave the toolbar reading a previous owner's signals.
                <div class:hidden=move || selected_world.get().is_none()>
                                <Suspense fallback=move || {
                                    view! {
                                        <TableSkeleton
                                            columns=vec![SkeletonColumn::new("flex-1", SkeletonCell::IconText), SkeletonColumn::new("w-24", SkeletonCell::Number)]
                                            rows=10
                                        />
                                    }
                                }>
                                    <MarketGrid
                                        show_saved_views=false
                                        id="currency-exchange-grid"
                                        label=t_string!(i18n, currency_exchange_full_results).to_string()
                                        each=rows columns market
                                        row_height=72.0
                                        key=CurrencyTrade::row_key
                                        metrics=with_units(exchange_metrics(), &[("total_profit", Unit::Gil), (COL_PRICE_PER_ITEM, Unit::Gil), (COL_RATE, Unit::Gil), (COL_HOURS, Unit::Hours)])
                                        subject=Arc::new(move |t: &CurrencyTrade| t.market_subject(selected_world.get().map(|w| w.id).unwrap_or_default()))
                                        header=move |id: &'static str| {
                                            if let Some(mode) = column_sort(id) {
                                                let label = column_label(id);
                                                view! { <SortHeader mode label sort_mode sort_dir /> }.into_any()
                                            } else {
                                                view! { <MetricSortHeader column=id label=Signal::derive(move || column_label(id)) /> }.into_any()
                                            }
                                        }
                                        view=move |trade: CurrencyTrade, id| {
                                            let content = match id {
                                            "item" => view! { <Reward offer=trade.offer market=market.scope /> }.into_any(),
                                            COL_COST => view! { <ItemAmount id=trade.offer.key.currency_id name=trade.offer.currency_name amount=trade.offer.key.currency /> }.into_any(),
                                            COL_SHOPS => view! { <div class="max-h-full overflow-y-auto"><ShopNames shops=trade.offer.shops /></div> }.into_any(),
                                            _ => view! { <div class="text-right tabular-nums w-full">{trade.cell_text(id)}</div> }.into_any(),
                                        };
                                        view! { <div class="px-3 flex h-full items-center min-w-0">{content}</div> }.into_any()
                                        }
                                        measure=|trade: &CurrencyTrade, id| (trade.cell_text(id), if matches!(id, "item" | COL_COST) { 120.0 } else { 24.0 })
                                    />
                                    <Show when=move || filters.row_count() == 0>
                                        <p role="status" class="px-3 py-8 text-center text-[color:var(--color-text-muted)]">
                                            {t!(i18n, currency_exchange_no_matches)}
                                        </p>
                                    </Show>
                                {move || {
                                    price_feed_error(&sales, &world_cheapest_listings)
                                        .map(|error| {
                                            view! {
                                                <div class="bg-red-900/50 p-4 rounded-lg text-white mt-4">
                                                    {t!(i18n, currency_exchange_error_loading)}<br />
                                                    {error}
                                                </div>
                                            }
                                        })
                                }}
                                </Suspense>
                </div>
            </div>
        </div>
    }.into_any()
}

fn item_cost_iter(shop: &SpecialShop) -> impl Iterator<Item = ItemId> + '_ {
    shop.item_cost_0
        .iter()
        .chain(shop.item_cost_1.iter())
        .chain(shop.item_cost_2.iter())
        .copied()
        .filter(|item_id| *item_id != 0)
        .map(|item_id| ItemId(item_id as i32))
}

#[derive(Clone, PartialEq)]
pub struct CurrencyTrade {
    offer: Offer,
    /// Actual NQ listing; the native revenue estimate may be lower.
    listing_price: Option<i32>,
    trades: u32,
    leftover: u32,
    number_received: i64,
    quote: Option<ExchangeQuote>,
}

impl CurrencyTrade {
    fn row_key(&self) -> Arc<Trade> {
        Arc::clone(&self.offer.key)
    }

    fn rate(&self) -> Option<f64> {
        self.quote?
            .gil_per_token(self.offer.key.currency, self.offer.key.receives)
    }

    fn market_subject(&self, world_id: i32) -> MarketSubject {
        MarketSubject {
            item_id: self.offer.key.item,
            hq: false,
            world_id,
            label: self.offer.reward_name.to_owned(),
            listing_price: self.listing_price,
        }
    }

    fn cell_text(&self, id: &str) -> String {
        match id {
            "item" => format!("{} ×{}", self.offer.reward_name, self.offer.key.receives),
            COL_COST => format!("{} ×{}", self.offer.currency_name, self.offer.key.currency),
            COL_SHOPS => self
                .offer
                .shops
                .iter()
                .max_by_key(|s| s.len())
                .copied()
                .unwrap_or_default()
                .to_owned(),
            COL_TRADES => self.trades.to_string(),
            COL_LEFTOVER => self.leftover.to_string(),
            COL_RATE => self
                .rate()
                .map_or_else(|| "—".into(), |rate| format!("{rate:.2}")),
            "number_received" => self.number_received.to_string(),
            COL_PRICE_PER_ITEM | "total_profit" | COL_HOURS => {
                let Some(quote) = self.quote else {
                    return "—".into();
                };
                match id {
                    COL_PRICE_PER_ITEM => quote.unit.to_string(),
                    "total_profit" => quote.revenue.to_string(),
                    _ => quote.hours.to_string(),
                }
            }
            _ => String::new(),
        }
    }
}

fn side_items(data: &xiv_gen::Data, items: &[(i32, u32)]) -> String {
    items
        .iter()
        .map(|&(id, n)| {
            let name = data.items.get(&ItemId(id)).map(|i| i.name.as_str());
            match name {
                Some(name) if !name.trim().is_empty() => format!("{n} × {name}"),
                _ => format!("{n} × #{id}"),
            }
        })
        .join(" · ")
}

// Show both sides alongside the reward even when the cost column is hidden.
#[component]
fn Reward(offer: Offer, market: Signal<String>) -> impl IntoView {
    let i18n = use_i18n();
    let key = &offer.key;
    let detail = |text: String| {
        let title = text.clone();
        view! { <small class="truncate text-xs" title=title>{text}</small> }
    };
    let costs = (!key.extras.is_empty()).then(|| {
        let items = side_items(tracked_data(), &key.extras);
        detail(if i18n.get_locale() == Locale::en {
            format!("Also pay {items} per trade")
        } else {
            format!("{} {items}", t_string!(i18n, related_exchange_costs))
        })
    });
    let bonus = (!key.bonus.is_empty()).then(|| {
        let items = side_items(tracked_data(), &key.bonus);
        detail(if i18n.get_locale() == Locale::en {
            format!("Also get {items} per trade")
        } else {
            format!("+ {items}")
        })
    });
    view! {
        <div class="flex flex-col min-w-0">
            <ItemAmount id=key.item name=offer.reward_name amount=key.receives reward_market=market />
            {costs}
            {bonus}
        </div>
    }
}

#[component]
fn ShopNames(shops: Arc<[&'static str]>) -> impl IntoView {
    view! {
        <div class="flex flex-col">
            {shops
                .iter()
                .map(|&shop| view! { <div class="truncate" title=shop>{shop}</div> })
                .collect::<Vec<_>>()}
        </div>
    }
}

#[component]
pub fn CurrencySelection() -> impl IntoView {
    let i18n = use_i18n();
    let data = tracked_data();
    let ui_categories = &data.item_ui_categorys;
    let items = &data.items;
    let currencies = crate::game_sources::exchange_currencies(data)
        .into_iter()
        .filter_map(|c| {
            let item = items.get(&c)?;
            let ui_category = ItemUiCategoryId(item.item_ui_category);
            let category = ui_categories.get(&ui_category)?;
            Some((item.key_id.0, item.name.as_str(), category.name.as_str()))
        })
        .collect::<Vec<_>>();

    let body_currencies = currencies.clone();
    let (search_text, set_search_text) = signal(String::new());
    let filtered_currencies = Memo::new(move |_| {
        let search = search_text().to_lowercase();
        body_currencies
            .iter()
            .filter(|(_, name, category)| {
                name.to_lowercase().contains(&search) || category.to_lowercase().contains(&search)
            })
            .cloned()
            .collect::<Vec<_>>()
    });

    view! {
        <div class="space-y-4">
            <MetaCanonical href="https://ultros.app/currency-exchange" />
            <MetaTitle title=t_string!(i18n, currency_exchange_meta_title_ultros) />
            <MetaDescription text=t_string!(i18n, currency_exchange_meta_desc_default) />

            // The route wrapper no longer renders a shared heading (the
            // exchange-item page brings its own ToolHeader), so the landing
            // page names itself.
            <h1 class="text-2xl font-bold text-[color:var(--brand-fg)]">
                {t!(i18n, currency_exchange_title)}
            </h1>

            // One panel for the blurb and the search box. The blurb is a single
            // sentence — the long marketing paragraph pushed the currency grid
            // below the fold on every viewport.
            <div class="panel p-4 rounded-xl flex flex-col sm:flex-row sm:items-center gap-3">
                <p class="flex-1 text-sm text-[color:var(--color-text-muted)]">
                    {t!(i18n, currency_exchange_hero_desc)}
                </p>
                <div class="relative w-full sm:w-72">
                    <div class="absolute inset-y-0 left-0 pl-3 flex items-center pointer-events-none">
                        <Icon
                            icon=icondata::BiSearchAlt2Regular
                            attr:class="w-4 h-4 text-[color:var(--color-text-muted)]"
                        />
                    </div>
                    <input
                        type="text"
                        placeholder=t_string!(i18n, currency_exchange_search_placeholder)
                        aria-label=t_string!(i18n, currency_exchange_search_placeholder)
                        class="input w-full pl-9"
                        on:input=move |ev| set_search_text(event_target_value(&ev))
                    />
                </div>
            </div>

            // Currency grid: icon + name + category on one dense row per
            // currency, the same shape the item explorer's result rows use.
            // `card-link` opts the anchor out of the global `a:not(...)` rule
            // in tailwind.css, which otherwise forces a transparent background
            // and underlines every text node inside the tile on hover.
            <div class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4 gap-2">
                <For
                    each=filtered_currencies
                    key=|(item_id, _, _)| *item_id
                    children=|(item_id, item_name, category_name)| {
                        view! {
                            <AppLink
                                // Absolute: `AppLink` is a plain anchor and
                                // does not resolve hrefs against the matched
                                // route. See `components::app_link`.
                                href=format!("/currency-exchange/{item_id}")
                                attr:class="card-link group flex items-center gap-2 px-3 py-2 rounded-lg border \
                                           border-white/5 bg-[color:var(--color-background-elevated)] \
                                           hover:bg-white/5 hover:border-brand-500/40 transition-colors"
                            >
                                <ItemIcon item_id=item_id icon_size=IconSize::Small />
                                <div class="flex flex-col min-w-0">
                                    <span
                                        class="truncate text-sm font-medium text-[color:var(--color-text)]
                                        group-hover:text-brand-300 transition-colors"
                                        title=item_name
                                    >
                                        {item_name}
                                    </span>
                                    <span class="truncate text-xs text-[color:var(--color-text-muted)]">
                                        {category_name}
                                    </span>
                                </div>
                            </AppLink>
                        }
                    }
                />
            </div>

            // Empty State
            {move || {
                if filtered_currencies().is_empty() {
                    Either::Left(
                        view! {
                            <div class="text-center p-8 text-[color:var(--color-text-muted)]">
                                {t!(i18n, currency_exchange_no_currencies_found)}
                            </div>
                        },
                    )
                } else {
                    Either::Right(view! { <div></div> })
                }
            }}
        </div>
    }.into_any()
}

#[component]
pub fn CurrencyExchange() -> impl IntoView {
    let location = crate::components::app_link::use_location_or_default();
    let route_key = Signal::derive(move || location.pathname.get());
    view! {
        <div class="app-inline-ad">
            <div class="w-full flex justify-center py-2">
                <Ad
                    class="ad-banner-ins"
                    ad_slot=ad_slots::CURRENCY_INLINE
                    placement="currency_inline"
                    refresh_key=route_key
                />
            </div>
        </div>
        <div class="main-content p-2 sm:p-6">
            <Outlet />
        </div>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trade(value: i32) -> CurrencyTrade {
        CurrencyTrade {
            offer: Offer {
                key: Arc::new(Trade {
                    currency_id: 1,
                    currency: 5,
                    item: 2,
                    receives: 1,
                    extras: vec![],
                    bonus: vec![],
                }),
                currency_name: "Currency",
                reward_name: "Reward",
                shops: Arc::default(),
            },
            listing_price: Some(200),
            trades: 0,
            leftover: 0,
            number_received: i64::from(value),
            quote: Some(ExchangeQuote {
                total: i64::from(value),
                unit: value,
                revenue: i64::from(value),
                hours: value as i16,
            }),
        }
    }

    /// The server used to stream the grid as soon as `sales` answered. Rows
    /// also need `listings`, so the markup was an empty grid that the browser
    /// (holding both feeds) could not hydrate, and the page crashed.
    #[tokio::test]
    async fn the_server_waits_for_both_price_feeds_whichever_is_slower() {
        use futures::{StreamExt, channel::oneshot, future::join};
        let _ = any_spawner::Executor::init_futures_executor();
        for slow_listings in [true, false] {
            let (send, receive) = oneshot::channel::<()>();
            let receive = std::sync::Mutex::new(Some(receive));
            let gate = std::sync::Arc::new(receive);
            let owner = Owner::new();
            let stream = owner.with(|| {
                let feed = |slow: bool| {
                    let gate = gate.clone();
                    ArcResource::new(
                        || (),
                        move |_| {
                            let wait = slow.then(|| gate.lock().unwrap().take()).flatten();
                            async move {
                                if let Some(wait) = wait {
                                    let _ = wait.await;
                                }
                                Ok::<i32, AppError>(1)
                            }
                        },
                    )
                };
                let sales = feed(!slow_listings);
                let listings = feed(slow_listings);
                // Same shape as the page: the memo lives outside `<Suspense>`.
                let (sales_rows, listing_rows) = (sales.clone(), listings.clone());
                let rows = Memo::new(move |_| {
                    let sales = sales_rows.get().and_then(Result::ok);
                    let listings = listing_rows.get().and_then(Result::ok);
                    sales.zip(listings).map_or(0, |(a, b)| a + b)
                });
                view! {
                    <Suspense fallback=|| "loading">
                        <p>{move || format!("rows={}", rows.get())}</p>
                        {move || price_feed_error(&sales, &listings)}
                    </Suspense>
                }
                .to_html_stream_in_order()
            });
            let release = async {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                let _ = send.send(());
            };
            let (html, ()) = join(stream.collect::<String>(), release).await;
            assert!(
                html.contains("rows=2"),
                "slow_listings={slow_listings}: {html}"
            );
        }
    }

    #[test]
    fn mixed_offers_keep_distinct_grid_keys_across_shops_and_repricing() {
        use ultros_api_types::cheapest_listings::CheapestListings;
        use ultros_api_types::recent_sales::{RecentSales, Sales};
        let data = xiv_gen_db::data();
        let reward = data
            .items
            .values()
            .find(|i| i.key_id.0 > 3 && i.item_search_category > 0)
            .unwrap()
            .key_id;
        let entry = |cost, bonus| SpecialShopEntry {
            slot: 0,
            cost: vec![(ItemId(1), 5), (ItemId(2), cost)],
            receive: vec![(reward, 2), (ItemId(3), bonus)],
        };
        let equivalent = SpecialShopEntry {
            slot: 7,
            cost: vec![(ItemId(2), 1), (ItemId(1), 5), (ItemId(2), 2)],
            ..entry(3, 1)
        };
        let offers = group_offers(
            data,
            ItemId(1),
            [
                (entry(3, 1), "Beta"),
                (equivalent, "Alpha"),
                (entry(4, 1), "Other cost"),
                (entry(3, 2), "Other reward"),
            ],
        );
        assert_eq!(offers.len(), 3);
        assert_eq!(&*offers[0].shops, &["Alpha", "Beta"]);
        assert_eq!(&*offers[1].shops, &["Other reward"]);
        assert_eq!(&*offers[2].shops, &["Other cost"]);

        let now = chrono::DateTime::from_timestamp(1_800_000_000, 0)
            .unwrap()
            .naive_utc();
        let price = |offers: &[Offer], quantity, unit| {
            let sales = RecentSales {
                sales: vec![SaleData {
                    item_id: reward.0,
                    hq: false,
                    sales: vec![Sales {
                        price_per_unit: unit,
                        sale_date: now,
                    }],
                }],
            };
            let listings = CheapestListings {
                cheapest_listings: vec![],
            };
            compute_prices(offers, Some(&sales), Some(&listings), quantity, "", now).unwrap()
        };
        let rows = price(&offers, 10, 100);
        let keys = rows
            .iter()
            .map(CurrencyTrade::row_key)
            .collect::<BTreeSet<_>>();
        assert_eq!(keys.len(), 3);
        assert!(rows.iter().all(|r| r.quote.unwrap().revenue == 400));
        let renamed = group_offers(data, ItemId(1), [(entry(3, 1), "New name")]);
        let updated = price(&renamed, 20, 90);
        assert_eq!(updated[0].row_key(), rows[0].row_key());
        assert_eq!(updated[0].quote.unwrap().revenue, 720);
    }

    #[test]
    fn large_balances_keep_multi_unit_rewards_priced_until_revenue_overflows() {
        use ultros_api_types::recent_sales::Sales;
        let now = chrono::DateTime::from_timestamp(1_800_000_000, 0)
            .unwrap()
            .naive_utc();
        let sales = [Sales {
            price_per_unit: 79,
            sale_date: now,
        }];
        let quote = |cost, receives| exchange_quote(i32::MAX, cost, receives, &sales, None, now);
        let pair = quote(1, 2).unwrap();
        assert_eq!(pair.total, 4_294_967_294);
        assert_eq!(pair.revenue, 339_302_416_226);
        assert!(quote(1, u32::MAX).is_none());
        assert!(quote(0, 1).is_none());
    }

    #[test]
    fn pricing_quantity_grouping_and_recent_cadence_stay_independent_of_market_stats() {
        use ultros_api_types::cheapest_listings::CheapestListings;
        use ultros_api_types::recent_sales::{RecentSales, Sales};
        let data = xiv_gen_db::data();
        let shop = "Test shop";
        let received = data
            .items
            .values()
            .find(|i| i.item_search_category > 0)
            .unwrap();
        let shop_items = || SpecialShopEntry {
            slot: 0,
            receive: vec![(received.key_id, 3)],
            cost: vec![(ItemId(1), 2), (ItemId(1), 3)],
        };
        let shops = group_offers(
            data,
            ItemId(1),
            [(shop_items(), shop), (shop_items(), shop)],
        );
        let now = chrono::DateTime::from_timestamp(1_800_000_000, 0)
            .unwrap()
            .naive_utc();
        let mut sales = RecentSales {
            sales: vec![SaleData {
                item_id: received.key_id.0,
                hq: false,
                sales: vec![
                    Sales {
                        price_per_unit: 100,
                        sale_date: now,
                    },
                    Sales {
                        price_per_unit: 90,
                        sale_date: now - TimeDelta::hours(12),
                    },
                ],
            }],
        };
        let mut listings = CheapestListings {
            cheapest_listings: vec![CheapestListingItem {
                item_id: received.key_id.0,
                hq: false,
                cheapest_price: 80,
                world_id: 21,
            }],
        };
        // A cheaper HQ row follows NQ in the wire data. It must never
        // replace the reward's sale sample or raw listing.
        sales.sales.push(SaleData {
            item_id: received.key_id.0,
            hq: true,
            sales: vec![Sales {
                price_per_unit: 2,
                sale_date: now,
            }],
        });
        listings.cheapest_listings.push(CheapestListingItem {
            item_id: received.key_id.0,
            hq: true,
            cheapest_price: 1,
            world_id: 21,
        });
        let zero = compute_prices(&shops, Some(&sales), Some(&listings), 0, "", now).unwrap();
        assert_eq!(zero[0].offer.key.currency, 5);
        assert_eq!(zero[0].number_received, 0);
        assert_eq!(zero[0].quote.unwrap().revenue, 0);
        assert_eq!(zero[0].cell_text(COL_RATE), "47.40");
        assert!(
            compute_prices(&shops, Some(&sales), Some(&listings), 4, "affordable", now)
                .unwrap()
                .is_empty()
        );
        let mut repeated = shop_items();
        repeated.receive.insert(0, (received.key_id, 2));
        let repeated = group_offers(data, ItemId(1), [(repeated, shop)]);
        let exact = compute_prices(
            &repeated,
            Some(&sales),
            Some(&listings),
            10,
            "affordable",
            now,
        )
        .unwrap();
        assert_eq!((exact[0].trades, exact[0].leftover), (2, 0));
        assert_eq!(exact[0].offer.key.receives, 5);
        assert_eq!(exact[0].number_received, 10);
        assert_eq!(exact[0].quote.unwrap().revenue, 790);
        for (listing, expected) in [(80, 79), (200, 100)] {
            listings.cheapest_listings[0].cheapest_price = listing;
            let rows = compute_prices(&shops, Some(&sales), Some(&listings), 12, "", now).unwrap();
            assert_eq!(rows.len(), 1, "identical shop offers stay grouped");
            assert_eq!(rows[0].offer.shops.len(), 1);
            let quote = rows[0].quote.unwrap();
            assert_eq!(quote.unit, expected);
            assert_eq!(rows[0].listing_price, Some(listing));
            assert_eq!((rows[0].trades, rows[0].leftover), (2, 2));
            assert_eq!(rows[0].number_received, 6, "only complete trades count");
            assert_eq!(quote.revenue, i64::from(expected) * 6);
            assert_eq!(quote.hours, 6);
        }
        listings.cheapest_listings.remove(0);
        let rows = compute_prices(&shops, Some(&sales), Some(&listings), 12, "", now).unwrap();
        assert_eq!(
            rows[0].quote.unwrap().unit,
            100,
            "only HQ listings remain, so use the latest NQ sale"
        );
        assert_eq!(rows[0].listing_price, None);
        sales.sales[0].sales[0].sale_date = now - TimeDelta::days(60);
        assert_eq!(
            compute_prices(&shops, Some(&sales), Some(&listings), 12, "", now)
                .unwrap()
                .len(),
            1
        );
        sales.sales[0].sales[0].sale_date -= TimeDelta::seconds(1);
        assert!(
            compute_prices(&shops, Some(&sales), Some(&listings), 12, "", now)
                .unwrap()
                .is_empty()
        );
        let all = compute_prices(&shops, Some(&sales), Some(&listings), 12, "all", now).unwrap();
        assert_eq!(all[0].number_received, 6);
        assert_eq!(all[0].cell_text(COL_TRADES), "2");
        assert_eq!(all[0].cell_text(COL_LEFTOVER), "2");
        for id in [COL_PRICE_PER_ITEM, "total_profit", COL_HOURS, COL_RATE] {
            assert_eq!(all[0].cell_text(id), "—");
        }
    }

    #[test]
    fn cost_filter_and_sort_use_currency_per_trade() {
        use crate::components::virtual_grid::metrics::{parse_filters, query_rows};
        let rows = [7, 9, 3].map(|amount| {
            let mut row = trade(100);
            Arc::make_mut(&mut row.offer.key).currency = amount;
            row
        });
        let filters = parse_filters(Some(r#"{"cost":{"op":"range","value":",7"}}"#));
        let result = query_rows(&rows, &exchange_metrics(), &filters, Some(COL_COST), true);
        let costs = result
            .rows
            .unwrap()
            .into_iter()
            .map(|row| row.offer.key.currency)
            .collect::<Vec<_>>();
        assert_eq!(costs, [3, 7]);
    }

    #[test]
    fn hidden_balance_metrics_filter_and_sort_without_rounding_or_pricing_missing_sales() {
        use crate::components::virtual_grid::metrics::{parse_filters, query_rows};
        let mut rows = [3, 4, 7].map(|amount| {
            let mut row = trade(1);
            Arc::make_mut(&mut row.offer.key).currency = amount;
            row.trades = 10 / amount;
            row.leftover = 10 % amount;
            row
        });
        rows[2].quote = None;
        assert_eq!(rows[0].cell_text(COL_RATE), "0.33");
        let metrics = exchange_metrics();
        let costs = |rules: &str, sort, asc| {
            let filters = parse_filters(Some(rules));
            query_rows(&rows, &metrics, &filters, Some(sort), asc)
                .rows
                .unwrap()
                .into_iter()
                .map(|row| row.offer.key.currency)
                .collect::<Vec<_>>()
        };
        assert_eq!(costs("{}", COL_RATE, true), [4, 3, 7]);
        assert_eq!(costs("{}", COL_RATE, false), [3, 4, 7]);
        assert_eq!(
            costs(r#"{"rate":{"op":"gte","value":"0.333"}}"#, COL_TRADES, true),
            [3]
        );
        assert_eq!(costs(r#"{"rate":{"op":"missing"}}"#, COL_RATE, true), [7]);
        assert_eq!(
            costs(
                r#"{"trades":{"op":"gte","value":"2"}}"#,
                COL_LEFTOVER,
                false
            ),
            [4, 3]
        );
        assert_eq!(
            costs(
                r#"{"leftover":{"op":"range","value":"2,"}}"#,
                COL_TRADES,
                true
            ),
            [7, 4]
        );
    }

    #[test]
    fn legacy_ranges_match_shared_filters_and_survive_canonical_links() {
        use crate::components::virtual_grid::metrics::query_rows;
        use crate::components::virtual_grid::registry::{canonical_query, resolve_filters};
        let aliases = exchange_filter_aliases();
        let rows = vec![trade(-1), trade(0), trade(9), trade(10), trade(11)];
        for field in [
            COL_PRICE_PER_ITEM,
            "number_received",
            "total_profit",
            COL_HOURS,
        ] {
            for (low, high) in [
                (None, None),
                (Some("10"), None),
                (None, Some("10")),
                (Some("10"), Some("10")),
                (Some("11"), Some("9")),
                (Some("invalid"), Some("10")),
            ] {
                let mut query = ParamsMap::new();
                if let Some(low) = low {
                    query.insert(format!("{field}_min"), low.to_string());
                }
                if let Some(high) = high {
                    query.insert(format!("{field}_max"), high.to_string());
                }
                let filters = resolve_filters(&query, &aliases);
                let expected: Vec<_> = rows
                    .iter()
                    .filter(|r| is_in_range(r.quote.unwrap().unit, field, &query))
                    .map(|r| r.quote.unwrap().unit)
                    .collect();
                let result = query_rows(&rows, &exchange_metrics(), &filters, None, false);
                assert_eq!(
                    result
                        .rows
                        .as_ref()
                        .unwrap_or(&rows)
                        .iter()
                        .map(|r| r.quote.unwrap().unit)
                        .collect::<Vec<_>>(),
                    expected
                );
                assert_eq!(
                    resolve_filters(&canonical_query(&query, &aliases), &aliases),
                    filters
                );
            }
        }
    }

    #[test]
    fn market_subject_uses_received_nq_item_and_raw_listing_on_home_world() {
        let mut row = trade(100);
        for world_id in [21, 74] {
            let subject = row.market_subject(world_id);
            assert_eq!(subject.item_id, 2);
            assert!(!subject.hq);
            assert_eq!(subject.world_id, world_id);
            assert_eq!(subject.listing_price, Some(200));
            assert_ne!(subject.listing_price, row.quote.map(|q| q.unit));
        }
        row.listing_price = None;
        assert_eq!(row.market_subject(21).listing_price, None);
    }

    /// `Display` must produce exactly the token `FromStr` parses back out of
    /// `?sort=` — that round trip is `SortHeader`'s whole mechanism. And
    /// hours-between-sales must default ascending: descending hours puts the
    /// slowest sellers on top, which is never why the column was clicked.
    #[test]
    fn sort_tokens_round_trip_and_hours_defaults_ascending() {
        for mode in [
            SortMode::Profit,
            SortMode::PricePerItem,
            SortMode::QtyReceived,
            SortMode::HoursBetweenSales,
        ] {
            assert_eq!(mode.to_string().parse::<SortMode>(), Ok(mode));
        }
        assert_eq!(SortMode::fallback(), SortMode::Profit);
        assert_eq!(SortMode::HoursBetweenSales.default_dir(), SortDir::Asc);
        assert_eq!(SortMode::Profit.default_dir(), SortDir::Desc);
    }

    #[test]
    fn local_world_choice_needs_no_home_and_rejects_broader_scopes() {
        use ultros_api_types::world::{Datacenter, Region, WorldData};
        let home = World {
            id: 1,
            name: "Home".into(),
            datacenter_id: 10,
        };
        let chosen = World {
            id: 2,
            name: "Chosen".into(),
            datacenter_id: 10,
        };
        let worlds = WorldHelper::from(WorldData {
            regions: vec![Region {
                id: 100,
                name: "Region".into(),
                datacenters: vec![Datacenter {
                    id: 10,
                    name: "Datacenter".into(),
                    region_id: 100,
                    worlds: vec![home.clone(), chosen.clone()],
                }],
            }],
        });
        assert_eq!(
            exchange_world(Some(&worlds), Some("Chosen"), None),
            Some(chosen.clone())
        );
        assert_eq!(
            exchange_world(Some(&worlds), Some("Chosen"), Some(home.clone())),
            Some(chosen)
        );
        assert_eq!(
            exchange_world(Some(&worlds), None, Some(home.clone())),
            Some(home.clone())
        );
        for invalid in ["Region", "Datacenter", "Typo"] {
            assert_eq!(exchange_world(Some(&worlds), Some(invalid), None), None);
            assert_eq!(
                exchange_world(Some(&worlds), Some(invalid), Some(home.clone())),
                Some(home.clone())
            );
        }
        assert_eq!(exchange_world(None, None, None), None);
    }

    /// The chips read "Profit ≥ 5000" / "Profit ≤ 5000", so the row sitting
    /// exactly on the typed number has to survive the filter. The pre-kit
    /// bounds were exclusive on both ends, which quietly dropped it and
    /// disagreed with every other tool in the app (`analyzer.rs`,
    /// `recipe_analyzer.rs`, `fc_crafting_analyzer.rs` all use `>=`/`<=`).
    #[test]
    fn range_filter_bounds_are_inclusive() {
        let params = |pairs: &[(&str, &str)]| {
            let mut q = ParamsMap::new();
            for (k, v) in pairs {
                q.insert(k.to_string(), v.to_string());
            }
            q
        };

        let min_only = params(&[("total_profit_min", "5000")]);
        assert!(
            is_in_range(5000, "total_profit", &min_only),
            "≥ includes 5000"
        );
        assert!(is_in_range(5001, "total_profit", &min_only));
        assert!(!is_in_range(4999, "total_profit", &min_only));

        let max_only = params(&[("total_profit_max", "5000")]);
        assert!(
            is_in_range(5000, "total_profit", &max_only),
            "≤ includes 5000"
        );
        assert!(is_in_range(4999, "total_profit", &max_only));
        assert!(!is_in_range(5001, "total_profit", &max_only));

        // A both-ends range on a single value must keep that value.
        let exact = params(&[("total_profit_min", "5000"), ("total_profit_max", "5000")]);
        assert!(is_in_range(5000, "total_profit", &exact));
        assert!(!is_in_range(4999, "total_profit", &exact));
        assert!(!is_in_range(5001, "total_profit", &exact));

        // No bounds at all still means "everything".
        assert!(is_in_range(0, "total_profit", &params(&[])));
    }

    #[test]
    fn sort_trades_orders_by_the_requested_column() {
        let priced = |profit: i32, hours: i16| {
            let mut row = trade(profit);
            row.quote.as_mut().unwrap().hours = hours;
            row
        };
        let unpriced = CurrencyTrade {
            quote: None,
            ..trade(0)
        };
        let mut rows = vec![priced(10, 5), unpriced, priced(30, 1), priced(20, 9)];
        sort_trades(&mut rows, SortMode::Profit, SortDir::Desc);
        assert_eq!(
            rows.iter()
                .map(|t| t.quote.map(|q| q.revenue))
                .collect::<Vec<_>>(),
            [Some(30), Some(20), Some(10), None]
        );
        sort_trades(&mut rows, SortMode::HoursBetweenSales, SortDir::Asc);
        assert_eq!(
            rows.iter()
                .map(|t| t.quote.map(|q| q.hours))
                .collect::<Vec<_>>(),
            [Some(1), Some(5), Some(9), None]
        );
    }

    /// `CurrencySelection` builds its category whitelist from the stable
    /// `ItemUICategory` row IDs (Currency = 100, Miscellany = 61, Other = 63)
    /// rather than the localized `name`, because matching the English name
    /// panicked on non-English datasets (GlitchTip #6849 → cascade #6850). This
    /// pins the ID→name mapping in the embedded (English) dataset so a future
    /// game-data bump that renumbers these categories fails loudly here instead
    /// of silently emptying the currency list.
    #[test]
    fn allowed_currency_category_ids_match_expected_names() {
        let data = xiv_gen_db::data();
        let cats = &data.item_ui_categorys;
        for (id, expected) in [(100, "Currency"), (61, "Miscellany"), (63, "Other")] {
            let cat = cats
                .get(&ItemUiCategoryId(id))
                .unwrap_or_else(|| panic!("ItemUICategory {id} missing from embedded data"));
            assert_eq!(
                cat.name, expected,
                "ItemUICategory {id} should be '{expected}' but was '{}'; \
                 update allowed_item_ui_categories in CurrencySelection",
                cat.name
            );
        }
    }

    /// Regression for GlitchTip #6849: on a non-English locale the category
    /// `name`s are translated, so the old
    /// `find(|c| c.name == "Currency").unwrap()` hit `None` and panicked,
    /// crashing `/currency-exchange`. Confirm both the crash precondition (the
    /// English names are absent from the `cn` dataset) and that the stable IDs
    /// the fix uses still resolve there.
    #[test]
    fn currency_categories_resolve_by_id_on_localized_data() {
        let cn = xiv_gen_db::data_for(xiv_gen::Language::Cn);
        let cats = &cn.item_ui_categorys;

        // Precondition that made the old name-based lookup unwrap `None`.
        for english in ["Currency", "Miscellany", "Other"] {
            assert!(
                !cats.values().any(|c| c.name == english),
                "the `cn` dataset should have no category literally named \
                 '{english}' (names are translated); the old name-based lookup \
                 unwrapped None here and panicked",
            );
        }

        // The IDs the fix uses must still exist (and be named) on `cn`.
        for id in [100, 61, 63] {
            let cat = cats
                .get(&ItemUiCategoryId(id))
                .unwrap_or_else(|| panic!("ItemUICategory {id} missing from cn dataset"));
            assert!(
                !cat.name.is_empty(),
                "ItemUICategory {id} should have a localized name on cn",
            );
        }
    }
}
