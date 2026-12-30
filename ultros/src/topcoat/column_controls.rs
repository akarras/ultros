use super::Query;
use ::topcoat::{
    context::Cx,
    runtime::{Event, expr, signal},
    view::{HoistView, View, component, view},
};
use std::collections::BTreeMap;
use ultros_app::i18n::{Locale, td_string};

/// One local, presentational switch. It never becomes a query parameter
/// or changes which fields a saved view, sort or CSV contains.
#[component]
pub(super) async fn table_tools(cx: &Cx) -> ::topcoat::Result<impl View> {
    Ok(view! { table_tools_in(locale: Locale::en) })
}

#[component]
pub(super) async fn table_tools_in(cx: &Cx, locale: Locale) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let columns_label = if is_en {
        "Columns"
    } else {
        td_string!(locale, analyzer_columns_button)
    };
    let dense_title = if is_en {
        "Compact table with more rows. Scroll sideways on small screens."
    } else {
        td_string!(locale, a11y_compact_results)
    };
    let dense_aria = if is_en {
        "Dense table"
    } else {
        td_string!(locale, a11y_compact_results)
    };
    let dense_label = if is_en {
        "Dense"
    } else {
        td_string!(locale, a11y_compact_results)
    };
    Ok(view! {
        <button type="button" class="tc-view-button tc-pick" popovertarget="tc-columns">(columns_label)</button>
        <label class="tc-density" title=(dense_title)>
            <input type="checkbox" id="tc-dense" autocomplete="off" aria-label=(dense_aria)>
            <span>(dense_label)</span>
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
    Ok(view! {
        column_picker_in(
            locale: Locale::en,
            query: query,
            world: world,
            options: options,
            widths: widths
        )
    })
}

#[component]
pub(super) async fn column_picker_in(
    cx: &Cx,
    locale: Locale,
    query: &Query,
    world: &str,
    options: Vec<(&'static str, &'static str, bool)>,
    widths: &str,
    #[default] unavailable: Vec<&'static str>,
) -> ::topcoat::Result<impl View> {
    Ok(HoistView::new(view! {
        <div class="tc-column-panel">
            column_form(locale: locale, query: query, world: world, options: options, widths: widths, unavailable: unavailable)
            column_menu(locale: locale)
        </div>
    }))
}

/// The menu on a right-clicked heading. workspace-headings.js places it and
/// makes the change, which the picker can also make.
#[component]
async fn column_menu(cx: &Cx, locale: Locale) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <div id="tc-column-menu" popover="auto" role="group">
            <button type="button" value="fit">(td_string!(locale, grid_auto_fit))</button>
            <button type="button" value="left">(td_string!(locale, grid_move_left))</button>
            <button type="button" value="right">(td_string!(locale, grid_move_right))</button>
            <button type="button" value="hide">(td_string!(locale, grid_hide_column))</button>
        </div>
    })
}

