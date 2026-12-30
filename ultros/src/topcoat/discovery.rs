use super::routes::topic;
use super::*;
use ::topcoat::{
    context::Cx,
    router::href,
    view::{Unescaped, View, ViewExt, component, view},
};
use std::sync::{Arc, RwLock};
use ultros_api_types::{cheapest_listings::CheapestListingMapKey, world_helper::WorldHelper};
use ultros_app::i18n::{Locale, td_string};

struct CachedWorldHtml {
    key: (usize, usize),
    world_options: String,
    market_region: String,
    market_all_worlds: String,
    sorted_choices: Arc<[String]>,
}

static WORLD_HTML_CACHE: RwLock<Option<Arc<CachedWorldHtml>>> = RwLock::new(None);

fn escape_html_into(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
}

fn cached_world_html(worlds: &WorldHelper) -> Arc<CachedWorldHtml> {
    let data = worlds.world_data();
    let key = (data as *const _ as usize, data.regions.len());
    if let Ok(guard) = WORLD_HTML_CACHE.read()
        && let Some(entry) = guard.as_ref()
        && entry.key == key
    {
        return Arc::clone(entry);
    }

    let mut world_options = String::with_capacity(6_000);
    let mut market_region = String::with_capacity(7_000);
    let mut market_all_worlds = String::with_capacity(7_000);
    let mut choices = Vec::with_capacity(160);

    for area in &data.regions {
        let pretty_area = area.name.replace('-', " ");
        // market_region & market_all_worlds optgroup open
        for (buf, suffix) in [
            (&mut market_region, " · Region"),
            (&mut market_all_worlds, " · All worlds"),
        ] {
            buf.push_str(r#"<optgroup label=""#);
            escape_html_into(buf, &area.name);
            buf.push_str(r#""><option value=""#);
            escape_html_into(buf, &area.name);
            buf.push_str(r#"">"#);
            if suffix.contains("All") {
                escape_html_into(buf, &pretty_area);
            } else {
                escape_html_into(buf, &area.name);
            }
            buf.push_str(suffix);
            buf.push_str("</option>");
        }
        choices.push(area.name.clone());

        for dc in &area.datacenters {
            // world_options optgroup
            world_options.push_str(r#"<optgroup label=""#);
            escape_html_into(&mut world_options, &pretty_area);
            world_options.push_str(" · ");
            escape_html_into(&mut world_options, &dc.name);
            world_options.push_str(r#"">"#);

            choices.push(dc.name.clone());
            for buf in [&mut market_region, &mut market_all_worlds] {
                buf.push_str(r#"<option value=""#);
                escape_html_into(buf, &dc.name);
                buf.push_str(r#"">"#);
                escape_html_into(buf, &dc.name);
                buf.push_str(" · DC</option>");
            }

            for w in &dc.worlds {
                choices.push(w.name.clone());
                for buf in [
                    &mut world_options,
                    &mut market_region,
                    &mut market_all_worlds,
                ] {
                    buf.push_str(r#"<option value=""#);
                    escape_html_into(buf, &w.name);
                    buf.push_str(r#"">"#);
                    escape_html_into(buf, &w.name);
                    buf.push_str("</option>");
                }
            }
            world_options.push_str("</optgroup>");
        }
        market_region.push_str("</optgroup>");
        market_all_worlds.push_str("</optgroup>");
    }

    choices.sort();
    let entry = Arc::new(CachedWorldHtml {
        key,
        world_options,
        market_region,
        market_all_worlds,
        sorted_choices: choices.into(),
    });
    if let Ok(mut guard) = WORLD_HTML_CACHE.write() {
        *guard = Some(Arc::clone(&entry));
    }
    entry
}

fn with_selected_option(base: &str, selected: &str) -> String {
    if selected.is_empty() {
        return base.to_owned();
    }
    let mut needle = String::with_capacity(selected.len() + 18);
    needle.push_str(r#"<option value=""#);
    escape_html_into(&mut needle, selected);
    needle.push_str(r#"">"#);
    let Some(pos) = base.find(&needle) else {
        return base.to_owned();
    };
    let insert_at = pos + needle.len() - 1;
    let mut out = String::with_capacity(base.len() + 9);
    out.push_str(&base[..insert_at]);
    out.push_str(" selected");
    out.push_str(&base[insert_at..]);
    out
}

pub(super) fn world_options_html(worlds: &WorldHelper, selected: &str) -> String {
    let cached = cached_world_html(worlds);
    with_selected_option(&cached.world_options, selected)
}

pub(super) fn market_options_html(
    worlds: &WorldHelper,
    selected: &str,
    all_worlds: bool,
) -> String {
    let cached = cached_world_html(worlds);
    let base = if all_worlds {
        &cached.market_all_worlds
    } else {
        &cached.market_region
    };
    with_selected_option(base, selected)
}

pub(super) fn sorted_market_choices(worlds: &WorldHelper, exclude: &str) -> Vec<String> {
    let cached = cached_world_html(worlds);
    cached
        .sorted_choices
        .iter()
        .filter(|other| other.as_str() != exclude)
        .cloned()
        .collect()
}

pub(super) fn write_escaped_html(out: &mut String, text: &str) {
    escape_html_into(out, text);
}

/// The fallback picker still explains where each world belongs when the
/// interactive picker or world catalogue cannot be loaded.
#[component]
pub(super) async fn world_options(
    cx: &Cx,
    site: &Site<'_>,
    selected: &str,
) -> ::topcoat::Result<impl View> {
    let html = world_options_html(&site.state.world_helper, selected);
    Ok(view! { (Unescaped::new_unchecked(html)) })
}

pub(super) async fn guide(cx: &Cx, site: &Site<'_>, slug: Option<&str>) -> Option<Page> {
    let locale = site.locale;
    let is_en = locale == Locale::en;
    if let Some(slug) = slug {
        let topic = ultros_app::help_topic(slug)?;
        let all_guides = if is_en {
            "← All guides".to_owned()
        } else {
            format!("← {}", td_string!(locale, help_all_topics_link))
        };
        let sections = [
            (td_string!(locale, help_section_inputs), topic.inputs),
            (
                td_string!(locale, help_section_assumptions),
                topic.assumptions,
            ),
            (
                if is_en {
                    "Reading the results"
                } else {
                    td_string!(locale, help_section_how_to_read)
                },
                topic.results,
            ),
            (
                if is_en {
                    "Next steps"
                } else {
                    td_string!(locale, help_section_next_actions)
                },
                topic.next_actions,
            ),
        ];
        let content = view! {
            <article class="tc-guide">
                <a (intent(cx, site.query.nav(href!(routes::guides).resolve(cx))))>(all_guides)</a>
                <div class="tc-title"><h1>(topic.title)</h1><small>(topic.category)</small></div>
                <p>(topic.summary)</p><p>(topic.purpose)</p>
                if let Some(image)=topic.image {
                    <img src=(image.src) alt=(format!("{} example",topic.title)) width=(image.width) height=(image.height) loading="lazy">
                }
                <div class="tc-guide-grid">
                    for (label,lines) in sections {
                        <section><h2>(label)</h2><ul>
                            for line in lines.iter().copied() {<li>(line)</li>}
                        </ul></section>
                    }
                </div>
            </article>
        }.single().await.ok()?.render(cx);
        let mut page = site.page(topic.title.into(), topic.summary.into(), content);
        page.placement = Placement::Guide;
        Some(page)
    } else {
        let heading = if is_en {
            "Help & guides"
        } else {
            td_string!(locale, help_page_heading)
        };
        let content = view! {
            <section><div class="tc-title"><h1>(heading)</h1></div><div class="tc-guide-grid">
                for topic in ultros_app::HELP_TOPICS {
                    <a (intent(cx, site.query.nav(href!(routes::guide, topic: topic.slug).resolve(cx))))><small>(topic.category)</small><h2>(topic.title)</h2><p>(topic.summary)</p></a>
                }
            </div></section>
        }.single().await.ok()?.render(cx);
        let page_title = if is_en {
            "Help"
        } else {
            td_string!(locale, help_page_heading)
        };
        let page_desc = if is_en {
            "Guides to Ultros market data, lists, crafting and analyzers."
        } else {
            td_string!(locale, help_meta_desc)
        };
        Some(site.page(page_title.into(), page_desc.into(), content))
    }
}

pub(super) fn result_intent(kind: &str) -> Option<&'static str> {
    matches!(
        kind,
        "item" | "category" | "currency" | "npc" | "job equipment"
    )
    .then_some("intent")
}

pub(super) async fn search(site: &Site<'_>, zone: &str) -> Option<Page> {
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let q = &site.query;
    let term = q.get("search").trim();
    if term.len() > 320 {
        return None;
    }
    let lang = ultros_app::social_card::game_language(locale);
    let results = site
        .state
        .search_service
        .search_in_locale_blocking(
            lang,
            term.to_owned(),
            crate::search_service::DEFAULT_SEARCH_LIMIT,
        )
        .await;
    let count = results.len();
    // Search ranks several kinds of result and allows fuzzy matches. Only
    // offer the explorer's literal name filter when it can return an item.
    let needle = term.to_lowercase();
    let matches_name = results
        .iter()
        .any(|hit| hit.result_type == "item" && hit.title.to_lowercase().contains(&needle));
    let compare = q.url(&[("search", ""), ("page", ""), ("q", term)]);
    let browse = q.url(&[("search", ""), ("page", "1")]);
    let page = q.page(count, 40);
    let requested_market = q.get("world");
    let market = site
        .state
        .world_helper
        .lookup_world_by_name(if requested_market.is_empty() {
            zone
        } else {
            requested_market
        })
        .map(|scope| scope.get_name().to_owned());
    // Plain item links already follow the viewer's default. Keep an explicit
    // market pinned even when the price lookup below times out.
    let link_market = market.as_deref().filter(|_| !requested_market.is_empty());
    let listed = results
        .iter()
        .skip((page - 1) * 40)
        .take(40)
        .filter(|hit| hit.result_type == "item")
        .filter_map(|hit| hit.icon_id.filter(|id| *id > 0))
        .collect::<Vec<_>>();
    // A price settles most searches without another page. The names must not
    // wait for it, so a slow market leaves the plain label in its place.
    let prices = match market.as_deref().filter(|_| !listed.is_empty()) {
        Some(market) => tokio::time::timeout(
            std::time::Duration::from_millis(400),
            crate::web::agent::prices_for_items(site.state, market, listed),
        )
        .await
        .ok()
        .and_then(Result::ok),
        None => None,
    };
    let price = |id: i32| {
        let map = &prices.as_ref()?.map;
        [false, true]
            .into_iter()
            .filter_map(|hq| map.get(&CheapestListingMapKey { item_id: id, hq }))
            .map(|listing| listing.price)
            .min()
    };
    let prev = q.url(&[("page", &(page - 1).to_string())]);
    let next = q.url(&[("page", &(page + 1).to_string())]);
    let search_summary = if is_en {
        format!(
            "Search · {}{count}{}",
            if count > 1 { "Top " } else { "" },
            if count == 1 { " match" } else { " matches" }
        )
    } else {
        format!(
            "{} · {}",
            td_string!(locale, search),
            td_string!(
                locale,
                vendor_resale_results_count,
                n = site.gil(count as u64)
            )
        )
    };
    let search_summary = match market.as_deref().filter(|_| prices.is_some()) {
        Some(market) => format!(
            "{search_summary} · {} {}",
            td_string!(locale, topcoat_price_scope),
            market.replace('-', " ")
        ),
        None => search_summary,
    };
    let nav_aria = if is_en {
        "Item explorer"
    } else {
        td_string!(locale, item_explorer_title_main)
    };
    let compare_label = if is_en {
        "Compare item prices →".to_owned()
    } else {
        format!("{} →", td_string!(locale, item_compare_action))
    };
    let browse_label = if is_en {
        "Browse all items"
    } else {
        td_string!(locale, item_explorer_title_main)
    };
    let empty_text = if is_en {
        "No matches. Try a shorter name or browse a category."
    } else {
        td_string!(locale, search_no_results)
    };
    let list_aria = if is_en {
        format!("Top {count} search results")
    } else {
        td_string!(locale, search_results).to_owned()
    };
    let pager_aria = if is_en {
        "Results"
    } else {
        td_string!(locale, search_results)
    };
    let prev_label = if is_en { "← Previous" } else { "←" };
    let next_label = if is_en { "Next →" } else { "→" };
    let content = markup! {cx;
        <section id="tc-search-results">
            <div class="tc-title">
                <div><small>(search_summary)</small><h1>(term)</h1></div>
                <nav class="tc-links" aria-label=(nav_aria)>
                    if matches_name {<a class="tc-view-button" (crate::topcoat::intent(cx, compare))>(compare_label)</a>}
                    <a (crate::topcoat::intent(cx, browse))>(browse_label)</a>
                </nav>
            </div>
            if count==0 {<p class="tc-note">(empty_text)</p>}
            else {
                <ol aria-label=(list_aria)>
                    for hit in results.into_iter().skip((page-1)*40).take(40) {
                        let title = if hit.result_type == "item" && hit.title.trim().is_empty() {
                            hit.icon_id
                                .filter(|id| *id > 0)
                                .map(|id| site.item_name(id).to_owned())
                                .unwrap_or(hit.title)
                        } else {
                            hit.title
                        };
                        let category = hit
                            .category
                            .filter(|c| !c.trim().is_empty())
                            .or_else(|| {
                                (hit.result_type == "item")
                                    .then(|| {
                                        let id = hit.icon_id.filter(|id| *id > 0)?;
                                        let item = site
                                            .data
                                            .items
                                            .get(&xiv_gen::ItemId(id))
                                            .or_else(|| {
                                                xiv_gen_db::data().items.get(&xiv_gen::ItemId(id))
                                            })?;
                                        site.item_category_name(item).map(str::to_owned)
                                    })
                                    .flatten()
                            })
                            .unwrap_or_default();
                        let cheapest = (hit.result_type == "item")
                            .then(|| price(hit.icon_id?))
                            .flatten();
                        let url = match (hit.result_type.as_str(), link_market, hit.icon_id) {
                            ("item", Some(market), Some(id)) if id > 0 => format!("/item/{market}/{id}"),
                            _ => hit.url,
                        };
                        <li><a href=(q.nav(url)) data-topcoat-link=(result_intent(&hit.result_type))>
                            if let Some(id)=hit.icon_id.filter(|id|*id>0) {
                                <img loading="lazy" alt="" width="28" height="28" src=(icon(id))>
                            }
                            <span>(title)</span>
                            <small>(category)</small>
                            if let Some(gil)=cheapest {<small class="tc-gil">(site.gil(gil as u64))</small>}
                            else {<small>(destination(locale, &hit.result_type))</small>}
                        </a></li>
                    }
                </ol>
                if count>40 {
                    <nav class="tc-pager" aria-label=(pager_aria)>
                        if page>1 {<a (crate::topcoat::intent(cx, prev))>(prev_label)</a>}
                        if is_en {
                            <span>"Page "(page)" of "(count.div_ceil(40))</span>
                        } else {
                            <span>(page)" / "(count.div_ceil(40))</span>
                        }
                        if page*40<count {<a (crate::topcoat::intent(cx, next))>(next_label)</a>}
                    </nav>
                }
            }
        </section>
    };
    let page_title = if is_en {
        format!("{term} · Search")
    } else {
        format!("{term} · {}", td_string!(locale, search))
    };
    let page_desc = if is_en {
        "Search FFXIV items, recipes, vendors and market tools."
    } else {
        td_string!(locale, search_hint_items)
    };
    let mut page = site.page(page_title, page_desc.into(), content);
    page.styles = &["explorer"];
    Some(page)
}

fn destination(locale: Locale, kind: &str) -> &str {
    if locale == Locale::en {
        return match kind {
            "item" => "Market",
            "recipe" => "Recipe",
            "category" => "Category",
            "job equipment" => "Job gear",
            "currency" => "Currency",
            "venture" => "Venture",
            "npc" => "NPC",
            "scrip source" => "Scrips",
            _ => kind,
        };
    }
    match kind {
        "item" => td_string!(locale, search_type_item),
        "recipe" => td_string!(locale, search_type_recipe),
        "category" => td_string!(locale, search_type_category),
        "job equipment" => td_string!(locale, search_type_job_equipment),
        "currency" => td_string!(locale, search_type_currency),
        "venture" => td_string!(locale, search_type_venture),
        "npc" => td_string!(locale, search_type_npc),
        "scrip source" => td_string!(locale, search_type_scrip_source),
        _ => kind,
    }
}

/// Titles for history are fetched from small, public groups of adjacent item
/// IDs. The ordered list itself is browser-only, just like the full editor.
pub(super) async fn history(site: &Site<'_>) -> Option<Page> {
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let lang = site.lang();
    let eyebrow = if is_en {
        "On this device"
    } else {
        td_string!(locale, local_lists_heading)
    };
    let heading = if is_en {
        "Viewing history"
    } else {
        td_string!(locale, history_title)
    };
    let clear_btn = if is_en {
        "Clear history"
    } else {
        td_string!(locale, history_clear)
    };
    let cancel_btn = td_string!(locale, cancel);
    let status_text = if is_en {
        "Viewing history is stored in this browser. Enable JavaScript to see it."
    } else {
        td_string!(locale, history_empty_hint)
    };
    let pager_aria = if is_en {
        "History pages"
    } else {
        td_string!(locale, search_history)
    };
    let browse_link = if is_en {
        "Browse items →".to_owned()
    } else {
        format!("{} →", td_string!(locale, item_explorer_title_main))
    };
    let content = markup! {
        <section id="tc-history" data-lang=(lang) data-version=(xiv_gen_db::pack_version(lang)) data-block=(crate::web::static_files::ITEM_NAME_BLOCK)
            data-world=(site.home.unwrap_or_default()) data-sale-label=(home::recent_sale_label(locale))
            data-item-label=(td_string!(locale, item)) data-confirm-clear=(td_string!(locale, recently_viewed_confirm_clear))
            data-newer=(td_string!(locale, not_found_go_back)) data-older=(td_string!(locale, item_explorer_load_next_page))>
            <div class="tc-title">
                <div><small>(eyebrow) if let Some(world) = site.home { " · " (world) }</small><h1>(heading)</h1></div>
                <div class="tc-controls">
                    <button hidden="hidden" type="button" class="tc-secondary" id="tc-history-clear">(clear_btn)</button>
                    <button hidden="hidden" type="button" class="tc-secondary" id="tc-history-cancel">(cancel_btn)</button>
                </div>
            </div>
            <p id="tc-history-status" class="tc-dim" role="status">(status_text)</p>
            <ol id="tc-history-items"></ol>
            <nav class="tc-pager" aria-label=(pager_aria)></nav>
            <div class="tc-links"><a href=(site.query.nav("/items"))>(browse_link)</a></div>
        </section>
    };
    let page_desc = if is_en {
        "Revisit items viewed on this device."
    } else {
        td_string!(locale, history_meta_desc)
    };
    Some(site.page(heading.into(), page_desc.into(), content))
}
