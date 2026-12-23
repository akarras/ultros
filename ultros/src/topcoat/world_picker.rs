//! The template is inert until a picker opens. Each instance owns its
//! search and drill-down state, including a picker inside Market defaults.
use ::topcoat::{
    context::Cx,
    runtime::{Event, expr, signal},
    view::{HoistView, View, ViewExt, component, view},
};
use ultros_app::i18n::{Locale, td_string};

// Public and shared across requests. Only the browser knows which directory,
// saved market and permitted choices belong to the triggering select.
pub(crate) async fn picker_template_for_locale(locale: Locale) -> ::topcoat::Result<String> {
    let cx = &Cx::new();
    let template = view! {
        <template id="tc-place-template">
            <dialog id="tc-place-dialog" aria-labelledby="wp-title" aria-describedby="wp-current">
                picker_body(locale: locale)
                <template id="wp-region">choice(locale: locale, branch: true, search: false)</template>
                <template id="wp-leaf">choice(locale: locale, branch: false, search: false)</template>
                <template id="wp-result">choice(locale: locale, branch: false, search: true)</template>
                <template id="wp-scope"><button type="button" class="wp-scope"></button></template>
            </dialog>
        </template>
    };
    Ok(HoistView::new(template).single().await?.render(cx))
}

#[component]
async fn picker_body(cx: &Cx, locale: Locale) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let title = if is_en {
        "Choose a market"
    } else {
        td_string!(locale, a11y_choose_world)
    };
    let close_aria = if is_en {
        "Close picker"
    } else {
        td_string!(locale, grid_close)
    };
    let search_placeholder = if is_en {
        "Search by name"
    } else {
        td_string!(locale, chart_filter_search)
    };
    let search_aria = if is_en {
        "Find a world, data center or region"
    } else {
        td_string!(locale, alert_drawer_world_label)
    };
    let clear_aria = if is_en {
        "Clear search"
    } else {
        td_string!(locale, search_box_clear_tooltip)
    };
    let region_label = if is_en {
        "Region"
    } else {
        td_string!(locale, region)
    };
    let dc_label = if is_en {
        "Data center"
    } else {
        td_string!(locale, datacenter)
    };
    let world_label = if is_en {
        "World"
    } else {
        td_string!(locale, world)
    };
    let no_matches = if is_en {
        "No matches. Try a different name or clear the search.".to_owned()
    } else {
        td_string!(locale, a11y_no_worlds).to_owned()
    };
    let (count_pre, count_one, count_many) = if is_en {
        (String::new(), " match".to_owned(), " matches".to_owned())
    } else {
        let tpl = td_string!(locale, vendor_resale_results_count, n = "\0");
        match tpl.split_once('\0') {
            Some((pre, suf)) => (pre.to_owned(), suf.to_owned(), suf.to_owned()),
            None => (String::new(), format!(" {tpl}"), format!(" {tpl}")),
        }
    };
    let empty_text = String::new();
    let home_prefix = if is_en {
        "Home · ".to_owned()
    } else {
        format!("{} · ", td_string!(locale, home_world))
    };
    let query = signal(cx, String::new);
    let step = signal(cx, String::new);
    let count = signal(cx, String::new);
    let region = signal(cx, String::new);
    let center = signal(cx, String::new);
    let reset = signal(cx, String::new);
    let home = signal(cx, String::new);
    let searching = expr!(!query.get().trim().is_empty());
    Ok(view! {
        <div class="wp-head">
            <div class="wp-intro">
                <h2 id="wp-title" class="wp-title">(title)</h2>
                <p id="wp-current" class="wp-current"></p>
            </div>
            <button type="button" class="wp-close" aria-label=(close_aria)></button>
        </div>
        <div class="wp-search">
            <input type="search" placeholder=(search_placeholder) aria-label=(search_aria)
                autocomplete="off" spellcheck="false" @input=$(|e: Event| query.set(e.target.value))>
            <button type="button" class="wp-close" aria-label=(clear_aria) :hidden=$(query.get().is_empty())></button>
        </div>
        <div class="wp-viewport">
            <div class="wp-browse" :inert=$(searching) @levelchange=$(|e: Event| step.set(e.data))>
                <div class="wp-tabs" @region=$(|e:Event|region.set(e.data)) @center=$(|e:Event|center.set(e.data))>
                    for (key, name) in [("0", region_label), ("1", dc_label)] {
                        <button class="wp-tab" type="button" aria-controls=(format!("wp-group-{key}"))
                            :hidden=$(if key=="0"{region.get().is_empty()}else{center.get().is_empty()})
                            :aria-expanded=$(if step.get() == key { "true" } else { "false" })
                            @click=$(|e: Event| step.set(if step.get() == key { e.current_target.value } else { key.to_owned() }))>
                            <span>(name)</span><strong>$(if key=="0"{region.get()}else{center.get()})</strong>
                        </button>
                    }
                </div>
                <div class="wp-columns">
                    for (key, name) in [("0", region_label), ("1", dc_label), ("2", world_label)] {
                        <section class="wp-column" id=(format!("wp-group-{key}")) data-level=(key)
                            aria-labelledby=(format!("wp-level-{key}")) :data-shown=$(step.get() == key)>
                            <h3 id=(format!("wp-level-{key}"))>(name)</h3>
                            <div class="wp-grid"></div>
                        </section>
                    }
                </div>
                <div class="wp-all"></div>
            </div>
            <div class="wp-results" :hidden=$(!searching)>
                <p class="wp-status" role="status" @matches=$(|e: Event| count.set(e.data))>
                    $(if count.get() == "0" { empty_text } else { count_pre })
                    $(if count.get() == "0" { no_matches } else { count.get() })
                    $(if count.get() == "0" { empty_text } else if count.get() == "1" { count_one } else { count_many })
                </p>
                <div class="wp-list"></div>
            </div>
        </div>
        <div class="wp-tools" @resetlabel=$(|e:Event|reset.set(e.data)) @homeworld=$(|e:Event|home.set(e.data))>
            <button type="button" class="wp-reset" :hidden=$(reset.get().is_empty())>$(reset.get())</button>
            <button type="button" class="wp-home" :hidden=$(home.get().is_empty())>(home_prefix)$(home.get())</button>
        </div>
    })
}