#[component]
async fn column_form(
    cx: &Cx,
    locale: Locale,
    query: &Query,
    world: &str,
    options: Vec<(&'static str, &'static str, bool)>,
    widths: &str,
    unavailable: Vec<&'static str>,
) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let title_label = if is_en {
        "Table columns"
    } else {
        td_string!(locale, analyzer_columns_button)
    };
    let widths_label = if is_en {
        "Widths"
    } else {
        td_string!(locale, grid_set_width)
    };
    let close_aria = if is_en {
        "Close columns"
    } else {
        td_string!(locale, grid_close)
    };
    let search_placeholder = if is_en {
        "Find a column…"
    } else {
        td_string!(locale, analyzer_columns_search)
    };
    let search_aria = if is_en {
        "Find a column"
    } else {
        td_string!(locale, analyzer_columns_search)
    };
    let auto_placeholder = if is_en {
        "Auto"
    } else {
        td_string!(locale, grid_auto_fit)
    };
    let size_hint = if is_en {
        "Minimum width · 60–800 px".to_owned()
    } else {
        format!("{} · 60–800", td_string!(locale, grid_width))
    };
    let reset_all_aria = if is_en {
        "Reset all column widths to automatic"
    } else {
        td_string!(locale, grid_reset_width)
    };
    let reset_all_label = if is_en {
        "Reset all"
    } else {
        td_string!(locale, grid_reset_layout)
    };
    let resize_on_table = if is_en {
        "Resize on table"
    } else {
        td_string!(locale, grid_resize_hint)
    };
    let item_label = if is_en {
        "Item"
    } else {
        td_string!(locale, item)
    };
    let defaults_label = if is_en {
        "Defaults"
    } else {
        td_string!(locale, analyzer_columns_picker_reset)
    };
    let (sel_prefix, sel_suffix) = if is_en {
        (String::new(), " selected".to_owned())
    } else {
        let tpl = td_string!(locale, lists_workspace_selected, count = "\0");
        match tpl.split_once('\0') {
            Some((pre, suf)) => (pre.to_owned(), suf.to_owned()),
            None => (String::new(), format!(" {tpl}")),
        }
    };
    let choose_col = if is_en {
        "Choose a column".to_owned()
    } else {
        td_string!(locale, analyzer_columns_add).to_owned()
    };
    let empty_text = String::new();
    let apply_label = if is_en {
        "Apply"
    } else {
        td_string!(locale, lists_shop_confirm_route)
    };
    let reset = [
        ("metrics", ""),
        (query.grid_page_key(), "1"),
        ("cols", ""),
        ("show-cols", ""),
        ("hide-cols", ""),
        ("col-order", ""),
        ("col-widths", ""),
        ("layout", ""),
        ("l", ""),
    ];
    let defaults = query.grid_url(&reset);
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
        // A live table takes the picker's word for its columns, so a browser
        // must not bring back checks from before a reload.
        <form id="tc-columns" method="get" action=(query.grid_action()) data-tc-browse="true" autocomplete="off" popover="auto" aria-labelledby="tc-columns-title"
            @reset=$(|_e| sizing.set(false))
            :class=$(if sizing.get() { "tc-sizing" } else { "" })>
            for (key,value) in &query.0 {
                if keep(key, value) {
                    <input type="hidden" name=(key) value=(value)>
                }
            }
            <input type="hidden" name="world" value=(world)>
            <input type="hidden" name="col-widths" value=(widths) disabled=(widths.is_empty())>
            if needs_marker { <input type="hidden" name=(query.grid_page_key()) value="1"> }
            <div class="tc-title">
                <h3 id="tc-columns-title">(title_label)</h3>
                <button type="button" class="tc-view-button" id="tc-size-toggle"
                    :aria-pressed=$(if sizing.get() { "true" } else { "false" })
                    @click=$(|_e| sizing.toggle())>(widths_label)</button>
                <button type="button" class="tc-view-button" popovertarget="tc-columns" popovertargetaction="hide" aria-label=(close_aria)>"×"</button>
            </div>
            if searchable {
                <input type="search" id="tc-col-find" autocomplete="off" placeholder=(search_placeholder)
                    aria-label=(search_aria)>
            }
            // Keep native checkbox markup small even with 100+ columns.
            // One client signal filters the existing labels in DOM order.
            <template id="tc-col-move">
                <button type="button" data-move="up">"↑"</button>
                <button type="button" data-move="down">"↓"</button>
            </template>
            <template id="tc-width-input">
                <input type="number" inputmode="numeric" autocomplete="off" min="60" max="800"
                    placeholder=(auto_placeholder) class="tc-size-field" aria-describedby="tc-size-hint">
            </template>
            <div class="tc-size-tools">
                <span id="tc-size-hint">(size_hint)</span>
                <button type="button" class="tc-view-button" id="tc-size-reset" aria-label=(reset_all_aria)>(reset_all_label)</button>
                <button type="button" class="tc-view-button" id="tc-adjust-widths" hidden="hidden">(resize_on_table)</button>
            </div>
            <div class="tc-col tc-size-first" :hidden=$(!sizing.get())>
                <label for="tc-size-item">(item_label)</label>
            </div>
            <div class="tc-col-choices">
                for (key,label,checked) in options {
                    let absent = unavailable.contains(&key);
                    let fixed = absent || (query.grid_page_key() == "items-page" && key == "price");
                    <div class="tc-col">
                        <label>
                            <input type="checkbox" name="metrics" value=(key) checked=(checked) disabled=(fixed)>(label)
                            if absent {
                                <small>(if key=="world" { td_string!(locale, item_explorer_column_single_world) } else { td_string!(locale, item_explorer_column_unavailable) })</small>
                            }
                        </label>
                        // A disabled checkbox is omitted from a native GET.
                        if fixed && checked { <input type="hidden" name="metrics" value=(key)> }
                    </div>
                }
            </div>
            <div class="tc-controls">
                <a (crate::topcoat::intent(cx, defaults))>(defaults_label)</a>
                <span role="status" id="tc-col-status"
                    @selection=$(|e: Event| selected.set(e.data))
                    @announce=$(|e: Event| message.set(e.data))>
                    <span :hidden=$(!show_count)>(sel_prefix)$(selected.get())(sel_suffix)</span>
                    $(if message.get().is_empty() {
                        if selected.get()=="0" { choose_col } else { empty_text }
                    } else { message.get() })
                </span>
                <button type="submit" :disabled=$(selected.get()=="0")>(apply_label)</button>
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
    Ok(view! {
        table_pager_in(
            locale: Locale::en,
            query: query,
            number: number,
            pages: pages,
            label: label
        )
    })
}

