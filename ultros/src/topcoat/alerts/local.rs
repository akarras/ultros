//! Browser alerts stay on the device until the player chooses to transfer
//! them. Keep account data out of the row templates.
use super::*;
use crate::web::oauth::AuthDiscordUser;
use ::topcoat::{
    context::context,
    runtime::{Event, procedure, signal},
    view::HoistView,
};
use axum::{Json, extract::State};

#[component]
pub(super) async fn adoption(cx: &Cx, locale: Locale) -> ::topcoat::Result<impl View> {
    let active = signal(cx, String::new);
    let paused = signal(cx, String::new);
    let total = signal(cx, String::new);
    let include = signal(cx, || false);
    let is_en = locale == Locale::en;
    let adopt_btn = td_string!(locale, guest_alert_adopt_button);
    let (paused_before, paused_after) = i18n::count_parts(&td_string!(
        locale,
        topcoat_alert_adopt_paused,
        count = "\0"
    ));
    Ok(HoistView::new(view! {
        <div class="tc-controls" @count=$(|e:Event|active.set(e.data))
            @paused=$(|e:Event|paused.set(e.data)) @total=$(|e:Event|total.set(e.data))>
            <label class="tc-alert-check" :hidden=$(paused.get()=="0")>
                <input type="checkbox" @change=$(|e:Event|include.set(e.target.checked))>
                (paused_before)$(paused.get())
                if is_en {
                    $(if paused.get()=="1"{" paused alert"}else{" paused alerts"})
                } else {
                    (paused_after)
                }
            </label>
            <button type="button" class="tc-secondary" :disabled=$(if include.get(){false}else{active.get()=="0"})>
                if is_en {
                    "Move "$(if include.get(){total.get()}else{active.get()})
                    $(if include.get(){if total.get()=="1"{" alert"}else{" alerts"}}else if active.get()=="1"{" alert"}else{" alerts"})" to account"
                } else {
                    (adopt_btn)" ("$(if include.get(){total.get()}else{active.get()})")"
                }
            </button>
        </div>
    }))
}

#[component]
pub(super) async fn browser_row(
    cx: &Cx,
    history: bool,
    locale: Locale,
) -> ::topcoat::Result<impl View> {
    let title = signal(cx, String::new);
    let detail = signal(cx, String::new);
    let stamp = signal(cx, String::new);
    let flag = signal(cx, || false);
    let price = signal(cx, String::new);
    let fired = signal(cx, String::new);
    let hq = signal(cx, || false);
    let hq_only = td_string!(locale, hq_only);
    let any_quality = td_string!(locale, lists_workspace_any_quality);
    let is_en = locale == Locale::en;
    let mark_read = td_string!(locale, topcoat_alert_mark_read);
    let unread = td_string!(locale, topcoat_alert_unread);
    let last_triggered = td_string!(locale, topcoat_alert_last_triggered);
    let (cooldown_before, cooldown_after) = i18n::count_parts(&td_string!(
        locale,
        topcoat_alert_cooldown_minutes,
        count = "\0"
    ));
    let active_label = td_string!(locale, gil_status_active);
    let paused_label = td_string!(locale, gil_status_paused);
    let pause_btn = td_string!(locale, gil_action_pause);
    let resume_btn = td_string!(locale, gil_action_resume);
    let delete_label = td_string!(locale, delete);
    let confirm_delete = if is_en {
        "Confirm deletion"
    } else {
        td_string!(locale, gil_action_confirm_delete)
    };
    Ok(HoistView::new(view! {
        <li @title=$(|e:Event|title.set(e.data)) @detail=$(|e:Event|detail.set(e.data))
            @stamp=$(|e:Event|stamp.set(e.data)) @flag=$(|e:Event|flag.set(e.data=="true"))
            @price=$(|e:Event|price.set(e.data)) @fired=$(|e:Event|fired.set(e.data))
            @hq=$(|e:Event|hq.set(e.data=="true"))>
            <img alt="" loading="lazy" width="32" height="32">
            if history {
                <div>
                    <small><span :hidden=$(!flag.get())>(unread)" · "</span>$(stamp.get())</small>
                    <a>$(title.get())</a><p>$(detail.get())</p>
                </div>
                <div class="tc-controls" :hidden=$(!flag.get())><button class="tc-secondary" type="button">(mark_read)</button></div>
            }else{
                <div>
                    <a>$(title.get())</a>
                    <p>$(detail.get())" · "$(if hq.get(){hq_only}else{any_quality})" · ≤ "<span class="tc-gil">$(price.get())</span></p>
                    <small>$(if flag.get(){active_label}else{paused_label})" · "(cooldown_before)$(stamp.get())(cooldown_after)</small>
                    <small :hidden=$(fired.get().is_empty())>(last_triggered)" "$(fired.get())</small>
                </div>
                <div class="tc-controls">
                    <button type="button" class="tc-secondary">$(if flag.get(){pause_btn}else{resume_btn})</button>
                    <details><summary>(delete_label)</summary><button type="button" class="tc-secondary">(confirm_delete)</button></details>
                </div>
            }
        </li>
    }))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct DeviceRule {
    item_id: i32,
    world_selector: AnySelector,
    price_threshold: i32,
    hq_only: bool,
    cooldown_seconds: i32,
}

// Check the current account on every call, including a retry after a tab
// was restored. Delivery and endpoint selection always belong to the server.
// The browser converts the result to a number. A rejected rule ("", zero)
// can be skipped, but an account change ("changed", NaN) ends the batch.
#[procedure("/market-beta/alerts/transfer")]
pub(in crate::topcoat) async fn transfer(
    cx: &Cx,
    viewer: String,
    rule: String,
) -> ::topcoat::Result<String> {
    let Some(user) = context::<Option<AuthDiscordUser>>(cx)
        .as_ref()
        .filter(|u| u.id.to_string() == viewer)
    else {
        return Ok("changed".into());
    };
    let Ok(DeviceRule {
        item_id,
        world_selector,
        price_threshold,
        hq_only,
        cooldown_seconds,
    }) = serde_json::from_str(&rule)
    else {
        return Ok(String::new());
    };
    if !xiv_gen_db::data()
        .items
        .contains_key(&xiv_gen::ItemId(item_id))
    {
        return Ok(String::new());
    }
    let state = context::<WebState>(cx);
    let Ok(target) = state
        .db
        .get_or_create_inapp_endpoint(user.id as i64, "This site")
        .await
    else {
        return Ok(String::new());
    };
    let request = CreateAlertRequest {
        trigger: AlertTrigger::BelowThreshold {
            item_id,
            world_selector,
            price_threshold,
            hq_only,
        },
        cooldown_seconds: Some(cooldown_seconds),
        endpoint_ids: vec![target],
        delivery: None,
    };
    Ok(rules_api::create_alert(
        State(state.db.clone()),
        State(state.event_senders.clone()),
        State(state.world_helper.clone()),
        user.clone(),
        Json(request),
    )
    .await
    .map(|Json(alert)| alert.id.to_string())
    .unwrap_or_default())
}
