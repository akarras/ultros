use super::*;
use crate::topcoat::updates::median_panel;
use ultros_api_types::list::ListWithPermission;

const KINDS: [(&str, &str); 7] = [
    ("price", "Price target"),
    ("median", "Below median"),
    ("stock", "Back in stock"),
    ("list", "List targets"),
    ("update", "List changes"),
    ("undercut", "Undercuts"),
    ("sale", "Retainer sales"),
];

const INTERVALS: [(i32, &str); 8] = [
    (60, "1 minute"),
    (300, "5 minutes"),
    (900, "15 minutes"),
    (1800, "30 minutes"),
    (3600, "1 hour"),
    (14400, "4 hours"),
    (43200, "12 hours"),
    (86400, "24 hours"),
];

fn item_path(item_id: i32, market: &str, hq_only: bool) -> String {
    let suffix = if hq_only { "?quality=hq" } else { "" };
    if market.is_empty() {
        format!("/item/{item_id}{suffix}")
    } else {
        format!("/item/{market}/{item_id}{suffix}")
    }
}

// OAuth persists the return URL in a cookie. Bound it and carry only public
// rule settings, never endpoint parameters, status notices or a free-form URL.
pub(super) fn login_path(q: &Query) -> String {
    let mut draft = Query::default();
    for key in ["kind", "item", "list", "market", "price", "hq", "cooldown"] {
        let value = q.get(key);
        if !value.is_empty() && value.len() <= 64 {
            draft.0.insert(key.into(), value.into());
        }
    }
    let next = q.nav(format!("/alerts{}", draft.url(&[("tab", "new")])));
    format!("/login{}", Query::default().url(&[("next", &next)]))
}

fn kind_label(locale: Locale, key: &str) -> &'static str {
    if locale == Locale::en {
        return KINDS
            .iter()
            .find_map(|&(k, label)| (k == key).then_some(label))
            .unwrap_or("Price target");
    }
    match key {
        "price" => td_string!(locale, alert_kind_item_price),
        "median" => td_string!(locale, alert_kind_below_median),
        "stock" => td_string!(locale, alert_kind_back_in_stock),
        "list" => td_string!(locale, list_subscribe_price_targets_mode),
        "update" => td_string!(locale, list_subscribe_updates_mode),
        "undercut" => td_string!(locale, alert_kind_undercut),
        "sale" => td_string!(locale, alert_kind_sold),
        _ => td_string!(locale, alert_kind_item_price),
    }
}

#[allow(dead_code)]
pub(super) fn requires_account(q: &Query) -> Option<&'static str> {
    requires_account_in(Locale::en, q)
}

pub(super) fn requires_account_in(locale: Locale, q: &Query) -> Option<&'static str> {
    KINDS.iter().find_map(|&(kind, _)| {
        (kind != "price" && kind == q.get("kind")).then(|| kind_label(locale, kind))
    })
}

fn destination_name_in(locale: Locale, endpoint: &Endpoint) -> &str {
    if matches!(endpoint.method, EndpointMethod::InApp {}) {
        if locale == Locale::en {
            "Ultros inbox"
        } else {
            td_string!(locale, endpoints_method_in_app)
        }
    } else {
        &endpoint.name
    }
}

struct Summary {
    title: String,
    check: String,
    market: String,
    path: String,
    price: Option<i32>,
    item: Option<i32>,
}

