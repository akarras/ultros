//! The market snapshot and section navigation use the same filtered offers
//! as the book. They also render in live fragments, without a second query.
use super::*;
use ::topcoat::{
    context::Cx,
    view::{View, component, view},
};
use ultros_api_types::{
    ActiveListing, CurrentlyShownItem,
    cheapest_listings::{CheapestListingMapKey, CheapestListingsMap},
    freshness::{FreshnessVerdict, calculate_freshness_verdict},
    item_stats::ItemStatsResponse,
    trends::ConfidenceBand,
    world_helper::{AnyResult, WorldHelper},
};
use ultros_app::{
    freshness::derive_freshness_inputs,
    i18n::{Locale, td_string},
};
use ultros_calc::verdict::CraftVerdict;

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
pub(super) fn freshness(
    locale: Locale,
    data: &CurrentlyShownItem,
    world_count: usize,
) -> (
    &'static str,
    &'static str,
    Option<chrono::DateTime<chrono::Utc>>,
) {
    let is_en = locale == Locale::en;
    let inputs = derive_freshness_inputs(
        &data.last_updated,
        &data.sales,
        world_count,
        chrono::Utc::now().naive_utc(),
    );
    let Some(latest) = data.last_updated.iter().map(|v| v.updated_at).max() else {
        return (
            "unknown",
            if is_en {
                "Last check unknown"
            } else {
                td_string!(locale, list_shop_age_unknown)
            },
            None,
        );
    };
    let (state, label) =
        match calculate_freshness_verdict(inputs.age, inputs.per_world_sales_per_day) {
            FreshnessVerdict::Fresh => (
                "fresh",
                if is_en {
                    "Checked"
                } else {
                    td_string!(locale, freshness_fresh)
                },
            ),
            FreshnessVerdict::Caution => (
                "caution",
                if is_en {
                    "Recheck prices"
                } else {
                    td_string!(locale, freshness_caution)
                },
            ),
            FreshnessVerdict::VerifyInGame => (
                "stale",
                if is_en {
                    "Stale · Verify in game"
                } else {
                    td_string!(locale, freshness_verify)
                },
            ),
            FreshnessVerdict::NoData => (
                "unknown",
                if is_en {
                    "Last check"
                } else {
                    td_string!(locale, freshness_no_data)
                },
            ),
        };
    (state, label, Some(latest.and_utc()))
}

pub(super) type Floors = std::sync::Arc<CheapestListingsMap>;

/// The cheapest offer of one quality in an area wider than the page's book.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Nearby<'a> {
    pub area: &'a str,
    pub world: i32,
    pub price: i32,
}

/// Areas around the page's market, narrowest first. Changing worlds inside a
/// data center is easy and changing data centers is not, so a reader needs
/// both answers. A saved `PRICE_ZONE` is as far as the reader wants to look.
pub(super) fn wider_areas<'a>(
    worlds: &'a WorldHelper,
    selected: AnyResult<'a>,
    price_zone: &str,
) -> Vec<&'a str> {
    let region = worlds.get_region(selected);
    let limit = worlds
        .lookup_world_by_name(price_zone)
        .and_then(|zone| zone.as_datacenter())
        .map(|dc| dc.id);
    let dc = match selected {
        AnyResult::World(world) => region
            .datacenters
            .iter()
            .find(|dc| dc.id == world.datacenter_id),
        AnyResult::Datacenter(dc) => Some(dc),
        AnyResult::Region(_) => return Vec::new(),
    };
    let mut areas = Vec::with_capacity(2);
    let limited = dc.is_some_and(|dc| limit == Some(dc.id));
    let several = region.datacenters.len() > 1;
    if let (AnyResult::World(_), Some(dc)) = (selected, dc)
        && (several || limited)
    {
        areas.push(dc.name.as_str());
    }
    let whole = match selected {
        AnyResult::World(_) => !limited,
        _ => several && !limited,
    };
    if whole {
        areas.push(region.name.as_str());
    }
    areas
}

