//! Equipment browser for a class or job, backed by the same grouping as the
//! full grid. Marketable sets are cached; toggling non-marketable items also
//! surfaces untradeable sets and standalone pieces without leaving Topcoat.
use super::*;
use crate::web::agent::{prices_for_items, vendor_price_map};
use std::collections::HashSet;
use ultros_app::{
    GroupableItem, JobSetGroup,
    i18n::{Locale, td_string},
};
use xiv_gen::Item;
pub(super) mod sets;

const SETS_PER_PAGE: usize = 25;
const ITEMS_PER_PAGE: usize = 40;

pub(super) fn resolve_job(data: &'static xiv_gen::Data, raw: &str) -> Option<String> {
    ultros_app::resolve_jobset_param(data, raw)
        .or_else(|| ultros_app::resolve_jobset_param(xiv_gen_db::data(), raw))
}

pub(super) fn job_display_label(
    locale: Locale,
    data: &'static xiv_gen::Data,
    canonical_abbr: &str,
) -> String {
    if locale == Locale::en {
        return canonical_abbr.to_owned();
    }
    let english = xiv_gen_db::data();
    english
        .class_jobs
        .iter()
        .find(|(_, job)| job.abbreviation.eq_ignore_ascii_case(canonical_abbr))
        .and_then(|(id, _)| data.class_jobs.get(id))
        .map(|job| {
            if !job.abbreviation.trim().is_empty() {
                job.abbreviation.as_str()
            } else if !job.name.trim().is_empty() {
                job.name.as_str()
            } else {
                canonical_abbr
            }
        })
        .unwrap_or(canonical_abbr)
        .to_owned()
}

fn resolve_market<'a>(q: &'a Query, zone: &'a str) -> &'a str {
    match (q.get("market").trim(), q.get("world").trim()) {
        ("", "") => zone,
        ("", world) => world,
        (market, _) => market,
    }
}

fn include_non_market(q: &Query) -> bool {
    matches!(q.get("show-non-market").trim(), "true" | "1")
}

fn job_catalog(
    data: &'static xiv_gen::Data,
    abbr: &str,
    show_non_market: bool,
) -> (Vec<JobSetGroup>, Vec<&'static Item>) {
    let market_only = !show_non_market;
    let job_items = ultros_app::collect_job_items_sorted(data, abbr, market_only);
    let groups = if market_only {
        ultros_app::marketable_job_sets(data, abbr)
            .map(|(_, groups)| groups)
            .unwrap_or_default()
    } else {
        let projections: Vec<GroupableItem> = job_items
            .iter()
            .filter(|(_, item)| item.level_item > 0)
            .map(|(id, item)| GroupableItem {
                id: **id,
                name: item.name.clone(),
                ilvl: item.level_item,
                level_equip: item.level_equip,
            })
            .collect();
        ultros_app::group_into_sets(projections).0
    };
    let in_a_group: HashSet<i32> = groups
        .iter()
        .flat_map(|g| g.items.iter().map(|i| i.id.0))
        .collect();
    let mut ungrouped: Vec<&'static Item> = job_items
        .into_iter()
        .filter(|(id, _)| !in_a_group.contains(&id.0))
        .map(|(_, item)| item)
        .collect();
    ungrouped.sort_by(|a, b| {
        b.level_item
            .cmp(&a.level_item)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.key_id.0.cmp(&b.key_id.0))
    });
    (groups, ungrouped)
}

struct SetRow<'a> {
    group: &'a JobSetGroup,
    has_detail: bool,
    has_marketable: bool,
    best_price: String,
    hq_price: String,
}

struct ItemRow {
    item: &'static Item,
    category: &'static str,
    marketable: bool,
    nq: Option<i32>,
    hq: Option<i32>,
    vendor: Option<u32>,
}