fn describe(site: &Site<'_>, trigger: &AlertTrigger, lists: &[ListWithPermission]) -> Summary {
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let market_rule = |item_id, selector, hq_only: bool, condition: String, price| {
        let market = site
            .state
            .world_helper
            .lookup_selector(selector)
            .map(|w| w.get_name().to_owned())
            .unwrap_or_default();
        let quality_label = if hq_only {
            td_string!(locale, hq_only)
        } else {
            td_string!(locale, lists_workspace_any_quality)
        };
        Summary {
            title: site.item_name(item_id).to_owned(),
            check: condition,
            price,
            item: Some(item_id),
            path: item_path(item_id, &market, hq_only),
            market: format!("{market} · {quality_label}"),
        }
    };
    match *trigger {
        AlertTrigger::BelowThreshold {
            item_id,
            world_selector,
            hq_only,
            price_threshold,
        } => market_rule(
            item_id,
            world_selector,
            hq_only,
            if is_en { "At or below" } else { "≤" }.into(),
            Some(price_threshold),
        ),
        AlertTrigger::BelowMedian {
            item_id,
            world_selector,
            hq_only,
            percent_below,
        } => market_rule(
            item_id,
            world_selector,
            hq_only,
            if is_en {
                format!("{percent_below}% below the 30-day median")
            } else {
                td_string!(locale, alerts_below_median_rule, percent = percent_below)
            },
            None,
        ),
        AlertTrigger::BackInStock {
            item_id,
            world_selector,
            hq_only,
        } => market_rule(
            item_id,
            world_selector,
            hq_only,
            td_string!(locale, alert_kind_back_in_stock).into(),
            None,
        ),
        AlertTrigger::ListItemThreshold { list_id } | AlertTrigger::ListUpdate { list_id } => {
            Summary {
                title: lists
                    .iter()
                    .find(|row| row.list.id == list_id)
                    .map(|row| row.list.name.clone())
                    .unwrap_or_else(|| {
                        if is_en {
                            format!("List #{list_id}")
                        } else {
                            td_string!(locale, lists_workspace_list_fallback, id = list_id)
                        }
                    }),
                check: if matches!(trigger, AlertTrigger::ListUpdate { .. }) {
                    if is_en {
                        "List changes"
                    } else {
                        td_string!(locale, list_subscribe_updates_mode)
                    }
                } else if is_en {
                    "Target prices"
                } else {
                    td_string!(locale, list_subscribe_price_targets_mode)
                }
                .into(),
                path: format!("/list/{list_id}"),
                market: td_string!(locale, list_shop_shopping_list).into(),
                price: None,
                item: None,
            }
        }
        AlertTrigger::RetainerUndercut { margin_percent } => Summary {
            title: td_string!(locale, alerts_retainer_undercut_rule).into(),
            check: if is_en {
                match margin_percent {
                    0 => "Any undercut".to_owned(),
                    margin => format!("Undercut by more than {margin}%"),
                }
            } else {
                td_string!(locale, alerts_margin_percent, margin = margin_percent)
            },
            market: if is_en {
                "My retainers"
            } else {
                td_string!(locale, retainers_title)
            }
            .into(),
            path: "/retainers/undercuts".into(),
            price: None,
            item: None,
        },
        AlertTrigger::RetainerSold {} => Summary {
            title: td_string!(locale, alerts_retainer_sold_rule).into(),
            check: if is_en {
                "Sale detected"
            } else {
                td_string!(locale, alert_kind_sold)
            }
            .into(),
            market: if is_en {
                "My retainers"
            } else {
                td_string!(locale, retainers_title)
            }
            .into(),
            path: "/retainers/listings".into(),
            price: None,
            item: None,
        },
    }
}

/// How often a rule may speak up, rather than how long it then keeps quiet.
#[allow(dead_code)]
fn pace(seconds: i32) -> String {
    pace_in(Locale::en, seconds)
}

fn pace_in(locale: Locale, seconds: i32) -> String {
    if locale != Locale::en {
        return if seconds >= 3600 && seconds % 3600 == 0 {
            td_string!(
                locale,
                market_history_interval_hours,
                value = seconds / 3600
            )
        } else {
            td_string!(
                locale,
                market_history_interval_minutes,
                value = (seconds / 60).max(1)
            )
        };
    }
    let every = INTERVALS
        .iter()
        .find(|(value, _)| *value == seconds)
        .map(|(_, label)| (*label).to_owned())
        .unwrap_or_else(|| match seconds {
            7200.. if seconds % 3600 == 0 => format!("{} hours", seconds / 3600),
            _ => format!("{} minutes", (seconds / 60).max(1)),
        });
    // "at most every hour", but "at most every 15 minutes".
    let every = every.strip_prefix("1 ").unwrap_or(&every);
    format!("at most every {every}")
}

fn interval_label(locale: Locale, seconds: i32, en_label: &'static str) -> String {
    if locale == Locale::en {
        return en_label.to_owned();
    }
    if seconds >= 3600 && seconds % 3600 == 0 {
        td_string!(
            locale,
            market_history_interval_hours,
            value = seconds / 3600
        )
    } else {
        td_string!(
            locale,
            market_history_interval_minutes,
            value = seconds / 60
        )
    }
}

