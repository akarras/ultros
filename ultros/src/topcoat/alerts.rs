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

pub(super) mod actions;
mod destinations;
pub(super) mod local;
mod rules;
use destinations::delivery;
use local::{adoption, browser_row};
use rules::{create_rule, rule_table};

const ACTION: &str = "/market-beta/alerts";
const CHUNK: usize = 30;

fn notice(status: &str) -> &'static str {
    match status {
        "created" => "Alert created. You can pause it or change where it’s delivered.",
        "rule" => "Alert updated.",
        "deleted" => "Alert deleted.",
        "saved" => "Delivery destination saved.",
        "removed" => "Destination removed. Check any rules that used it.",
        "read" => "Marked as read.",
        "cleared" => "Older notifications cleared.",
        "sent" => "Message sent.",
        "queued" => "Message queued.",
        "changed" => "The signed-in account changed. Check the current account before continuing.",
        "failed" => {
            "Couldn’t make that change. Check the selected rule, destination and permissions."
        }
        "unavailable" => "Delivery didn’t succeed. Check the destination and try again.",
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
    let signed = user.is_some();
    let account_kind = rules::requires_account(q).filter(|_| !signed);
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
    let status = notice(q.get("status"));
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
    let local = targets
        .iter()
        .find(|ep| matches!(ep.method, EndpointMethod::InApp {}))
        .map(|ep| ep.id);
    let title = match tab {
        "rules" => "Alert rules",
        "new" => "New alert",
        "destinations" => "Alert destinations",
        _ => "Alert inbox",
    };
    let cx = &Cx::new();
    let body=view!{
        <section class="tc-access" id="tc-alerts" data-tab=(tab) data-unread=(unread) data-inapp=(local.unwrap_or_default())>
            <div class="tc-title">
                <h1>(if tab=="new"{"New alert"}else{"Alerts"})</h1>
                if signed || tab!="new"{
                    <nav class="tc-controls" aria-label="Alert tools">
                        if signed{<a href="/bot">"Discord bot"</a>}
                        else{<a href="/login?next=/alerts">"Sign in with Discord"</a>}
                        if tab!="new"{<a href="/alerts?tab=new" class="tc-button">"New alert"</a>}
                    </nav>
                }
            </div>
            if !status.is_empty(){<p role="status" class="tc-notice">(status)</p>}
            <nav class="tc-tabs" aria-label="Alert sections">
                <a href="?tab=inbox" aria-current=((tab=="inbox").to_string())>"Inbox"<span class="tc-unread" data-badge="true"></span></a>
                <a href="?tab=rules" aria-current=((tab=="rules").to_string())>"Rules"</a>
                if signed{<a href="?tab=destinations" aria-current=((tab=="destinations").to_string())>"Destinations"</a>}
            </nav>
            <p id="tc-alert-message" role="status"></p>
            if !signed{
                if tab=="new"{
                    if let Some(label)=account_kind{
                        <p class="tc-alert-delivery"><strong>(label)</strong>" · "
                            <a id="tc-alert-login" href=(rules::login_path(q))>"Sign in with Discord"</a>" to create this alert."
                        </p>
                    }else{
                        <p class="tc-alert-delivery">"Browser alerts run while Ultros is open. "
                            <a id="tc-alert-login" href=(rules::login_path(q))>"Sign in with Discord"</a>" for background alerts."
                        </p>
                    }
                }else{
                    <p class="tc-alert-delivery">"Price alerts run while Ultros is open in this browser. Sign in for background delivery, Discord, list updates and retainer alerts."</p>
                }
                <noscript><p>"Turn on JavaScript to manage alerts saved in this browser."</p></noscript>
            }
            if signed && tab!="new"{adopt_controls()}
            if tab=="inbox"{
                if signed{inbox(viewer:viewer,events:&events,unread:unread,older:before.is_some())}
                <section id="tc-local-history" hidden="hidden">
                    <div class="tc-title">
                        <h2>"On this device"</h2>
                        <div class="tc-controls">
                            <button type="button" class="tc-secondary">"Mark all read"</button>
                            <details><summary>"Clear history"</summary>
                                <button type="button" class="tc-secondary">"Confirm clearing local history"</button>
                            </details>
                        </div>
                    </div>
                    <ul class="tc-roster tc-notifications"></ul>
                    (blank(
                        "BsBell",
                        "Nothing yet",
                        "When a price you are watching is reached, it shows up here.",
                        "/alerts?tab=new",
                        "Create a price alert",
                    ))
                    <template>browser_row(history:true)</template>
                </section>
            }else if tab=="rules"{
                if signed{rule_table(site:site,viewer:viewer,rules:&rules,targets:&targets,lists:&lists)}
                if !signed{
                    <section id="tc-local-rules" hidden="hidden">
                        <div class="tc-title">
                            <h2><span></span>" / 50 browser alerts"</h2>
                            <div class="tc-controls"><button type="button" class="tc-secondary" hidden="hidden">"Enable desktop notifications"</button></div>
                        </div>
                        <ul class="tc-roster tc-notifications"></ul>
                        (blank(
                            "BsBell",
                            "Let the price come to you",
                            "Pick an item and a price. Ultros tells you when a listing reaches it.",
                            "/alerts?tab=new",
                            "Create a price alert",
                        ))
                        <template>browser_row(history:false)</template>
                    </section>
                }
            }else if tab=="new"{
                if account_kind.is_some(){
                    <a href=(q.url(&[("kind","price"),("list","")]))>"Create a browser price alert"</a>
                }else{
                    create_rule(site:site,viewer:viewer,targets:&targets,lists:&lists,zone:zone)
                }
                if signed{adopt_controls()}
            }else{
                delivery(viewer:viewer,targets:&targets,guilds:guilds,discord:q.get("discord")=="1")
            }
        </section>
    }.single().await.ok()?.render(cx);
    Some(site.page(
        title.into(),
        "Manage price alerts, delivery destinations and your notification inbox.".into(),
        body,
    ))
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

fn delivery_state(event: &AlertEvent) -> &'static str {
    if event.pending_destinations > 0 {
        "Queued"
    } else if event.delivered {
        "Delivered"
    } else if event.delivery_error.is_some() {
        "Delivery failed"
    } else if event.accepted_at.is_some() {
        "Accepted"
    } else {
        "Recorded"
    }
}