/// The best offer of one quality in each area. When the whole region's best is
/// also the data center's, one entry says so.
pub(super) fn nearby<'a>(
    areas: &[(&'a str, Floors)],
    item_id: i32,
    hq: bool,
    exclusions: &std::collections::BTreeSet<i32>,
) -> Vec<Nearby<'a>> {
    let mut found = Vec::<Nearby>::with_capacity(areas.len());
    for (area, prices) in areas {
        let Some(offer) = prices
            .map
            .get(&CheapestListingMapKey { item_id, hq })
            .filter(|o| o.price > 0 && !exclusions.contains(&o.world_id))
        else {
            continue;
        };
        found.retain(|n| (n.world, n.price) != (offer.world_id, offer.price));
        found.push(Nearby {
            area,
            world: offer.world_id,
            price: offer.price,
        });
    }
    found
}

/// Which of them to send a buyer to, if any beats `price` on their own world.
/// Another data center has to save a good deal more than a neighbour does.
pub(super) fn better_deal<'a>(places: &[Nearby<'a>], world: i32, price: i32) -> Option<Nearby<'a>> {
    let price = i64::from(price);
    places
        .iter()
        .copied()
        .filter(|place| {
            let saved = price - i64::from(place.price);
            place.world != world && saved > 0 && (saved * 20 >= price || saved >= 1_000)
        })
        .reduce(|near, far| {
            let more = i64::from(near.price) - i64::from(far.price);
            if more >= 10_000 && more * 10 >= price {
                far
            } else {
                near
            }
        })
}

/// What sells here in a day, over the last 30 days.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Pace {
    pub sales: f64,
    pub units: f64,
}

/// `sales` is `(sold at, units)`. The page holds at most the latest 200 sales,
/// so a busy item covers fewer days than the window.
pub(super) fn pace(sales: impl Iterator<Item = (i64, i32)>, now: i64) -> Option<Pace> {
    const DAY: i64 = 86_400;
    let (mut count, mut units, mut oldest, mut older) = (0_u32, 0_i64, now, false);
    for (at, quantity) in sales {
        if at < now - 30 * DAY {
            older = true;
            continue;
        }
        count += 1;
        units += i64::from(quantity.max(1));
        oldest = oldest.min(at);
    }
    // Two sales an hour apart are not 48 a day.
    if !older && count < 3 {
        return None;
    }
    let days = if older {
        30.
    } else {
        ((now - oldest) as f64 / DAY as f64).max(1.)
    };
    Some(Pace {
        sales: f64::from(count) / days,
        units: units as f64 / days,
    })
}

impl Pace {
    /// How long the units listed now would last at this rate.
    fn supply(self, listed: i64) -> Option<i64> {
        (self.units > 0. && listed > 0).then(|| (listed as f64 / self.units).ceil() as i64)
    }
}