#[component]
async fn destinations(
    cx: &Cx,
    locale: Locale,
    targets: &[Endpoint],
    q: &Query,
    selected: Option<&[i32]>,
) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let send_to = if is_en {
        "Send to"
    } else {
        td_string!(locale, alert_drawer_deliver_to)
    };
    let disabled_suffix = if is_en {
        "Disabled"
    } else {
        td_string!(locale, alerts_status_disabled)
    };
    let manage_dests = if is_en {
        "Manage destinations"
    } else {
        td_string!(locale, alerts_tab_endpoints)
    };
    Ok(view! {
        <fieldset class="tc-choose-destinations">
            <legend>(send_to)</legend>
            for endpoint in targets{
                <label>
                    <input type="checkbox" name="endpoint" value=(endpoint.id)
                        checked=(selected.map(|rows|rows.contains(&endpoint.id)).unwrap_or_else(||matches!(endpoint.method,EndpointMethod::InApp{})))>
                    <span>(destination_name_in(locale, endpoint)) if endpoint.disabled_reason.is_some(){" · "(disabled_suffix)}</span>
                </label>
            }
            <a href=(q.nav("/alerts?tab=destinations"))>(manage_dests)</a>
        </fieldset>
    })
}

#[component]
pub(super) async fn rule_table(
    cx: &Cx,
    site: &Site<'_>,
    viewer: u64,
    rules: &[Alert],
    targets: &[Endpoint],
    lists: &[ListWithPermission],
) -> ::topcoat::Result<impl View> {
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let edit = site.query.get("edit").parse::<i32>().ok();
    let enabled = rules.iter().filter(|row| row.enabled).count();
    let mut ordered = rules.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|rule| !rule.enabled);
    let rows = ordered
        .into_iter()
        .map(|rule| {
            let selected = targets
                .iter()
                .filter(|ep| rule.endpoint_ids.contains(&ep.id))
                .collect::<Vec<_>>();
            (rule, describe(site, &rule.trigger, lists), selected)
        })
        .collect::<Vec<_>>();
    let on_label = if is_en {
        "on"
    } else {
        td_string!(locale, alerts_status_enabled)
    };
    let paused_lower = if is_en {
        "paused"
    } else {
        td_string!(locale, alerts_status_disabled)
    };
    let filter_label = if is_en {
        "Filter rules"
    } else {
        td_string!(locale, search)
    };
    let empty_title = if is_en {
        "Let the price come to you"
    } else {
        td_string!(locale, alerts_empty_title)
    };
    let empty_body = if is_en {
        "Pick an item and a price, or hear about sales, undercuts and list changes."
    } else {
        td_string!(locale, alerts_empty_body)
    };
    let empty_cta = if is_en {
        "Create an alert"
    } else {
        td_string!(locale, alert_drawer_submit)
    };
    let switch_on = if is_en {
        "On"
    } else {
        td_string!(locale, toolbar_pill_on)
    };
    let switch_paused = td_string!(locale, gil_status_paused);
    let edit_link = if is_en {
        "Edit"
    } else {
        td_string!(locale, list_item_row_edit_item_aria)
    };
    let delete_label = td_string!(locale, delete);
    let confirm_delete = if is_en {
        "Confirm deletion"
    } else {
        td_string!(locale, gil_action_confirm_delete)
    };
    let unit_price_label = if is_en {
        "Unit price · gil"
    } else {
        td_string!(locale, alert_drawer_threshold_label)
    };
    let save_changes = if is_en {
        "Save changes"
    } else {
        td_string!(locale, save)
    };
    let cancel_label = td_string!(locale, cancel);
    Ok(view! {
        <section id="tc-rules">
            <div class="tc-title">
                <h2>(enabled)" "(on_label) if rules.len()>enabled{" · "(rules.len()-enabled)" "(paused_lower)}</h2>
                if rules.len()>1{<label class="tc-rule-filter" hidden="hidden">(filter_label)<input type="search" placeholder="Item, market, list…"></label>}
            </div>
            if rules.is_empty(){
                (blank(
                    "BsBell",
                    empty_title,
                    empty_body,
                    &site.query.nav("/alerts?tab=new"),
                    empty_cta,
                ))
            }
            <ul class="tc-roster tc-notifications">
                for (rule,summary,selected) in rows{
                    <li id=(format!("rule-{}",rule.id)) data-rule=(rule.id)>
                        if let Some(id)=summary.item{<img width="36" height="36" loading="lazy" alt="" src=(icon(id))>}
                        else{<span class="tc-initial" aria-hidden="true">(community::initial(&summary.title))</span>}
                        <div>
                            <strong><a href=(site.query.nav(summary.path))>(&summary.title)</a></strong>
                            <p>(&summary.check) if let Some(price)=summary.price{" "<span class="tc-gil">(site.gil(price))</span>}</p>
                            <small>(&summary.market)" · "(pace_in(locale, rule.cooldown_seconds))
                                if !selected.is_empty(){" · "(if is_en { "to " } else { "" })(selected.iter().map(|ep|destination_name_in(locale, ep)).collect::<Vec<_>>().join(", "))}
                            </small>
                            if let Some(at)=rule.last_fired_at{<small>(if is_en { "Last alert " } else { "" })(moment_in(locale, at.to_utc()))</small>}
                            if rule.enabled{
                                if selected.is_empty(){<small class="tc-loss">(td_string!(locale, topcoat_alert_no_destination))</small>}
                                else if selected.iter().all(|ep|ep.disabled_reason.is_some()){<small class="tc-loss">(td_string!(locale, endpoints_disabled_notice))</small>}
                                else if selected.iter().any(|ep|ep.disabled_reason.is_some()){<small class="tc-loss">(td_string!(locale, endpoints_delivery_failed))</small>}
                            }
                        </div>
                        <div class="tc-controls">
                            <form method="post" action=(ACTION)>
                                (site.query.lang_field())
                                <input type="hidden" name="viewer" value=(viewer)>
                                <input type="hidden" name="id" value=(rule.id)>
                                <button class="tc-switch" role="switch" aria-checked=(rule.enabled.to_string()) aria-label=(format!("{}, {}",summary.title,summary.check)) name="action" value=(if rule.enabled{"pause"}else{"resume"})>(if rule.enabled{switch_on}else{switch_paused})</button>
                            </form>
                            <details class="tc-menu" name="row-menu">
                                <summary aria-label=(format!("More for {}",summary.title))></summary>
                                <div>
                                    <a href=(site.query.nav(format!("?tab=rules&edit={}#rule-{}",rule.id,rule.id)))>(edit_link)</a>
                                    <details>
                                        <summary>(delete_label)</summary>
                                        <form method="post" action=(ACTION)>
                                            (site.query.lang_field())
                                            <input type="hidden" name="viewer" value=(viewer)>
                                            <input type="hidden" name="id" value=(rule.id)>
                                            <button name="action" value="delete" class="tc-revoke">(confirm_delete)</button>
                                        </form>
                                    </details>
                                </div>
                            </details>
                        </div>
                        if edit==Some(rule.id){
                            <form class="tc-controls tc-rule-form" method="post" action=(ACTION)>
                                (site.query.lang_field())
                                <input type="hidden" name="viewer" value=(viewer)>
                                <input type="hidden" name="id" value=(rule.id)>
                                if let Some(price)=summary.price{
                                    <label>(unit_price_label)<input type="number" name="price" min="1" max="2147483647" value=(price) required="required"></label>
                                }
                                <label>(td_string!(locale, topcoat_alert_cooldown_seconds))<input type="number" name="cooldown" min="60" max="86400" value=(rule.cooldown_seconds) required="required"></label>
                                destinations(locale:locale,targets:targets,q:&site.query,selected:Some(&rule.endpoint_ids[..]))
                                <button name="action" value="update">(save_changes)</button>
                                <a href=(site.query.nav("?tab=rules"))>(cancel_label)</a>
                            </form>
                        }
                    </li>
                }
            </ul>
            <p role="status" class="tc-filtered"></p>
        </section>
    })
}

