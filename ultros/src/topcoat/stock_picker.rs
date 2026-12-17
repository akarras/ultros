//! No account or inventory values are needed to render the shared stock
//! template. The browser supplies counts after opening the editor.
use ::topcoat::{
    context::Cx,
    runtime::{Event, expr, signal},
    view::{HoistView, View, ViewExt, component, view},
};

pub(crate) async fn stock_template() -> ::topcoat::Result<String> {
    let cx = &Cx::new();
    let template = view! {
        <template id="tc-stock-template">
            <dialog id="tc-stock-dialog" class="tc-stock-dialog" aria-labelledby="tc-stock-heading">
                stock_fields()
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
async fn stock_fields(cx: &Cx) -> ::topcoat::Result<impl View> {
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
                $(if consent { "Use on-hand materials?" } else { "On-hand materials" })
            </h2>
            <button type="button" data-close="true">"Close"</button>
        </div>
        <div :hidden=$(!consent)>
            <p>"Ultros will use "$(amount.get())" saved material "
                $(if amount.get() == "1" { "quantity" } else { "quantities" })
                " to estimate your remaining costs. This sends item IDs and counts to Ultros for calculations in this tab. They stay out of links and saved filters."
            </p>
            <div class="tc-controls">
                <button type="button" data-allow="true">"Use for this tab"</button>
                <button type="button" data-close="true">"Cancel"</button>
            </div>
        </div>
        <form :hidden=$(consent) @permitted=$(|e: Event| allowed.set(e.data == "true"))>
            <p>"Saved in this browser. Enter what you already have. Set a quantity to zero to remove it."</p>
            <input type="search" placeholder="Find materials…" aria-label="Find materials" autocomplete="off">
            <div class="tc-stock-rows"></div>
            <nav class="tc-controls" aria-label="Saved materials" :hidden=$(pages.get().is_empty())
                @page=$(|e: Event| page.set(e.data)) @pages=$(|e: Event| pages.set(e.data))>
                <button type="button" value="back" :hidden=$(page.get()=="1")>"Previous"</button>
                <span>$(page.get())" / "$(pages.get())</span>
                <button type="button" value="next" :hidden=$(page.get()==pages.get())>"Next"</button>
            </nav>
            <p role="status" @problem=$(|e: Event| issue.set(e.data))
                @changes=$(|e: Event| {
                    changes.set(e.data);
                    issue.set("".to_owned());
                })>
                $(if !issue.get().is_empty() { issue.get() } else { changes.get() })
                $(if !issue.get().is_empty() { "" } else if changes.get().is_empty() { "" }
                    else if changes.get()=="1" { " unsaved change" } else { " unsaved changes" })
            </p>
            <div class="tc-controls">
                <button type="submit">"Save quantities"</button>
                <button type="button" data-close="true">"Cancel"</button>
                <button type="button" data-stop="true" :hidden=$(!allowed.get())>"Stop using stock in this tab"</button>
            </div>
        </form>
    })
}