#[component]
async fn inbox(
    cx: &Cx,
    viewer: u64,
    events: &[AlertEvent],
    unread: u64,
    older: bool,
) -> ::topcoat::Result<impl View> {
    let visible = &events[..events.len().min(CHUNK)];
    Ok(view! {
        <section id="tc-inbox">
            <div class="tc-title">
                <h2>(if unread==0{"Nothing new".to_owned()}else{format!("{unread} unread")})</h2>
                <div class="tc-controls">
                    if let Some(first)=visible.first(){
                        if unread>0{
                            <form method="post" action=(ACTION)>
                                <input type="hidden" name="viewer" value=(viewer)>
                                <input type="hidden" name="event" value=(first.id)>
                                <button class="tc-secondary" name="action" value="read-all">(if older{"Mark these and older read"}else{"Mark all read"})</button>
                            </form>
                        }
                    }
                    <details class="tc-menu" name="row-menu">
                        <summary aria-label="More for the inbox"></summary>
                        <div>
                            <a href="?tab=inbox">"Refresh"</a>
                            if let Some(first)=visible.first(){
                                <details>
                                    <summary>"Clear history"</summary>
                                    <form method="post" action=(ACTION)>
                                        <input type="hidden" name="viewer" value=(viewer)>
                                        <input type="hidden" name="event" value=(first.id)>
                                        <button class="tc-revoke" name="action" value="clear">"Clear these and older notifications"</button>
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
                    "Nothing yet",
                    "Sales, undercuts and prices you’re waiting for show up here.",
                    "?tab=rules",
                    "Review your alert rules",
                ))
            }
            <ul class="tc-roster tc-notifications">
                for row in visible{
                    <li data-unread=(row.read_at.is_none().to_string()) data-event=(row.id)>
                        if row.item_id>0{<img loading="lazy" width="36" height="36" alt="" src=(icon(row.item_id))>}
                        <div>
                            <strong>
                                if row.read_at.is_none(){<span class="tc-sr">"Unread: "</span>}
                                if let Some(path)=event_path(row){<a href=(path)>(event_title(row))</a>}else{(event_title(row))}
                            </strong>
                            if let Some(body)=&row.body{<p>(ultros_app::display_body(body))</p>}
                            else if let Some(price)=row.matched_price{<p class="tc-gil">(gil(price))</p>}
                            <small>
                                (moment(row.fired_at.to_utc()))
                                // Arriving is what should happen. Only say so when it didn't.
                                if matches!(delivery_state(row),"Delivery failed"|"Queued"){
                                    " · "<span class=(if delivery_state(row)=="Queued"{""}else{"tc-loss"})>(delivery_state(row))</span>
                                }
                            </small>
                        </div>
                        <form class="tc-controls" method="post" action=(ACTION)>
                            <input type="hidden" name="viewer" value=(viewer)>
                            <input type="hidden" name="event" value=(row.id)>
                            if row.read_at.is_none(){<button class="tc-secondary" name="action" value="read">"Mark read"</button>}
                            <details class="tc-menu" name="row-menu">
                                <summary aria-label=(format!("More for {}",event_title(row)))></summary>
                                <div><button name="action" value="resend">"Send again"</button><p>(delivery_state(row))</p></div>
                            </details>
                        </form>
                    </li>
                }
            </ul>
            <nav class="tc-pager" aria-label="Notification pages">
                if older{<a href="?tab=inbox">"← Latest"</a>}
                if events.len()>CHUNK{<a href=(format!("?tab=inbox&before={}",events[CHUNK-1].id))>"Older →"</a>}
            </nav>
        </section>
    })
}

fn event_title(event: &AlertEvent) -> String {
    event.title.clone().unwrap_or_else(|| {
        if event.item_id > 0 {
            item_name(event.item_id).to_owned()
        } else {
            "Ultros alert".into()
        }
    })
}

#[component]
async fn adopt_controls(cx: &Cx) -> ::topcoat::Result<impl View> {
    Ok(view! {
                <div id="tc-adopt" hidden="hidden">
                    <p>"Browser alerts stop checking prices while you’re signed in. Move them to your Ultros inbox for background delivery."</p>
                    <template>adoption()</template>
                </div>
    })
}
