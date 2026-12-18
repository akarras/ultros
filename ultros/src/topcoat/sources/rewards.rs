//! Reuse the immutable game pack. Neither reverse index is built on the
//! listing or history path, and only one page of offers goes into the HTML.
use super::*;
use std::collections::BTreeSet;
use xiv_gen::{
    ClassJobCategoryId, ENpcResidentId, Leve, LeveRewardItemGroupId, LeveRewardItemId, SpecialShop,
};

pub(super) struct Exchange {
    pub shop: &'static SpecialShop,
    pub quantity: u32,
    pub cost: Vec<(ItemId, u32)>,
}

static TRADES: LazyLock<HashMap<i32, Vec<Exchange>>> = LazyLock::new(|| {
    let data = xiv_gen_db::data();
    let mut rows = HashMap::<i32, Vec<Exchange>>::new();
    for shop in data.special_shops.values() {
        for trade in shop.entries().filter(|t| !t.cost.is_empty()) {
            for (item, quantity) in trade.receive {
                if quantity == 0 {
                    continue;
                }
                rows.entry(item.0).or_default().push(Exchange {
                    shop,
                    quantity,
                    cost: trade.cost.clone(),
                });
            }
        }
    }
    for offers in rows.values_mut() {
        offers.sort_by_key(|row| row.shop.key_id.0);
    }
    rows
});

static LEVES: LazyLock<HashMap<i32, Vec<&'static Leve>>> = LazyLock::new(|| {
    let data = xiv_gen_db::data();
    let mut rows = HashMap::<i32, Vec<_>>::new();
    for leve in data.leves.values() {
        let Some(reward) = data
            .leve_reward_items
            .get(&LeveRewardItemId(leve.leve_reward_item))
        else {
            continue;
        };
        // Several reward tiers can include the same item. Count the leve once.
        let ids = reward
            .leve_reward_item_group
            .iter()
            .filter_map(|&id| {
                data.leve_reward_item_groups
                    .get(&LeveRewardItemGroupId(i32::from(id)))
            })
            .flat_map(|group| group.item)
            .filter(|&id| id != 0)
            .collect::<BTreeSet<_>>();
        for id in ids {
            rows.entry(i32::from(id)).or_default().push(leve);
        }
    }
    for leves in rows.values_mut() {
        leves.sort_by_key(|leve| (leve.class_job_level, leve.key_id.0));
    }
    rows
});

pub(super) fn exchanges(id: i32) -> &'static [Exchange] {
    TRADES.get(&id).map(Vec::as_slice).unwrap_or_default()
}
pub(super) fn leves(id: i32) -> &'static [&'static Leve] {
    LEVES.get(&id).map(Vec::as_slice).unwrap_or_default()
}
fn job(leve: &Leve) -> &'static str {
    xiv_gen_db::data()
        .class_job_categorys
        .get(&ClassJobCategoryId(leve.class_job_category))
        .map(|c| c.name.as_str())
        .unwrap_or("Unknown job")
}

use ::topcoat::{
    context::Cx,
    view::{View, component, view},
};

