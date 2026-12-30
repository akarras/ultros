//! The public template contains no list, account or item data. Those values
//! come from the page and the authenticated list request on each open.
use super::i18n;
use ::topcoat::{
    context::Cx,
    runtime::{Event, expr, signal},
    view::{HoistView, View, ViewExt, component, view},
};
use ultros_app::i18n::{Locale, td_string};

/// A result with no material table can carry the same picker rows in one
/// escaped data attribute. Keep the tuple order in sync with registerListActions.
pub(super) fn batch_items(
    data: &'static xiv_gen::Data,
    items: impl IntoIterator<Item = (i32, i32, Option<bool>)>,
) -> Option<String> {
    let rows = items
        .into_iter()
        .filter(|&(id, quantity, _)| {
            id > 0 && quantity > 0 && xiv_gen_db::data().items.contains_key(&xiv_gen::ItemId(id))
        })
        .map(|(id, quantity, hq)| {
            (
                id,
                quantity,
                super::list_quality(id, hq),
                i18n::item_name_in(data, id),
            )
        })
        .collect::<Vec<_>>();
    if rows.is_empty() {
        return None;
    }
    serde_json::to_string(&rows).ok()
}

pub(crate) async fn list_picker_template_for_locale(locale: Locale) -> ::topcoat::Result<String> {
    let cx = &Cx::new();
    let is_en = locale == Locale::en;
    let title = td_string!(locale, add_to_list_tooltip);
    let close_label = td_string!(locale, close);
    let editor_link = if is_en {
        "Create a list or use the full editor →".to_owned()
    } else {
        format!("{} →", td_string!(locale, create_list))
    };
    let template = view! {
        <template id="tc-add-template">
            <dialog id="tc-add" aria-labelledby="tc-add-title">
                <div class="tc-title">
                    <h2 id="tc-add-title">(title)</h2>
                    <form method="dialog"><button>(close_label)</button></form>
                </div>
                picker_form(locale: locale)
                <p role="status" id="tc-add-status"></p>
                <a id="tc-editor" href="/list">(editor_link)</a>
                <template id="tc-add-row-template">
                    <div class="tc-add-row">
                        batch_fields(import:false, locale: locale)
                    </div>
                </template>
            </dialog>
        </template>
    };
    Ok(HoistView::new(template).single().await?.render(cx))
}

pub(crate) async fn import_template_for_locale(locale: Locale) -> ::topcoat::Result<String> {
    let cx = &Cx::new();
    let template = view! {
        <template>
            <dialog id="tc-import" aria-labelledby="tc-import-label">
                import_forms(locale: locale)
                <template id="tc-import-row"><div>batch_fields(import:true, locale: locale)</div></template>
            </dialog>
        </template>
    };
    Ok(HoistView::new(template).single().await?.render(cx))
}

