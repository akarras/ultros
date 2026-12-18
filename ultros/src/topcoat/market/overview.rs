//! The market snapshot and section navigation use the same filtered offers
//! as the book. They also render in live fragments, without a second query.
use super::*;
use ::topcoat::{
    context::Cx,
    view::{View, component, view},
};
use ultros_api_types::{
    ActiveListing, CurrentlyShownItem,
    freshness::{FreshnessVerdict, calculate_freshness_verdict},
};
use ultros_app::freshness::derive_freshness_inputs;

#[derive(Clone, Copy)]
pub(super) struct Offer {
    pub world: i32,
    pub price: i32,
    pub quantity: i32,
    pub high: bool,
}

impl Offer {
    fn total(self) -> i64 {
        i64::from(self.price) * i64::from(self.quantity)
    }
}

#[derive(Default)]
pub(super) struct Offers {
    // Show both unit prices even when the book is filtered. Only the
    // matching quality can contribute to the whole-stack recommendation.
    pub floors: [Option<Offer>; 2],
    pub stack: Option<Offer>,
}

impl Offers {
    pub(super) fn from_listings<'a>(
        rows: impl Iterator<Item = &'a ActiveListing>,
        filter: Option<bool>,
    ) -> Self {
        let mut best = Self::default();
        for row in rows.filter(|r| r.quantity > 0 && r.price_per_unit > 0) {
            let offer = Offer {
                world: row.world_id,
                price: row.price_per_unit,
                quantity: row.quantity,
                high: row.hq,
            };
            let unit = &mut best.floors[usize::from(offer.high)];
            let price_key = |r: Offer| (r.price, r.quantity, r.world);
            if unit.is_none_or(|old| price_key(offer) < price_key(old)) {
                *unit = Some(offer);
            }
            let cost_key = |r: Offer| (r.total(), r.price, r.world, r.high);
            if filter.is_none_or(|hq| hq == offer.high)
                && best.stack.is_none_or(|old| cost_key(offer) < cost_key(old))
            {
                best.stack = Some(offer);
            }
        }
        best
    }
}

/// Compare against the market's last ingest, never the timestamp of the
/// latest offer. A newly relisted stack can be on a very stale board.
pub(super) fn freshness(data: &CurrentlyShownItem, world_count: usize) -> (&'static str, String) {
    let inputs = derive_freshness_inputs(
        &data.last_updated,
        &data.sales,
        world_count,
        chrono::Utc::now().naive_utc(),
    );
    let Some(latest) = data.last_updated.iter().map(|v| v.updated_at).max() else {
        return ("unknown", "Last check unknown".into());
    };
    let (state, label) =
        match calculate_freshness_verdict(inputs.age, inputs.per_world_sales_per_day) {
            FreshnessVerdict::Fresh => ("fresh", "Checked"),
            FreshnessVerdict::Caution => ("caution", "Recheck prices"),
            FreshnessVerdict::VerifyInGame => ("stale", "Stale · Verify in game"),
            FreshnessVerdict::NoData => ("unknown", "Last check"),
        };
    (
        state,
        format!("{label} · {} UTC", latest.format("%b %d %H:%M")),
    )
}

pub(super) struct Snapshot<'a> {
    pub offers: Offers,
    pub estimates: ultros_calc::analysis::RealPriceBreakdown,
    pub hq_available: bool,
    pub filter: Option<bool>,
    pub median: Option<i32>,
    pub counts: Counts,
    pub units: i64,
    pub vendor: Option<i32>,
    pub market: &'a str,
}

#[derive(Clone, Copy)]
pub(super) struct Counts {
    pub listings: usize,
    pub sales: usize,
    pub tiers: usize,
}

