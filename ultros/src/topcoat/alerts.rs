//! Render one notification section per request. Opening the inbox does not
//! enumerate rules, destinations, the world catalogue or Discord channels.
use super::*;
use crate::web::api::{alerts as rules_api, endpoints};
use ::topcoat::{
    context::Cx,
    view::{View, ViewExt, component, view},
};
use ultros_api_types::alert::*;
use ultros_api_types::world_helper::AnySelector;
use ultros_app::i18n::{Locale, td_string};

pub(super) mod actions;
mod destinations;
pub(super) mod local;
mod rules;
use destinations::delivery;
use local::{adoption, browser_row};
use rules::{create_rule, rule_table};

const ACTION: &str = "/market-beta/alerts";
const CHUNK: usize = 30;

// Only a shortcut for a specific list and trigger edits a subscription.
// The general new-rule form can still create a separate price-target rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ListSubscription {
    list_id: i32,
    updates: bool,
}

impl ListSubscription {
    fn parse(kind: &str, list: &str) -> Option<Self> {
        Some(Self {
            list_id: list.parse().ok().filter(|id| *id > 0)?,
            updates: match kind {
                "list" => false,
                "update" => true,
                _ => return None,
            },
        })
    }

    fn trigger(self) -> AlertTrigger {
        let list_id = self.list_id;
        if self.updates {
            AlertTrigger::ListUpdate { list_id }
        } else {
            AlertTrigger::ListItemThreshold { list_id }
        }
    }

    async fn existing(
        self,
        db: &ultros_db::UltrosDb,
        owner: i64,
    ) -> anyhow::Result<Option<ultros_db::entity::alert::Model>> {
        if self.updates {
            Ok(db
                .get_list_update_alert(owner, self.list_id)
                .await?
                .map(|(rule, _)| rule))
        } else {
            Ok(db
                .get_user_list_threshold_alerts(owner)
                .await?
                .into_iter()
                .find(|(_, trigger)| trigger.list_id == self.list_id)
                .map(|(rule, _)| rule))
        }
    }
}

struct ExistingSubscription {
    rule: ultros_db::entity::alert::Model,
    endpoint_ids: Vec<i32>,
}

pub(super) fn moment_in(
    locale: Locale,
    at: chrono::DateTime<chrono::Utc>,
) -> ::topcoat::view::Unescaped<String> {
    if locale == Locale::en {
        return moment(at);
    }
    let exact = at.format("%Y-%m-%d %H:%M UTC");
    let stamp = at.format("%Y-%m-%dT%H:%M:%SZ");
    let text = i18n::format_date_short(locale, at);
    ::topcoat::view::Unescaped::new_unchecked(format!(
        r#"<time datetime="{stamp}" title="{exact}">{text}</time>"#
    ))
}

fn notice_in(locale: Locale, status: &str) -> &'static str {
    if locale == Locale::en {
        return match status {
            "created" => "Alert created. You can pause it or change where it’s delivered.",
            "rule" => "Alert updated.",
            "deleted" => "Alert deleted.",
            "saved" => "Delivery destination saved.",
            "removed" => "Destination removed. Check any rules that used it.",
            "read" => "Marked as read.",
            "cleared" => "Older notifications cleared.",
            "sent" => "Message sent.",
            "queued" => "Message queued.",
            "changed" => {
                "The signed-in account changed. Check the current account before continuing."
            }
            "failed" => {
                "Couldn’t make that change. Check the selected rule, destination and permissions."
            }
            "unavailable" => "Delivery didn’t succeed. Check the destination and try again.",
            _ => "",
        };
    }
    match status {
        "created" => td_string!(locale, alert_drawer_created_toast),
        "rule" => td_string!(locale, save),
        "deleted" => td_string!(locale, alerts_alert_deleted),
        "saved" => td_string!(locale, endpoints_created_toast),
        "removed" => td_string!(locale, endpoints_deleted_toast),
        "read" => td_string!(locale, inbox_mark_all_read),
        "cleared" => td_string!(locale, inbox_clear_all),
        "sent" => td_string!(locale, endpoints_test_delivered_toast),
        "queued" => td_string!(locale, history_resend_success_toast),
        "changed" => td_string!(locale, topcoat_alert_account_changed),
        "failed" => td_string!(locale, error),
        "unavailable" => td_string!(locale, endpoints_delivery_failed),
        _ => "",
    }
}

