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
    world::World,
    world_helper::{AnyResult, WorldHelper},
};
use ultros_app::{
    freshness::derive_freshness_inputs,
    i18n::{Locale, td_string},
};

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
) -> (&'static str, String) {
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
                "Last check unknown".into()
            } else {
                td_string!(locale, list_shop_age_unknown).to_owned()
            },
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
    (
        state,
        format!(
            "{label} · {} UTC",
            i18n::format_date_short_naive(locale, latest)
        ),
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CrossWorldSavings<'a> {
    pub zone: &'a str,
    pub world_id: i32,
    pub price: i32,
    pub saved: i32,
    pub pct: i32,
    pub hq: bool,
}

/// Resolve the comparison zone for cross-world savings on a single-world view.
/// Honors the visitor's `PRICE_ZONE` when it is a multi-world scope (datacenter
/// or region) containing `current_world`; falls back to `current_world`'s region
/// when `site_zone` is a single world, unset, or outside `current_world`'s scope.
pub(super) fn savings_zone<'a>(
    worlds: &'a WorldHelper,
    current_world: &'a World,
    site_zone: &'a str,
) -> &'a str {
    let current = AnyResult::World(current_world);
    let region = worlds.get_region(current);
    if let Some(zone) = worlds.lookup_world_by_name(site_zone)
        && current.is_in(&zone)
    {
        match zone {
            AnyResult::Region(r) => r.name.as_str(),
            AnyResult::Datacenter(d) => d.name.as_str(),
            AnyResult::World(_) => region.name.as_str(),
        }
    } else {
        region.name.as_str()
    }
}