#[component]
async fn import_forms(cx: &Cx, locale: Locale) -> ::topcoat::Result<impl View> {
    // An unconfirmed write is terminal. Only closing the dialog is safe.
    let phase = signal(cx, || "paste".to_owned());
    let selected = signal(cx, || false);
    let checking = expr!(phase.get() == "checking");
    let saving = expr!(phase.get() == "saving");
    let review = expr!(phase.get() == "review");
    let is_en = locale == Locale::en;
    let heading = if is_en {
        "Import items"
    } else {
        td_string!(locale, list_view_tooltip_import_item)
    };
    let close_label = td_string!(locale, close);
    let cancel_label = td_string!(locale, cancel);
    let paste_label = if is_en {
        "Paste a MakePlace list or one item per line"
    } else {
        td_string!(locale, list_view_make_place)
    };
    let placeholder = if is_en {
        "Eastern Indoor Pond: 2\nRuby Red Dye: 7".to_owned()
    } else {
        let data = i18n::data_for_locale(locale);
        format!(
            "{}: 2\n{}: 7",
            i18n::item_name_in(data, 33258),
            i18n::item_name_in(data, 5057)
        )
    };
    let source_hint = if is_en {
        "Include Furniture and Dyes. Skip the combined breakdown. Only item names are sent for matching."
    } else {
        td_string!(locale, make_place_instructions)
    };
    let preview_button = if is_en {
        "Preview items"
    } else {
        td_string!(locale, lists_recipe_preview_action)
    };
    let preview_hint = if is_en {
        "Quantities add to existing rows. Review the amounts or uncheck items to leave them out."
    } else {
        td_string!(locale, lists_workspace_recipe_add_hint)
    };
    let back_label = if is_en {
        "Back to text"
    } else {
        td_string!(locale, not_found_go_back)
    };
    let add_label = td_string!(locale, add_to_list_tooltip);
    Ok(view! {
        <div class="tc-title"><h2 id="tc-import-label">(heading)</h2>
            <button type="button" class="tc-view-button" data-close="true" :disabled=$(saving)>
                $(if phase.get()=="failed" { close_label } else { cancel_label })
            </button>
        </div>
        <form class="tc-controls" data-source="true" @phase=$(|e: Event| phase.set(e.data))
            :hidden=$(if checking { false } else { phase.get()!="paste" })>
            <label>(paste_label)
                <textarea required="required" maxlength="65536" rows="7" spellcheck="false" :readonly=$(checking)
                    placeholder=(placeholder)></textarea>
            </label>
            <p>(source_hint)</p>
            <button type="submit" :disabled=$(checking)>(preview_button)</button>
        </form>
        <form class="tc-controls" data-preview="true" @selection=$(|e: Event| selected.set(e.data!="0"))
            :hidden=$(if checking { true } else { phase.get()=="paste" })>
            <p>(preview_hint)</p>
            <div class="tc-preview-rows" :inert=$(!review)></div>
            <button type="button" data-back="true" :disabled=$(!review) @click=$(|_e| phase.set("paste".to_owned()))>(back_label)</button>
            <button type="submit" :disabled=$(if review { !selected.get() } else { true })>(add_label)</button>
        </form>
        <output role="status"></output>
    })
}

#[component]
async fn picker_form(cx: &Cx, locale: Locale) -> ::topcoat::Result<impl View> {
    // An empty mode covers loading, saving and completed requests. No submit
    // or required input is active until we have at least one writable list.
    let mode = signal(cx, String::new);
    let creating = signal(cx, || false);
    let selected = signal(cx, || true);
    let single = expr!(mode.get() == "single");
    let batch = expr!(mode.get() == "batch");
    let needs_name = expr!(if mode.get().is_empty() {
        false
    } else {
        creating.get()
    });
    let is_en = locale == Locale::en;
    let list_label = td_string!(locale, list_shop_shopping_list);
    let new_device_label = if is_en {
        "New device list"
    } else {
        td_string!(locale, guest_workspace_new_name)
    };
    let batch_legend = if is_en {
        "Items to add"
    } else {
        td_string!(locale, lists_workspace_add_items_label)
    };
    let quantity_label = td_string!(locale, list_view_quantity);
    let quality_label = td_string!(locale, lists_workspace_quality);
    let device_new = td_string!(locale, guest_workspace_create);
    let device_saved = td_string!(locale, guest_workspace_saved);
    let add_label = td_string!(locale, add_to_list_tooltip);
    Ok(view! {
        <form id="tc-add-form" class="tc-controls" :hidden=$(mode.get().is_empty())
            @mode=$(|e: Event| {
                mode.set(e.data);
                selected.set(true);
            })>
            <label>(list_label)
                <select name="destination" required="required" :disabled=$(mode.get().is_empty())
                    data-device-new=(device_new) data-device-saved=(device_saved)
                    @change=$(|e: Event| creating.set(e.target.value == "new-device"))></select>
            </label>
            <label :hidden=$(!needs_name)>(new_device_label)
                <input name="local-name" maxlength="100" placeholder=(list_label)
                    :disabled=$(!needs_name) :required=$(needs_name)>
            </label>
            <fieldset id="tc-batch" :hidden=$(!batch) :disabled=$(!batch)
                data-quantity=(quantity_label) data-quality=(quality_label)
                @selection=$(|e: Event| selected.set(e.data != "0"))>
                <legend>(batch_legend)</legend>
                <div class="tc-batch-items"></div>
            </fieldset>
            <label :hidden=$(!single)>(quantity_label)
                <input name="quantity" type="number" required="required" min="1" max=(i32::MAX) value="1" :disabled=$(!single)>
            </label>
            <label :hidden=$(!single)>(quality_label)
                <select name="quality" :disabled=$(!single)>
                    quality_options(locale: locale)
                </select>
            </label>
            <button type="submit" :disabled=$(if batch { !selected.get() } else { !single })>(add_label)</button>
        </form>
    })
}