#[component]
pub(super) async fn create_rule(
    cx: &Cx,
    site: &Site<'_>,
    viewer: u64,
    targets: &[Endpoint],
    lists: &[ListWithPermission],
    zone: &str,
    existing: Option<&ExistingSubscription>,
) -> ::topcoat::Result<impl View> {
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let q = &site.query;
    let guest = viewer == 0;
    let selected = q.get("kind");
    let kind = if guest || !KINDS.iter().any(|(k, _)| *k == selected) {
        "price"
    } else {
        selected
    };
    let market = site
        .state
        .world_helper
        .lookup_world_by_name(q.get("market"))
        .map(|w| w.get_name().to_owned())
        .unwrap_or_else(|| zone.to_owned());
    let list_kind = matches!(kind, "list" | "update");
    let prefill = list_kind && !q.get("list").is_empty();
    let selected_list = ListSubscription::parse(kind, q.get("list"))
        .and_then(|target| lists.iter().find(|entry| entry.list.id == target.list_id));
    let goal = q.get("price").parse::<i32>().ok().filter(|n| *n > 0);
    let interval = q
        .get("cooldown")
        .parse::<i32>()
        .ok()
        .filter(|n| INTERVALS.iter().any(|(v, _)| v == n))
        .unwrap_or(3600);
    let item_id = q
        .get("item")
        .parse::<i32>()
        .ok()
        .filter(|id| xiv_gen_db::data().items.contains_key(&xiv_gen::ItemId(*id)));
    let item_kind = matches!(kind, "price" | "stock" | "median");
    let chosen = item_id.filter(|_| item_kind);
    let can_hq = chosen
        .and_then(|id| xiv_gen_db::data().items.get(&xiv_gen::ItemId(id)))
        .is_some_and(|item| item.can_be_hq);
    let hq = can_hq && q.get("hq") == "1";
    let search = q.get("find").trim();
    let matches = if !search.is_empty() && search.len() <= 400 && item_kind {
        let lang = ultros_app::social_card::game_language(locale);
        site.state
            .search_service
            .search_in_locale_blocking(lang, search.to_owned(), 24)
            .await
            .into_iter()
            .filter_map(|hit| hit.url.strip_prefix("/item/")?.parse::<i32>().ok())
            .take(12)
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let worlds = site.state.world_helper.world_data();
    let ready = (!item_kind || item_id.is_some())
        && (!list_kind || !lists.is_empty())
        && (!prefill || selected_list.is_some());
    let change_item = if is_en {
        "Change item"
    } else {
        td_string!(locale, create_alert_change_item)
    };
    let alert_type_aria = td_string!(locale, alert_kind_label);
    let find_item_label = if is_en {
        "Find item"
    } else {
        td_string!(locale, create_alert_item_label)
    };
    let find_item_placeholder = if is_en {
        "Item name"
    } else {
        td_string!(locale, create_alert_search_placeholder)
    };
    let search_btn = td_string!(locale, search);
    let no_items_msg = if is_en {
        "No matching items. Try part of the item name."
    } else {
        td_string!(locale, lists_workspace_no_items)
    };
    let market_label = if is_en {
        "Market"
    } else {
        td_string!(locale, alert_drawer_world_label)
    };
    let region_suffix = td_string!(locale, region);
    let dc_suffix = if is_en {
        "DC"
    } else {
        td_string!(locale, datacenter)
    };
    let price_label = if is_en {
        "Max gil per unit"
    } else {
        td_string!(locale, alert_drawer_threshold_label)
    };
    let pct_below_label = if is_en {
        "% below median"
    } else {
        td_string!(locale, below_median_alert_percent_label)
    };
    let hq_only_label = td_string!(locale, hq_only);
    let shopping_list_label = td_string!(locale, list_shop_shopping_list);
    let undercut_margin_label = if is_en {
        "Undercut margin · %"
    } else {
        td_string!(locale, undercut_alert_margin_label)
    };
    let submit_btn = if let Some(subscription) = existing {
        match (is_en, subscription.rule.enabled) {
            (true, true) => "Save changes",
            (true, false) => "Save and resume alert",
            (false, true) => td_string!(locale, save),
            (false, false) => td_string!(locale, gil_action_resume),
        }
    } else if guest {
        if is_en {
            "Save in this browser"
        } else {
            td_string!(locale, alert_drawer_submit)
        }
    } else {
        td_string!(locale, alert_drawer_submit)
    };
    let cancel_label = td_string!(locale, cancel);
    let hint_text: String = if is_en {
        match kind {
            "stock" => "A listing appears after 10 minutes or more without stock.",
            "median" => "30-day median per quality.",
            "list" => {
                "Follow target prices on every item in this list, including items added later."
            }
            "update" => "Notify me when the list or its items change.",
            "undercut" => "Watch tracked retainers. A margin of 0% reports any undercut.",
            "sale" => "Notify me when a removed listing matches a sale for a tracked retainer.",
            _ => "New or updated listings at this price or less.",
        }
        .to_owned()
    } else {
        match kind {
            "stock" => td_string!(locale, back_in_stock_alert_description, minutes = 10),
            "median" => td_string!(locale, below_median_alert_description).to_owned(),
            "list" => td_string!(locale, list_subscribe_description).to_owned(),
            "update" => td_string!(locale, list_update_subscribe_description).to_owned(),
            "undercut" => td_string!(locale, undercut_alert_description).to_owned(),
            "sale" => td_string!(locale, sold_alert_description).to_owned(),
            _ => td_string!(locale, item_view_price_alert_tooltip).to_owned(),
        }
    };
    Ok(view! {
        <section id="tc-create-alert" class="tc-preference">
            if let Some(id)=chosen{
                <div class="tc-alert-item">
                    <h2><img src=(icon(id)) width="32" height="32" alt="">
                        <a id="tc-alert-item" href=(q.nav(item_path(id,&market,hq)))>(site.item_name(id))</a>
                    </h2>
                    <a id="tc-alert-change" href=(q.url(&[("item",""),("find",""),("price",""),("status","")]))>(change_item)</a>
                </div>
            }
            if !guest{
                <nav aria-label=(alert_type_aria) class="tc-alert-kinds" data-item=(chosen.is_some().to_string())>
                    for (key,_) in KINDS{
                        if chosen.is_none() || matches!(key,"price"|"stock"|"median"){
                            <a href=(q.url(&[("kind",key),("find",""),("status","")])) aria-current=((kind==key).to_string())>(kind_label(locale, key))</a>
                        }
                    }
                </nav>
            }
            if item_kind && chosen.is_none(){
                <form class="tc-controls" id="tc-alert-search" method="get">
                    (q.lang_field())
                    <input type="hidden" name="tab" value="new">
                    <input type="hidden" name="kind" value=(kind)>
                    <input type="hidden" name="market" value=(&market)>
                    if q.get("hq")=="1"{<input type="hidden" name="hq" value="1">}
                    if interval!=3600{<input type="hidden" name="cooldown" value=(interval)>}
                    <label>(find_item_label)<input type="search" value=(search) name="find" placeholder=(find_item_placeholder) required="required" maxlength="100"></label>
                    <button>(search_btn)</button>
                </form>
                if !search.is_empty(){
                    <div class="tc-access-tags">
                        for id in &matches{
                            <a href=(q.url(&[("item",&id.to_string()),("find","")]))><img alt="" width="24" height="24" src=(icon(*id))>(site.item_name(*id))</a>
                        }
                    </div>
                    if matches.is_empty(){<p role="status">(no_items_msg)</p>}
                }
            }
            if list_kind&&lists.is_empty(){<p><a href=(site.query.nav("/list"))>(if is_en { "Create an account list" } else { td_string!(locale, create_list) })</a>(if is_en { " before adding a list alert." } else { "" })</p>}
            else if prefill && selected_list.is_none(){
                <p>(if is_en { "This list is unavailable. " } else { td_string!(locale, error) })
                    <a href=(q.url(&[("list","")]))>(if is_en { "Choose another list" } else { shopping_list_label })</a>
                </p>
            }
            if ready{
                <form class="tc-controls tc-rule-form" method="post" action=(ACTION) id="tc-new-rule" data-guest=(guest.to_string()) data-item=(chosen.is_some().to_string())>
                    (site.query.lang_field())
                    <input type="hidden" name="viewer" value=(viewer)>
                    <input type="hidden" name="kind" value=(kind)>
                    if item_kind{
                        if let Some(id)=item_id{
                            <input type="hidden" name="item" value=(id)>
                            <label>(market_label)<select name="market" data-place="true" required="required">
                                for region in &worlds.regions{
                                    <option value=(&region.name) data-scope=(format!("Region:{}",region.id)) selected=(region.name==market)>(&region.name)" · "(region_suffix)</option>
                                    for dc in &region.datacenters{
                                        <option value=(&dc.name) data-scope=(format!("Datacenter:{}",dc.id)) selected=(dc.name==market)>(&dc.name)" · "(dc_suffix)</option>
                                        for w in &dc.worlds{
                                            <option value=(&w.name) data-scope=(format!("World:{}",w.id)) selected=(w.name==market)>(&w.name)</option>
                                        }
                                    }
                                }
                            </select></label>
                            if kind=="price"{
                                <label>(price_label)<input type="number" inputmode="numeric" name="price" min="1" max="2147483647" value=(goal.map(|n|n.to_string()).unwrap_or_default()) required="required"></label>
                            }else if kind=="median"{
                                <label>(pct_below_label)<input type="number" inputmode="numeric" min=(*BELOW_MEDIAN_PERCENT_RANGE.start()) max=(*BELOW_MEDIAN_PERCENT_RANGE.end()) name="percent" value="20" required="required"></label>
                            }
                            if can_hq{
                                <label class="tc-alert-check"><input type="checkbox" name="hq" value="1" checked=(hq)>(hq_only_label)</label>
                            }
                        }
                    }else if let Some(entry)=selected_list{
                        <input type="hidden" name="list" value=(entry.list.id)>
                        <p><strong>(&entry.list.name)</strong>" · "
                            <a href=(q.url(&[("list","")]))>(if is_en { "Choose another list" } else { shopping_list_label })</a>
                        </p>
                    }else if list_kind{
                        <label>(shopping_list_label)<select name="list" required="required">
                            for entry in lists{<option value=(entry.list.id)>(&entry.list.name)</option>}
                        </select></label>
                    }else if kind=="undercut"{
                        <label>(undercut_margin_label)<input type="number" name="percent" min="0" max="200" required="required" value="0"></label>
                    }
                    if let Some(subscription)=existing{
                        <input type="hidden" name="id" value=(subscription.rule.id)>
                        <p>(if is_en { "Editing existing settings for this list · " } else { "" })(pace_in(locale, subscription.rule.cooldown_seconds))</p>
                    }else{
                        <label>(td_string!(locale, topcoat_alert_cooldown))<select name="cooldown">
                            for (value,label) in INTERVALS{
                                <option value=(value) selected=(value==interval)>(interval_label(locale, value, label))</option>
                            }
                        </select></label>
                    }
                    <p class="tc-alert-hint">
                    if can_hq{<span class="tc-alert-any">(if is_en { "NQ and HQ · ".to_owned() } else { format!("{} / {} · ", site.quality(false), site.quality(true)) })</span><span class="tc-alert-hq">(hq_only_label)" · "</span>}
                    (hint_text)</p>
                    if kind=="median"{
                        <output id="tc-alert-median" aria-label="Current prices in gil per unit" data-min-sales=(BELOW_MEDIAN_MIN_SAMPLES)>(if is_en { "Needs a reliable sales history for each quality." } else { td_string!(locale, below_median_alert_baseline_thin) })</output>
                        <template id="tc-median-panel">median_panel(item:chosen.unwrap_or_default())</template>
                    }
                    if !guest{destinations(locale:locale,targets:targets,q:&site.query,selected:existing.map(|s|s.endpoint_ids.as_slice()))}
                    <div class="tc-controls tc-alert-actions">
                        <button name="action" value=(if prefill{"subscribe"}else{"create"}) disabled=(guest)>(submit_btn)</button>
                        <a href=(site.query.nav("/alerts?tab=rules"))>(cancel_label)</a>
                        if !guest && chosen.is_some(){<a class="tc-alert-all" href=(site.query.nav("/alerts?tab=new"))>(if is_en { "All alert types" } else { alert_type_aria })</a>}
                    </div>
                </form>
            }
        </section>
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pace_reads_as_a_limit() {
        assert_eq!(pace(3600), "at most every hour");
        assert_eq!(pace(900), "at most every 15 minutes");
        assert_eq!(pace(5400), "at most every 90 minutes");
        assert_eq!(pace(21600), "at most every 6 hours");
    }

    #[test]
    fn login_keeps_the_alert_draft_and_discards_unrelated_query_fields() {
        let q = Query::parse(&"/alerts?tab=new&kind=median&item=5057&market=Aether&hq=1&price=234&cooldown=900&status=created&edit=2&discord=1&find=foo&lang=ko".parse().unwrap());
        let target = Query::parse(&login_path(&q).parse().unwrap());
        assert_eq!(target.0.len(), 1);
        let next = target.get("next");
        assert!(next.starts_with("/alerts?"));
        let restored = Query::parse(&next.parse().unwrap());
        assert_eq!(restored.0.len(), 8);
        for key in [
            "tab", "kind", "item", "market", "hq", "price", "cooldown", "lang",
        ] {
            assert_eq!(restored.get(key), q.get(key));
        }
        assert!(requires_account(&restored).is_some());
        assert!(requires_account(&Query::default()).is_none());
    }
}