#[component]
pub(super) async fn item_prices(
    cx: &Cx,
    snapshot: &Snapshot<'_>,
    site: &Site<'_>,
    q: &Query,
) -> ::topcoat::Result<impl View> {
    let offers = &snapshot.offers;
    let filter = snapshot.filter;
    let vendor = snapshot.vendor;
    let sales = snapshot.counts.sales;
    let real = snapshot.estimates;
    let units = snapshot.units;
    let listings = snapshot.counts.listings;
    let source = format!(
        "{}#tc-vendors",
        q.url(&[("view", "sources"), ("page", ""), ("vendor-page", "")])
    );
    let savings = if filter == Some(true) {
        None
    } else {
        offers.floors[0]
            .zip(vendor)
            .and_then(|(offer, npc)| (offer.price > npc).then_some(offer.price - npc))
    };
    Ok(view! {
        <dl class="tc-stats" data-market-prices="true" aria-label=(format!("Prices on {} before tax",snapshot.market))>
            for (high, floor) in [false,true].into_iter().zip(offers.floors) {
                if !high || snapshot.hq_available {
                    <div class="tc-floor" data-quality=(quality(high)) data-match=(filter.is_none_or(|f|f==high).to_string())>
                        <dt>(quality(high))" / unit"</dt>
                        if let Some(offer)=floor {
                            <dd class="tc-gil">
                                <a class="tc-mark-price" data-ultros-result=(if filter.is_none_or(|f|f==high){"price"}else{""})
                                    data-topcoat-link="never" href=(history::compare_listing(q,high,offer.price))
                                    title="Compare this unit price with sale history"
                                    aria-label=(format!("Chart {} gil against {} sales",gil(offer.price),quality(high)))>(gil(offer.price))</a>
                            </dd>
                            <dd class="tc-price-detail">(site.world(offer.world))" · ×"(gil(offer.quantity))</dd>
                        } else {
                            <dd>"—"</dd>
                            <dd class="tc-price-detail">"No listings"</dd>
                        }
                    </div>
                }
            }
            <div class="tc-stack-min">
                <dt>"Lowest stack"</dt>
                if let Some(offer)=offers.stack {
                    <dd class="tc-gil"><a data-topcoat-link="intent" href=(format!("{}#listings",q.url(&[("view","listings"),("order","total"),("page","")])))
                        aria-label=(format!("See lowest stack totals, from {} gil before tax",gil(offer.total())))>(gil(offer.total()))</a></dd>
                    <dd class="tc-price-detail">(site.world(offer.world))" · "(gil(offer.quantity))" "(quality(offer.high))</dd>
                } else {
                    <dd>"—"</dd>
                    <dd class="tc-price-detail">"No listings"</dd>
                }
            </div>
            <div class="tc-recent-sales">
                <dt>"Median / unit"</dt>
                <dd class=(if snapshot.median.is_some(){"tc-gil"}else{""})>(amount(snapshot.median))</dd>
                <dd class="tc-price-detail">
                    if real.primary().is_some() {
                        <button type="button" class="tc-check-price" popovertarget="tc-real-prices"
                            title="Compare recent sales with the lowest listings">
                            if sales==0 {"Real price by quality"}else{"Real price · "(sales)(if sales==1{" sale"}else{" sales"})}
                        </button>
                        <section popover="auto" id="tc-real-prices" role="dialog" aria-labelledby="tc-real-heading">
                            <div class="tc-title">
                                <h2 id="tc-real-heading">"Real price · "(snapshot.market)</h2>
                                <button class="tc-view-button" type="button" popovertarget="tc-real-prices" popovertargetaction="hide" autofocus="autofocus">"Close"</button>
                            </div>
                            <p>"Compare the cheapest listing with an estimate from recent sales of the same quality. Prices are per unit, before tax."</p>
                            <table>
                                <thead><tr><th scope="col">"Quality"</th><th scope="col">"Lowest"</th><th scope="col">"Real price"</th><th scope="col">"Sales used"</th></tr></thead>
                                <tbody>
                                    for (high,estimate) in [(false,real.nq),(true,real.hq)] {
                                        if !high || snapshot.hq_available {
                                            <tr>
                                                <th scope="row">(quality(high))</th>
                                                <td>if let Some(offer)=offers.floors[usize::from(high)] {
                                                    <span class="tc-gil">(gil(offer.price))</span>
                                                } else {"—"}</td>
                                                if let Some(value)=estimate {
                                                    <td><span class="tc-gil">(gil(value.value))</span></td><td>(value.used)" of "(value.total)</td>
                                                } else {
                                                    <td>"—"</td><td>"0"</td>
                                                }
                                            </tr>
                                        }
                                    }
                                </tbody>
                            </table>
                            <p>"Unusual prices can be filtered out. With too few sales for a reliable average, the estimate uses the median."</p>
                            <a class="tc-view-button" data-topcoat-link="intent" href=(format!("{}#listings",q.url(&[("view","sales"),("page","")])))>"See recent sales →"</a>
                        </section>
                    } else {
                        "No recent sales"
                    }
                </dd>
            </div>
            <div class="tc-available">
                <dt>"Units listed"</dt>
                <dd data-ultros-result=(if listings==0{"empty"}else{""})>(gil(units))</dd>
                <dd class="tc-price-detail">(gil(listings as u64))(if listings==1{" stack"}else{" stacks"})</dd>
            </div>
            if let Some(npc)=vendor {
                <div class="tc-vendor-offer" data-saves=(savings.is_some().to_string())>
                    <dt>"Vendor · NQ"</dt>
                    <dd class="tc-gil"><a (crate::topcoat::intent(cx, &source)) aria-label=(format!("Find vendors selling NQ for {} gil per unit",gil(npc)))>(gil(npc))</a></dd>
                    <dd class="tc-price-detail">
                        if let Some(diff)=savings {"Save "(gil(diff))" each"}else{"Find vendors →"}
                    </dd>
                </div>
            }
        </dl>
    })
}

