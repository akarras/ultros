//! These components are inert in the document. The device editor and
//! account lists open the same trip UI, including while offline.
use ::topcoat::{
    Result,
    context::Cx,
    runtime::{Event, signal},
    view::{HoistView, View, component, view},
};

#[component]
pub(super) async fn shopping_templates(cx: &Cx, account: bool) -> Result<impl View> {
    Ok(view! {
        <template id="tc-trip-panel">trip()</template>
        <template id="tc-trip-stack">
            <li class="tc-trip-line">
                <div class="tc-trip-identity">
                    <img width="28" height="28" alt="" loading="lazy">
                    <div>
                        <a target="_blank" rel="noopener"></a>
                        <span class="tc-trip-quality"></span>
                        <span class="tc-trip-caption"></span>
                    </div>
                </div>
                <div class="tc-trip-cost">
                    <strong class="tc-gil"></strong>
                    <span class="tc-dim"><span></span>" × "<span class="tc-gil"></span></span>
                </div>
                <form class="tc-trip-order">
                    <input type="number" inputmode="numeric" min="1" required="required">
                    <button type="submit" class="tc-button">"Bought"</button>
                    <button type="button" class="tc-view-button">"Unavailable"</button>
                </form>
            </li>
        </template>
        if account {
            <template id="tc-progress-panel">
                <section class="tc-pending-progress" id="tc-pending-progress" tabindex="-1" aria-label="Shopping progress on this device">
                    <p role="status"></p><div></div><ul></ul>
                </section>
            </template>
            <template id="tc-progress-change">pending_count()</template>
            <template id="tc-list-live">
                <div class="tc-live tc-list-live">
                    <a class="tc-list-back" href="/list">"← Lists"</a>
                    <span role="status">"Connecting…"</span>
                    <button type="button" class="tc-view-button">"Pause"</button>
                    <a hidden="hidden">"Reload"</a><a hidden="hidden">"Sync changes in the full editor"</a>
                </div>
            </template>
        } else {
            device_comparison()
        }
    })
}

// Only the layout is sent to the browser. Quotes, order names and travel
// preferences are populated locally from the device solver.
#[component]
async fn device_comparison(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        <template id="tc-device-controls">device_form()</template>
        <template id="tc-device-results">
            <section id="tc-route-results" class="tc-project">
                <dl class="tc-stats">
                    <div><dt>"Units needed"</dt><dd></dd></div>
                    <div><dt>"Unit estimate"</dt><dd class="tc-gil"></dd><dd class="tc-delta" hidden="hidden"></dd></div>
                    <div><dt>"Whole stacks"</dt><dd class="tc-gil"></dd></div>
                    <div><dt>"Extra units"</dt><dd></dd></div>
                </dl>
            </section>
        </template>
        <template id="tc-device-route">device_route()</template>
        <template id="tc-device-stop">
            <div class="tc-title"><h3></h3><strong class="tc-gil"></strong></div>
            <div class="tc-scroll">
                <table class="tc-compact tc-stack-orders">
                    <thead><tr><th scope="col">"Item"</th><th scope="col">"Quality"</th>
                        <th scope="col">"Stacks × units"</th><th scope="col">"Per unit"</th><th scope="col">"Total"</th>
                    </tr></thead>
                    <tbody></tbody>
                </table>
            </div>
        </template>
        <template id="tc-device-stack">
            <tr>
                <th scope="row"><a class="tc-identity"><img width="28" height="28" alt="" loading="lazy"></a></th>
                <td data-column="Quality"></td><td data-column="Stacks × units"></td>
                <td data-column="Per unit"><span class="tc-gil"></span></td>
                <td data-column="Total"><span class="tc-gil"></span></td>
            </tr>
        </template>
    })
}

#[component]
async fn device_form(cx: &Cx) -> Result<impl View> {
    let message = signal(cx, String::new);
    let loading = signal(cx, || false);
    Ok(HoistView::new(view! {
        <form @message=$(|e:Event|message.set(e.data)) @loading=$(|e:Event|loading.set(e.data=="true"))>
            <h2 tabindex="-1">"Compare trips"</h2>
            <div class="tc-controls">
                <label>"Travel"<select>
                    <option value="scope">"Whole market"</option>
                    <option value="dc">"Home data center"</option>
                    <option value="world">"Home world"</option>
                </select></label>
                <button type="submit" :disabled=$(loading.get())>"Refresh prices"</button>
                <button type="button">"Close"</button>
            </div>
            <details class="tc-device-limits">
                <summary>"Skip worlds or data centers"</summary><div class="tc-trip-stops"></div>
            </details>
            <p class="tc-dim" role="status">$(message.get())</p>
        </form>
    }))
}

