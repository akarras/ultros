//! Saved view names, links and defaults are browser-owned. The cached
//! template is identical for every analyzer, catalog and viewer.
use ::topcoat::{
    context::Cx,
    runtime::{Event, expr, signal},
    view::{HoistView, View, ViewExt, component, view},
};

pub(crate) async fn saved_views_template() -> ::topcoat::Result<String> {
    let cx = &Cx::new();
    let template = view! {
        <template id="tc-views-template">
            <dialog id="tc-views" aria-labelledby="tc-views-title">
                <div class="tc-title">
                    <h2 id="tc-views-title">"Saved views"</h2>
                    <button type="button">"Close"</button>
                </div>
                <p class="tc-dim">"Save the applied filters and columns on this device."</p>
                view_fields()
                <template id="tc-saved-row">
                    <div class="tc-view-row">
                        <div><a></a><small class="tc-dim"></small></div>
                        <button type="button">"Remove"</button>
                    </div>
                </template>
                <template id="tc-classic-row">
                    <div class="tc-view-pair"><a class="tc-view-row"></a><a>"Open here"</a></div>
                </template>
            </dialog>
        </template>
    };
    Ok(HoistView::new(template).single().await?.render(cx))
}

#[component]
async fn view_fields(cx: &Cx) -> ::topcoat::Result<impl View> {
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
            <label>"View name"<input autocomplete="off" required="required" maxlength="64"></label>
            <label :hidden=$(world.get().is_empty())>
                $(if tool.get()=="flip-finder" { "Sell on" } else { "Market" })
                <select name="view-market" :disabled=$(world.get().is_empty())>
                    <option value="pin">"Always "$(world.get())</option>
                    <option value="follow">"Current world"</option>
                </select>
            </label>
            <button type="submit" :disabled=$(!readable.get())>"Save"</button>
        </form>
        <p role="status" @message=$(|e: Event| message.set(e.data))>$(message.get())</p>
        <div class="tc-saved-views"></div>
        <div class="tc-default-view" :hidden=$(default.get().is_empty())
            @landing=$(|e: Event| default.set(e.data))>
            <p class="tc-dim">
                $(if tool.get()=="items" {
                    "Use these filters and columns across item categories. The link chooses the category and world."
                } else if tool.get()=="currency-exchange" {
                    "Use these filters and columns for every currency. Enter each balance separately."
                } else if saved {
                    "Your beta default applies on any world. Links with their own filters still open as shared."
                } else {
                    "Start this analyzer with the current filters and columns on any world. Your classic default stays unchanged."
                })
            </p>
            <div class="tc-controls">
                <button type="button">$(if saved { "Replace default" } else { "Set as default" })</button>
                <a :hidden=$(!saved)>"Open default"</a>
                <button type="button" :hidden=$(!saved)>"Clear default"</button>
            </div>
        </div>
        <div class="tc-classic-views" @entries=$(|e: Event| classic.set(e.data=="true"))>
            <div :hidden=$(!classic.get())>
                <h3>"Classic views"</h3>
                <small class="tc-dim">"Open here keeps compatible filters and columns. Other views open in the advanced table."</small>
            </div>
            <div></div>
        </div>
    })
}