/// Small rates matter most here. "0.0" would read as no sales at all.
fn rate(value: f64) -> String {
    match value {
        v if v <= 0. => "0".into(),
        v if v < 0.05 => "<0.1".into(),
        v if v < 9.95 => format!("{v:.1}"),
        v => format!("{v:.0}"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ConfidenceDisplay {
    pub level: &'static str,
    pub label: String,
    pub detail: String,
    pub suspicious: bool,
}

impl ConfidenceDisplay {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn resolve(
        stats: Option<&ItemStatsResponse>,
        quality_filter: Option<bool>,
        freshness: &str,
        sales: usize,
    ) -> Self {
        Self::resolve_in(Locale::en, stats, quality_filter, freshness, sales)
    }

    pub(super) fn resolve_in(
        locale: Locale,
        stats: Option<&ItemStatsResponse>,
        quality_filter: Option<bool>,
        freshness: &str,
        sales: usize,
    ) -> Self {
        let is_en = locale == Locale::en;
        let variant = stats.and_then(|resp| match quality_filter {
            Some(hq) => resp.variant_for(hq),
            None => resp
                .variants
                .iter()
                .find(|v| !v.hq && v.confidence_band != ConfidenceBand::Unknown)
                .or_else(|| {
                    resp.variants
                        .iter()
                        .find(|v| v.confidence_band != ConfidenceBand::Unknown)
                }),
        });
        if let Some(variant) = variant.filter(|v| v.confidence_band != ConfidenceBand::Unknown) {
            let (level, band_label, help) = match variant.confidence_band {
                ConfidenceBand::High => (
                    "high",
                    td_string!(locale, confidence_high),
                    if is_en {
                        "Strong sample size, diverse buyers, very little launder noise."
                    } else {
                        td_string!(locale, confidence_band_high_help)
                    },
                ),
                ConfidenceBand::Medium => (
                    "medium",
                    td_string!(locale, confidence_medium),
                    if is_en {
                        "Usable, but treat as approximate."
                    } else {
                        td_string!(locale, confidence_band_medium_help)
                    },
                ),
                ConfidenceBand::Low => (
                    "low",
                    if is_en {
                        "Low confidence"
                    } else {
                        td_string!(locale, confidence_band_low)
                    },
                    if is_en {
                        "Thin market or noisy history — rough estimate only."
                    } else {
                        td_string!(locale, confidence_band_low_help)
                    },
                ),
                ConfidenceBand::Unusable => (
                    "unusable",
                    td_string!(locale, confidence_band_unusable),
                    if is_en {
                        "Half or more of recent sales look like currency-transfer launder."
                    } else {
                        td_string!(locale, confidence_band_unusable_help)
                    },
                ),
                ConfidenceBand::Unknown => unreachable!(),
            };
            let suspicion_pct = (variant.launder_suspicion.clamp(0.0, 1.0) * 100.0).round() as u32;
            let suspicious = variant.confidence_band == ConfidenceBand::Unusable
                || variant.launder_suspicion > 0.5;
            let cleaned = i18n::gil_in(locale, variant.cleaned_sample_size_30d);
            let label = if is_en {
                if suspicious && suspicion_pct > 0 {
                    if variant.confidence_band == ConfidenceBand::Unusable {
                        format!("{band_label} ({cleaned} cleaned · 30d · {suspicion_pct}% flagged)")
                    } else {
                        format!(
                            "{band_label} ({cleaned} cleaned · 30d · {suspicion_pct}% suspicious)"
                        )
                    }
                } else if variant.launder_suspicion >= 0.25 && suspicion_pct > 0 {
                    format!("{band_label} ({cleaned} cleaned · 30d · {suspicion_pct}% filtered)")
                } else {
                    format!("{band_label} ({cleaned} cleaned · 30d)")
                }
            } else if suspicious && suspicion_pct > 0 {
                format!("{band_label} ({cleaned} · 30d · {suspicion_pct}%)")
            } else {
                format!("{band_label} ({cleaned} · 30d)")
            };
            let detail = if is_en {
                format!(
                    "{help} Based on {cleaned} cleaned of {} sales over 30 days ({suspicion_pct}% flagged).",
                    i18n::gil_in(locale, variant.sample_size_30d),
                )
            } else {
                format!(
                    "{help} ({})",
                    td_string!(locale, confidence_band_sample_size)
                        .replace("%n%", &i18n::gil_in(locale, variant.sample_size_30d))
                )
            };
            return Self {
                level,
                label,
                detail,
                suspicious,
            };
        }
        let (level, label) = match (freshness, sales) {
            ("stale", _) => (
                "low",
                if is_en {
                    "Low confidence"
                } else {
                    td_string!(locale, confidence_band_low)
                },
            ),
            ("fresh", s) if s >= 20 => ("high", td_string!(locale, confidence_high)),
            (_, s) if s >= 5 => (
                "medium",
                if is_en {
                    "Moderate confidence"
                } else {
                    td_string!(locale, confidence_medium)
                },
            ),
            _ => (
                "low",
                if is_en {
                    "Low confidence"
                } else {
                    td_string!(locale, confidence_band_low)
                },
            ),
        };
        Self {
            level,
            label: label.to_owned(),
            detail: if is_en {
                "Estimated from recent market freshness and sales count.".to_owned()
            } else {
                td_string!(locale, confidence_band_medium_help).to_owned()
            },
            suspicious: false,
        }
    }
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
    pub item: i32,
    /// The quality the answer above judges. The tiles below compare the same.
    pub judged: bool,
    pub nearby: Vec<Nearby<'a>>,
    /// The reader's own world, when the page covers more than that.
    pub home: Option<(&'a str, i32)>,
    pub craft: Option<(i32, CraftVerdict)>,
    pub pace: Option<Pace>,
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
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let offers = &snapshot.offers;
    let filter = snapshot.filter;
    let vendor = snapshot.vendor;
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
    let no_listings_label = td_string!(locale, no_listings);
    let real_price_word = if is_en {
        "Real price"
    } else {
        td_string!(locale, real_price)
    };
    let close_label = td_string!(locale, close);
    let see_sales_cta = if is_en {
        "See recent sales →".to_owned()
    } else {
        format!("{} →", td_string!(locale, sale_history))
    };
    let no_sales_label = td_string!(locale, item_verdict_no_recent_sales);
    let units_listed_label = if is_en {
        "Units listed"
    } else {
        td_string!(locale, market_alive_units)
    };
    let judged = snapshot.judged;
    let here = offers.floors[usize::from(judged)];
    let grade = move |place: &str| {
        if snapshot.hq_available {
            format!("{} · {place}", site.quality(judged))
        } else {
            place.to_owned()
        }
    };
    let craft_note = move |verdict: CraftVerdict| match verdict {
        CraftVerdict::CraftSaves { gil, .. } => Some(td_string!(
            locale,
            craft_summary_save_gil,
            gil = site.gil(gil)
        )),
        CraftVerdict::BuyCheaper { gil, .. } => Some(td_string!(
            locale,
            craft_summary_more_gil,
            gil = site.gil(gil)
        )),
        CraftVerdict::AboutEven => Some(td_string!(locale, topcoat_craft_even).to_owned()),
        CraftVerdict::UnpricedIngredients | CraftVerdict::NoBuyPrice => None,
    };
    let craft_href = q.url(&[("view", "verdicts"), ("page", "")]);
    let supply = snapshot.pace.and_then(|pace| pace.supply(units));
    let stacks_detail = if is_en {
        format!(
            "{}{}",
            site.gil(listings as u64),
            if listings == 1 { " stack" } else { " stacks" }
        )
    } else {
        td_string!(
            locale,
            item_view_listings_count,
            count = site.gil(listings as u64)
        )
    };
    let vendor_heading = format!(
        "{} · {}",
        td_string!(locale, item_explorer_vendor),
        site.quality(false)
    );
    let find_vendors_cta = if is_en {
        "Find vendors →".to_owned()
    } else {
        format!("{} →", td_string!(locale, related_vendor_sources_title))
    };
    let unit_suffix = if is_en {
        " / unit".to_owned()
    } else {
        format!(" · {}", td_string!(locale, item_compare_per_unit))
    };
    Ok(view! {
        <dl class="tc-stats" data-market-prices="true" aria-label=(format!("Prices on {} before tax",snapshot.market))>
            for (high, floor) in [false,true].into_iter().zip(offers.floors) {
                if !high || snapshot.hq_available {
                    <div class="tc-floor" data-quality=(quality(high)) data-match=(filter.is_none_or(|f|f==high).to_string())>
                        <dt>(site.quality(high))(&unit_suffix)</dt>
                        if let Some(offer)=floor {
                            <dd class="tc-gil">
                                <a class="tc-mark-price" data-ultros-result=(if filter.is_none_or(|f|f==high){"price"}else{""})
                                    data-topcoat-link="never" href=(history::compare_listing(q,high,offer.price))
                                    title="Compare this unit price with sale history"
                                    aria-label=(format!("Chart {} gil against {} sales",site.gil(offer.price),site.quality(high)))>(site.gil(offer.price))</a>
                            </dd>
                            <dd class="tc-price-detail">(site.world(offer.world))" · ×"(site.gil(offer.quantity))</dd>
                        } else {
                            <dd>"—"</dd>
                            <dd class="tc-price-detail">(no_listings_label)</dd>
                        }
                    </div>
                }
            }
            if let Some((world,price))=snapshot.home {
                <div class="tc-nearby-price">
                    <dt>(td_string!(locale, home_world))</dt>
                    <dd class="tc-gil"><a (crate::topcoat::intent(cx, world_href(q, world, snapshot.item)))>(site.gil(price))</a></dd>
                    <dd class="tc-price-detail">(grade(world))</dd>
                </div>
            }
            for place in &snapshot.nearby {
                let world=site.world(place.world);
                // The market tabs above say "Region" too, and it fits the tile.
                let whole=site.state.world_helper.lookup_world_by_name(place.area).is_some_and(|a|a.as_region().is_some());
                let saved=here.filter(|offer|offer.world!=place.world && offer.price>place.price)
                    .map(|offer|(1.-f64::from(place.price)/f64::from(offer.price))*100.)
                    .filter(|percent|*percent>=1.);
                <div class="tc-nearby-price" data-saves=(saved.is_some().to_string())>
                    <dt title=(place.area.replace('-', " "))>(td_string!(locale, topcoat_best_in, area = if whole {td_string!(locale, region)} else {place.area}))</dt>
                    <dd class="tc-gil"><a (crate::topcoat::intent(cx, world_href(q, &world, snapshot.item)))>(site.gil(place.price))</a></dd>
                    <dd class="tc-price-detail">(grade(&world)) if let Some(percent)=saved {" "<b>(format!("−{percent:.0}%"))</b>}</dd>
                </div>
            }
            if let Some((unit,verdict))=snapshot.craft {
                <div class="tc-craft-price" data-saves=(matches!(verdict,CraftVerdict::CraftSaves{..}).to_string())>
                    <dt>(td_string!(locale, craft_for))</dt>
                    <dd class="tc-gil"><a (crate::topcoat::intent(cx, format!("{craft_href}#item-verdicts")))>(site.gil(unit))</a></dd>
                    if let Some(note)=craft_note(verdict) {<dd class="tc-price-detail">(note)</dd>}
                </div>
            }
            <div class="tc-recent-sales">
                <dt>(td_string!(locale, analyzer_col_sales_per_day))</dt>
                <dd>(snapshot.pace.map_or_else(||"—".to_owned(),|pace|rate(pace.sales)))</dd>
                <dd class="tc-price-detail">
                    if real.primary().is_some() {
                        <button type="button" class="tc-check-price" popovertarget="tc-real-prices"
                            title="Compare recent sales with the lowest listings">
                            if let Some(median)=snapshot.median {
                                (td_string!(locale, median_label))" "(site.gil(median))
                            } else {
                                (real_price_word)
                            }
                        </button>
                        <section popover="auto" id="tc-real-prices" role="dialog" aria-labelledby="tc-real-heading">
                            <div class="tc-title">
                                <h2 id="tc-real-heading">(real_price_word)" · "(snapshot.market)</h2>
                                <button class="tc-view-button" type="button" popovertarget="tc-real-prices" popovertargetaction="hide" autofocus="autofocus">(close_label)</button>
                            </div>
                            <p>"Compare the cheapest listing with an estimate from recent sales of the same quality. Prices are per unit, before tax."</p>
                            <table>
                                <thead><tr>
                                    <th scope="col">(td_string!(locale, lists_workspace_quality))</th>
                                    <th scope="col">(if is_en{"Lowest"}else{td_string!(locale, price_basis_listing_min)})</th>
                                    <th scope="col">(real_price_word)</th>
                                    <th scope="col">(if is_en{"Sales used"}else{td_string!(locale, market_stat_sales)})</th>
                                </tr></thead>
                                <tbody>
                                    for (high,estimate) in [(false,real.nq),(true,real.hq)] {
                                        if !high || snapshot.hq_available {
                                            <tr>
                                                <th scope="row">(site.quality(high))</th>
                                                <td>if let Some(offer)=offers.floors[usize::from(high)] {
                                                    <span class="tc-gil">(site.gil(offer.price))</span>
                                                } else {"—"}</td>
                                                if let Some(value)=estimate {
                                                    <td><span class="tc-gil">(site.gil(value.value))</span></td><td>(value.used)(if is_en{" of "}else{" / "})(value.total)</td>
                                                } else {
                                                    <td>"—"</td><td>"0"</td>
                                                }
                                            </tr>
                                        }
                                    }
                                </tbody>
                            </table>
                            <p>"Unusual prices can be filtered out. With too few sales for a reliable average, the estimate uses the median."</p>
                            <a class="tc-view-button" data-topcoat-link="intent" href=(format!("{}#listings",q.url(&[("view","sales"),("page","")])))>(see_sales_cta)</a>
                        </section>
                    } else {
                        (no_sales_label)
                    }
                </dd>
            </div>
            <div class="tc-available">
                <dt>(units_listed_label)</dt>
                <dd data-ultros-result=(if listings==0{"empty"}else{""})>(site.gil(units))</dd>
                <dd class="tc-price-detail">(stacks_detail) if let Some(days)=supply {" · "(td_string!(locale, topcoat_days_supply, days = site.gil(days)))}</dd>
            </div>
            if let Some(npc)=vendor {
                <div class="tc-vendor-offer" data-saves=(savings.is_some().to_string())>
                    <dt>(vendor_heading)</dt>
                    <dd class="tc-gil"><a (crate::topcoat::intent(cx, &source)) aria-label=(format!("Find vendors selling NQ for {} gil per unit",site.gil(npc)))>(site.gil(npc))</a></dd>
                    <dd class="tc-price-detail">
                        if let Some(diff)=savings {
                            if is_en { "Save "(site.gil(diff))" each" }
                            else { (td_string!(locale, item_view_savings_save))" "(site.gil(diff)) }
                        } else { (&find_vendors_cta) }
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

pub(super) fn flip_check_href(q: &Query, buy_world: &str, hq: bool) -> String {
    let quality = if hq { "hq" } else { "nq" };
    format!(
        "{}#tc-trade",
        q.url(&[
            ("compare-buy-from", buy_world),
            ("quality", quality),
            ("page", ""),
        ])
    )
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
    locale: Locale,
    sections: &Sections<'_>,
    q: &Query,
) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let active = sections.view;
    let counts = sections.counts;
    let tools = [
        ("depth", "Depth"),
        ("basket", td_string!(locale, bulk_basket_title)),
        (
            "sources",
            if is_en {
                "Sources & uses"
            } else {
                td_string!(locale, item_view_nav_sources)
            },
        ),
        ("verdicts", td_string!(locale, item_view_nav_sell_craft)),
        (
            "charts",
            if is_en {
                "Charts"
            } else {
                td_string!(locale, item_view_nav_history)
            },
        ),
        ("related", td_string!(locale, item_view_nav_related)),
    ];
    let selected = tools
        .iter()
        .find(|(key, _)| *key == active)
        .map(|(_, title)| *title);
    let nav_aria = if is_en {
        "Item sections"
    } else {
        td_string!(locale, item_view_nav_aria)
    };
    let more_label = if is_en {
        "More"
    } else {
        td_string!(locale, online_more)
    };
    let main_tabs = [
        (
            "listings",
            td_string!(locale, item_view_nav_listings),
            counts.listings,
        ),
        ("sales", td_string!(locale, market_stat_sales), counts.sales),
    ];
    Ok(view! {
        <nav id="history" data-item-section-nav="true" class="tc-tabs tc-section-tabs" aria-label=(nav_aria)>
            for (key,label,count) in main_tabs {
                <a (crate::topcoat::intent(cx, sections.href(q,key))) aria-current=((key==active).to_string())>
                    (label)<span class="tc-tab-count" data-market-count=(key)>(i18n::gil_in(locale, count as u64))</span>
                </a>
            }
            if is_en {
                <a (crate::topcoat::intent(cx, sections.href(q,"worlds"))) aria-current=((active=="worlds").to_string()) class="tc-compare-worlds"><span>"Compare "</span>"worlds"</a>
            } else {
                <a (crate::topcoat::intent(cx, sections.href(q,"worlds"))) aria-current=((active=="worlds").to_string()) class="tc-compare-worlds"><span>(td_string!(locale, item_compare_action))" "</span>(td_string!(locale, worlds))</a>
            }
            <details>
                <summary data-selected=(selected.is_some().to_string())>(selected.unwrap_or(more_label))</summary>
                <div>
                    for (key,label) in tools {
                        <a data-topcoat-link=(if matches!(key,"depth"|"sources"|"related"){"intent"}else{"never"}) href=(if key=="charts" { if active=="charts" {"#market-history".to_owned()} else {history::expand(q)} } else {sections.href(q,key)})
                            aria-current=((key==active).to_string())>
                            (label)
                            if key=="depth" {<span class="tc-tab-count" data-market-count="depth">(i18n::gil_in(locale, counts.tiers as u64))</span>}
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

    fn sample_world_helper() -> WorldHelper {
        use ultros_api_types::world::{Datacenter, Region, World, WorldData};
        WorldHelper::new(WorldData {
            regions: vec![
                Region {
                    id: 1,
                    name: "North-America".into(),
                    datacenters: vec![
                        Datacenter {
                            id: 10,
                            name: "Aether".into(),
                            region_id: 1,
                            worlds: vec![
                                World {
                                    id: 63,
                                    datacenter_id: 10,
                                    name: "Gilgamesh".into(),
                                },
                                World {
                                    id: 79,
                                    datacenter_id: 10,
                                    name: "Cactuar".into(),
                                },
                            ],
                        },
                        Datacenter {
                            id: 11,
                            name: "Primal".into(),
                            region_id: 1,
                            worlds: vec![World {
                                id: 78,
                                datacenter_id: 11,
                                name: "Behemoth".into(),
                            }],
                        },
                    ],
                },
                Region {
                    id: 2,
                    name: "Japan".into(),
                    datacenters: vec![Datacenter {
                        id: 20,
                        name: "Elemental".into(),
                        region_id: 2,
                        worlds: vec![World {
                            id: 90,
                            datacenter_id: 20,
                            name: "Aegis".into(),
                        }],
                    }],
                },
            ],
        })
    }

    fn floors(rows: &[(bool, i32, i32)]) -> Floors {
        use ultros_api_types::cheapest_listings::CheapestListingData;
        Floors::new(CheapestListingsMap {
            map: rows
                .iter()
                .map(|&(hq, price, world_id)| {
                    (
                        CheapestListingMapKey { item_id: 5057, hq },
                        CheapestListingData { price, world_id },
                    )
                })
                .collect(),
        })
    }

    #[test]
    fn a_saved_price_zone_limits_how_far_to_look() {
        let worlds = sample_world_helper();
        let place = |name| worlds.lookup_world_by_name(name).unwrap();
        let areas = |name, zone| wider_areas(&worlds, place(name), zone);
        assert_eq!(
            areas("Gilgamesh", "North-America"),
            ["Aether", "North-America"]
        );
        assert_eq!(areas("Gilgamesh", "Aether"), ["Aether"]);
        // A single world, another data center or another region is no limit.
        for zone in ["Gilgamesh", "Cactuar", "Primal", "Japan", ""] {
            assert_eq!(
                areas("Gilgamesh", zone),
                ["Aether", "North-America"],
                "{zone}"
            );
        }
        assert_eq!(areas("Aether", "North-America"), ["North-America"]);
        assert!(areas("Aether", "Aether").is_empty());
        assert!(areas("North-America", "North-America").is_empty());
    }

    // Grade 2 Gemdraught of Strength on Gilgamesh: HQ sold for 681 one world
    // over while the page called 1,444 a good time to buy, because the unwanted
    // NQ saved more gil and only one saving was kept.
    #[test]
    fn each_quality_finds_its_own_cheapest_world() {
        let none = Default::default();
        let areas = [
            ("Aether", floors(&[(false, 695, 65), (true, 681, 65)])),
            (
                "North-America",
                floors(&[(false, 695, 65), (true, 499, 91)]),
            ),
        ];
        let hq = nearby(&areas, 5057, true, &none);
        assert_eq!(
            hq.iter()
                .map(|n| (n.area, n.world, n.price))
                .collect::<Vec<_>>(),
            [("Aether", 65, 681), ("North-America", 91, 499)]
        );
        // The neighbour wins: 182 gil is not worth another data center.
        assert_eq!(better_deal(&hq, 63, 1_444).unwrap().price, 681);
        // One entry when the region has nothing better than the data center.
        let nq = nearby(&areas, 5057, false, &none);
        assert_eq!(nq.len(), 1);
        assert_eq!((nq[0].area, nq[0].price), ("North-America", 695));
        assert_eq!(better_deal(&nq, 63, 4_599).unwrap().world, 65);
        // Never a world the reader has hidden.
        let hidden = std::collections::BTreeSet::from([65]);
        assert_eq!(nearby(&areas, 5057, true, &hidden).len(), 1);
    }

    #[test]
    fn a_trip_has_to_be_worth_it() {
        let at = |world, price| Nearby {
            area: "",
            world,
            price,
        };
        // Under 5% and under 1,000 gil.
        assert_eq!(better_deal(&[at(79, 1_950)], 63, 2_000), None);
        assert_eq!(
            better_deal(&[at(79, 49_000)], 63, 50_000).unwrap().world,
            79
        );
        // Already the cheapest, or dearer.
        assert_eq!(better_deal(&[at(63, 1_000)], 63, 2_000), None);
        assert_eq!(better_deal(&[at(79, 3_000)], 63, 2_000), None);
        // A distant world needs to save much more than the one next door.
        let near = at(79, 900_000);
        assert_eq!(
            better_deal(&[near, at(91, 860_000)], 63, 1_000_000)
                .unwrap()
                .world,
            79
        );
        assert_eq!(
            better_deal(&[near, at(91, 500_000)], 63, 1_000_000)
                .unwrap()
                .world,
            91
        );
        assert_eq!(better_deal(&[], 63, 2_000), None);
    }

    #[test]
    fn the_daily_pace_covers_days_without_sales() {
        const NOW: i64 = 1_800_000_000;
        let day = 86_400;
        let of = |days: &[i64]| pace(days.iter().map(|d| (NOW - d * day, 2)), NOW);
        assert_eq!(of(&[]), None);
        // Two sales today say nothing about a normal day.
        assert_eq!(of(&[0, 0]), None);
        // Quiet for a month, after a busy autumn.
        let quiet = of(&[40, 41, 42]).unwrap();
        assert_eq!((quiet.sales, quiet.supply(50)), (0., None));
        // Three this month and older ones: the whole month counts.
        let slow = of(&[1, 2, 3, 40]).unwrap();
        assert!((slow.sales - 0.1).abs() < 1e-9);
        assert_eq!(slow.supply(2), Some(10));
        // The page only holds the latest sales of a busy item.
        assert_eq!(of(&[0, 1, 1, 2, 2]).unwrap().sales, 2.5);
        assert_eq!(
            [0., 0.01, 0.14, 7.06, 38.1].map(rate),
            ["0", "<0.1", "0.1", "7.1", "38"]
        );
        let q = Query::parse(&"/item/Gilgamesh/5057?page=2".parse().unwrap());
        assert_eq!(
            flip_check_href(&q, "Behemoth", true),
            "?compare-buy-from=Behemoth&quality=hq#tc-trade"
        );
    }

    #[test]
    fn confidence_display_uses_clickhouse_band_cleaned_samples_and_launder_indicator() {
        use ultros_api_types::item_stats::ItemStatsVariant;

        let stats = ItemStatsResponse {
            world_id: Some(63),
            item_id: 5057,
            variants: vec![
                ItemStatsVariant {
                    hq: false,
                    sample_size_30d: 140,
                    cleaned_sample_size_30d: 128,
                    vwap_30d: 500,
                    p50_30d: 490,
                    confidence_band: ConfidenceBand::High,
                    launder_suspicion: 0.08,
                },
                ItemStatsVariant {
                    hq: true,
                    sample_size_30d: 20,
                    cleaned_sample_size_30d: 3,
                    vwap_30d: 9_999_999,
                    p50_30d: 9_999_999,
                    confidence_band: ConfidenceBand::Unusable,
                    launder_suspicion: 0.85,
                },
            ],
        };

        let nq = ConfidenceDisplay::resolve(Some(&stats), Some(false), "stale", 1);
        assert_eq!(nq.level, "high");
        assert!(!nq.suspicious);
        assert!(nq.label.contains("High confidence"), "{}", nq.label);
        assert!(nq.label.contains("128 cleaned"), "{}", nq.label);

        let hq = ConfidenceDisplay::resolve(Some(&stats), Some(true), "fresh", 50);
        assert_eq!(hq.level, "unusable");
        assert!(hq.suspicious);
        assert!(hq.label.contains("Suspicious"), "{}", hq.label);
        assert!(hq.label.contains("3 cleaned"), "{}", hq.label);
        assert!(hq.label.contains("85% flagged"), "{}", hq.label);

        // Falls back cleanly when ClickHouse stats are unavailable or Unknown.
        let fallback = ConfidenceDisplay::resolve(None, None, "fresh", 25);
        assert_eq!(fallback.level, "high");
        assert_eq!(fallback.label, "High confidence");
        assert!(!fallback.suspicious);

        let unknown = ItemStatsResponse {
            world_id: Some(63),
            item_id: 5057,
            variants: vec![ItemStatsVariant {
                hq: false,
                sample_size_30d: 0,
                cleaned_sample_size_30d: 0,
                vwap_30d: 0,
                p50_30d: 0,
                confidence_band: ConfidenceBand::Unknown,
                launder_suspicion: 0.0,
            }],
        };
        let unknown_fallback = ConfidenceDisplay::resolve(Some(&unknown), None, "fresh", 8);
        assert_eq!(unknown_fallback.level, "medium");
        assert_eq!(unknown_fallback.label, "Moderate confidence");
    }
}