#[component]
async fn batch_fields(cx: &Cx, import: bool, locale: Locale) -> ::topcoat::Result<impl View> {
    // Each cloned row has its own scope and can safely reuse the same IDs.
    let included = signal(cx, || true);
    Ok(view! {
        <label>
            <input type="checkbox" checked="checked" @change=$(|e: Event| included.set(e.target.checked))>
            <span></span>
        </label>
        <input type="number" min="1" max=(if import {i32::MAX} else {999999}) required="required" :disabled=$(!included.get())>
        if !import {
            <select :disabled=$(!included.get())>
                quality_options(locale: locale)
            </select>
        }
    })
}

#[component]
async fn quality_options(cx: &Cx, locale: Locale) -> ::topcoat::Result<impl View> {
    let any_label = td_string!(locale, lists_workspace_any);
    let nq_label = td_string!(locale, lists_workspace_nq);
    let hq_label = td_string!(locale, lists_workspace_hq);
    Ok(view! {
        <option value="">(any_label)</option>
        <option value="nq">(nq_label)</option>
        <option value="hq">(hq_label)</option>
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batches_localize_names_and_keep_nq_only_materials_out_of_hq_picker() {
        let ja = i18n::data_for_locale(Locale::ja);
        let packed = batch_items(ja, [(5057, 7, Some(false)), (2, 12, Some(false))]).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&packed).unwrap(),
            serde_json::json!([
                [5057, 7, "nq", i18n::item_name_in(ja, 5057)],
                [2, 12, "nq-only", i18n::item_name_in(ja, 2)]
            ])
        );
        assert!(batch_items(ja, [(5057, 0, None), (2, -1, None), (i32::MAX, 1, None)]).is_none());
    }

    #[tokio::test]
    async fn single_item_quantity_accepts_the_full_positive_list_item_range() {
        let html = list_picker_template_for_locale(Locale::en).await.unwrap();
        let input = html
            .split('<')
            .find(|tag| tag.starts_with("input ") && tag.contains(r#"name="quantity""#))
            .expect("single-item quantity input");
        assert!(input.contains(r#"min="1""#));
        assert!(input.contains(&format!(r#"max="{}""#, i32::MAX)));
    }

    #[tokio::test]
    async fn list_picker_template_localizes_japanese() {
        let en = list_picker_template_for_locale(Locale::en).await.unwrap();
        let ja = list_picker_template_for_locale(Locale::ja).await.unwrap();
        assert!(en.contains("Add to list"));
        assert!(en.contains("Create a list or use the full editor →"));
        assert!(ja.contains(td_string!(Locale::ja, add_to_list_tooltip)));
        for (key, label) in [
            ("quantity", td_string!(Locale::ja, list_view_quantity)),
            ("quality", td_string!(Locale::ja, lists_workspace_quality)),
            ("device-new", td_string!(Locale::ja, guest_workspace_create)),
            (
                "device-saved",
                td_string!(Locale::ja, guest_workspace_saved),
            ),
        ] {
            assert!(ja.contains(&format!(r#"data-{key}="{label}""#)));
        }
        assert!(ja.contains(td_string!(Locale::ja, close)));
        assert_ne!(ja, en);
    }

    #[tokio::test]
    async fn import_template_localizes_japanese() {
        let en = import_template_for_locale(Locale::en).await.unwrap();
        let ja = import_template_for_locale(Locale::ja).await.unwrap();
        assert!(en.contains("Import items"));
        assert!(en.contains("Eastern Indoor Pond: 2"));
        assert!(ja.contains(td_string!(Locale::ja, list_view_tooltip_import_item)));
        assert!(ja.contains(td_string!(Locale::ja, add_to_list_tooltip)));
        assert!(ja.contains(td_string!(Locale::ja, cancel)));
        assert!(ja.contains(i18n::item_name_in(i18n::data_for_locale(Locale::ja), 33258)));
        assert_ne!(ja, en);
    }
}