pub(super) async fn render(site: &Site<'_>, user: Option<&UserData>, zone: &str) -> Option<Page> {
    let q = &site.query;
    if !q.supports(&[
        "tab", "before", "status", "find", "item", "market", "kind", "hq", "list", "edit",
        "discord", "price", "cooldown",
    ]) {
        return None;
    }
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let signed = user.is_some();
    let account_kind = rules::requires_account_in(locale, q).filter(|_| !signed);
    let viewer = user.map(|u| u.id).unwrap_or_default();
    let tab = match q.get("tab") {
        "new" => "new",
        "rules" => "rules",
        "endpoints" | "destinations" if signed => "destinations",
        "history" | "inbox" => "inbox",
        "" if !signed => "rules",
        "" => "inbox",
        _ => return None,
    };
    let db = &site.state.db;
    let owner = viewer as i64;
    let before = q.get("before").parse::<i64>().ok().filter(|n| *n > 0);
    let status = notice_in(locale, q.get("status"));
    let (events, unread, targets, rules, guilds, lists) = tokio::join!(
        async {
            if !signed || tab != "inbox" {
                return Some(Vec::new());
            }
            Some(
                db.get_recent_alert_events_for_user(owner, (CHUNK + 1) as u64, before)
                    .await
                    .ok()?
                    .into_iter()
                    .map(crate::alerts::inbox::alert_event_to_api)
                    .collect::<Vec<_>>(),
            )
        },
        async {
            if signed {
                db.count_unread_alert_events_for_user(owner).await.ok()
            } else {
                Some(0)
            }
        },
        async {
            if signed && tab != "inbox" {
                endpoints::read_endpoints(db, owner, true).await.ok()
            } else {
                Some(Vec::new())
            }
        },
        async {
            if signed && tab == "rules" {
                rules_api::read_alerts(db, owner).await.ok()
            } else {
                Some(Vec::new())
            }
        },
        async {
            if signed && tab == "destinations" && q.get("discord") == "1" {
                site.account_get::<Vec<DiscordWritableGuild>>("/api/v1/endpoints/discord-guilds")
                    .await
            } else {
                None
            }
        },
        async {
            if signed
                && (tab == "rules" || tab == "new" && matches!(q.get("kind"), "list" | "update"))
            {
                crate::web::read_lists(db, owner).await.ok()
            } else {
                Some(Vec::new())
            }
        }
    );
    let (events, unread, targets, rules, lists) = (events?, unread?, targets?, rules?, lists?);
    let existing = if signed
        && tab == "new"
        && let Some(target) = ListSubscription::parse(q.get("kind"), q.get("list"))
        && lists.iter().any(|entry| entry.list.id == target.list_id)
        && let Some(rule) = target.existing(db, owner).await.ok()?
    {
        Some(ExistingSubscription {
            endpoint_ids: db.list_endpoint_ids_for_alert(rule.id).await.ok()?,
            rule,
        })
    } else {
        None
    };
    let local = targets
        .iter()
        .find(|ep| matches!(ep.method, EndpointMethod::InApp {}))
        .map(|ep| ep.id);
    let title = match tab {
        "rules" => {
            if is_en {
                "Alert rules"
            } else {
                td_string!(locale, alerts_tab_rules)
            }
        }
        "new" if existing.is_some() => {
            if is_en {
                "Edit alert"
            } else {
                td_string!(locale, inbox_manage_alerts)
            }
        }
        "new" => {
            if is_en {
                "New alert"
            } else {
                td_string!(locale, add_alert_button)
            }
        }
        "destinations" => {
            if is_en {
                "Alert destinations"
            } else {
                td_string!(locale, alerts_tab_endpoints)
            }
        }
        _ => {
            if is_en {
                "Alert inbox"
            } else {
                td_string!(locale, alerts_page_heading)
            }
        }
    };
    let description = if is_en {
        "Manage price alerts, delivery destinations and your notification inbox."
    } else {
        td_string!(locale, alerts_meta_desc)
    };
    let heading_label = if tab == "new" {
        title
    } else {
        td_string!(locale, alerts)
    };
    let discord_bot_label = if is_en {
        "Discord bot"
    } else {
        td_string!(locale, discord_bot)
    };
    let sign_in_label = td_string!(locale, sign_in_discord);
    let new_alert_btn = if is_en {
        "New alert"
    } else {
        td_string!(locale, add_alert_button)
    };
    let inbox_tab = if is_en {
        "Inbox"
    } else {
        td_string!(locale, alerts_tab_history)
    };
    let rules_tab = if is_en {
        "Rules"
    } else {
        td_string!(locale, alerts_tab_rules)
    };
    let dest_tab = if is_en {
        "Destinations"
    } else {
        td_string!(locale, alerts_tab_endpoints)
    };
    let on_device_heading = if signed {
        td_string!(locale, local_lists_heading)
    } else {
        td_string!(locale, guest_alert_history_heading)
    };
    let mark_all_read = td_string!(locale, inbox_mark_all_read);
    let clear_history = if is_en {
        "Clear history"
    } else {
        td_string!(locale, history_clear)
    };
    let confirm_clear_local = td_string!(locale, topcoat_alert_clear_local);
    let empty_inbox_title = if is_en {
        "Nothing yet"
    } else {
        td_string!(locale, inbox_empty)
    };
    let empty_inbox_body = td_string!(locale, topcoat_alert_empty_local);
    let create_price_alert_cta = if is_en {
        "Create a price alert"
    } else {
        td_string!(locale, alert_drawer_submit)
    };
    let enable_desktop = if is_en {
        "Enable desktop notifications"
    } else {
        td_string!(locale, guest_alert_enable_browser)
    };
    let empty_rules_title = if is_en {
        "Let the price come to you"
    } else {
        td_string!(locale, alerts_empty_title)
    };
    let empty_rules_body = if is_en {
        "Pick an item and a price. Ultros tells you when a listing reaches it."
    } else {
        td_string!(locale, guest_alert_rules_empty)
    };
    let cx = &Cx::new();
    let body=view!{
        <section class="tc-access" id="tc-alerts" data-tab=(tab) data-unread=(unread) data-inapp=(local.unwrap_or_default())>
            <div class="tc-title">
                <h1>(heading_label)</h1>
                if signed || tab!="new"{
                    <nav class="tc-controls" aria-label="Alert tools">
                        if signed{<a href=(site.query.nav("/bot"))>(discord_bot_label)</a>}
                        else{<a href=(q.login_to("/alerts"))>(sign_in_label)</a>}
                        if tab!="new"{<a href=(site.query.nav("/alerts?tab=new")) class="tc-button">(new_alert_btn)</a>}
                    </nav>
                }
            </div>
            if !status.is_empty(){<p role="status" class="tc-notice">(status)</p>}
            <nav class="tc-tabs" aria-label="Alert sections">
                <a href=(site.query.nav("?tab=inbox")) aria-current=((tab=="inbox").to_string())>(inbox_tab)<span class="tc-unread" data-badge="true"></span></a>
                <a href=(site.query.nav("?tab=rules")) aria-current=((tab=="rules").to_string())>(rules_tab)</a>
                if signed{<a href=(site.query.nav("?tab=destinations")) aria-current=((tab=="destinations").to_string())>(dest_tab)</a>}
            </nav>
            <p id="tc-alert-message" role="status"
                data-account-changed=(td_string!(locale, topcoat_alert_account_changed))
                data-load-failed=(td_string!(locale, topcoat_alert_load_failed))></p>
            if !signed{
                if tab=="new"{
                    if let Some(label)=account_kind{
                        <p class="tc-alert-delivery"><strong>(label)</strong>" · "
                            <a id="tc-alert-login" href=(rules::login_path(q))>(sign_in_label)</a>(if is_en { " to create this alert." } else { "" })
                        </p>
                    }else if is_en {
                        <p class="tc-alert-delivery">"Browser alerts run while Ultros is open. "
                            <a id="tc-alert-login" href=(rules::login_path(q))>(sign_in_label)</a>" for background alerts."
                        </p>
                    }else{
                        <p class="tc-alert-delivery">(td_string!(locale, guest_alert_saved_on_device_note))" "
                            <a id="tc-alert-login" href=(rules::login_path(q))>(sign_in_label)</a>
                        </p>
                    }
                }else if is_en {
                    <p class="tc-alert-delivery">"Price alerts run while Ultros is open in this browser. Sign in for background delivery, Discord, list updates and retainer alerts."</p>
                }else{
                    <p class="tc-alert-delivery">(td_string!(locale, guest_alert_intro))" "(td_string!(locale, guest_alert_signin_pitch))</p>
                }
                <noscript><p>(td_string!(locale, topcoat_alert_javascript))</p></noscript>
            }
            if signed && tab!="new"{adopt_controls(locale:locale)}
            if tab=="inbox"{
                if signed{inbox(site:site,viewer:viewer,events:&events,unread:unread,before:before)}
                <section id="tc-local-history" hidden="hidden">
                    <div class="tc-title">
                        <h2>(on_device_heading)</h2>
                        <div class="tc-controls">
                            <button type="button" class="tc-secondary">(mark_all_read)</button>
                            <details><summary>(clear_history)</summary>
                                <button type="button" class="tc-secondary">(confirm_clear_local)</button>
                            </details>
                        </div>
                    </div>
                    <ul class="tc-roster tc-notifications"></ul>
                    (blank(
                        "BsBell",
                        empty_inbox_title,
                        empty_inbox_body,
                        &site.query.nav("/alerts?tab=new"),
                        create_price_alert_cta,
                    ))
                    <template>browser_row(history:true,locale:locale)</template>
                </section>
            }else if tab=="rules"{
                if signed{rule_table(site:site,viewer:viewer,rules:&rules,targets:&targets,lists:&lists)}
                if !signed{
                    <section id="tc-local-rules" hidden="hidden">
                        <div class="tc-title">
                            <h2>if !is_en{(td_string!(locale, guest_alert_rules_heading))" "}<span></span>(if is_en { " / 50 browser alerts" } else { " / 50" })</h2>
                            <div class="tc-controls"><button type="button" class="tc-secondary" hidden="hidden">(enable_desktop)</button></div>
                        </div>
                        <ul class="tc-roster tc-notifications"></ul>
                        (blank(
                            "BsBell",
                            empty_rules_title,
                            empty_rules_body,
                            &site.query.nav("/alerts?tab=new"),
                            create_price_alert_cta,
                        ))
                        <template>browser_row(history:false,locale:locale)</template>
                    </section>
                }
            }else if tab=="new"{
                if account_kind.is_some(){
                    <a href=(q.url(&[("kind","price"),("list","")]))>(if is_en { "Create a browser price alert" } else { create_price_alert_cta })</a>
                }else{
                    create_rule(site:site,viewer:viewer,targets:&targets,lists:&lists,zone:zone,existing:existing.as_ref())
                }
                if signed{adopt_controls(locale:locale)}
            }else{
                delivery(locale:locale,q:q,viewer:viewer,targets:&targets,guilds:guilds,discord:q.get("discord")=="1")
            }
        </section>
    }.single().await.ok()?.render(cx);
    Some(site.page(title.into(), description.into(), body))
}

