//! A Flip Finder deep link verifies the actual stack on the buy world.
//! Chart medians are separate and never used to quote a trade.
use super::*;
use ultros_api_types::{
    CurrentlyShownItem,
    freshness::{FreshnessVerdict, calculate_freshness_verdict},
};
use ultros_app::{FlipSaleEstimates, cheapest_buy, freshness::derive_freshness_inputs};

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
    q: &'a Query,
    id: i32,
    quality_filter: Option<bool>,
    estimates: FlipSaleEstimates,
    sell_rate: Option<f32>,
    sell_world: &'a str,
}

fn freshness(data: &CurrentlyShownItem) -> &'static str {
    let inputs = derive_freshness_inputs(
        &data.last_updated,
        &data.sales,
        1,
        chrono::Utc::now().naive_utc(),
    );
    match calculate_freshness_verdict(inputs.age, inputs.per_world_sales_per_day) {
        FreshnessVerdict::Fresh => "Recent buy listings",
        FreshnessVerdict::Caution => "Buy listings may have changed",
        FreshnessVerdict::VerifyInGame => "Stale buy listings · Verify in game",
        FreshnessVerdict::NoData => "Buy listing age unknown · Verify in game",
    }
}

impl Check<'_> {
    async fn render(&self, buy: Option<&CurrentlyShownItem>) -> Option<String> {
        let Self {
            q,
            id,
            quality_filter,
            estimates,
            sell_rate,
            sell_world,
        } = *self;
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
            (false, _, _, _) => "Unable to load the buy market. Recheck before travelling.",
            (_, false, _, _) => "No buy listing for this selection.",
            (_, _, false, _) => "No reliable recent sales for the same quality. Profit is unknown.",
            (_, _, _, true) => "No profit after 5% sale tax.",
            _ => "Estimated profit after 5% sale tax.",
        };
        let trade = trade.as_ref();
        Some(markup! {
            <section id="tc-trade" aria-labelledby="tc-trade-title">
                <div class="tc-title">
                    <h2 id="tc-trade-title">"Flip check · "(world)" → "(sell_world)
                        if let Some(hq)=grade {" · "(quality(hq))}
                    </h2>
                    <div class="tc-links">
                        <a data-topcoat-link="never" href=(format!("{history}#market-history"))>"Compare prices"</a>
                        <a data-topcoat-link="never" href=(reverse)>"Reverse"</a>
                        <a data-topcoat-link="never" href=(dismiss) aria-label="Dismiss flip check">"Dismiss"</a>
                    </div>
                </div>
                if let Some(listing)=offer {
                    <dl class="tc-stats">
                        <div><dt><a data-topcoat-link="never" href=(format!("/item/{world}/{id}?quality={filter}#listings"))>"Buy on "(world)" ↗︎"</a></dt><dd class="tc-gil">(gil(listing.price_per_unit))</dd></div>
                        <div><dt>"Stack cost · "(gil(listing.quantity))" units"</dt><dd class="tc-gil">(gil(i64::from(listing.quantity)*i64::from(listing.price_per_unit)))</dd></div>
                        if let Some(v)=trade {
                            <div><dt>"Est. sale on "(sell_world)</dt><dd class="tc-gil">(gil(v.estimated_sale_price))</dd></div>
                            <div><dt>"Profit per unit"</dt><dd class=(if no_profit{"tc-gil tc-loss"}else{"tc-gil tc-gain"})>(gil(v.profit_per_unit))</dd></div>
                            <div><dt>"Stack profit"</dt><dd class=(if no_profit{"tc-gil tc-loss"}else{"tc-gil tc-gain"})>(gil(v.stack_profit))</dd></div>
                        }
                    </dl>
                }
                <p class="tc-dim">(status)
                    if let Some(market)=buy {
                        if offer.is_some() {" "(freshness(market))"."}
                    }
                    if let Some(rate)=sell_rate { " "(format!("{rate:.1} sales/day on {sell_world}.")) }
                </p>
            </section>
        })
    }
}