#[component]
async fn npc_locations(cx: &Cx, npc: ENpcResidentId) -> ::topcoat::Result<impl View> {
    let data = xiv_gen_db::data();
    let name = data
        .e_npc_residents
        .get(&npc)
        .map(|r| r.singular.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("NPC");
    let places = data
        .npc_placements
        .get(&npc)
        .map(Vec::as_slice)
        .unwrap_or_default();
    Ok(view! {
        <div class="tc-reward-npc">
            <a data-topcoat-link="intent" href=(format!("/npc/{}#tc-locations",npc.0))>(name)" →"</a>
            for place in places{
                if let Some(coords)=pin(data,place) {
                    <details class="tc-map">
                        <summary>(location(data,place))<span>"Map"</span></summary>
                        map_view(place:place,coords:coords,name:name)
                    </details>
                } else {
                    <div class="tc-dim">(location(data,place))</div>
                }
            }
        </div>
    })
}

#[component]
pub(super) async fn reward_sections(
    cx: &Cx,
    id: i32,
    market: &str,
    q: &Query,
) -> ::topcoat::Result<impl View> {
    let data = xiv_gen_db::data();
    let shops = exchanges(id);
    let quests = leves(id);
    let trades = q.page_for("exchange-page", shops.len(), PER_PAGE);
    let rewards = q.page_for("leve-page", quests.len(), PER_PAGE);
    let link = |key: &str, page: usize, anchor: &str| {
        format!("{}#{anchor}", q.url(&[(key, &page.to_string())]))
    };
    let name = item_name(id);
    let target = Query::default().url(&[
        ("world", market),
        ("show", "all"),
        ("field", "item"),
        ("op", "eq"),
        ("bound", name),
    ]);
    Ok(view! {
        if !shops.is_empty(){
            <section id="exchange-sources">
                <h2>"Exchanges · "(shops.len())</h2>
                <div class="tc-rewards">
                    for trade in shops.iter().skip((trades-1)*PER_PAGE).take(PER_PAGE) {
                        let vendors=data.special_shop_npcs.get(&trade.shop.key_id).map(Vec::as_slice).unwrap_or_default();
                        <article>
                            <div class="tc-reward-title">
                                <h3>(if trade.shop.name.is_empty(){"Exchange shop"}else{trade.shop.name.as_str()})</h3>
                                <span>"× "(gil(trade.quantity))</span>
                            </div>
                            for &(cost,n) in &trade.cost{
                                <div class="tc-cost-item">
                                    <a data-topcoat-link="intent" href=(format!("/item/{market}/{}",cost.0))>
                                        <img alt="" src=(icon(cost.0)) width="24" height="24" loading="lazy">
                                        (gil(n))" × "(item_name(cost.0))
                                    </a>
                                    if exchange::is_currency(cost.0){
                                        <a data-topcoat-link="intent" href=(format!("/currency-exchange/{}{target}",cost.0))>"Compare →"</a>
                                    }
                                </div>
                            }
                            if !vendors.is_empty(){
                                <details class="tc-issuers">
                                    <summary>"View "(vendors.len())(if vendors.len()==1{" vendor"}else{" vendors"})</summary>
                                    for &npc in vendors {npc_locations(npc:npc)}
                                </details>
                            }
                        </article>
                    }
                </div>
                if shops.len()>PER_PAGE{
                    <nav class="tc-pager" aria-label="Exchange sources">
                        if trades>1{<a data-topcoat-link="intent" href=(link("exchange-page",trades-1,"exchange-sources"))>"← Previous"</a>}
                        <span>"Page "(trades)" of "(shops.len().div_ceil(PER_PAGE))</span>
                        if trades*PER_PAGE<shops.len(){<a data-topcoat-link="intent" href=(link("exchange-page",trades+1,"exchange-sources"))>"Next →"</a>}
                    </nav>
                }
            </section>
        }
        if !quests.is_empty(){
            <section id="leve-sources">
                <h2>"Levequest rewards · "(quests.len())</h2>
                <p class="tc-dim">"Possible rewards vary. Check the offer before accepting."</p>
                <div class="tc-rewards">
                    for &leve in quests.iter().skip((rewards-1)*PER_PAGE).take(PER_PAGE) {
                        let issuers=data.leve_issuers.get(&leve.key_id).map(Vec::as_slice).unwrap_or_default();
                        <article>
                            <div class="tc-reward-title">
                                <h3>(&leve.name)</h3>
                                <span>"Lv. "(leve.class_job_level)</span>
                            </div>
                            <div class="tc-dim">(job(leve))</div>
                            if issuers.is_empty(){<span class="tc-dim">"Quest giver unknown"</span>}
                            else{
                                <details class="tc-issuers">
                                    <summary>(if issuers.len()==1{"Quest giver"}else{"Quest givers"})</summary>
                                    for &npc in issuers {npc_locations(npc:npc)}
                                </details>
                            }
                        </article>
                    }
                </div>
                if quests.len()>PER_PAGE{
                    <nav class="tc-pager" aria-label="Levequest rewards">
                        if rewards>1{<a data-topcoat-link="intent" href=(link("leve-page",rewards-1,"leve-sources"))>"← Previous"</a>}
                        <span>"Page "(rewards)" of "(quests.len().div_ceil(PER_PAGE))</span>
                        if rewards*PER_PAGE<quests.len(){<a data-topcoat-link="intent" href=(link("leve-page",rewards+1,"leve-sources"))>"Next →"</a>}
                    </nav>
                }
            </section>
        }
    })
}