#[component]
pub(super) async fn table_pager_in(
    cx: &Cx,
    locale: Locale,
    query: &Query,
    number: usize,
    pages: usize,
    label: &'static str,
) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let first_page_label = if is_en {
        "Return to the first page"
    } else {
        td_string!(locale, not_found_go_back)
    };
    let prev_aria = if is_en {
        "Previous page"
    } else {
        td_string!(locale, not_found_go_back)
    };
    let prev_text = if is_en { " Previous" } else { "" };
    let next_aria = if is_en {
        "Next page"
    } else {
        td_string!(locale, item_explorer_load_next_page)
    };
    let next_text = if is_en { "Next " } else { "" };
    let page_label = if is_en {
        "Page"
    } else {
        td_string!(locale, search_type_page)
    };
    let of_sep = if is_en { "of " } else { "/ " };
    let plain_page = if is_en {
        format!("Page {number} of {pages}")
    } else {
        format!("{page_label} {number} / {pages}")
    };
    let go_label = if is_en {
        "Go"
    } else {
        td_string!(locale, lists_shop_confirm_route)
    };
    let go_aria = if is_en {
        "Go to page"
    } else {
        td_string!(locale, lists_shop_confirm_route)
    };
    let link = |page: usize| {
        format!(
            "{}#tc-table-page",
            query.url(&[(query.grid_page_key(), &page.to_string())])
        )
    };
    Ok(view! {
        if pages>1 || number>1 {
            <nav class="tc-pager tc-grid-pager" aria-label=(label)>
                if number>pages {
                    <a (crate::topcoat::intent(cx, link(1)))>(first_page_label)</a>
                } else {
                    if number>1 {
                        <a rel="prev" aria-label=(prev_aria) (crate::topcoat::intent(cx, link(number-1)))>"←" if !prev_text.is_empty() {<span>(prev_text)</span>}</a>
                    }
                    if pages>2 {
                        <form method="get" data-tc-browse="true" action="#tc-table-page">
                            for (key,value) in &query.0 {
                                if key!=query.grid_page_key() { <input type="hidden" name=(key) value=(value)> }
                            }
                            <label>(page_label)
                                <input type="number" name=(query.grid_page_key()) inputmode="numeric" required="required"
                                    min="1" max=(pages) value=(number) autocomplete="off">
                                <span>(of_sep)(pages)</span>
                            </label>
                            <button class="tc-view-button" aria-label=(go_aria)>(go_label)</button>
                        </form>
                    } else {
                        <span>(plain_page)</span>
                    }
                    if number<pages {
                        <a rel="next" aria-label=(next_aria) (crate::topcoat::intent(cx, link(number+1)))>if !next_text.is_empty(){<span>(next_text)</span>}"→"</a>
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

    #[tokio::test]
    async fn job_columns_submit_fixed_and_unavailable_selections_in_order() {
        let cx = &Cx::new();
        let query = &Query::parse(
            &"/items/jobset/SAM?page=2&items-page=3&show-non-market=true"
                .parse()
                .unwrap(),
        );
        let options = vec![
            ("world", "Best world", true),
            ("price", "NQ", true),
            ("vendor", "Vendor", false),
        ];
        let html = view! {
            column_form(locale: Locale::en, query: query, world: "Gilgamesh", options: options,
                widths: "world.170", unavailable: vec!["world", "vendor"])
        }
        .single()
        .await
        .unwrap()
        .render(cx);
        assert!(html.contains(r##"action="#tc-jobset-other""##));
        assert!(html.contains(r#"name="page" value="2""#));
        assert!(html.contains(r#"name="show-non-market" value="true""#));
        assert!(!html.contains(r#"name="items-page""#));
        let hidden = |key| format!(r#"type="hidden" name="metrics" value="{key}""#);
        assert!(html.find(&hidden("world")).unwrap() < html.find(&hidden("price")).unwrap());
        assert!(!html.contains(&hidden("vendor")));
        assert!(html.contains(td_string!(Locale::en, item_explorer_column_single_world)));
    }

    #[tokio::test]
    async fn column_controls_localize_for_japanese() {
        let cx = &Cx::new();
        let tools_ja = view! { table_tools_in(locale: Locale::ja) }
            .single()
            .await
            .unwrap()
            .render(cx);
        assert!(tools_ja.contains(td_string!(Locale::ja, analyzer_columns_button)));
        assert!(tools_ja.contains(td_string!(Locale::ja, a11y_compact_results)));

        let query = &Query::parse(&"/?page=2".parse().unwrap());
        let pager_ja = view! {
            table_pager_in(locale: Locale::ja, query: query, number: 2, pages: 5, label: "ページ")
        }
        .single()
        .await
        .unwrap()
        .render(cx);
        assert!(pager_ja.contains(td_string!(Locale::ja, search_type_page)));
        assert!(pager_ja.contains(td_string!(Locale::ja, lists_shop_confirm_route)));
    }
}
