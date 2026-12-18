use super::Query;
use ::topcoat::{
    context::Cx,
    runtime::{Event, expr, signal},
    view::{HoistView, View, component, view},
};
use std::collections::BTreeMap;

/// One local, presentational switch. It never becomes a query parameter
/// or changes which fields a saved view, sort or CSV contains.
#[component]
pub(super) async fn table_tools(cx: &Cx) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <button type="button" class="tc-view-button tc-pick" popovertarget="tc-columns">"Columns"</button>
        <label class="tc-density" title="Compact table with more rows. Scroll sideways on small screens.">
            <input type="checkbox" id="tc-dense" autocomplete="off" aria-label="Dense table">
            <span>"Dense"</span>
        </label>
    })
}

// Parse old and new layout keys once, then carry only validated keys and
// finite, bounded pixel values through native GET forms and CSS.
pub(super) fn packed_widths(widths: &BTreeMap<String, f64>) -> String {
    widths
        .iter()
        .map(|(key, value)| format!("{key}.{value:.0}"))
        .collect::<Vec<_>>()
        .join(".")
}

pub(super) fn pinned_width(widths: &BTreeMap<String, f64>) -> String {
    widths
        .get("item")
        .map(|px| format!("--tc-item-min:{px:.0}px"))
        .unwrap_or_default()
}

/// Native GET works without scripts. Checked inputs are serialized in DOM
/// order, so the optional keyboard controls need no hidden state.
#[component]
pub(super) async fn column_picker(
    cx: &Cx,
    query: &Query,
    world: &str,
    options: Vec<(&'static str, &'static str, bool)>,
    widths: &str,
) -> ::topcoat::Result<impl View> {
    Ok(HoistView::new(view! {
        <div class="tc-column-panel">
            column_form(query: query, world: world, options: options, widths: widths)
        </div>
    }))
}

#[component]
async fn column_form(
    cx: &Cx,
    query: &Query,
    world: &str,
    options: Vec<(&'static str, &'static str, bool)>,
    widths: &str,
) -> ::topcoat::Result<impl View> {
    let reset = [
        ("metrics", ""),
        ("page", "1"),
        ("cols", ""),
        ("show-cols", ""),
        ("hide-cols", ""),
        ("col-order", ""),
        ("col-widths", ""),
        ("layout", ""),
        ("l", ""),
    ];
    let defaults = query.url(&reset);
    // Without scripts, clearing all checks can leave only the market and
    // language. Mark that as an explicit reset so a saved view cannot undo it.
    let keep = move |key: &str, value: &str| {
        !matches!(key, "full" | "world")
            && !reset.iter().any(|(k, _)| *k == key)
            && !value.is_empty()
    };
    let needs_marker = !query
        .0
        .iter()
        .any(|(key, value)| key != "lang" && keep(key, value));
    // Native checkboxes remain the source of truth for order and submission.
    // The adapter reports the count after restoring or reordering the DOM.
    let sizing = signal(cx, || false);
    let selected = signal(cx, String::new);
    let message = signal(cx, String::new);
    let show_count = expr!(if message.get().is_empty() {
        if selected.get().is_empty() {
            false
        } else {
            selected.get() != "0"
        }
    } else {
        false
    });
    let searchable = options.len() > 12;
    Ok(view! {
        <form id="tc-columns" method="get" data-tc-browse="true" popover="auto" aria-labelledby="tc-columns-title"
            @reset=$(|_e| sizing.set(false))
            :class=$(if sizing.get() { "tc-sizing" } else { "" })>
            for (key,value) in &query.0 {
                if keep(key, value) {
                    <input type="hidden" name=(key) value=(value)>
                }
            }
            <input type="hidden" name="world" value=(world)>
            <input type="hidden" name="col-widths" value=(widths) disabled=(widths.is_empty())>
            if needs_marker { <input type="hidden" name="page" value="1"> }
            <div class="tc-title">
                <h3 id="tc-columns-title">"Table columns"</h3>
                <button type="button" class="tc-view-button" id="tc-size-toggle"
                    :aria-pressed=$(if sizing.get() { "true" } else { "false" })
                    @click=$(|_e| sizing.toggle())>"Widths"</button>
                <button type="button" class="tc-view-button" popovertarget="tc-columns" popovertargetaction="hide" aria-label="Close columns">"×"</button>
            </div>
            if searchable {
                <input type="search" id="tc-col-find" autocomplete="off" placeholder="Find a column…"
                    aria-label="Find a column">
            }
            // Keep native checkbox markup small even with 100+ columns.
            // One client signal filters the existing labels in DOM order.
            <template id="tc-col-move">
                <button type="button" data-move="up">"↑"</button>
                <button type="button" data-move="down">"↓"</button>
            </template>
            <template id="tc-width-input">
                <input type="number" inputmode="numeric" autocomplete="off" min="60" max="800"
                    placeholder="Auto" class="tc-size-field" aria-describedby="tc-size-hint">
            </template>
            <div class="tc-size-tools">
                <span id="tc-size-hint">"Minimum width · 60–800 px"</span>
                <button type="button" class="tc-view-button" id="tc-size-reset" aria-label="Reset all column widths to automatic">"Reset all"</button>
                <button type="button" class="tc-view-button" id="tc-adjust-widths" hidden="hidden">"Resize on table"</button>
            </div>
            <div class="tc-col tc-size-first" :hidden=$(!sizing.get())>
                <label for="tc-size-item">"Item"</label>
            </div>
            <div class="tc-col-choices">
                for (key,label,checked) in options {
                    <div class="tc-col">
                        <label><input type="checkbox" name="metrics" value=(key) checked=(checked)>(label)</label>
                    </div>
                }
            </div>
            <div class="tc-controls">
                <a (crate::topcoat::intent(cx, defaults))>"Defaults"</a>
                <span role="status" id="tc-col-status"
                    @selection=$(|e: Event| selected.set(e.data))
                    @announce=$(|e: Event| message.set(e.data))>
                    <span :hidden=$(!show_count)>$(selected.get())" selected"</span>
                    $(if message.get().is_empty() {
                        if selected.get()=="0" { "Choose a column".to_owned() } else { "".to_owned() }
                    } else { message.get() })
                </span>
                <button type="submit" :disabled=$(selected.get()=="0")>"Apply"</button>
            </div>
        </form>
    })
}

