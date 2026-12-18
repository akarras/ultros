use super::routes::topic;
use super::*;
use ::topcoat::{
    context::Cx,
    router::href,
    runtime::link,
    view::{View, ViewExt, component, view},
};

/// The fallback picker still explains where each world belongs when the
/// interactive picker or world catalogue cannot be loaded.
#[component]
pub(super) async fn world_options(
    cx: &Cx,
    site: &Site<'_>,
    selected: &str,
) -> ::topcoat::Result<impl View> {
    Ok(view! {
        for area in &site.state.world_helper.world_data().regions {
            for dc in &area.datacenters {
                <optgroup label=(format!("{} · {}",area.name.replace('-', " "),dc.name))>
                    for world in &dc.worlds {
                        <option value=(&world.name) selected=(world.name==selected)>(&world.name)</option>
                    }
                </optgroup>
            }
        }
    })
}

/// The overview and the explorer support the same regions, data centers and worlds.
#[component]
pub(super) async fn market_select(
    cx: &Cx,
    site: &Site<'_>,
    market: &str,
) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <label class="tc-market-select"><span>"Market"</span><select name="world" data-place="true" autocomplete="off" required="required">
            if market.is_empty() {<option value="">"Select a market"</option>}
            for region in &site.state.world_helper.world_data().regions {
                <optgroup label=(&region.name)>
                    <option value=(&region.name) selected=(region.name==market)>(&region.name)" · Region"</option>
                    for dc in &region.datacenters {
                        <option value=(&dc.name) selected=(dc.name==market)>(&dc.name)" · DC"</option>
                        for w in &dc.worlds {
                            <option value=(&w.name) selected=(w.name==market)>(&w.name)</option>
                        }
                    }
                </optgroup>
            }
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
            <section><h1>"Help & guides"</h1><div class="tc-guide-grid">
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
                            <span>
                                if let Some(id)=hit.icon_id.filter(|id|*id>0) {
                                    <img loading="lazy" alt="" width="28" height="28" src=(icon(id))>
                                }
                                (destination(&hit.result_type))
                            </span>
                            <small>(hit.category.unwrap_or_default())</small>
                            (hit.title)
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
                    <button hidden="hidden" type="button" id="tc-history-clear">"Clear history"</button>
                    <button hidden="hidden" type="button" id="tc-history-cancel">"Cancel"</button>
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
