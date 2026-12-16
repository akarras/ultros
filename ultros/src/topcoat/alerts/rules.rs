use super::*;
use ultros_api_types::list::ListWithPermission;

const KINDS: [(&str, &str); 7] = [
    ("price", "Price threshold"),
    ("median", "Below median"),
    ("stock", "Back in stock"),
    ("list", "List targets"),
    ("update", "List changes"),
    ("undercut", "Undercuts"),
    ("sale", "Retainer sales"),
];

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
            path: if market.is_empty() {
                format!("/item/{item_id}")
            } else {
                format!("/item/{market}/{item_id}")
            },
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
            check: format!("Margin · {margin_percent}%"),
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

fn duration(seconds: i32) -> String {
    if seconds % 3600 == 0 {
        format!("{}h", seconds / 3600)
    } else if seconds % 60 == 0 {
        format!("{}m", seconds / 60)
    } else {
        format!("{seconds}s")
    }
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
                    <span>(&endpoint.name) if endpoint.disabled_reason.is_some(){" · Disabled"}</span>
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
    let active = rules.iter().filter(|row| row.enabled).count();
    let rows = rules
        .iter()
        .map(|rule| (rule, describe(site, &rule.trigger, lists)))
        .collect::<Vec<_>>();
    Ok(view! {
        <section id="tc-rules">
            <div class="tc-title">
                <h2>(active)" active · "(rules.len()-active)" paused"</h2>
                if rules.len()>1{<label class="tc-rule-filter" hidden="hidden">"Filter rules"<input type="search" placeholder="Item, market, list…"></label>}
            </div>
            if rules.is_empty(){<p class="tc-note">"No account rules yet. "<a href="/alerts?tab=new">"Add a price, list or retainer alert"</a></p>}
            <ul class="tc-roster tc-notifications">
                for (rule,summary) in rows{
                    <li id=(format!("rule-{}",rule.id)) data-rule=(rule.id)>
                        if let Some(id)=summary.item{<img width="32" height="32" loading="lazy" alt="" src=(icon(id))>}
                        <div>
                            <a href=(&summary.path)><strong>(&summary.title)</strong></a>
                            <p>(&summary.check) if let Some(price)=summary.price{" "<span class="tc-gil">(gil(price))</span>}</p>
                            <small>(&summary.market)" · Cooldown "(duration(rule.cooldown_seconds))</small>
                        </div>
                        <div>
                            if !rule.enabled{<strong class="tc-dim">"Paused"</strong>}
                            else if rule.endpoint_ids.is_empty(){<strong class="tc-loss">"No destinations"</strong>}
                            else{<strong class="tc-gain">"Active"</strong>}
                            <small>(targets.iter().filter(|e|rule.endpoint_ids.contains(&e.id)).map(|e|e.name.as_str()).collect::<Vec<_>>().join(", "))</small>
                            if let Some(at)=rule.last_fired_at{<small>(at.format("Last sent %b %e, %H:%M UTC").to_string())</small>}
                        </div>
                        <div class="tc-controls">
                            <form method="post" action=(ACTION)>
                                <input type="hidden" name="viewer" value=(viewer)>
                                <input type="hidden" name="id" value=(rule.id)>
                                <button class="tc-secondary" name="action" value=(if rule.enabled{"pause"}else{"resume"})>(if rule.enabled{"Pause"}else{"Resume"})</button>
                            </form>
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
                        if edit==Some(rule.id){
                            <form class="tc-controls tc-rule-form" method="post" action=(ACTION)>
                                <input type="hidden" name="viewer" value=(viewer)>
                                <input type="hidden" name="id" value=(rule.id)>
                                if let Some(price)=summary.price{
                                    <label>"Unit price · gil"<input type="number" name="price" min="1" max="2147483647" value=(price) required="required"></label>
                                }
                                <label>"Cooldown · seconds"<input type="number" name="cooldown" min="60" max="86400" value=(rule.cooldown_seconds) required="required"></label>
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
    let item_id = q
        .get("item")
        .parse::<i32>()
        .ok()
        .filter(|id| xiv_gen_db::data().items.contains_key(&xiv_gen::ItemId(*id)));
    let item_kind = matches!(kind, "price" | "stock" | "median");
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
            if !guest{
                <nav aria-label="Alert type" class="tc-alert-kinds">
                    for (key,label) in KINDS{
                        <a href=(q.url(&[("kind",key),("find",""),("status","")])) aria-current=((kind==key).to_string())>(label)</a>
                    }
                </nav>
            }
            if item_kind{
                <form class="tc-controls" id="tc-alert-search" method="get">
                    <input type="hidden" name="tab" value="new">
                    <input type="hidden" name="kind" value=(kind)>
                    <input type="hidden" name="market" value=(&market)>
                    <label>"Find item"<input type="search" value=(search) name="find" placeholder="Item name" required="required" maxlength="100"></label>
                    <button>"Search"</button>
                </form>
                if !search.is_empty(){
                    <div class="tc-access-tags">
                        for id in &matches{
                            <a href=(q.url(&[("item",&id.to_string()),("find","")]))>(item_name(*id))</a>
                        }
                    </div>
                    if matches.is_empty(){<p>"No matching items."</p>}
                }
            }
            if matches!(kind,"list"|"update")&&lists.is_empty(){<p><a href="/list">"Create an account list"</a>" before adding a list alert."</p>}
            if ready{
                <form class="tc-controls tc-rule-form" method="post" action=(ACTION) id="tc-new-rule" data-guest=(guest.to_string())>
                    <input type="hidden" name="viewer" value=(viewer)>
                    <input type="hidden" name="kind" value=(kind)>
                    if item_kind{
                        if let Some(id)=item_id{
                            <h2><img src=(icon(id)) width="32" height="32" alt=""><a href=(format!("/item/{id}"))>(item_name(id))</a></h2>
                            <input type="hidden" name="item" value=(id)>
                            <label>"Market"<select name="market" required="required">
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
                                <label>"At or below · gil per unit"<input type="number" name="price" min="1" max="2147483647" value=(goal.map(|n|n.to_string()).unwrap_or_default()) required="required"></label>
                            }else if kind=="median"{
                                <label>"Below 30-day median · %"<input type="number" min="5" max="90" name="percent" value="20" required="required"></label>
                            }
                            if xiv_gen_db::data().items.get(&xiv_gen::ItemId(id)).is_some_and(|it|it.can_be_hq){
                                <label class="tc-alert-check"><input type="checkbox" name="hq" value="1" checked=(q.get("hq")=="1")>"HQ only"</label>
                            }
                        }
                    }else if matches!(kind,"list"|"update"){
                        <label>"Shopping list"<select name="list" required="required">
                            for entry in lists{<option value=(entry.list.id) selected=(selected_list==Some(entry.list.id))>(&entry.list.name)</option>}
                        </select></label>
                    }else if kind=="undercut"{
                        <label>"Undercut margin · %"<input type="number" name="percent" min="0" max="200" required="required" value="0"></label>
                    }
                    <label>"Cooldown"<select name="cooldown">
                        for (value,label) in [(60,"1 minute"),(300,"5 minutes"),(900,"15 minutes"),(1800,"30 minutes"),(3600,"1 hour"),(14400,"4 hours"),(43200,"12 hours"),(86400,"24 hours")]{
                            <option value=(value) selected=(value==3600)>(label)</option>
                        }
                    </select></label>
                    <p>(match kind{
                        "stock"=>"Notify me when a listing appears after at least 10 minutes without stock.",
                        "median"=>"Compare listings with the median for the same quality. Requires enough recent sales.",
                        "list"=>"Follow target prices on every item in this list, including items added later.",
                        "update"=>"Notify me when the list or its items change.",
                        "undercut"=>"Watch tracked retainers. A margin of 0% reports any undercut.",
                        "sale"=>"Notify me when a removed listing matches a sale for a tracked retainer.",
                        _=>"A matching listing can trigger this alert once per cooldown.",
                    })</p>
                    if !guest{destinations(targets:targets,selected:None)}
                    <button name="action" value="create" disabled=(guest)>(if guest{"Save in this browser"}else{"Create alert"})</button>
                    <a href="/alerts?tab=rules">"Cancel"</a>
                </form>
            }
        </section>
    })
}