/// The provider supplies the filtered count. Quick picks already caps the
/// verified set. All trades has its own count, as do the other ranked tools.
#[component]
pub(super) async fn table_pager(
    cx: &Cx,
    query: &Query,
    number: usize,
    pages: usize,
    label: &'static str,
) -> ::topcoat::Result<impl View> {
    let link = |page: usize| {
        format!(
            "{}#tc-table-page",
            query.url(&[("page", &page.to_string())])
        )
    };
    Ok(view! {
        if pages>1 || number>1 {
            <nav class="tc-pager tc-grid-pager" aria-label=(label)>
                if number>pages {
                    <a (crate::topcoat::intent(cx, link(1)))>"Return to the first page"</a>
                } else {
                    if number>1 {
                        <a rel="prev" aria-label="Previous page" (crate::topcoat::intent(cx, link(number-1)))>"←"<span>" Previous"</span></a>
                    }
                    if pages>2 {
                        <form method="get" data-tc-browse="true" action="#tc-table-page">
                            for (key,value) in &query.0 {
                                if key!="page" { <input type="hidden" name=(key) value=(value)> }
                            }
                            <label>"Page"
                                <input type="number" name="page" inputmode="numeric" required="required"
                                    min="1" max=(pages) value=(number) autocomplete="off">
                                <span>"of "(pages)</span>
                            </label>
                            <button class="tc-view-button" aria-label="Go to page">"Go"</button>
                        </form>
                    } else {
                        <span>"Page "(number)" of "(pages)</span>
                    }
                    if number<pages {
                        <a rel="next" aria-label="Next page" (crate::topcoat::intent(cx, link(number+1)))><span>"Next "</span>"→"</a>
                    }
                }
            </nav>
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::topcoat::view::ViewExt;

    async fn pager(number: usize, pages: usize) -> String {
        let cx = &Cx::new();
        let query = &Query::parse(
            &"/?scan=all&rank=profit&q=Iron+%26+Steel&page=5"
                .parse()
                .unwrap(),
        );
        view! {
            table_pager(query: query, number: number, pages: pages, label: "Results")
        }
        .single()
        .await
        .unwrap()
        .render(cx)
    }

    #[tokio::test]
    async fn next_page_follows_the_filtered_count_beyond_the_quick_pick_limit() {
        let mid = pager(5, 30).await;
        assert!(mid.contains("rel=\"next\""));
        assert!(mid.contains("page=6#tc-table-page"));
        assert!(mid.contains("page=4#tc-table-page"));
        assert!(mid.contains("name=\"scan\" value=\"all\""));
        assert!(mid.contains("name=\"rank\" value=\"profit\""));
        assert!(mid.contains("Iron &amp; Steel"));
        assert_eq!(mid.matches("name=\"page\"").count(), 1);
        assert!(!pager(5, 5).await.contains("rel=\"next\""));
        assert!(!pager(1, 3).await.contains("rel=\"prev\""));
        assert!(!pager(1, 2).await.contains("<form"));
        assert!(!pager(1, 1).await.contains("<nav"));
        assert!(pager(9, 3).await.contains("page=1#tc-table-page"));
    }
}
