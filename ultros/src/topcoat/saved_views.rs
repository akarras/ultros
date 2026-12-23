//! Saved view names, links and defaults are browser-owned. The cached
//! template is identical for every analyzer, catalog and viewer.
use ::topcoat::{
    context::Cx,
    runtime::{Event, expr, signal},
    view::{HoistView, View, ViewExt, component, view},
};
use ultros_app::i18n::{Locale, td_string};

pub(crate) async fn saved_views_template_for_locale(locale: Locale) -> ::topcoat::Result<String> {
    let is_en = locale == Locale::en;
    let heading = if is_en {
        "Saved views"
    } else {
        td_string!(locale, analyzer_saved_views)
    };
    let close_label = if is_en {
        "Close"
    } else {
        td_string!(locale, grid_close)
    };
    let intro = if is_en {
        "Save the applied filters and columns on this device."
    } else {
        td_string!(locale, guest_workspace_saved)
    };
    let cx = &Cx::new();
    let template = view! {
        <template id="tc-views-template">
            <dialog id="tc-views" aria-labelledby="tc-views-title">
                <div class="tc-title">
                    <h2 id="tc-views-title">(heading)</h2>
                    <button type="button">(close_label)</button>
                </div>
                <p class="tc-dim">(intro)</p>
                view_fields(locale: locale)
                <template id="tc-saved-row">view_row(locale: locale, classic: false)</template>
                <template id="tc-classic-row">view_row(locale: locale, classic: true)</template>
            </dialog>
        </template>
    };
    Ok(HoistView::new(template).single().await?.render(cx))
}

#[component]
async fn view_fields(cx: &Cx, locale: Locale) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let view_name_label = if is_en {
        "View name"
    } else {
        td_string!(locale, grid_view_name)
    };
    let lbl_sell_on: &'static str = if is_en {
        "Sell on"
    } else {
        td_string!(locale, recipe_analyzer_sell_world_label)
    };
    let lbl_market: &'static str = if is_en {
        "Market"
    } else {
        td_string!(locale, analyzer_picker_group_market)
    };
    let always_prefix = if is_en {
        "Always ".to_owned()
    } else {
        format!("{}: ", td_string!(locale, analyzer_pin_view_to_world))
    };
    let current_world = if is_en {
        "Current world"
    } else {
        td_string!(locale, world)
    };
    let save_label = if is_en {
        "Save"
    } else {
        td_string!(locale, save)
    };
    let desc_items: &'static str = if is_en {
        "Use these filters and columns across item categories. The link chooses the category and world."
    } else {
        td_string!(locale, analyzer_make_default_view)
    };
    let desc_exchange: &'static str = if is_en {
        "Use these filters and columns for every currency. Enter each balance separately."
    } else {
        td_string!(locale, analyzer_make_default_view)
    };
    let desc_saved: &'static str = if is_en {
        "Your beta default applies on any world. Links with their own filters still open as shared."
    } else {
        td_string!(locale, grid_view_default_saved)
    };
    let desc_unsaved: &'static str = if is_en {
        "Start this analyzer with the current filters and columns on any world. Your classic default stays unchanged."
    } else {
        td_string!(locale, analyzer_make_default_view)
    };
    let lbl_replace_default: &'static str = if is_en {
        "Replace default"
    } else {
        td_string!(locale, grid_view_make_default)
    };
    let lbl_set_default: &'static str = if is_en {
        "Set as default"
    } else {
        td_string!(locale, grid_view_make_default)
    };
    let open_default = if is_en {
        "Open default"
    } else {
        td_string!(locale, grid_view_recommended)
    };
    let clear_default = if is_en {
        "Clear default"
    } else {
        td_string!(locale, grid_view_reset_recommended)
    };
    let classic_heading = if is_en {
        "Classic views"
    } else {
        td_string!(locale, labs_topcoat_return)
    };
    let classic_note = if is_en {
        "Open here keeps compatible filters and columns. Other views open in the advanced table."
    } else {
        td_string!(locale, analyzer_saved_views)
    };
    let tool = signal(cx, String::new);
    let world = signal(cx, String::new);
    let readable = signal(cx, || true);
    let default = signal(cx, String::new);
    let saved = expr!(default.get() == "saved");
    let classic = signal(cx, || false);
    let message = signal(cx, String::new);
    Ok(view! {
        <form class="tc-controls" @tool=$(|e: Event| tool.set(e.data))
            @market=$(|e: Event| world.set(e.data)) @readable=$(|e: Event| readable.set(e.data=="true"))>
            <label>(view_name_label)<input autocomplete="off" required="required" maxlength="64"></label>
            <label :hidden=$(world.get().is_empty())>
                $(if tool.get()=="flip-finder" { lbl_sell_on } else { lbl_market })
                <select name="view-market" :disabled=$(world.get().is_empty())>
                    <option value="pin">(always_prefix)$(world.get())</option>
                    <option value="follow">(current_world)</option>
                </select>
            </label>
            <button type="submit" :disabled=$(!readable.get())>(save_label)</button>
        </form>
        <p role="status" @message=$(|e: Event| message.set(e.data))>$(message.get())</p>
        <div class="tc-saved-views"></div>
        <div class="tc-default-view" :hidden=$(default.get().is_empty())
            @landing=$(|e: Event| default.set(e.data))>
            <p class="tc-dim">
                $(if tool.get()=="items" {
                    desc_items
                } else if tool.get()=="currency-exchange" {
                    desc_exchange
                } else if saved {
                    desc_saved
                } else {
                    desc_unsaved
                })
            </p>
            <div class="tc-controls">
                <button type="button">$(if saved { lbl_replace_default } else { lbl_set_default })</button>
                <a data-topcoat-link="never" :hidden=$(!saved)>(open_default)</a>
                <button type="button" :hidden=$(!saved)>(clear_default)</button>
            </div>
        </div>
        <div class="tc-classic-views" @entries=$(|e: Event| classic.set(e.data=="true"))>
            <div :hidden=$(!classic.get())>
                <h3>(classic_heading)</h3>
                <small class="tc-dim">(classic_note)</small>
            </div>
            <div></div>
        </div>
    })
}