#[component]
async fn device_route(cx: &Cx) -> Result<impl View> {
    let title = signal(cx, String::new);
    let approximate = signal(cx, || false);
    let cost = signal(cx, String::new);
    let stops = signal(cx, String::new);
    let extra = signal(cx, String::new);
    let missing = signal(cx, String::new);
    Ok(HoistView::new(view! {
        <details class="tc-route" @worlds=$(|e:Event|title.set(e.data))
            @approximate=$(|e:Event|approximate.set(e.data=="true")) @cost=$(|e:Event|cost.set(e.data))
            @stops=$(|e:Event|stops.set(e.data)) @extra=$(|e:Event|extra.set(e.data)) @missing=$(|e:Event|missing.set(e.data))>
            <summary>
                <span class="tc-trip-label"><strong>$(title.get())</strong>
                    <span :hidden=$(!approximate.get())>"Large order · approximate"</span>
                </span>
                <span class="tc-route-totals">
                    <strong class="tc-gil">$(cost.get())</strong>
                    <span>$(stops.get())$(if stops.get()=="1"{" stop"}else{" stops"})</span>
                    <span>$(extra.get())" extra"</span>
                    <span :class=$(if missing.get().is_empty(){"tc-gain"}else{"tc-loss"})>
                        $(missing.get())$(if missing.get().is_empty(){"Complete"}else{" short"})
                    </span>
                </span>
            </summary>
            <div class="tc-lock-controls">
                <button type="button" class="tc-button" data-lock-trip="">"Lock trip"</button>
                <span class="tc-dim">"Record purchases on this device"</span>
            </div>
        </details>
    }))
}

#[component]
async fn trip(cx: &Cx) -> Result<impl View> {
    let undo = signal(cx, String::new);
    let review = signal(cx, || false);
    let check = signal(cx, || false);
    let pending = signal(cx, || false);
    let another = signal(cx, || false);
    let notice = signal(cx, String::new);
    let message = signal(cx, String::new);
    Ok(HoistView::new(view! {
        <section id="tc-active-trip" class="tc-project tc-active-trip" aria-label="Locked shopping trip" hidden="hidden"
            @undoable=$(|e:Event|undo.set(e.data)) @pending=$(|e:Event|pending.set(e.data=="true"))
            @reviewable=$(|e:Event|review.set(e.data=="true")) @checkcounts=$(|e:Event|check.set(e.data=="true"))
            @another=$(|e:Event|another.set(e.data=="true")) @notice=$(|e:Event|notice.set(e.data))
            @message=$(|e:Event|message.set(e.data))>
            <div class="tc-title">
                <h2 tabindex="-1"></h2>
                <div class="tc-trip-totals"><span>"Locked total"<strong class="tc-gil"></strong></span><span>"This stop"<strong class="tc-gil"></strong></span></div>
            </div>
            <p class="tc-dim"></p><progress aria-label="Stacks recorded"></progress>
            <nav class="tc-trip-nav" aria-label="Trip stops"></nav>
            <p class="tc-note" :hidden=$(notice.get().is_empty())>$(notice.get())</p>
            <div class="tc-trip-actions">
                <button class="tc-view-button" type="button" :hidden=$(undo.get()=="hidden") :disabled=$(undo.get()!="ready")>"Undo purchase"</button>
                <button class="tc-view-button" type="button" disabled="disabled">"Open companion"</button>
                <button class="tc-view-button" type="button" :disabled=$(!review.get())>$(if check.get(){"Check counts"}else{"Review new prices"})</button>
                <button class="tc-view-button" type="button" :disabled=$(pending.get())>"End trip"</button>
            </div>
            <p class="tc-trip-status" role="status">$(message.get())</p>
            <div class="tc-trip-lines"></div>
            <button class="tc-button" type="button" :hidden=$(!another.get())>"Next world"</button>
            <ul class="tc-trip-missing"></ul>
            <section class="tc-trip-preview" hidden="hidden" aria-label="Review replacement routes"></section>
        </section>
    }))
}

#[component]
async fn pending_count(cx: &Cx) -> Result<impl View> {
    let state = signal(cx, String::new);
    let current = signal(cx, String::new);
    let desired = signal(cx, String::new);
    let quantity = signal(cx, String::new);
    let saving = signal(cx, || false);
    Ok(HoistView::new(view! {
        <li aria-live="polite" @phase=$(|e:Event|state.set(e.data)) @confirmed=$(|e:Event|current.set(e.data))
            @desired=$(|e:Event|desired.set(e.data)) @quantity=$(|e:Event|quantity.set(e.data)) @saving=$(|e:Event|saving.set(e.data=="true"))>
            <span></span>
            <small>
                $(if state.get()=="locked" {"Check access before retrying."}
                    else if state.get()=="check" {"Save unconfirmed. Check before retrying."}
                    else if state.get()=="queued" {"Waiting to sync."}
                    else if current.get().is_empty() {"List changed. Review the row before entering a new count."}
                    else {"List changed. "})
                $(current.get())$(if current.get().is_empty(){""}else{" / "})
                $(if current.get().is_empty(){"".to_owned()}else{quantity.get()})$(if current.get().is_empty(){""}else{" confirmed."})
            </small>
            <div class="tc-queue-actions">
                <a class="tc-view-button">"Review row"</a>
                <button type="button" class="tc-view-button" data-resolve="" :disabled=$(saving.get())>"Set to "$(desired.get())</button>
                <button type="button" class="tc-view-button" data-step="-1" :disabled=$(desired.get()=="0")>"−"</button>
                <button type="button" class="tc-view-button" data-step="1" :disabled=$(desired.get()==quantity.get())>"+"</button>
                <button type="button" class="tc-view-button" data-discard="" :disabled=$(saving.get())>
                    $(if current.get().is_empty(){"Discard"}else{"Keep "})$(current.get())
                </button>
            </div>
        </li>
    }))
}
