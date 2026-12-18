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
                <template id="wp-region">choice(branch:true,search:false)</template>
                <template id="wp-leaf">choice(branch:false,search:false)</template>
                <template id="wp-result">choice(branch:false,search:true)</template>
                <template id="wp-scope"><button type="button" class="wp-scope"></button></template>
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
    let region = signal(cx, String::new);
    let center = signal(cx, String::new);
    let reset = signal(cx, String::new);
    let home = signal(cx, String::new);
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
                <div class="wp-tabs" @region=$(|e:Event|region.set(e.data)) @center=$(|e:Event|center.set(e.data))>
                    for (key, name) in [("0","Region"),("1","Data center")] {
                        <button class="wp-tab" type="button" aria-controls=(format!("wp-group-{key}"))
                            :hidden=$(if key=="0"{region.get().is_empty()}else{center.get().is_empty()})
                            :aria-expanded=$(if step.get() == key { "true" } else { "false" })
                            @click=$(|e: Event| step.set(if step.get() == key { e.current_target.value } else { key.to_owned() }))>
                            <span>(name)</span><strong>$(if key=="0"{region.get()}else{center.get()})</strong>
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
        <div class="wp-tools" @resetlabel=$(|e:Event|reset.set(e.data)) @homeworld=$(|e:Event|home.set(e.data))>
            <button type="button" class="wp-reset" :hidden=$(reset.get().is_empty())>$(reset.get())</button>
            <button type="button" class="wp-home" :hidden=$(home.get().is_empty())>"Home · "$(home.get())</button>
        </div>
    })
}

#[component]
async fn choice(cx: &Cx, branch: bool, search: bool) -> ::topcoat::Result<impl View> {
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
                <span class="wp-badge" :hidden=$(status.get()!="home")>$(if status.get()=="home"{"Home"}else{""})</span>
            </button>
        }
    }))
}
