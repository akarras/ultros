//! The public template contains no list, account or item data. Those values
//! come from the page and the authenticated list request on each open.
use ::topcoat::{
    context::Cx,
    runtime::{Event, expr, signal},
    view::{HoistView, View, ViewExt, component, view},
};

pub(crate) async fn list_picker_template() -> ::topcoat::Result<String> {
    let cx = &Cx::new();
    let template = view! {
        <template id="tc-add-template">
            <dialog id="tc-add" aria-labelledby="tc-add-title">
                <div class="tc-title">
                    <h2 id="tc-add-title">"Add to list"</h2>
                    <form method="dialog"><button>"Close"</button></form>
                </div>
                picker_form()
                <p role="status" id="tc-add-status"></p>
                <a id="tc-editor" href="/list">"Create a list or use the full editor →"</a>
                <template id="tc-add-row-template">
                    <div class="tc-add-row">
                        batch_fields()
                    </div>
                </template>
            </dialog>
        </template>
    };
    Ok(HoistView::new(template).single().await?.render(cx))
}

#[component]
async fn picker_form(cx: &Cx) -> ::topcoat::Result<impl View> {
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
    Ok(view! {
        <form id="tc-add-form" class="tc-controls" :hidden=$(mode.get().is_empty())
            @mode=$(|e: Event| {
                mode.set(e.data);
                selected.set(true);
            })>
            <label>"Shopping list"
                <select name="destination" required="required" :disabled=$(mode.get().is_empty())
                    @change=$(|e: Event| creating.set(e.target.value == "new-device"))></select>
            </label>
            <label :hidden=$(!needs_name)>"New device list"
                <input name="local-name" maxlength="100" placeholder="Shopping list"
                    :disabled=$(!needs_name) :required=$(needs_name)>
            </label>
            <fieldset id="tc-batch" :hidden=$(!batch) :disabled=$(!batch)
                @selection=$(|e: Event| selected.set(e.data != "0"))>
                <legend>"Items to add"</legend>
                <div class="tc-batch-items"></div>
            </fieldset>
            <label :hidden=$(!single)>"Quantity"
                <input name="quantity" type="number" required="required" min="1" max="999999" value="1" :disabled=$(!single)>
            </label>
            <label :hidden=$(!single)>"Quality"
                <select name="quality" :disabled=$(!single)>
                    quality_options()
                </select>
            </label>
            <button type="submit" :disabled=$(if batch { !selected.get() } else { !single })>"Add to list"</button>
        </form>
    })
}

#[component]
async fn batch_fields(cx: &Cx) -> ::topcoat::Result<impl View> {
    // Each cloned row has its own scope and can safely reuse the same IDs.
    let included = signal(cx, || true);
    Ok(view! {
        <label>
            <input type="checkbox" checked="checked" @change=$(|e: Event| included.set(e.target.checked))>
            <span></span>
        </label>
        <input type="number" min="1" max="999999" required="required" :disabled=$(!included.get())>
        <select :disabled=$(!included.get())>
            quality_options()
        </select>
    })
}

#[component]
async fn quality_options(cx: &Cx) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <option value="">"Any"</option>
        <option value="nq">"NQ"</option>
        <option value="hq">"HQ"</option>
    })
}
