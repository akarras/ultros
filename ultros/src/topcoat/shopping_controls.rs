//! These components are inert in the document. The device editor and
//! account lists open the same trip UI, including while offline.
use ::topcoat::{
    Result,
    context::Cx,
    runtime::{Event, signal},
    view::{HoistView, View, component, view},
};
use ultros_app::i18n::{Locale, td_string};

#[component]
pub(super) async fn shopping_templates(cx: &Cx, account: bool) -> Result<impl View> {
    Ok(view! { shopping_templates_in(account: account, locale: Locale::en) })
}

#[allow(dead_code)]
#[component]
pub(super) async fn shopping_templates_in(
    cx: &Cx,
    account: bool,
    locale: Locale,
) -> Result<impl View> {
    let is_en = locale == Locale::en;
    let bought = td_string!(locale, list_shop_bought);
    let unavailable = if is_en {
        "Unavailable"
    } else {
        td_string!(locale, list_shop_gone)
    };
    let progress_aria = if is_en {
        "Shopping progress on this device"
    } else {
        td_string!(locale, list_shop_trip)
    };
    let back_lists = if is_en {
        "← Lists"
    } else {
        td_string!(locale, guest_workspace_back)
    };
    let connecting = td_string!(locale, online_connecting);
    let pause = td_string!(locale, gil_action_pause);
    let reload = td_string!(locale, update_banner_reload);
    let sync_full = if is_en {
        "Sync changes in the full editor"
    } else {
        td_string!(locale, list_recovery_retry)
    };
    Ok(view! {
        <template id="tc-trip-panel">trip(locale: locale)</template>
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
                    <button type="submit" class="tc-button">(bought)</button>
                    <button type="button" class="tc-view-button">(unavailable)</button>
                </form>
            </li>
        </template>
        if account {
            <template id="tc-progress-panel">
                <section class="tc-pending-progress" id="tc-pending-progress" tabindex="-1" aria-label=(progress_aria)>
                    <p role="status"></p><div></div><ul></ul>
                </section>
            </template>
            <template id="tc-progress-change">pending_count(locale: locale)</template>
            <template id="tc-list-live">
                <div class="tc-live tc-list-live">
                    <a class="tc-list-back" href="/list">(back_lists)</a>
                    <span role="status">(connecting)</span>
                    <button type="button" class="tc-view-button">(pause)</button>
                    <a hidden="hidden">(reload)</a><a hidden="hidden">(sync_full)</a>
                </div>
            </template>
        } else {
            device_comparison(locale: locale)
        }
    })
}

