use super::routes::topic;
use super::*;
use ::topcoat::{
    context::Cx,
    router::href,
    runtime::link,
    view::{Unescaped, View, ViewExt, component, view},
};
use std::sync::{Arc, RwLock};
use ultros_api_types::world_helper::WorldHelper;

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

/// The overview and the explorer support the same regions, data centers and worlds.
#[component]
pub(super) async fn market_select(
    cx: &Cx,
    site: &Site<'_>,
    market: &str,
) -> ::topcoat::Result<impl View> {
    let options = market_options_html(&site.state.world_helper, market, false);
    Ok(view! {
        <label class="tc-market-select"><span>"Market"</span><select name="world" data-place="true" autocomplete="off" required="required">
            if market.is_empty() {<option value="">"Select a market"</option>}
            (Unescaped::new_unchecked(options))
        </select></label>
    })
}

pub(super) async fn guide(cx: &Cx, site: &Site<'_>, slug: Option<&str>) -> Option<Page> {
    if let Some(slug) = slug {
        let topic = ultros_app::help_topic(slug)?;
        let content = view! {
            <article class="tc-guide">
                link(href: href!(routes::guides), "← All guides")
                <div class="tc-title"><h1>(topic.title)</h1><small>(topic.category)</small></div>
                <p>(topic.summary)</p><p>(topic.purpose)</p>
                if let Some(image)=topic.image {
                    <img src=(image.src) alt=(format!("{} example",topic.title)) width=(image.width) height=(image.height) loading="lazy">
                }
                <div class="tc-guide-grid">
                    for (label,lines) in [("Inputs",topic.inputs),("Assumptions",topic.assumptions),("Reading the results",topic.results),("Next steps",topic.next_actions)] {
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
        let content = view! {
            <section><div class="tc-title"><h1>"Help & guides"</h1></div><div class="tc-guide-grid">
                for topic in ultros_app::HELP_TOPICS {
                    <a (intent(cx, href!(routes::guide, topic: topic.slug)))><small>(topic.category)</small><h2>(topic.title)</h2><p>(topic.summary)</p></a>
                }
            </div></section>
        }.single().await.ok()?.render(cx);
        Some(site.page(
            "Help".into(),
            "Guides to Ultros market data, lists, crafting and analyzers.".into(),
            content,
        ))
    }
}

pub(super) fn result_intent(kind: &str) -> Option<&'static str> {
    matches!(
        kind,
        "item" | "category" | "currency" | "npc" | "job equipment"
    )
    .then_some("intent")
}

pub(super) async fn search(site: &Site<'_>) -> Option<Page> {
    let q = &site.query;
    let term = q.get("search").trim();
    if term.len() > 320 {
        return None;
    }
    let results = site.state.search_service.search(term);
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
    let prev = q.url(&[("page", &(page - 1).to_string())]);
    let next = q.url(&[("page", &(page + 1).to_string())]);
    let content = markup! {cx;
        <section id="tc-search-results">
            <div class="tc-title">
                <div><small>"Search · " if count>1 {"Top "}(count)(if count==1{" match"}else{" matches"})</small><h1>(term)</h1></div>
                <nav class="tc-links" aria-label="Item explorer">
                    if matches_name {<a class="tc-view-button" (crate::topcoat::intent(cx, compare))>"Compare item prices →"</a>}
                    <a (crate::topcoat::intent(cx, browse))>"Browse all items"</a>
                </nav>
            </div>
            if count==0 {<p class="tc-note">"No matches. Try a shorter name or browse a category."</p>}
            else {
                <ol aria-label=(format!("Top {count} search results"))>
                    for hit in results.into_iter().skip((page-1)*40).take(40) {
                        <li><a href=(&hit.url) data-topcoat-link=(result_intent(&hit.result_type))>
                            if let Some(id)=hit.icon_id.filter(|id|*id>0) {
                                <img loading="lazy" alt="" width="28" height="28" src=(icon(id))>
                            }
                            <span>(hit.title)</span>
                            <small>(hit.category.unwrap_or_default())</small>
                            <small>(destination(&hit.result_type))</small>
                        </a></li>
                    }
                </ol>
                if count>40 {
                    <nav class="tc-pager" aria-label="Results">
                        if page>1 {<a (crate::topcoat::intent(cx, prev))>"← Previous"</a>}
                        <span>"Page "(page)" of "(count.div_ceil(40))</span>
                        if page*40<count {<a (crate::topcoat::intent(cx, next))>"Next →"</a>}
                    </nav>
                }
            }
        </section>
    };
    let mut page = site.page(
        format!("{term} · Search"),
        "Search FFXIV items, recipes, vendors and market tools.".into(),
        content,
    );
    page.styles = &["explorer"];
    Some(page)
}

fn destination(kind: &str) -> &str {
    match kind {
        "item" => "Market",
        "recipe" => "Recipe",
        "category" => "Category",
        "job equipment" => "Job gear",
        "currency" => "Currency",
        "venture" => "Venture",
        "npc" => "NPC",
        "scrip source" => "Scrips",
        _ => kind,
    }
}

/// Titles for history are fetched from small, public groups of adjacent item
/// IDs. The ordered list itself is browser-only, just like the full editor.
pub(super) async fn history(site: &Site<'_>) -> Option<Page> {
    let content = markup! {
        <section id="tc-history" data-version=(xiv_gen_db::pack_version("en")) data-block=(crate::web::static_files::ITEM_NAME_BLOCK)>
            <div class="tc-title">
                <div><small>"On this device"</small><h1>"Viewing history"</h1></div>
                <div class="tc-controls">
                    <button hidden="hidden" type="button" class="tc-secondary" id="tc-history-clear">"Clear history"</button>
                    <button hidden="hidden" type="button" class="tc-secondary" id="tc-history-cancel">"Cancel"</button>
                </div>
            </div>
            <p id="tc-history-status" class="tc-dim" role="status">"Viewing history is stored in this browser. Enable JavaScript to see it."</p>
            <ol id="tc-history-items"></ol>
            <nav class="tc-pager" aria-label="History pages"></nav>
            <div class="tc-links"><a href="/items">"Browse items →"</a></div>
        </section>
    };
    Some(site.page(
        "Viewing history".into(),
        "Revisit items viewed on this device.".into(),
        content,
    ))
}
