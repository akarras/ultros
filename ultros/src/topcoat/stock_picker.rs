//! No account or inventory values are needed to render the shared stock
//! template. The browser supplies counts after opening the editor.
use ::topcoat::{
    context::Cx,
    runtime::{Event, expr, signal},
    view::{HoistView, View, ViewExt, component, view},
};
use ultros_app::i18n::{Locale, td_string};

pub(crate) async fn stock_template_for_locale(locale: Locale) -> ::topcoat::Result<String> {
    let cx = &Cx::new();
    let template = view! {
        <template id="tc-stock-template">
            <dialog id="tc-stock-dialog" class="tc-stock-dialog" aria-labelledby="tc-stock-heading">
                stock_fields(locale: locale)
                <template id="tc-stock-row">
                    <label>
                        <img width="28" height="28" loading="lazy" alt="">
                        <span></span>
                        <input type="number" inputmode="numeric" min="0" max="2147483647" step="1" placeholder="0">
                    </label>
                </template>
            </dialog>
        </template>
    };
    Ok(HoistView::new(template).single().await?.render(cx))
}

#[component]
async fn stock_fields(cx: &Cx, locale: Locale) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let lbl_consent_heading: &'static str = if is_en {
        "Use on-hand materials?"
    } else {
        td_string!(locale, recipe_analyzer_filter_use_on_hand_label)
    };
    let lbl_heading: &'static str = if is_en {
        "On-hand materials"
    } else {
        td_string!(locale, on_hand_heading)
    };
    let close_label = if is_en {
        "Close"
    } else {
        td_string!(locale, grid_close)
    };
    let allow_label = if is_en {
        "Use for this tab"
    } else {
        td_string!(locale, recipe_analyzer_filter_use_on_hand_label)
    };
    let cancel_label = if is_en {
        "Cancel"
    } else {
        td_string!(locale, cancel)
    };
    let form_intro = if is_en {
        "Saved in this browser. Enter what you already have. Set a quantity to zero to remove it."
    } else {
        td_string!(locale, tooltip_use_on_hand)
    };
    let search_placeholder = if is_en {
        "Find materials…"
    } else {
        td_string!(locale, create_alert_search_placeholder)
    };
    let search_aria = if is_en {
        "Find materials"
    } else {
        td_string!(locale, search_box_aria_label)
    };
    let nav_aria = if is_en {
        "Saved materials"
    } else {
        td_string!(locale, on_hand_heading)
    };
    let prev_label = if is_en { "Previous" } else { "←" };
    let prev_aria = if is_en {
        "Previous"
    } else {
        td_string!(locale, not_found_go_back)
    };
    let next_label = if is_en { "Next" } else { "→" };
    let next_aria = if is_en {
        "Next"
    } else {
        td_string!(locale, item_explorer_load_next_page)
    };
    let (on_hand_pre, on_hand_post) = if is_en {
        (String::new(), String::new())
    } else {
        let tpl = td_string!(locale, related_recipe_ingredient_on_hand, count = "\0");
        match tpl.split_once('\0') {
            Some((pre, suf)) => (pre.to_owned(), suf.to_owned()),
            None => (String::new(), format!(" {tpl}")),
        }
    };
    let use_on_hand_desc = td_string!(locale, tooltip_use_on_hand);
    let unsaved_one = if is_en {
        " unsaved change".to_owned()
    } else {
        format!(" · {}", td_string!(locale, device_runtime_unsaved))
    };
    let unsaved_many = if is_en {
        " unsaved changes".to_owned()
    } else {
        format!(" · {}", td_string!(locale, device_runtime_unsaved))
    };
    let empty_text = String::new();
    let save_label = if is_en {
        "Save quantities"
    } else {
        td_string!(locale, save)
    };
    let stop_label = if is_en {
        "Stop using stock in this tab"
    } else {
        td_string!(locale, clear_all)
    };
    let amount = signal(cx, String::new);
    let consent = expr!(!amount.get().is_empty());
    let allowed = signal(cx, || false);
    let changes = signal(cx, String::new);
    let issue = signal(cx, String::new);
    let page = signal(cx, String::new);
    let pages = signal(cx, String::new);
    Ok(view! {
        <div class="tc-title">
            <h2 id="tc-stock-heading" @consent=$(|e: Event| amount.set(e.data))>
                $(if consent { lbl_consent_heading } else { lbl_heading })
            </h2>
            <button type="button" data-close="true">(close_label)</button>
        </div>
        <div :hidden=$(!consent)>
            if is_en {
                <p>"Ultros will use "$(amount.get())" saved material "
                    $(if amount.get() == "1" { "quantity" } else { "quantities" })
                    " to estimate your remaining costs. This sends item IDs and counts to Ultros for calculations in this tab. They stay out of links and saved filters."
                </p>
            } else {
                <p>(on_hand_pre)$(amount.get())(on_hand_post)" — "(use_on_hand_desc)</p>
            }
            <div class="tc-controls">
                <button type="button" data-allow="true">(allow_label)</button>
                <button type="button" data-close="true">(cancel_label)</button>
            </div>
        </div>
        <form :hidden=$(consent) @permitted=$(|e: Event| allowed.set(e.data == "true"))>
            <p>(form_intro)</p>
            <input type="search" placeholder=(search_placeholder) aria-label=(search_aria) autocomplete="off">
            <div class="tc-stock-rows"></div>
            <nav class="tc-controls" aria-label=(nav_aria) :hidden=$(pages.get().is_empty())
                @page=$(|e: Event| page.set(e.data)) @pages=$(|e: Event| pages.set(e.data))>
                <button type="button" value="back" aria-label=(prev_aria) :hidden=$(page.get()=="1")>(prev_label)</button>
                <span>$(page.get())" / "$(pages.get())</span>
                <button type="button" value="next" aria-label=(next_aria) :hidden=$(page.get()==pages.get())>(next_label)</button>
            </nav>
            <p role="status" @problem=$(|e: Event| issue.set(e.data))
                @changes=$(|e: Event| {
                    changes.set(e.data);
                    issue.set("".to_owned());
                })>
                $(if !issue.get().is_empty() { issue.get() } else { changes.get() })
                $(if !issue.get().is_empty() { empty_text } else if changes.get().is_empty() { empty_text }
                    else if changes.get()=="1" { unsaved_one } else { unsaved_many })
            </p>
            <div class="tc-controls">
                <button type="submit">(save_label)</button>
                <button type="button" data-close="true">(cancel_label)</button>
                <button type="button" data-stop="true" :hidden=$(!allowed.get())>(stop_label)</button>
            </div>
        </form>
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stock_template_for_locale_localizes_japanese_and_keeps_english() {
        let en = stock_template_for_locale(Locale::en).await.unwrap();
        assert!(en.contains("On-hand materials"));
        assert!(en.contains("Save quantities"));

        let ja = stock_template_for_locale(Locale::ja).await.unwrap();
        assert!(ja.contains(td_string!(Locale::ja, on_hand_heading)));
        assert!(ja.contains(td_string!(Locale::ja, save)));
        assert!(ja.contains(td_string!(Locale::ja, cancel)));
        assert!(!ja.contains("On-hand materials"));
    }
}