fn event_path(event: &AlertEvent) -> Option<String> {
    if let Some(link) = event.click_url.as_deref() {
        let path = link.strip_prefix("https://ultros.app").unwrap_or(link);
        if path.starts_with('/')
            && !path.starts_with("//")
            && !path.contains(['\\', '\r', '\n', '\t'])
        {
            return Some(path.to_owned());
        }
    }
    (event.item_id > 0).then(|| format!("/item/{}", event.item_id))
}

fn delivery_state_in(locale: Locale, event: &AlertEvent) -> (&'static str, bool, bool) {
    let is_en = locale == Locale::en;
    if event.pending_destinations > 0 {
        (
            if is_en {
                "Queued"
            } else {
                td_string!(locale, online_pending)
            },
            true,
            false,
        )
    } else if event.delivered {
        (
            if is_en {
                "Delivered"
            } else {
                td_string!(locale, history_col_delivered)
            },
            false,
            false,
        )
    } else if event.delivery_error.is_some() {
        (
            if is_en {
                "Delivery failed"
            } else {
                td_string!(locale, endpoints_delivery_failed)
            },
            false,
            true,
        )
    } else if event.accepted_at.is_some() {
        (
            if is_en {
                "Accepted"
            } else {
                td_string!(locale, history_col_delivered)
            },
            false,
            false,
        )
    } else {
        (
            if is_en {
                "Recorded"
            } else {
                td_string!(locale, list_shop_recorded)
            },
            false,
            false,
        )
    }
}