#[component]
async fn view_row(cx: &Cx, locale: Locale, classic: bool) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let open_here = if is_en {
        "Open here"
    } else {
        td_string!(locale, changelog_try_it)
    };
    let remove_label = if is_en {
        "Remove"
    } else {
        td_string!(locale, lists_workspace_remove)
    };
    let title = signal(cx, String::new);
    let url = signal(cx, String::new);
    let market = signal(cx, String::new);
    let local = signal(cx, String::new);
    let label = signal(cx, String::new);
    Ok(HoistView::new(view! {
        if classic{
            <div class="tc-view-pair" @title=$(|e:Event| title.set(e.data)) @url=$(|e:Event|url.set(e.data))
                @local=$(|e:Event|local.set(e.data)) @label=$(|e:Event|label.set(e.data))>
                <a class="tc-view-row" :href=$(url.get())>$(title.get())" ↗︎"</a>
                <a data-topcoat-link="never" :href=$(local.get()) :aria-label=$(label.get())>(open_here)</a>
            </div>
        }else{
            <div class="tc-view-row" @title=$(|e:Event|title.set(e.data)) @url=$(|e:Event|url.set(e.data))
                @market=$(|e:Event|market.set(e.data)) @label=$(|e:Event|label.set(e.data))>
                <div><a data-topcoat-link="never" :href=$(url.get())>$(title.get())</a><small class="tc-dim" :hidden=$(market.get().is_empty())>$(market.get())</small></div>
                <button type="button" :aria-label=$(label.get())>(remove_label)</button>
            </div>
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn saved_views_template_for_locale_localizes_japanese_and_keeps_english() {
        let en = saved_views_template_for_locale(Locale::en).await.unwrap();
        assert!(en.contains("Saved views"));
        assert!(en.contains("View name"));

        let ja = saved_views_template_for_locale(Locale::ja).await.unwrap();
        assert!(ja.contains(td_string!(Locale::ja, analyzer_saved_views)));
        assert!(ja.contains(td_string!(Locale::ja, grid_view_name)));
        assert!(ja.contains(td_string!(Locale::ja, save)));
        assert!(!ja.contains("Saved views"));
    }
}