/// A comparison can temporarily widen a world or DC to its region. Keep
/// the originating market in the path, and the compared area in ?market=.
/// Each tab and its count describe that same area. Only the explicit
/// return link restores the original book and any Flip Finder check.
#[derive(Clone, Copy)]
pub(super) struct Sections<'a> {
    pub id: i32,
    pub market: &'a str,
    pub origin: &'a str,
    pub region: &'a str,
    pub view: &'a str,
    pub counts: Counts,
}

impl Sections<'_> {
    pub(super) fn back(&self, q: &Query) -> String {
        format!(
            "/item/{}/{}{}#listings",
            self.origin,
            self.id,
            q.url(&[("view", "listings"), ("page", ""), ("market", "")])
        )
    }

    pub(super) fn href(&self, q: &Query, view: &str) -> String {
        if view == "worlds" {
            let area = if self.view == "worlds" {
                self.market
            } else {
                self.region
            };
            return format!(
                "/item/{}/{}{}#listings",
                self.origin,
                self.id,
                q.url(&[("view", view), ("page", ""), ("market", area)])
            );
        }
        let (view, anchor) = if view == "related" {
            ("sources", "related")
        } else {
            (view, "listings")
        };
        format!("{}#{anchor}", q.url(&[("view", view), ("page", "")]))
    }
}

pub(super) fn world_href(q: &Query, world: &str, id: i32) -> String {
    format!(
        "/item/{world}/{id}{}#listings",
        q.url(&[
            ("view", "listings"),
            ("market", ""),
            ("page", ""),
            ("compare-buy-from", "")
        ])
    )
}

