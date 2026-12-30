//! A Flip Finder deep link verifies the actual stack on the buy world.
//! Chart medians are separate and never used to quote a trade.
use super::*;
use ultros_api_types::{
    CurrentlyShownItem,
    freshness::{FreshnessVerdict, calculate_freshness_verdict},
};
use ultros_app::{
    FlipSaleEstimates, cheapest_buy,
    freshness::derive_freshness_inputs,
    i18n::{Locale, td_string},
};

pub(super) fn prepare(
    site: &Site<'_>,
    sell: &CurrentlyShownItem,
    query: &Query,
    sell_world: &str,
    id: i32,
    quality_filter: Option<bool>,
    vendor: Option<i32>,
) -> Option<futures::future::BoxFuture<'static, String>> {
    let world = query.get("compare-buy-from");
    if world.is_empty() {
        return None;
    }
    let locale = site.locale;
    let db = site.state.db.clone();
    let cache = site.state.world_cache.clone();
    let sell_world = sell_world.to_owned();
    let q = query.clone();
    let estimates = FlipSaleEstimates::from_market(sell, vendor);
    let sell_rate = derive_freshness_inputs(
        &sell.last_updated,
        &sell.sales,
        1,
        chrono::Utc::now().naive_utc(),
    )
    .scope_sales_per_day;
    Some(
        async move {
            let world = q.get("compare-buy-from");
            let buy = tokio::time::timeout(
                std::time::Duration::from_secs(6),
                crate::web::read_item_market(&db, &cache, world, id),
            )
            .await
            .ok()
            .and_then(Result::ok);
            let compare = Check {
                locale,
                q: &q,
                id,
                quality_filter,
                estimates,
                sell_rate,
                sell_world: &sell_world,
            };
            compare.render(buy.as_ref()).await.unwrap_or_default()
        }
        .boxed(),
    )
}

struct Check<'a> {
    locale: Locale,
    q: &'a Query,
    id: i32,
    quality_filter: Option<bool>,
    estimates: FlipSaleEstimates,
    sell_rate: Option<f32>,
    sell_world: &'a str,
}

fn freshness(locale: Locale, data: &CurrentlyShownItem) -> &'static str {
    let is_en = locale == Locale::en;
    let inputs = derive_freshness_inputs(
        &data.last_updated,
        &data.sales,
        1,
        chrono::Utc::now().naive_utc(),
    );
    match calculate_freshness_verdict(inputs.age, inputs.per_world_sales_per_day) {
        FreshnessVerdict::Fresh => {
            if is_en {
                "Recent buy listings"
            } else {
                td_string!(locale, freshness_fresh)
            }
        }
        FreshnessVerdict::Caution => {
            if is_en {
                "Buy listings may have changed"
            } else {
                td_string!(locale, freshness_caution)
            }
        }
        FreshnessVerdict::VerifyInGame => {
            if is_en {
                "Stale buy listings · Verify in game"
            } else {
                td_string!(locale, freshness_verify)
            }
        }
        FreshnessVerdict::NoData => {
            if is_en {
                "Buy listing age unknown · Verify in game"
            } else {
                td_string!(locale, freshness_no_data)
            }
        }
    }
}