#[component]
async fn choice(
    cx: &Cx,
    locale: Locale,
    branch: bool,
    search: bool,
) -> ::topcoat::Result<impl View> {
    let home_badge: &'static str = if locale == Locale::en {
        "Home"
    } else {
        td_string!(locale, home_world)
    };
    let label = signal(cx, String::new);
    let parent = signal(cx, String::new);
    let active = signal(cx, || false);
    let status = signal(cx, String::new);
    Ok(HoistView::new(view! {
        if branch {
            <button type="button" class="wp-item" @label=$(|e:Event|label.set(e.data)) @selected=$(|e:Event|active.set(e.data=="true"))
                :aria-pressed=$(if active.get(){"true"}else{"false"})>$(label.get())</button>
        }else{
            <button type="button" class="wp-item" @label=$(|e:Event|label.set(e.data)) @parent=$(|e:Event|parent.set(e.data))
                @status=$(|e:Event|status.set(e.data)) :aria-current=$(status.get()=="current")>
                if search{ <span><strong>$(label.get())</strong><small>$(parent.get())</small></span> }else{ $(label.get()) }
                <span class="wp-badge" :hidden=$(status.get()!="home")>$(if status.get()=="home"{home_badge}else{""})</span>
            </button>
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn picker_template_for_locale_localizes_japanese_and_keeps_english() {
        let en = picker_template_for_locale(Locale::en).await.unwrap();
        assert!(en.contains("Choose a market"));
        assert!(en.contains("Data center"));

        let ja = picker_template_for_locale(Locale::ja).await.unwrap();
        assert!(ja.contains(td_string!(Locale::ja, a11y_choose_world)));
        assert!(ja.contains(td_string!(Locale::ja, datacenter)));
        assert!(ja.contains(td_string!(Locale::ja, region)));
        assert!(!ja.contains("Choose a market"));
    }
}