#[component]
async fn inbox(
    cx: &Cx,
    site: &Site<'_>,
    viewer: u64,
    events: &[AlertEvent],
    unread: u64,
    before: Option<i64>,
) -> ::topcoat::Result<impl View> {
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let older = before.is_some();
    let visible = &events[..events.len().min(CHUNK)];
    let heading = if unread == 0 {
        if is_en {
            "Nothing new".to_owned()
        } else {
            td_string!(locale, inbox_empty).to_owned()
        }
    } else if is_en {
        format!("{unread} unread")
    } else {
        td_string!(locale, inbox_unread_sr, count = unread)
    };
    let mark_all_label = if older && is_en {
        "Mark these and older read"
    } else {
        td_string!(locale, inbox_mark_all_read)
    };
    let refresh_label = td_string!(locale, refresh);
    let clear_history = if is_en {
        "Clear history"
    } else {
        td_string!(locale, history_clear)
    };
    let clear_confirm = if is_en {
        "Clear these and older notifications"
    } else {
        td_string!(locale, inbox_clear_confirm)
    };
    let empty_title = if is_en {
        "Nothing yet"
    } else {
        td_string!(locale, inbox_empty)
    };
    let empty_body = if is_en {
        "Sales, undercuts and prices you’re waiting for show up here."
    } else {
        td_string!(locale, alerts_empty_body)
    };
    let review_rules_cta = if is_en {
        "Review your alert rules"
    } else {
        td_string!(locale, inbox_manage_alerts)
    };
    let resend_label = if is_en {
        "Send again"
    } else {
        td_string!(locale, history_resend_button)
    };
    let older_label = if is_en {
        "Older →".to_owned()
    } else {
        format!("{} →", td_string!(locale, history_load_more))
    };
    Ok(view! {
        <section id="tc-inbox">
            <div class="tc-title">
                <h2>(heading)</h2>
                <div class="tc-controls">
                    if let Some(first)=visible.first(){
                        if unread>0{
                            <form method="post" action=(ACTION)>
                                (site.query.lang_field())
                                <input type="hidden" name="viewer" value=(viewer)>
                                <input type="hidden" name="event" value=(first.id)>
                                <button class="tc-secondary" name="action" value="read-all">(mark_all_label)</button>
                            </form>
                        }
                    }
                    <details class="tc-menu" name="row-menu">
                        <summary aria-label="More for the inbox"></summary>
                        <div>
                            <a href=(site.query.nav("?tab=inbox"))>(refresh_label)</a>
                            if let Some(first)=visible.first(){
                                <details>
                                    <summary>(clear_history)</summary>
                                    <form method="post" action=(ACTION)>
                                        (site.query.lang_field())
                                        <input type="hidden" name="viewer" value=(viewer)>
                                        <input type="hidden" name="event" value=(first.id)>
                                        <button class="tc-revoke" name="action" value="clear">(clear_confirm)</button>
                                    </form>
                                </details>
                            }
                        </div>
                    </details>
                </div>
            </div>
            if visible.is_empty(){
                (blank(
                    "BsBell",
                    empty_title,
                    empty_body,
                    "?tab=rules",
                    review_rules_cta,
                ))
            }
            <ul class="tc-roster tc-notifications">
                for row in visible{
                    let (state_label, queued, failed) = delivery_state_in(locale, row);
                    <li data-unread=(row.read_at.is_none().to_string()) data-event=(row.id)>
                        if row.item_id>0{<img loading="lazy" width="36" height="36" alt="" src=(icon(row.item_id))>}
                        <div>
                            <strong>
                                if row.read_at.is_none(){<span class="tc-sr">(td_string!(locale, topcoat_alert_unread))" · "</span>}
                                if let Some(path)=event_path(row){<a href=(site.query.nav(path))>(event_title_in(site.data, row))</a>}else{(event_title_in(site.data, row))}
                            </strong>
                            if let Some(body)=&row.body{<p>(ultros_app::display_body(body))</p>}
                            else if let Some(price)=row.matched_price{<p class="tc-gil">(site.gil(price))</p>}
                            <small>
                                (moment_in(locale, row.fired_at.to_utc()))
                                // Arriving is what should happen. Only say so when it didn't.
                                if queued || failed {
                                    " · "<span class=(if queued{""}else{"tc-loss"})>(state_label)</span>
                                }
                            </small>
                        </div>
                        <form class="tc-controls" method="post" action=(ACTION)>
                            (site.query.lang_field())
                            <input type="hidden" name="viewer" value=(viewer)>
                            <input type="hidden" name="event" value=(row.id)>
                            if let Some(cursor)=before{<input type="hidden" name="before" value=(cursor)>}
                            if row.read_at.is_none(){<button class="tc-secondary" name="action" value="read">(td_string!(locale, topcoat_alert_mark_read))</button>}
                            <details class="tc-menu" name="row-menu">
                                <summary aria-label=(format!("More for {}",event_title_in(site.data, row)))></summary>
                                <div><button name="action" value="resend">(resend_label)</button><p>(state_label)</p></div>
                            </details>
                        </form>
                    </li>
                }
            </ul>
            <nav class="tc-pager" aria-label="Notification pages">
                if older{<a href=(site.query.nav("?tab=inbox"))>"← Latest"</a>}
                if events.len()>CHUNK{<a href=(site.query.nav(format!("?tab=inbox&before={}",events[CHUNK-1].id)))>(older_label)</a>}
            </nav>
        </section>
    })
}

