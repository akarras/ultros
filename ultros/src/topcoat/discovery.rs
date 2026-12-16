use super::*;

pub(super) async fn guide(site: &Site<'_>, slug: Option<&str>) -> Option<Page> {
    if let Some(slug) = slug {
        let topic = ultros_app::help_topic(slug)?;
        let content = markup! {
            <article class="tc-guide">
                <a href="/help">"← All guides"</a>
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
        };
        let mut page = site.page(topic.title.into(), topic.summary.into(), content);
        page.placement = Placement::Guide;
        Some(page)
    } else {
        let content = markup! {
            <section><h1>"Help & guides"</h1><div class="tc-guide-grid">
                for topic in ultros_app::HELP_TOPICS {
                    <a href=(format!("/help/{}",topic.slug))><small>(topic.category)</small><h2>(topic.title)</h2><p>(topic.summary)</p></a>
                }
            </div></section>
        };
        Some(site.page(
            "Help".into(),
            "Guides to Ultros market data, lists, crafting and analyzers.".into(),
            content,
        ))
    }
}

pub(super) async fn search(site: &Site<'_>) -> Option<Page> {
    let q = &site.query;
    let term = q.get("search").trim();
    if term.len() > 320 {
        return None;
    }
    let results = site.state.search_service.search(term);
    let count = results.len();
    let page = q.page(count, 40);
    let prev = q.url(&[("page", &(page - 1).to_string())]);
    let next = q.url(&[("page", &(page + 1).to_string())]);
    let content = markup! {
        <section>
            <div class="tc-title">
                <div><small>"ITEM EXPLORER"</small><h1>(term)</h1></div>
                <span>(gil(count as u64))" results"</span>
            </div>
            <a href="/items">"Browse all items"</a>
            if count==0 {<p class="tc-note">"No matches. Try a shorter name or browse a category."</p>}
            else {
                <div class="tc-scroll"><table><thead><tr><th>"Name"</th><th>"Category"</th><th>"Type"</th></tr></thead>
                <tbody>
                    for hit in results.into_iter().skip((page-1)*40).take(40) {
                        <tr><th><a href=(&hit.url)>
                            if let Some(id)=hit.url.strip_prefix("/item/").and_then(|s|s.parse::<i32>().ok()) { <img loading="lazy" alt="" src=(icon(id))> }
                            (hit.title)</a></th><td>(hit.category.unwrap_or_default())</td><td>(hit.result_type)</td></tr>
                    }
                </tbody></table></div>
                <nav class="tc-pager" aria-label="Results">
                    if page>1 {<a href=(prev)>"← Previous"</a>}
                    <span>"Page "(page)" of "(count.div_ceil(40))</span>
                    if page*40<count {<a href=(next)>"Next →"</a>}
                </nav>
            }
        </section>
    };
    Some(site.page(
        format!("{term} · Search"),
        "Search FFXIV items, recipes, vendors and market tools.".into(),
        content,
    ))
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