#[component]
pub(super) async fn item_sections(
    cx: &Cx,
    sections: &Sections<'_>,
    q: &Query,
) -> ::topcoat::Result<impl View> {
    let active = sections.view;
    let counts = sections.counts;
    let tools = [
        ("depth", "Depth"),
        ("basket", "Bulk basket"),
        ("sources", "Sources & uses"),
        ("verdicts", "Sell & craft"),
        ("charts", "Charts"),
        ("related", "Related"),
    ];
    let selected = tools
        .iter()
        .find(|(key, _)| *key == active)
        .map(|(_, title)| *title);
    Ok(view! {
        <nav id="history" data-item-section-nav="true" class="tc-tabs tc-section-tabs" aria-label="Item sections">
            for (key,label,count) in [("listings","Listings",counts.listings),("sales","Sales",counts.sales)] {
                <a (crate::topcoat::intent(cx, sections.href(q,key))) aria-current=((key==active).to_string())>
                    (label)<span class="tc-tab-count" data-market-count=(key)>(gil(count as u64))</span>
                </a>
            }
            <a (crate::topcoat::intent(cx, sections.href(q,"worlds"))) aria-current=((active=="worlds").to_string()) class="tc-compare-worlds"><span>"Compare "</span>"worlds"</a>
            <details>
                <summary data-selected=(selected.is_some().to_string())>(selected.unwrap_or("More"))</summary>
                <div>
                    for (key,label) in tools {
                        <a data-topcoat-link=(if matches!(key,"depth"|"sources"|"related"){"intent"}else{"never"}) href=(if key=="charts" { if active=="charts" {"#market-history".to_owned()} else {history::expand(q)} } else {sections.href(q,key)})
                            aria-current=((key==active).to_string())>
                            (label)
                            if key=="depth" {<span class="tc-tab-count" data-market-count="depth">(gil(counts.tiers as u64))</span>}
                        </a>
                    }
                </div>
            </details>
        </nav>
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(price: i32, quantity: i32, world: i32, high: bool) -> ActiveListing {
        ActiveListing {
            price_per_unit: price,
            quantity,
            world_id: world,
            hq: high,
            id: 0,
            item_id: 5057,
            retainer_id: 0,
            timestamp: Default::default(),
        }
    }

    #[test]
    fn cheapest_stack_must_be_purchasable_in_the_selected_quality() {
        let rows = [
            listing(100, 99, 54, false),
            listing(100, 2, 63, false),
            listing(120, 1, 73, true),
            listing(400, 0, 73, true),
            listing(0, 1, 70, false),
        ];
        let both = Offers::from_listings(rows.iter(), None);
        let nq = Offers::from_listings(rows.iter(), Some(false));
        assert_eq!(both.floors[0].unwrap().world, 63);
        assert_eq!(both.stack.unwrap().total(), 120);
        assert_eq!(nq.stack.unwrap().total(), 200);
        assert_eq!(nq.floors[1].unwrap().price, 120);
        assert!(
            Offers::from_listings(rows[..2].iter(), Some(true))
                .stack
                .is_none()
        );
        assert_eq!(
            Offers::from_listings([listing(i32::MAX, 999, 63, false)].iter(), None)
                .stack
                .unwrap()
                .total(),
            i64::from(i32::MAX) * 999
        );
    }

    #[test]
    fn comparison_has_a_return_path_even_after_a_market_override() {
        let mut query = Query::default();
        for (key, value) in [
            ("market", "Aether"),
            ("quality", "hq"),
            ("order", "total"),
            ("exclude-worlds", "63,79"),
            ("page", "2"),
            ("period", "7"),
        ] {
            query.0.insert(key.into(), value.into());
        }
        let mut page = Sections {
            id: 5057,
            market: "Aether",
            origin: "Aether",
            region: "North-America",
            view: "listings",
            counts: Counts {
                listings: 0,
                sales: 0,
                tiers: 0,
            },
        };
        let comparison = page.href(&query, "worlds");
        assert!(comparison.starts_with("/item/Aether/5057?"));
        assert!(comparison.contains("market=North-America"));
        page.view = "worlds";
        page.market = "North-America";
        query.0.insert("market".into(), "North-America".into());
        for view in ["listings", "sales", "basket", "verdicts", "sources"] {
            assert!(page.href(&query, view).contains("market=North-America"));
        }
        for link in [page.back(&query), world_href(&query, "Faerie", 5057)] {
            for value in [
                "quality=hq",
                "order=total",
                "exclude-worlds=63%2C79",
                "period=7",
                "view=listings",
            ] {
                assert!(link.contains(value), "{link}");
            }
            assert!(
                !link.contains("market=") && !link.contains("page="),
                "{link}"
            );
        }
    }
}