/// Evaluate cross-world savings across NQ and HQ (or the active quality filter),
/// returning whichever quality yields the largest positive saving meeting
/// `pct >= 5 || saved >= 1000`.
pub(super) fn cross_world_savings<'a>(
    zone: &'a str,
    current_world_id: i32,
    item_id: i32,
    floors: [Option<Offer>; 2],
    quality_filter: Option<bool>,
    zone_prices: &CheapestListingsMap,
    exclusions: &std::collections::BTreeSet<i32>,
) -> Option<CrossWorldSavings<'a>> {
    let qualities: &[bool] = match quality_filter {
        Some(true) => &[true],
        Some(false) => &[false],
        None => &[false, true],
    };
    qualities
        .iter()
        .copied()
        .filter_map(|hq| {
            let local_price = floors[usize::from(hq)]?.price;
            if local_price <= 0 {
                return None;
            }
            let cheapest = zone_prices
                .map
                .get(&CheapestListingMapKey { item_id, hq })
                .filter(|c| {
                    c.price > 0
                        && c.price < local_price
                        && c.world_id != current_world_id
                        && !exclusions.contains(&c.world_id)
                })?;
            let saved = local_price - cheapest.price;
            let pct = (f64::from(saved) / f64::from(local_price) * 100.0).round() as i32;
            (pct >= 5 || saved >= 1000).then_some(CrossWorldSavings {
                zone,
                world_id: cheapest.world_id,
                price: cheapest.price,
                saved,
                pct,
                hq,
            })
        })
        .max_by_key(|saving| (saving.saved, saving.pct))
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
    let no_listings_label = td_string!(locale, no_listings);
    let lowest_stack_label = if is_en {
        "Lowest stack"
    } else {
        td_string!(locale, list_shop_lowest_label)
    };
    let median_label_text = if is_en {
        "Median / unit"
    } else {
        td_string!(locale, median_label)
    };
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
            <div class="tc-stack-min">
                <dt>(lowest_stack_label)</dt>
                if let Some(offer)=offers.stack {
                    <dd class="tc-gil"><a data-topcoat-link="intent" href=(format!("{}#listings",q.url(&[("view","listings"),("order","total"),("dir",""),("page","")])))
                        aria-label=(format!("See lowest stack totals, from {} gil before tax",site.gil(offer.total())))>(site.gil(offer.total()))</a></dd>
                    <dd class="tc-price-detail">(site.world(offer.world))" · "(site.gil(offer.quantity))" "(site.quality(offer.high))</dd>
                } else {
                    <dd>"—"</dd>
                    <dd class="tc-price-detail">(no_listings_label)</dd>
                }
            </div>
            <div class="tc-recent-sales">
                <dt>(median_label_text)</dt>
                <dd class=(if snapshot.median.is_some(){"tc-gil"}else{""})>(amount_in(locale, snapshot.median))</dd>
                <dd class="tc-price-detail">
                    if real.primary().is_some() {
                        <button type="button" class="tc-check-price" popovertarget="tc-real-prices"
                            title="Compare recent sales with the lowest listings">
                            if sales==0 {
                                if is_en {"Real price by quality"} else {(real_price_word)}
                            } else if is_en {
                                "Real price · "(sales)(if sales==1{" sale"}else{" sales"})
                            } else {
                                (real_price_word)" · "(td_string!(locale, vendor_resale_n_sales, count = sales))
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
                <dd class="tc-price-detail">(stacks_detail)</dd>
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

    #[test]
    fn cross_world_savings_evaluates_both_nq_and_hq_and_honors_region_scope() {
        use std::collections::{BTreeSet, HashMap};
        use ultros_api_types::cheapest_listings::CheapestListingData;

        let worlds = sample_world_helper();
        let gilgamesh = worlds
            .lookup_world_by_name("Gilgamesh")
            .unwrap()
            .as_world()
            .unwrap();

        // PRICE_ZONE honored when it's a multi-world scope containing current world;
        // falls back to current world's region for single worlds or unrelated zones.
        assert_eq!(
            savings_zone(&worlds, gilgamesh, "North-America"),
            "North-America"
        );
        assert_eq!(savings_zone(&worlds, gilgamesh, "Aether"), "Aether");
        assert_eq!(
            savings_zone(&worlds, gilgamesh, "Gilgamesh"),
            "North-America"
        );
        assert_eq!(savings_zone(&worlds, gilgamesh, "Cactuar"), "North-America");
        assert_eq!(savings_zone(&worlds, gilgamesh, "Primal"), "North-America");
        assert_eq!(savings_zone(&worlds, gilgamesh, "Japan"), "North-America");

        let floors = [
            Some(Offer {
                world: 63,
                price: 2_000,
                quantity: 10,
                high: false,
            }),
            Some(Offer {
                world: 63,
                price: 20_000,
                quantity: 5,
                high: true,
            }),
        ];
        let prices = CheapestListingsMap {
            map: HashMap::from([
                (
                    CheapestListingMapKey {
                        item_id: 5057,
                        hq: false,
                    },
                    CheapestListingData {
                        price: 1_800, // saves 200 (10%) on Cactuar
                        world_id: 79,
                    },
                ),
                (
                    CheapestListingMapKey {
                        item_id: 5057,
                        hq: true,
                    },
                    CheapestListingData {
                        price: 15_000, // saves 5,000 (25%) on Behemoth (other DC in region)
                        world_id: 78,
                    },
                ),
            ]),
        };
        let empty = BTreeSet::new();

        // Unfiltered view evaluates BOTH NQ and HQ and picks HQ's larger 5,000 gil saving.
        let best = cross_world_savings("North-America", 63, 5057, floors, None, &prices, &empty)
            .expect("should pick larger HQ saving");
        assert_eq!(
            best,
            CrossWorldSavings {
                zone: "North-America",
                world_id: 78,
                price: 15_000,
                saved: 5_000,
                pct: 25,
                hq: true,
            }
        );

        // NQ filter restricts evaluation to NQ only.
        let nq_only = cross_world_savings(
            "North-America",
            63,
            5057,
            floors,
            Some(false),
            &prices,
            &empty,
        )
        .expect("should pick NQ saving");
        assert!(!nq_only.hq);
        assert_eq!(nq_only.world_id, 79);
        assert_eq!(nq_only.saved, 200);
        assert_eq!(nq_only.pct, 10);

        // Excluded worlds are not recommended.
        let excluded_behemoth = BTreeSet::from([78]);
        let fallback = cross_world_savings(
            "North-America",
            63,
            5057,
            floors,
            None,
            &prices,
            &excluded_behemoth,
        )
        .expect("should fall back to non-excluded NQ saving");
        assert!(!fallback.hq);
        assert_eq!(fallback.world_id, 79);

        // Threshold requires pct >= 5 || saved >= 1000.
        let tiny_prices = CheapestListingsMap {
            map: HashMap::from([(
                CheapestListingMapKey {
                    item_id: 5057,
                    hq: false,
                },
                CheapestListingData {
                    price: 1_950, // saves 50 (2.5%) — below both thresholds
                    world_id: 79,
                },
            )]),
        };
        assert_eq!(
            cross_world_savings(
                "North-America",
                63,
                5057,
                floors,
                None,
                &tiny_prices,
                &empty
            ),
            None
        );

        // Large absolute saving (>= 1000) qualifies even when pct < 5%.
        let big_abs_floors = [
            Some(Offer {
                world: 63,
                price: 50_000,
                quantity: 1,
                high: false,
            }),
            None,
        ];
        let big_abs_prices = CheapestListingsMap {
            map: HashMap::from([(
                CheapestListingMapKey {
                    item_id: 5057,
                    hq: false,
                },
                CheapestListingData {
                    price: 49_000, // saves 1,000 (2%)
                    world_id: 79,
                },
            )]),
        };
        let big_abs = cross_world_savings(
            "North-America",
            63,
            5057,
            big_abs_floors,
            None,
            &big_abs_prices,
            &empty,
        )
        .expect("1000 gil saving meets absolute threshold");
        assert_eq!(big_abs.saved, 1_000);
        assert_eq!(big_abs.pct, 2);

        // Inline Flip Check link includes compare-buy-from, quality, and #tc-trade anchor.
        let q = Query::parse(&"/item/Gilgamesh/5057?page=2".parse().unwrap());
        let flip = flip_check_href(&q, "Behemoth", true);
        assert_eq!(flip, "?compare-buy-from=Behemoth&quality=hq#tc-trade");
        let flip_nq = flip_check_href(&q, "Cactuar", false);
        assert_eq!(flip_nq, "?compare-buy-from=Cactuar&quality=nq#tc-trade");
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