pub(super) async fn gear(
    site: &Site<'_>,
    user: Option<&UserData>,
    job: &str,
    level: Option<&str>,
    zone: &str,
) -> Option<Page> {
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let q = &site.query;
    let data = site.data;
    let english = xiv_gen_db::data();
    let scope = site
        .state
        .world_helper
        .lookup_world_by_name(resolve_market(q, zone))?;
    let name = scope.get_name();
    let abbr = resolve_job(data, job)?;
    let abbr = abbr.as_str();
    if let Some(raw) = level {
        let ilvl = raw.parse::<i32>().ok()?;
        let group = ultros_app::marketable_job_sets(data, abbr)
            .and_then(|(_, groups)| groups.into_iter().find(|g| g.ilvl == ilvl))
            .or_else(|| {
                ultros_app::marketable_job_sets(english, abbr)
                    .and_then(|(_, groups)| groups.into_iter().find(|g| g.ilvl == ilvl))
            })?;
        return sets::detail(site, user, abbr, group, name).await;
    }
    let display_job = job_display_label(locale, data, abbr);
    let display_job = display_job.as_str();
    let show_non_market = include_non_market(q);
    let (groups, ungrouped) = job_catalog(data, abbr, show_non_market);
    let marketable_ilvls: HashSet<i32> = if show_non_market {
        ultros_app::marketable_job_sets(data, abbr)
            .map(|(_, sets)| sets.into_iter().map(|g| g.ilvl).collect())
            .unwrap_or_default()
    } else {
        HashSet::new()
    };
    let set_count = groups.len();
    let page_no = q.page(set_count, SETS_PER_PAGE);
    let visible_sets = if set_count == 0 {
        &[][..]
    } else {
        let start = (page_no - 1) * SETS_PER_PAGE;
        let end = (page_no * SETS_PER_PAGE).min(set_count);
        &groups[start..end]
    };
    let ungrouped_count = ungrouped.len();
    let items_page = q.page_for("items-page", ungrouped_count, ITEMS_PER_PAGE);
    let visible_items = if ungrouped_count == 0 {
        &[][..]
    } else {
        let start = (items_page - 1) * ITEMS_PER_PAGE;
        let end = (items_page * ITEMS_PER_PAGE).min(ungrouped_count);
        &ungrouped[start..end]
    };
    let mut price_ids: Vec<i32> = visible_sets
        .iter()
        .flat_map(|g| {
            g.items.iter().filter_map(|piece| {
                (!show_non_market
                    || data
                        .items
                        .get(&piece.id)
                        .or_else(|| english.items.get(&piece.id))
                        .is_some_and(|i| i.item_search_category > 0))
                .then_some(piece.id.0)
            })
        })
        .chain(
            visible_items
                .iter()
                .filter(|item| item.item_search_category > 0)
                .map(|item| item.key_id.0),
        )
        .collect();
    price_ids.sort_unstable();
    price_ids.dedup();
    let (prices, prices_unavailable) = if price_ids.is_empty() {
        (None, false)
    } else {
        let fetched = prices_for_items(site.state, name, price_ids).await.ok();
        let unavailable = fetched.is_none();
        (fetched, unavailable)
    };
    let prices = prices.as_ref();
    let per_item = |id: i32, hq: bool| {
        let choices = prices?.find_matching_listings(id);
        if hq {
            choices.hq
        } else {
            choices.chosen(false)
        }
    };
    let total = |ids: &[i32], hq: bool| {
        let (mut count, mut sum) = (0usize, 0i64);
        for &id in ids {
            if let Some(listing) = per_item(id, hq) {
                count += 1;
                sum += i64::from(listing.price);
            }
        }
        if count == 0 {
            "—".to_owned()
        } else if count == ids.len() {
            site.gil(sum)
        } else {
            format!("{} ({count}/{})", site.gil(sum), ids.len())
        }
    };
    let set_rows: Vec<SetRow<'_>> = visible_sets
        .iter()
        .map(|group| {
            let has_marketable = !show_non_market
                || group.items.iter().any(|piece| {
                    data.items
                        .get(&piece.id)
                        .or_else(|| english.items.get(&piece.id))
                        .is_some_and(|i| i.item_search_category > 0)
                });
            let has_detail =
                !show_non_market || (has_marketable && marketable_ilvls.contains(&group.ilvl));
            let (best_price, hq_price) = if has_marketable {
                let ids: Vec<i32> = group.items.iter().map(|i| i.id.0).collect();
                (total(&ids, false), total(&ids, true))
            } else {
                ("—".to_owned(), "—".to_owned())
            };
            SetRow {
                group,
                has_detail,
                has_marketable,
                best_price,
                hq_price,
            }
        })
        .collect();
    let other_cat = if is_en {
        "Other"
    } else {
        td_string!(locale, market_heat_cat_other)
    };
    let vendors = vendor_price_map();
    let item_rows: Vec<ItemRow> = visible_items
        .iter()
        .map(|&item| {
            let id = item.key_id.0;
            let marketable = item.item_search_category > 0;
            let summary = marketable
                .then(|| prices.map(|map| map.find_matching_listings(id)))
                .flatten();
            let nq = summary.as_ref().and_then(|s| s.lq).map(|l| l.price);
            let hq = (marketable && item.can_be_hq)
                .then(|| summary.as_ref().and_then(|s| s.hq).map(|l| l.price))
                .flatten();
            let vendor = vendors.get(&id).and_then(|&v| u32::try_from(v).ok());
            ItemRow {
                item,
                category: site.item_category_name(item).unwrap_or(other_cat),
                marketable,
                nq,
                hq,
                vendor,
            }
        })
        .collect();
    let has_any_non_market = groups.is_empty()
        && ungrouped.is_empty()
        && !show_non_market
        && !ultros_app::collect_job_items_sorted(data, abbr, false).is_empty();
    let href_with = |changes: &[(&str, &str)]| {
        let raw = q.url(changes);
        if raw == "?" {
            format!("/items/jobset/{abbr}")
        } else {
            raw
        }
    };
    let toggle_href = if show_non_market {
        href_with(&[("show-non-market", ""), ("page", ""), ("items-page", "")])
    } else {
        href_with(&[
            ("show-non-market", "true"),
            ("page", ""),
            ("items-page", ""),
        ])
    };
    let empty_state = (set_rows.is_empty() && item_rows.is_empty()).then(|| {
        if has_any_non_market {
            if is_en {
                blank(
                    "FaCompassSolid",
                    &format!("No marketable gear for {abbr}"),
                    "No marketable equipment matches this job right now. Include non-marketable gear to inspect untradeable pieces.",
                    &toggle_href,
                    "Include non-marketable gear",
                )
            } else {
                blank(
                    "FaCompassSolid",
                    td_string!(locale, job_set_detail_no_listings),
                    td_string!(locale, item_explorer_filtering_unmarketable),
                    &toggle_href,
                    td_string!(locale, item_explorer_showing_all),
                )
            }
        } else if is_en {
            blank(
                "FaCompassSolid",
                &format!("No gear listed for {abbr}"),
                "No equippable items are assigned to this job in the current game data.",
                &format!("/items?world={name}"),
                "Browse item explorer",
            )
        } else {
            blank(
                "FaCompassSolid",
                td_string!(locale, search_no_results),
                td_string!(locale, list_summary_no_marketable),
                &format!("/items?world={name}"),
                td_string!(locale, item_explorer_title_main),
            )
        }
    });
    let market_options = discovery::market_options_html(&site.state.world_helper, name, true);
    let title = if is_en {
        format!("{abbr} gear sets")
    } else {
        td_string!(locale, social_card_jobset_title, job = display_job)
    };
    let heading = title.as_str();
    let back_explorer = if is_en {
        "← Item explorer".to_owned()
    } else {
        format!("← {}", td_string!(locale, item_explorer_title_main))
    };
    let deck_text = if is_en {
        if show_non_market {
            format!(
                "Showing all equippable gear, including untradeable raid, quest, and tomestone pieces. Market prices reflect {name}."
            )
        } else {
            format!(
                "Compare marketable gear sets and standalone pieces on {name}. Select a set to inspect slots, materials, and home prices."
            )
        }
    } else if show_non_market {
        format!("{} · {name}", td_string!(locale, item_explorer_showing_all))
    } else {
        td_string!(locale, social_card_jobset_description, job = display_job)
    };
    let market_label = if is_en {
        "Market"
    } else {
        td_string!(locale, analyzer_picker_group_market)
    };
    let update_label = if is_en {
        "Update"
    } else {
        td_string!(locale, refresh)
    };
    let toggle_label = if is_en {
        if show_non_market {
            "Showing all gear · Marketable only"
        } else {
            "Include non-marketable gear"
        }
    } else if show_non_market {
        td_string!(locale, item_explorer_showing_all)
    } else {
        td_string!(locale, item_explorer_filtering_unmarketable)
    };
    let count_summary = if is_en {
        format!(
            "{}{} · {}{}",
            site.gil(set_count as u64),
            if set_count == 1 {
                " gear set"
            } else {
                " gear sets"
            },
            site.gil(ungrouped_count as u64),
            if ungrouped_count == 1 {
                " other piece"
            } else {
                " other pieces"
            }
        )
    } else {
        format!(
            "{}: {} · {}",
            td_string!(locale, job_set_card_section_heading),
            site.gil(set_count as u64),
            td_string!(
                locale,
                item_explorer_results_count,
                n = site.gil(ungrouped_count as u64)
            )
        )
    };
    let gear_sets_heading = td_string!(locale, job_set_card_section_heading);
    let partial_totals_hint = if is_en {
        "Partial totals show the number of pieces priced."
    } else {
        td_string!(locale, job_set_detail_tool_context)
    };
    let set_col = if is_en {
        "Set"
    } else {
        td_string!(locale, job_set_default)
    };
    let ilvl_col = if is_en {
        "Item level"
    } else {
        td_string!(locale, item_level)
    };
    let equip_col = if is_en {
        "Equip level"
    } else {
        td_string!(locale, level)
    };
    let pieces_col = if is_en {
        "Pieces"
    } else {
        td_string!(locale, cart_qty)
    };
    let best_price_col = if is_en {
        "Best price"
    } else {
        td_string!(locale, job_set_card_total_nq)
    };
    let hq_only_col = if is_en {
        "HQ only"
    } else {
        td_string!(locale, job_set_card_total_hq)
    };
    let not_marketable_label = if is_en {
        "Not marketable"
    } else {
        td_string!(locale, list_item_row_unavailable_on_market)
    };
    let prev_label = if is_en { "← Previous" } else { "←" };
    let next_label = if is_en { "Next →" } else { "→" };
    let other_heading = if is_en {
        if set_rows.is_empty() {
            "Equippable gear"
        } else {
            "Other gear"
        }
    } else if set_rows.is_empty() {
        td_string!(locale, search_type_job_equipment)
    } else {
        td_string!(locale, market_heat_cat_other)
    };
    let other_count_summary = if is_en {
        format!(
            "{}{} · Highest item level first",
            site.gil(ungrouped_count as u64),
            if ungrouped_count == 1 {
                " item"
            } else {
                " items"
            }
        )
    } else {
        td_string!(
            locale,
            item_explorer_results_count,
            n = site.gil(ungrouped_count as u64)
        )
    };
    let other_list_aria = if is_en {
        format!("Other {abbr} gear on {name}")
    } else {
        format!("{other_heading} · {display_job} · {name}")
    };
    let ilvl_prefix = td_string!(locale, item_explorer_ilvl_prefix);
    let lv_prefix = td_string!(locale, item_explorer_lv_prefix);
    let nq_label = td_string!(locale, nq);
    let hq_label = td_string!(locale, hq);
    let vendor_label = td_string!(locale, item_explorer_vendor);
    let content = markup! {cx;
        <div class="tc-title">
            <div>
                <small>
                    <a (crate::topcoat::intent(cx, format!("/items?world={name}")))>(back_explorer)</a>
                    " · "(name)
                </small>
                <h1>(heading)</h1>
                <p class="tc-deck">(deck_text)</p>
            </div>
            <form method="get" data-tc-browse="true" class="tc-controls">
                if !q.get("lang").is_empty() {
                    <input type="hidden" name="lang" value=(q.get("lang"))>
                }
                if show_non_market {
                    <input type="hidden" name="show-non-market" value="true">
                }
                <label>(market_label)<select name="market" data-place="true">
                    (::topcoat::view::Unescaped::new_unchecked(market_options))
                </select></label>
                <button type="submit">(update_label)</button>
            </form>
        </div>
        <div class="tc-jobset-bar">
            <div class="tc-links">
                <a class="tc-view-button" (crate::topcoat::intent(cx, toggle_href.as_str())) aria-pressed=(show_non_market.to_string())>
                    (toggle_label)
                </a>
            </div>
            <span class="tc-dim">(count_summary)</span>
        </div>
        if prices_unavailable {
            if is_en {
                <p class="tc-note" role="status">"Prices are unavailable. " <a (crate::topcoat::intent(cx, q.url(&[])))>"Retry prices"</a></p>
            } else {
                <p class="tc-note" role="status">(td_string!(locale, guest_workspace_prices_failed))" "<a (crate::topcoat::intent(cx, q.url(&[])))>(td_string!(locale, connected_regions_retry))</a></p>
            }
        }
    };
    let secondary = markup! {cx;
        if let Some(empty) = empty_state {
            (empty)
        } else {
            if !set_rows.is_empty() {
                <section id="tc-jobset-sets">
                    <div class="tc-title">
                        <h2>(gear_sets_heading)</h2>
                        <span class="tc-dim">(partial_totals_hint)</span>
                    </div>
                    <div class="tc-scroll"><table>
                        <thead><tr><th>(set_col)</th><th>(ilvl_col)</th><th>(equip_col)</th><th>(pieces_col)</th><th>(best_price_col)</th><th>(hq_only_col)</th></tr></thead>
                        <tbody>
                        for row in &set_rows {
                            <tr>
                                <th>
                                    if row.has_detail {
                                        <a href=(format!("/items/jobset/{abbr}/set/{}?market={name}", row.group.ilvl))>
                                            if let Some(first) = row.group.items.first() {<img alt="" width="36" height="36" loading="lazy" src=(icon(first.id.0))>}
                                            (&row.group.stem)
                                        </a>
                                    } else {
                                        <details class="tc-gear-set-pieces">
                                            <summary>
                                                if let Some(first) = row.group.items.first() {<img alt="" width="36" height="36" loading="lazy" src=(icon(first.id.0))>}
                                                <span>(&row.group.stem)</span>
                                            </summary>
                                            <ul class="tc-links">
                                                for piece in &row.group.items {
                                                    <li><a (crate::topcoat::intent(cx, format!("/item/{name}/{}", piece.id.0)))>(site.item_name(piece.id.0))</a></li>
                                                }
                                            </ul>
                                        </details>
                                    }
                                </th>
                                <td>(row.group.ilvl)</td>
                                <td>(row.group.level_equip.map(|lv| site.gil(lv)).unwrap_or_else(|| "—".into()))</td>
                                <td>(row.group.items.len())</td>
                                if row.has_marketable {
                                    <td class=(if row.best_price != "—" { "tc-gil" } else { "tc-dim" })>(&row.best_price)</td>
                                    <td class=(if row.hq_price != "—" { "tc-gil" } else { "tc-dim" })>(&row.hq_price)</td>
                                } else {
                                    <td class="tc-dim"><span class="tc-grade">(not_marketable_label)</span></td>
                                    <td class="tc-dim">"—"</td>
                                }
                            </tr>
                        }
                        </tbody>
                    </table></div>
                    if set_count > SETS_PER_PAGE {
                        <nav class="tc-pager" aria-label=(if is_en { "Gear pages" } else { gear_sets_heading })>
                            if page_no > 1 {
                                <a (crate::topcoat::intent(cx, href_with(&[("page", &(page_no - 1).to_string())])))>(prev_label)</a>
                            }
                            if is_en {
                                <span>"Page "(page_no)" of "(set_count.div_ceil(SETS_PER_PAGE))</span>
                            } else {
                                <span>(page_no)" / "(set_count.div_ceil(SETS_PER_PAGE))</span>
                            }
                            if page_no * SETS_PER_PAGE < set_count {
                                <a (crate::topcoat::intent(cx, href_with(&[("page", &(page_no + 1).to_string())])))>(next_label)</a>
                            }
                        </nav>
                    }
                </section>
            } else {
                if is_en {
                    <p class="tc-note" role="status">"No named gear sets for "(abbr)". Individual equippable pieces are listed below."</p>
                } else {
                    <p class="tc-note" role="status">(td_string!(locale, job_set_detail_no_listings))</p>
                }
            }
            if !item_rows.is_empty() {
                <section id="tc-jobset-other">
                    <div class="tc-title">
                        <h2>(other_heading)</h2>
                        <span class="tc-dim">(other_count_summary)</span>
                    </div>
                    <ol class="tc-gear-items" aria-label=(other_list_aria)>
                        for row in &item_rows {
                            <li>
                                <div class="tc-list-choice">
                                    <a (crate::topcoat::intent(cx, format!("/item/{name}/{}", row.item.key_id.0)))>
                                        <img loading="lazy" alt="" width="28" height="28" src=(icon(row.item.key_id.0))>
                                        <span>
                                            (site.item_name(row.item.key_id.0))
                                            <small>
                                                (row.category)" · "(ilvl_prefix)" "(row.item.level_item)
                                                if ultros_app::has_equip_level(row.item) { " · "(lv_prefix)" "(row.item.level_equip) }
                                            </small>
                                        </span>
                                    </a>
                                    <button (site.copy_action(cx, row.item.key_id.0))></button>
                                </div>
                                <div class="tc-gear-prices">
                                    if !row.marketable {
                                        <span class="tc-grade">(not_marketable_label)</span>
                                    } else {
                                        if let Some(price) = row.nq {
                                            <a (crate::topcoat::intent(cx, format!("/item/{name}/{}?quality=nq#listings", row.item.key_id.0))) class="tc-gear-quote">
                                                <small>(nq_label)</small>
                                                <span class="tc-gil">(site.gil(price))</span>
                                            </a>
                                        } else {
                                            <span class="tc-gear-quote tc-dim"><small>(nq_label)</small>"—"</span>
                                        }
                                        if row.item.can_be_hq {
                                            if let Some(price) = row.hq {
                                                <a (crate::topcoat::intent(cx, format!("/item/{name}/{}?quality=hq#listings", row.item.key_id.0))) class="tc-gear-quote">
                                                    <small>(hq_label)</small>
                                                    <span class="tc-gil">(site.gil(price))</span>
                                                </a>
                                            } else {
                                                <span class="tc-gear-quote tc-dim"><small>(hq_label)</small>"—"</span>
                                            }
                                        }
                                    }
                                    if let Some(price) = row.vendor {
                                        <a (crate::topcoat::intent(cx, format!("/item/{name}/{}?view=sources#tc-vendors", row.item.key_id.0))) class="tc-gear-quote">
                                            <small>(vendor_label)</small>
                                            <span class="tc-gil">(site.gil(price))</span>
                                        </a>
                                    }
                                </div>
                            </li>
                        }
                    </ol>
                    if ungrouped_count > ITEMS_PER_PAGE {
                        <nav class="tc-pager" aria-label=(if is_en { "Other gear pages" } else { other_heading })>
                            if items_page > 1 {
                                <a (crate::topcoat::intent(cx, format!("{}#tc-jobset-other", href_with(&[("items-page", &(items_page - 1).to_string())]))))>(prev_label)</a>
                            }
                            if is_en {
                                <span>"Page "(items_page)" of "(ungrouped_count.div_ceil(ITEMS_PER_PAGE))</span>
                            } else {
                                <span>(items_page)" / "(ungrouped_count.div_ceil(ITEMS_PER_PAGE))</span>
                            }
                            if items_page * ITEMS_PER_PAGE < ungrouped_count {
                                <a (crate::topcoat::intent(cx, format!("{}#tc-jobset-other", href_with(&[("items-page", &(items_page + 1).to_string())]))))>(next_label)</a>
                            }
                        </nav>
                    }
                </section>
            }
        }
    };
    let page_desc = if is_en {
        format!("{abbr} equipment prices for {name}.")
    } else {
        td_string!(locale, social_card_jobset_description, job = display_job)
    };
    let mut page = site.page(title, page_desc, content);
    page.section_id = Some("tc-jobset");
    page.styles = &["explorer"];
    page.canonical = format!("https://ultros.app/items/jobset/{abbr}");
    page.secondary = secondary.into();
    Some(page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_job_accepts_english_and_localized_params_across_locales() {
        let ja_data = i18n::data_for_locale(Locale::ja);
        assert_eq!(resolve_job(ja_data, "SAM").as_deref(), Some("SAM"));
        assert_eq!(resolve_job(ja_data, "sam").as_deref(), Some("SAM"));
        assert_eq!(resolve_job(ja_data, "samurai").as_deref(), Some("SAM"));
        assert_eq!(resolve_job(ja_data, "NOTAJOB"), None);

        let en_label = job_display_label(Locale::en, xiv_gen_db::data(), "SAM");
        let ja_label = job_display_label(Locale::ja, ja_data, "SAM");
        assert_eq!(en_label, "SAM");
        assert!(!ja_label.is_empty());
        assert_eq!(resolve_job(ja_data, &ja_label).as_deref(), Some("SAM"));
    }

    #[test]
    fn resolve_market_prefers_explicit_market_over_world_and_zone() {
        let pick = |url: &str| {
            let q = Query::parse(&url.parse().unwrap());
            resolve_market(&q, "North-America").to_owned()
        };
        assert_eq!(pick("/items/jobset/SAM"), "North-America");
        assert_eq!(pick("/items/jobset/SAM?world=Gilgamesh"), "Gilgamesh");
        assert_eq!(pick("/items/jobset/SAM?market=Aether"), "Aether");
        assert_eq!(
            pick("/items/jobset/SAM?market=Aether&world=Gilgamesh"),
            "Aether"
        );
        assert_eq!(
            pick("/items/jobset/SAM?market=Gilgamesh&world=Gilgamesh"),
            "Gilgamesh"
        );
    }

    #[test]
    fn include_non_market_parses_toggle_values() {
        for (url, expected) in [
            ("/items/jobset/SAM", false),
            ("/items/jobset/SAM?show-non-market=false", false),
            ("/items/jobset/SAM?show-non-market=true", true),
            ("/items/jobset/SAM?show-non-market=1", true),
        ] {
            let q = Query::parse(&url.parse().unwrap());
            assert_eq!(include_non_market(&q), expected, "{url}");
        }
    }

    #[test]
    fn job_catalog_handles_empty_set_jobs_and_non_market_toggle() {
        let data = xiv_gen_db::data();
        assert_eq!(ultros_app::resolve_jobset_param(data, "NOTAJOB"), None);

        for abbr in ["ADV", "BST"] {
            assert_eq!(
                ultros_app::resolve_jobset_param(data, abbr).as_deref(),
                Some(abbr)
            );
            for show_non_market in [false, true] {
                let (groups, ungrouped) = job_catalog(data, abbr, show_non_market);
                let grouped_count: usize = groups.iter().map(|g| g.items.len()).sum();
                let expected =
                    ultros_app::collect_job_items_sorted(data, abbr, !show_non_market).len();
                assert_eq!(
                    grouped_count + ungrouped.len(),
                    expected,
                    "{abbr} show_non_market={show_non_market}"
                );
            }
        }
        let (bst_groups, bst_ungrouped) = job_catalog(data, "BST", true);
        assert!(!bst_groups.is_empty() || !bst_ungrouped.is_empty());

        let (market_groups, market_ungrouped) = job_catalog(data, "SAM", false);
        assert!(!market_groups.is_empty());
        assert!(
            market_ungrouped
                .iter()
                .all(|item| item.item_search_category > 0)
        );
        assert!(
            market_ungrouped
                .windows(2)
                .all(|w| w[0].level_item >= w[1].level_item)
        );

        let (all_groups, all_ungrouped) = job_catalog(data, "SAM", true);
        let market_total =
            market_groups.iter().map(|g| g.items.len()).sum::<usize>() + market_ungrouped.len();
        let all_total =
            all_groups.iter().map(|g| g.items.len()).sum::<usize>() + all_ungrouped.len();
        assert!(all_total > market_total);
        assert_eq!(
            all_total,
            ultros_app::collect_job_items_sorted(data, "SAM", false).len()
        );
        let all_group_ids: HashSet<i32> = all_groups
            .iter()
            .flat_map(|g| g.items.iter().map(|i| i.id.0))
            .collect();
        assert!(
            all_ungrouped
                .iter()
                .all(|item| !all_group_ids.contains(&item.key_id.0))
        );
    }
}