impl Check<'_> {
    async fn render(&self, buy: Option<&CurrentlyShownItem>) -> Option<String> {
        let Self {
            locale,
            q,
            id,
            quality_filter,
            estimates,
            sell_rate,
            sell_world,
        } = *self;
        let is_en = locale == Locale::en;
        let world = q.get("compare-buy-from");
        let trade = buy.and_then(|market| estimates.best_trade(market));
        let offer = trade
            .as_ref()
            .map(|v| &v.buy_listing)
            .or_else(|| buy.and_then(|data| cheapest_buy(data, quality_filter)));
        let grade = offer.map(|row| row.hq).or(quality_filter);
        let filter = match grade {
            Some(false) => "nq",
            Some(true) => "hq",
            None => "",
        };
        let period = if q.get("period").is_empty() {
            "30"
        } else {
            q.get("period")
        };
        let no_profit = trade.as_ref().is_some_and(|v| v.profit_per_unit <= 0);
        let history = q.url(&[("against", world), ("quality", filter), ("period", period)]);
        let reverse =
            format!("/item/{world}/{id}?compare-buy-from={sell_world}&quality={filter}#tc-trade");
        let dismiss = q.url(&[("compare-buy-from", "")]);
        let status = match (buy.is_some(), offer.is_some(), trade.is_some(), no_profit) {
            (false, _, _, _) => {
                if is_en {
                    "Unable to load the buy market. Recheck before travelling."
                } else {
                    td_string!(locale, item_compare_unavailable)
                }
            }
            (_, false, _, _) => {
                if is_en {
                    "No buy listing for this selection."
                } else {
                    td_string!(locale, item_compare_no_listings)
                }
            }
            (_, _, false, _) => {
                if is_en {
                    "No reliable recent sales for the same quality. Profit is unknown."
                } else {
                    td_string!(locale, item_compare_no_recent_sales)
                }
            }
            (_, _, _, true) => {
                if is_en {
                    "No profit after 5% sale tax."
                } else {
                    td_string!(locale, item_compare_not_profitable)
                }
            }
            _ => {
                if is_en {
                    "Estimated profit after 5% sale tax."
                } else {
                    td_string!(locale, item_compare_profit_after_tax)
                }
            }
        };
        let trade = trade.as_ref();
        let heading = if is_en {
            "Flip check"
        } else {
            td_string!(locale, item_compare_flip_route)
        };
        let compare_cta = if is_en {
            "Compare prices"
        } else {
            td_string!(locale, item_compare_action)
        };
        let dismiss_label = td_string!(locale, cart_dismiss);
        let dismiss_aria = if is_en {
            "Dismiss flip check"
        } else {
            td_string!(locale, item_compare_dismiss)
        };
        let buy_on_label = td_string!(locale, item_compare_buy_on);
        let est_sale_label = if is_en {
            format!("Est. sale on {sell_world}")
        } else {
            format!(
                "{} · {sell_world}",
                td_string!(locale, item_compare_est_sale_price)
            )
        };
        let profit_unit_label = if is_en {
            "Profit per unit"
        } else {
            td_string!(locale, top_opportunities_profit_each)
        };
        let stack_profit_label = if is_en {
            "Stack profit"
        } else {
            td_string!(locale, profit)
        };
        let rate_unit = td_string!(locale, item_compare_sales_per_day);
        Some(markup! {
            <section id="tc-trade" aria-labelledby="tc-trade-title">
                <div class="tc-title">
                    <h2 id="tc-trade-title">(heading)" · "(world)" → "(sell_world)
                        if let Some(hq)=grade {" · "(quality_in(locale, hq))}
                    </h2>
                    <div class="tc-links">
                        <a data-topcoat-link="never" href=(format!("{history}#market-history"))>(compare_cta)</a>
                        <a data-topcoat-link="never" href=(q.nav(reverse))>"Reverse"</a>
                        <a data-topcoat-link="never" href=(dismiss) aria-label=(dismiss_aria)>(dismiss_label)</a>
                    </div>
                </div>
                if let Some(listing)=offer {
                    let stack_label = if is_en {
                        format!("Stack cost · {} units", i18n::gil_in(locale, listing.quantity))
                    } else {
                        format!(
                            "{} · {}",
                            td_string!(locale, item_compare_stack_total),
                            i18n::gil_in(locale, listing.quantity)
                        )
                    };
                    <dl class="tc-stats">
                        <div><dt><a data-topcoat-link="never" href=(q.nav(format!("/item/{world}/{id}?quality={filter}#listings")))>(buy_on_label)" "(world)" ↗︎"</a></dt><dd class="tc-gil">(i18n::gil_in(locale, listing.price_per_unit))</dd></div>
                        <div><dt>(stack_label)</dt><dd class="tc-gil">(i18n::gil_in(locale, i64::from(listing.quantity)*i64::from(listing.price_per_unit)))</dd></div>
                        if let Some(v)=trade {
                            <div><dt>(&est_sale_label)</dt><dd class="tc-gil">(i18n::gil_in(locale, v.estimated_sale_price))</dd></div>
                            <div><dt>(profit_unit_label)</dt><dd class=(if no_profit{"tc-gil tc-loss"}else{"tc-gil tc-gain"})>(i18n::gil_in(locale, v.profit_per_unit))</dd></div>
                            <div><dt>(stack_profit_label)</dt><dd class=(if no_profit{"tc-gil tc-loss"}else{"tc-gil tc-gain"})>(i18n::gil_in(locale, v.stack_profit))</dd></div>
                        }
                    </dl>
                }
                <p class="tc-dim">(status)
                    if let Some(market)=buy {
                        if offer.is_some() {" "(freshness(locale, market))"."}
                    }
                    if let Some(rate)=sell_rate {
                        if is_en { " "(format!("{rate:.1} sales/day on {sell_world}.")) }
                        else { " "(format!("{rate:.1} {rate_unit} · {sell_world}")) }
                    }
                </p>
            </section>
        })
    }
}
