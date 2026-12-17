//! The template is inert until a picker opens. Each instance owns its
//! search and drill-down state, including a picker inside Market defaults.
use ::topcoat::{
    context::Cx,
    runtime::{Event, expr, signal},
    view::{HoistView, View, ViewExt, component, view},
};

// Public and shared across requests. Only the browser knows which directory,
// saved market and permitted choices belong to the triggering select.
pub(crate) async fn picker_template() -> ::topcoat::Result<String> {
    let cx = &Cx::new();
    let template = view! {
        <template id="tc-place-template">
            <dialog id="tc-place-dialog" aria-labelledby="wp-title" aria-describedby="wp-current">
                picker_body()
            </dialog>
        </template>
    };
    Ok(HoistView::new(template).single().await?.render(cx))
}

#[component]
async fn picker_body(cx: &Cx) -> ::topcoat::Result<impl View> {
    let query = signal(cx, String::new);
    let step = signal(cx, String::new);
    let count = signal(cx, String::new);
    let searching = expr!(!query.get().trim().is_empty());
    Ok(view! {
        <div class="wp-head">
            <div class="wp-intro">
                <h2 id="wp-title" class="wp-title">"Choose a market"</h2>
                <p id="wp-current" class="wp-current"></p>
            </div>
            <button type="button" class="wp-close" aria-label="Close picker"></button>
        </div>
        <div class="wp-search">
            <input type="search" placeholder="Search by name" aria-label="Find a world, data center or region"
                autocomplete="off" spellcheck="false" @input=$(|e: Event| query.set(e.target.value))>
            <button type="button" class="wp-close" aria-label="Clear search" :hidden=$(query.get().is_empty())></button>
        </div>
        <div class="wp-viewport">
            <div class="wp-browse" :inert=$(searching) @levelchange=$(|e: Event| step.set(e.data))>
                <div class="wp-tabs">
                    for (key, name) in [("0","Region"),("1","Data center")] {
                        <button class="wp-tab" type="button" aria-controls=(format!("wp-group-{key}"))
                            :aria-expanded=$(if step.get() == key { "true" } else { "false" })
                            @click=$(|e: Event| step.set(if step.get() == key { e.current_target.value } else { key.to_owned() }))>
                            <span>(name)</span><strong></strong>
                        </button>
                    }
                </div>
                <div class="wp-columns">
                    for (key, name) in [("0","Region"),("1","Data center"),("2","World")] {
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
                    $(if count.get() == "0" { "No matches. Try a different name or clear the search.".to_owned() } else { count.get() })
                    $(if count.get() == "0" { "" } else if count.get() == "1" { " match" } else { " matches" })
                </p>
                <div class="wp-list"></div>
            </div>
        </div>
        <div class="wp-tools"></div>
    })
}
