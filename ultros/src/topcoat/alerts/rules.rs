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
    let next = format!("/alerts{}", draft.url(&[("tab", "new")]));
    format!("/login{}", Query::default().url(&[("next", &next)]))
}

pub(super) fn requires_account(q: &Query) -> Option<&'static str> {
    KINDS
        .iter()
        .find_map(|(kind, label)| (*kind != "price" && *kind == q.get("kind")).then_some(*label))
}

fn destination_name(endpoint: &Endpoint) -> &str {
    if matches!(endpoint.method, EndpointMethod::InApp {}) {
        "Ultros inbox"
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
    let market_rule = |item_id, selector, hq_only: bool, condition: String, price| {
        let market = site
            .state
            .world_helper
            .lookup_selector(selector)
            .map(|w| w.get_name().to_owned())
            .unwrap_or_default();
        Summary {
            title: item_name(item_id).to_owned(),
            check: condition,
            price,
            item: Some(item_id),
            path: item_path(item_id, &market, hq_only),
            market: format!(
                "{market} · {}",
                if hq_only { "HQ only" } else { "Any quality" }
            ),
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
            "At or below".into(),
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
            format!("{percent_below}% below the 30-day median"),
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
            "Back in stock".into(),
            None,
        ),
        AlertTrigger::ListItemThreshold { list_id } | AlertTrigger::ListUpdate { list_id } => {
            Summary {
                title: lists
                    .iter()
                    .find(|row| row.list.id == list_id)
                    .map(|row| row.list.name.clone())
                    .unwrap_or_else(|| format!("List #{list_id}")),
                check: if matches!(trigger, AlertTrigger::ListUpdate { .. }) {
                    "List changes"
                } else {
                    "Target prices"
                }
                .into(),
                path: format!("/list/{list_id}"),
                market: "Shopping list".into(),
                price: None,
                item: None,
            }
        }
        AlertTrigger::RetainerUndercut { margin_percent } => Summary {
            title: "Retainer undercuts".into(),
            check: match margin_percent {
                0 => "Any undercut".to_owned(),
                margin => format!("Undercut by more than {margin}%"),
            },
            market: "My retainers".into(),
            path: "/retainers/undercuts".into(),
            price: None,
            item: None,
        },
        AlertTrigger::RetainerSold {} => Summary {
            title: "Retainer sales".into(),
            check: "Sale detected".into(),
            market: "My retainers".into(),
            path: "/retainers/listings".into(),
            price: None,
            item: None,
        },
    }
}

/// How often a rule may speak up, rather than how long it then keeps quiet.
fn pace(seconds: i32) -> String {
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

#[component]
async fn destinations(
    cx: &Cx,
    targets: &[Endpoint],
    selected: Option<&[i32]>,
) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <fieldset class="tc-choose-destinations">
            <legend>"Send to"</legend>
            for endpoint in targets{
                <label>
                    <input type="checkbox" name="endpoint" value=(endpoint.id)
                        checked=(selected.map(|rows|rows.contains(&endpoint.id)).unwrap_or_else(||matches!(endpoint.method,EndpointMethod::InApp{})))>
                    <span>(destination_name(endpoint)) if endpoint.disabled_reason.is_some(){" · Disabled"}</span>
                </label>
            }
            <a href="/alerts?tab=destinations">"Manage destinations"</a>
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
    Ok(view! {
        <section id="tc-rules">
            <div class="tc-title">
                <h2>(enabled)" on" if rules.len()>enabled{" · "(rules.len()-enabled)" paused"}</h2>
                if rules.len()>1{<label class="tc-rule-filter" hidden="hidden">"Filter rules"<input type="search" placeholder="Item, market, list…"></label>}
            </div>
            if rules.is_empty(){
                (blank(
                    "BsBell",
                    "Let the price come to you",
                    "Pick an item and a price, or hear about sales, undercuts and list changes.",
                    "/alerts?tab=new",
                    "Create an alert",
                ))
            }
            <ul class="tc-roster tc-notifications">
                for (rule,summary,selected) in rows{
                    <li id=(format!("rule-{}",rule.id)) data-rule=(rule.id)>
                        if let Some(id)=summary.item{<img width="36" height="36" loading="lazy" alt="" src=(icon(id))>}
                        else{<span class="tc-initial" aria-hidden="true">(community::initial(&summary.title))</span>}
                        <div>
                            <strong><a href=(&summary.path)>(&summary.title)</a></strong>
                            <p>(&summary.check) if let Some(price)=summary.price{" "<span class="tc-gil">(gil(price))</span>}</p>
                            <small>(&summary.market)" · "(pace(rule.cooldown_seconds))
                                if !selected.is_empty(){" · to "(selected.iter().map(|ep|destination_name(ep)).collect::<Vec<_>>().join(", "))}
                            </small>
                            if let Some(at)=rule.last_fired_at{<small>"Last alert "(moment(at.to_utc()))</small>}
                            if rule.enabled{
                                if selected.is_empty(){<small class="tc-loss">"Nowhere to send it. Edit this rule to choose a destination."</small>}
                                else if selected.iter().all(|ep|ep.disabled_reason.is_some()){<small class="tc-loss">"Delivery is off for every destination."</small>}
                                else if selected.iter().any(|ep|ep.disabled_reason.is_some()){<small class="tc-loss">"One destination stopped working."</small>}
                            }
                        </div>
                        <div class="tc-controls">
                            <form method="post" action=(ACTION)>
                                <input type="hidden" name="viewer" value=(viewer)>
                                <input type="hidden" name="id" value=(rule.id)>
                                <button class="tc-switch" role="switch" aria-checked=(rule.enabled.to_string()) aria-label=(format!("{}, {}",summary.title,summary.check)) name="action" value=(if rule.enabled{"pause"}else{"resume"})>(if rule.enabled{"On"}else{"Paused"})</button>
                            </form>
                            <details class="tc-menu" name="row-menu">
                                <summary aria-label=(format!("More for {}",summary.title))></summary>
                                <div>
                                    <a href=(format!("?tab=rules&edit={}#rule-{}",rule.id,rule.id))>"Edit"</a>
                                    <details>
                                        <summary>"Delete"</summary>
                                        <form method="post" action=(ACTION)>
                                            <input type="hidden" name="viewer" value=(viewer)>
                                            <input type="hidden" name="id" value=(rule.id)>
                                            <button name="action" value="delete" class="tc-revoke">"Confirm deletion"</button>
                                        </form>
                                    </details>
                                </div>
                            </details>
                        </div>
                        if edit==Some(rule.id){
                            <form class="tc-controls tc-rule-form" method="post" action=(ACTION)>
                                <input type="hidden" name="viewer" value=(viewer)>
                                <input type="hidden" name="id" value=(rule.id)>
                                if let Some(price)=summary.price{
                                    <label>"Unit price · gil"<input type="number" name="price" min="1" max="2147483647" value=(price) required="required"></label>
                                }
                                <label>"Wait between alerts · seconds"<input type="number" name="cooldown" min="60" max="86400" value=(rule.cooldown_seconds) required="required"></label>
                                destinations(targets:targets,selected:Some(&rule.endpoint_ids[..]))
                                <button name="action" value="update">"Save changes"</button>
                                <a href="?tab=rules">"Cancel"</a>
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
) -> ::topcoat::Result<impl View> {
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
    let selected_list = q.get("list").parse::<i32>().ok();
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
        site.state
            .search_service
            .search(search)
            .into_iter()
            .filter_map(|hit| hit.url.strip_prefix("/item/")?.parse::<i32>().ok())
            .take(12)
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let worlds = site.state.world_helper.world_data();
    let ready = (!item_kind || item_id.is_some())
        && (!matches!(kind, "list" | "update") || !lists.is_empty());
    Ok(view! {
        <section id="tc-create-alert" class="tc-preference">
            if let Some(id)=chosen{
                <div class="tc-alert-item">
                    <h2><img src=(icon(id)) width="32" height="32" alt="">
                        <a id="tc-alert-item" href=(item_path(id,&market,hq))>(item_name(id))</a>
                    </h2>
                    <a id="tc-alert-change" href=(q.url(&[("item",""),("find",""),("price",""),("status","")]))>"Change item"</a>
                </div>
            }
            if !guest{
                <nav aria-label="Alert type" class="tc-alert-kinds" data-item=(chosen.is_some().to_string())>
                    for (key,label) in KINDS{
                        if chosen.is_none() || matches!(key,"price"|"stock"|"median"){
                            <a href=(q.url(&[("kind",key),("find",""),("status","")])) aria-current=((kind==key).to_string())>(label)</a>
                        }
                    }
                </nav>
            }
            if item_kind && chosen.is_none(){
                <form class="tc-controls" id="tc-alert-search" method="get">
                    <input type="hidden" name="tab" value="new">
                    <input type="hidden" name="kind" value=(kind)>
                    <input type="hidden" name="market" value=(&market)>
                    if q.get("hq")=="1"{<input type="hidden" name="hq" value="1">}
                    if interval!=3600{<input type="hidden" name="cooldown" value=(interval)>}
                    <label>"Find item"<input type="search" value=(search) name="find" placeholder="Item name" required="required" maxlength="100"></label>
                    <button>"Search"</button>
                </form>
                if !search.is_empty(){
                    <div class="tc-access-tags">
                        for id in &matches{
                            <a href=(q.url(&[("item",&id.to_string()),("find","")]))><img alt="" width="24" height="24" src=(icon(*id))>(item_name(*id))</a>
                        }
                    </div>
                    if matches.is_empty(){<p role="status">"No matching items. Try part of the item name."</p>}
                }
            }
            if matches!(kind,"list"|"update")&&lists.is_empty(){<p><a href="/list">"Create an account list"</a>" before adding a list alert."</p>}
            if ready{
                <form class="tc-controls tc-rule-form" method="post" action=(ACTION) id="tc-new-rule" data-guest=(guest.to_string()) data-item=(chosen.is_some().to_string())>
                    <input type="hidden" name="viewer" value=(viewer)>
                    <input type="hidden" name="kind" value=(kind)>
                    if item_kind{
                        if let Some(id)=item_id{
                            <input type="hidden" name="item" value=(id)>
                            <label>"Market"<select name="market" data-place="true" required="required">
                                for region in &worlds.regions{
                                    <option value=(&region.name) data-scope=(format!("Region:{}",region.id)) selected=(region.name==market)>(&region.name)" · Region"</option>
                                    for dc in &region.datacenters{
                                        <option value=(&dc.name) data-scope=(format!("Datacenter:{}",dc.id)) selected=(dc.name==market)>(&dc.name)" · DC"</option>
                                        for w in &dc.worlds{
                                            <option value=(&w.name) data-scope=(format!("World:{}",w.id)) selected=(w.name==market)>(&w.name)</option>
                                        }
                                    }
                                }
                            </select></label>
                            if kind=="price"{
                                <label>"Max gil per unit"<input type="number" inputmode="numeric" name="price" min="1" max="2147483647" value=(goal.map(|n|n.to_string()).unwrap_or_default()) required="required"></label>
                            }else if kind=="median"{
                                <label>"% below median"<input type="number" inputmode="numeric" min=(*BELOW_MEDIAN_PERCENT_RANGE.start()) max=(*BELOW_MEDIAN_PERCENT_RANGE.end()) name="percent" value="20" required="required"></label>
                            }
                            if can_hq{
                                <label class="tc-alert-check"><input type="checkbox" name="hq" value="1" checked=(hq)>"HQ only"</label>
                            }
                        }
                    }else if matches!(kind,"list"|"update"){
                        <label>"Shopping list"<select name="list" required="required">
                            for entry in lists{<option value=(entry.list.id) selected=(selected_list==Some(entry.list.id))>(&entry.list.name)</option>}
                        </select></label>
                    }else if kind=="undercut"{
                        <label>"Undercut margin · %"<input type="number" name="percent" min="0" max="200" required="required" value="0"></label>
                    }
                    <label>"Wait between alerts"<select name="cooldown">
                        for (value,label) in INTERVALS{
                            <option value=(value) selected=(value==interval)>(label)</option>
                        }
                    </select></label>
                    <p class="tc-alert-hint">
                    if can_hq{<span class="tc-alert-any">"NQ and HQ · "</span><span class="tc-alert-hq">"HQ only · "</span>}
                    (match kind{
                        "stock"=>"A listing appears after 10 minutes or more without stock.",
                        "median"=>"30-day median per quality.",
                        "list"=>"Follow target prices on every item in this list, including items added later.",
                        "update"=>"Notify me when the list or its items change.",
                        "undercut"=>"Watch tracked retainers. A margin of 0% reports any undercut.",
                        "sale"=>"Notify me when a removed listing matches a sale for a tracked retainer.",
                        _=>"New or updated listings at this price or less.",
                    })</p>
                    if kind=="median"{
                        <output id="tc-alert-median" aria-label="Current prices in gil per unit" data-min-sales=(BELOW_MEDIAN_MIN_SAMPLES)>"Needs a reliable sales history for each quality."</output>
                        <template id="tc-median-panel">median_panel(item:chosen.unwrap_or_default())</template>
                    }
                    if !guest{destinations(targets:targets,selected:None)}
                    <div class="tc-controls tc-alert-actions">
                        <button name="action" value="create" disabled=(guest)>(if guest{"Save in this browser"}else{"Create alert"})</button>
                        <a href="/alerts?tab=rules">"Cancel"</a>
                        if !guest && chosen.is_some(){<a class="tc-alert-all" href="/alerts?tab=new">"All alert types"</a>}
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
        let q = Query::parse(&"/alerts?tab=new&kind=median&item=5057&market=Aether&hq=1&price=234&cooldown=900&status=created&edit=2&discord=1&find=foo".parse().unwrap());
        let target = Query::parse(&login_path(&q).parse().unwrap());
        assert_eq!(target.0.len(), 1);
        let next = target.get("next");
        assert!(next.starts_with("/alerts?"));
        let restored = Query::parse(&next.parse().unwrap());
        assert_eq!(restored.0.len(), 7);
        for key in ["tab", "kind", "item", "market", "hq", "price", "cooldown"] {
            assert_eq!(restored.get(key), q.get(key));
        }
        assert!(requires_account(&restored).is_some());
        assert!(requires_account(&Query::default()).is_none());
    }
}