fn event_title_in(data: &'static xiv_gen::Data, event: &AlertEvent) -> String {
    event.title.clone().unwrap_or_else(|| {
        if event.item_id > 0 {
            i18n::item_name_in(data, event.item_id).to_owned()
        } else {
            "Ultros alert".into()
        }
    })
}

#[component]
async fn adopt_controls(cx: &Cx, locale: Locale) -> ::topcoat::Result<impl View> {
    let body = td_string!(locale, topcoat_alert_adopt_help);
    Ok(view! {
        <div id="tc-adopt" hidden="hidden">
            <p>(body)</p>
            <template>adoption(locale:locale)</template>
        </div>
    })
}

#[cfg(test)]
mod browser_alert_tests {
    use super::*;

    #[tokio::test]
    async fn browser_history_and_rule_captions_follow_the_page_locale() {
        for locale in i18n::ALL_LOCALES {
            let cx = &Cx::new();
            let history = view! { browser_row(history:true,locale:locale) }
                .single()
                .await
                .unwrap()
                .render(cx);
            assert!(history.contains(td_string!(locale, topcoat_alert_mark_read)));
            assert!(history.contains(td_string!(locale, topcoat_alert_unread)));
            let rules = view! { browser_row(history:false,locale:locale) }
                .single()
                .await
                .unwrap()
                .render(cx);
            let (before, after) = i18n::count_parts(&td_string!(
                locale,
                topcoat_alert_cooldown_minutes,
                count = "\0"
            ));
            assert!(rules.contains(before.trim()) && rules.contains(after.trim()));
            assert!(rules.contains(td_string!(locale, topcoat_alert_last_triggered)));
            if locale != Locale::en {
                assert!(!rules.contains("min cooldown") && !rules.contains("Last triggered"));
            }
        }
    }

    #[tokio::test]
    async fn signed_in_transfer_explains_that_paused_rules_will_be_enabled() {
        let cx = &Cx::new();
        let locale = Locale::ja;
        let html = view! { adopt_controls(locale:locale) }
            .single()
            .await
            .unwrap()
            .render(cx);
        assert!(html.contains(td_string!(locale, topcoat_alert_adopt_help)));
        assert!(!html.contains(td_string!(locale, guest_alert_signin_pitch)));
        assert!(html.contains(td_string!(locale, guest_alert_adopt_button)));
        let (before, after) = i18n::count_parts(&td_string!(
            locale,
            topcoat_alert_adopt_paused,
            count = "\0"
        ));
        assert!(html.contains(&before) && html.contains(&after));
    }
}