// Only the layout is sent to the browser. Quotes, order names and travel
// preferences are populated locally from the device solver.
#[component]
async fn device_comparison(cx: &Cx, locale: Locale) -> Result<impl View> {
    let is_en = locale == Locale::en;
    let units_needed = if is_en {
        "Units needed"
    } else {
        td_string!(locale, lists_workspace_needed)
    };
    let unit_estimate = if is_en {
        "Unit estimate"
    } else {
        td_string!(locale, lists_estimate_label)
    };
    let whole_stacks = if is_en {
        "Whole stacks"
    } else {
        td_string!(locale, list_shop_trip)
    };
    let extra_units = if is_en {
        "Extra units"
    } else {
        td_string!(locale, bulk_basket_col_receive)
    };
    let col_item = td_string!(locale, lists_workspace_item);
    let col_quality = td_string!(locale, lists_workspace_quality);
    let col_stacks = if is_en {
        "Stacks × units"
    } else {
        td_string!(locale, bulk_basket_col_listings)
    };
    let col_unit = if is_en {
        "Per unit"
    } else {
        td_string!(locale, cart_listing_unit_price)
    };
    let col_total = td_string!(locale, retainers_total);
    Ok(view! {
        <template id="tc-device-controls">device_form(locale: locale)</template>
        <template id="tc-device-results">
            <section id="tc-route-results" class="tc-project">
                <dl class="tc-stats">
                    <div><dt>(units_needed)</dt><dd></dd></div>
                    <div><dt>(unit_estimate)</dt><dd class="tc-gil"></dd><dd class="tc-delta" hidden="hidden"></dd></div>
                    <div><dt>(whole_stacks)</dt><dd class="tc-gil"></dd></div>
                    <div><dt>(extra_units)</dt><dd></dd></div>
                </dl>
            </section>
        </template>
        <template id="tc-device-route">device_route(locale: locale)</template>
        <template id="tc-device-stop">
            <div class="tc-title"><h3></h3><strong class="tc-gil"></strong></div>
            <div class="tc-scroll">
                <table class="tc-compact tc-stack-orders">
                    <thead><tr><th scope="col">(col_item)</th><th scope="col">(col_quality)</th>
                        <th scope="col">(col_stacks)</th><th scope="col">(col_unit)</th><th scope="col">(col_total)</th>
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
async fn device_form(cx: &Cx, locale: Locale) -> Result<impl View> {
    let message = signal(cx, String::new);
    let loading = signal(cx, || false);
    let is_en = locale == Locale::en;
    let heading = if is_en {
        "Compare trips"
    } else {
        td_string!(locale, list_shop_compare)
    };
    let travel = if is_en {
        "Travel"
    } else {
        td_string!(locale, list_travel_label)
    };
    let scope_opt = if is_en {
        "Whole market"
    } else {
        td_string!(locale, list_travel_scope)
    };
    let dc_opt = if is_en {
        "Home data center"
    } else {
        td_string!(locale, list_travel_datacenter_unset)
    };
    let world_opt = td_string!(locale, list_shop_home_label);
    let refresh = td_string!(locale, guest_workspace_refresh_prices);
    let close_label = td_string!(locale, close);
    let skip_summary = if is_en {
        "Skip worlds or data centers"
    } else {
        td_string!(locale, list_view_exclude_worlds)
    };
    Ok(HoistView::new(view! {
        <form @message=$(|e:Event|message.set(e.data)) @loading=$(|e:Event|loading.set(e.data=="true"))>
            <h2 tabindex="-1">(heading)</h2>
            <div class="tc-controls">
                <label>(travel)<select>
                    <option value="scope">(scope_opt)</option>
                    <option value="dc">(dc_opt)</option>
                    <option value="world">(world_opt)</option>
                </select></label>
                <button type="submit" :disabled=$(loading.get())>(refresh)</button>
                <button type="button">(close_label)</button>
            </div>
            <details class="tc-device-limits">
                <summary>(skip_summary)</summary><div class="tc-trip-stops"></div>
            </details>
            <p class="tc-dim" role="status">$(message.get())</p>
        </form>
    }))
}

#[component]
async fn device_route(cx: &Cx, locale: Locale) -> Result<impl View> {
    let title = signal(cx, String::new);
    let approximate = signal(cx, || false);
    let cost = signal(cx, String::new);
    let stops = signal(cx, String::new);
    let extra = signal(cx, String::new);
    let missing = signal(cx, String::new);
    let is_en = locale == Locale::en;
    let approx_label = if is_en {
        "Large order · approximate"
    } else {
        td_string!(locale, bulk_basket_approximate)
    };
    let complete_label = if is_en {
        "Complete"
    } else {
        td_string!(locale, list_view_done)
    };
    let lock_label = if is_en {
        "Lock trip"
    } else {
        td_string!(locale, lists_shop_confirm_route)
    };
    let record_note = if is_en {
        "Record purchases on this device"
    } else {
        td_string!(locale, guest_workspace_saved)
    };
    Ok(HoistView::new(view! {
        <details class="tc-route" @worlds=$(|e:Event|title.set(e.data))
            @approximate=$(|e:Event|approximate.set(e.data=="true")) @cost=$(|e:Event|cost.set(e.data))
            @stops=$(|e:Event|stops.set(e.data)) @extra=$(|e:Event|extra.set(e.data)) @missing=$(|e:Event|missing.set(e.data))>
            <summary>
                <span class="tc-trip-label"><strong>$(title.get())</strong>
                    <span :hidden=$(!approximate.get())>(approx_label)</span>
                </span>
                <span class="tc-route-totals">
                    <strong class="tc-gil">$(cost.get())</strong>
                    <span>$(stops.get())$(if stops.get()=="1"{" stop"}else{" stops"})</span>
                    <span>$(extra.get())" extra"</span>
                    <span :class=$(if missing.get().is_empty(){"tc-gain"}else{"tc-loss"})>
                        $(missing.get())$(if missing.get().is_empty(){complete_label}else{" short"})
                    </span>
                </span>
            </summary>
            <div class="tc-lock-controls">
                <button type="button" class="tc-button" data-lock-trip="">(lock_label)</button>
                <span class="tc-dim">(record_note)</span>
            </div>
        </details>
    }))
}

#[component]
async fn trip(cx: &Cx, locale: Locale) -> Result<impl View> {
    let undo = signal(cx, String::new);
    let review = signal(cx, || false);
    let check = signal(cx, || false);
    let pending = signal(cx, || false);
    let another = signal(cx, || false);
    let notice = signal(cx, String::new);
    let message = signal(cx, String::new);
    let is_en = locale == Locale::en;
    let trip_aria = if is_en {
        "Locked shopping trip"
    } else {
        td_string!(locale, lists_shop_current_route)
    };
    let locked_total = if is_en {
        "Locked total"
    } else {
        td_string!(locale, retainers_total)
    };
    let this_stop = if is_en {
        "This stop"
    } else {
        td_string!(locale, list_shop_route)
    };
    let progress_aria = if is_en {
        "Stacks recorded"
    } else {
        td_string!(locale, list_shop_recorded)
    };
    let stops_aria = if is_en {
        "Trip stops"
    } else {
        td_string!(locale, list_shop_route)
    };
    let undo_label = td_string!(locale, list_shop_undo_purchase);
    let companion_label = if is_en {
        "Open companion"
    } else {
        td_string!(locale, list_shop_popout)
    };
    let check_counts_label = if is_en {
        "Check counts"
    } else {
        td_string!(locale, list_shop_replan)
    };
    let review_prices_label = if is_en {
        "Review new prices"
    } else {
        td_string!(locale, list_shop_replan)
    };
    let end_trip = if is_en {
        "End trip"
    } else {
        td_string!(locale, close)
    };
    let next_world = td_string!(locale, list_shop_next);
    let preview_aria = if is_en {
        "Review replacement routes"
    } else {
        td_string!(locale, list_shop_review_label)
    };
    Ok(HoistView::new(view! {
        <section id="tc-active-trip" class="tc-project tc-active-trip" aria-label=(trip_aria) hidden="hidden"
            @undoable=$(|e:Event|undo.set(e.data)) @pending=$(|e:Event|pending.set(e.data=="true"))
            @reviewable=$(|e:Event|review.set(e.data=="true")) @checkcounts=$(|e:Event|check.set(e.data=="true"))
            @another=$(|e:Event|another.set(e.data=="true")) @notice=$(|e:Event|notice.set(e.data))
            @message=$(|e:Event|message.set(e.data))>
            <div class="tc-title">
                <h2 tabindex="-1"></h2>
                <div class="tc-trip-totals"><span>(locked_total)<strong class="tc-gil"></strong></span><span>(this_stop)<strong class="tc-gil"></strong></span></div>
            </div>
            <p class="tc-dim"></p><progress aria-label=(progress_aria)></progress>
            <nav class="tc-trip-nav" aria-label=(stops_aria)></nav>
            <p class="tc-note" :hidden=$(notice.get().is_empty())>$(notice.get())</p>
            <div class="tc-trip-actions">
                <button class="tc-view-button" type="button" :hidden=$(undo.get()=="hidden") :disabled=$(undo.get()!="ready")>(undo_label)</button>
                <button class="tc-view-button" type="button" disabled="disabled">(companion_label)</button>
                <button class="tc-view-button" type="button" :disabled=$(!review.get())>$(if check.get(){check_counts_label}else{review_prices_label})</button>
                <button class="tc-view-button" type="button" :disabled=$(pending.get())>(end_trip)</button>
            </div>
            <p class="tc-trip-status" role="status">$(message.get())</p>
            <div class="tc-trip-lines"></div>
            <button class="tc-button" type="button" :hidden=$(!another.get())>(next_world)</button>
            <ul class="tc-trip-missing"></ul>
            <section class="tc-trip-preview" hidden="hidden" aria-label=(preview_aria)></section>
        </section>
    }))
}

#[component]
async fn pending_count(cx: &Cx, locale: Locale) -> Result<impl View> {
    let state = signal(cx, String::new);
    let current = signal(cx, String::new);
    let desired = signal(cx, String::new);
    let quantity = signal(cx, String::new);
    let saving = signal(cx, || false);
    let is_en = locale == Locale::en;
    let queued_msg = if is_en {
        "Waiting to sync."
    } else {
        td_string!(locale, online_pending)
    };
    let review_row = if is_en {
        "Review row"
    } else {
        td_string!(locale, list_recovery_title)
    };
    let discard_label = if is_en {
        "Discard"
    } else {
        td_string!(locale, cancel)
    };
    let keep_prefix = if is_en {
        "Keep "
    } else {
        td_string!(locale, guest_workspace_keep)
    };
    Ok(HoistView::new(view! {
        <li aria-live="polite" @phase=$(|e:Event|state.set(e.data)) @confirmed=$(|e:Event|current.set(e.data))
            @desired=$(|e:Event|desired.set(e.data)) @quantity=$(|e:Event|quantity.set(e.data)) @saving=$(|e:Event|saving.set(e.data=="true"))>
            <span></span>
            <small>
                $(if state.get()=="locked" {"Check access before retrying."}
                    else if state.get()=="check" {"Save unconfirmed. Check before retrying."}
                    else if state.get()=="queued" {queued_msg}
                    else if current.get().is_empty() {"List changed. Review the row before entering a new count."}
                    else {"List changed. "})
                $(current.get())$(if current.get().is_empty(){""}else{" / "})
                $(if current.get().is_empty(){"".to_owned()}else{quantity.get()})$(if current.get().is_empty(){""}else{" confirmed."})
            </small>
            <div class="tc-queue-actions">
                <a class="tc-view-button">(review_row)</a>
                <button type="button" class="tc-view-button" data-resolve="" :disabled=$(saving.get())>"Set to "$(desired.get())</button>
                <button type="button" class="tc-view-button" data-step="-1" :disabled=$(desired.get()=="0")>"−"</button>
                <button type="button" class="tc-view-button" data-step="1" :disabled=$(desired.get()==quantity.get())>"+"</button>
                <button type="button" class="tc-view-button" data-discard="" :disabled=$(saving.get())>
                    $(if current.get().is_empty(){discard_label}else{keep_prefix})$(current.get())
                </button>
            </div>
        </li>
    }))
}
