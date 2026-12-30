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
fn job_in(locale: Locale, data: &'static xiv_gen::Data, leve: &Leve) -> &'static str {
    let key = ClassJobCategoryId(leve.class_job_category);
    data.class_job_categorys
        .get(&key)
        .map(|c| c.name.as_str())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            xiv_gen_db::data()
                .class_job_categorys
                .get(&key)
                .map(|c| c.name.as_str())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| {
            if locale == Locale::en {
                "Unknown job"
            } else {
                td_string!(locale, unknown)
            }
        })
}

use ::topcoat::{
    context::Cx,
    view::{View, component, view},
};

#[component]
async fn npc_locations(
    cx: &Cx,
    locale: Locale,
    data: &'static xiv_gen::Data,
    npc: ENpcResidentId,
    exchange: Option<(&'static xiv_gen::Data, ItemId)>,
    q: &Query,
) -> ::topcoat::Result<impl View> {
    let en = xiv_gen_db::data();
    let name = data
        .e_npc_residents
        .get(&npc)
        .map(|r| r.singular.as_str())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            en.e_npc_residents
                .get(&npc)
                .map(|r| r.singular.as_str())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("NPC");
    let places = data
        .npc_placements
        .get(&npc)
        .filter(|p| !p.is_empty())
        .or_else(|| en.npc_placements.get(&npc))
        .map(Vec::as_slice)
        .unwrap_or_default();
    Ok(view! {
        <div class="tc-reward-npc">
            <a data-topcoat-link="intent" href=(q.nav(format!("/npc/{}#tc-locations",npc.0)))>(name)" →"</a>
            if let Some((catalog, current)) = exchange {
                let count = ultros_app::game_sources::other_catalog_item_count(catalog, npc, current);
                <p class="tc-dim">(td_string!(locale, npc_other_catalog_items, count = count))</p>
            }
            if places.is_empty() {
                <p class="tc-dim">(td_string!(locale, npc_location_unknown))</p>
            } else {
                npc_maps(locale:locale,data:data,places:places,name:name)
            }
        </div>
    })
}

#[component]
pub(super) async fn reward_sections(
    cx: &Cx,
    locale: Locale,
    data: &'static xiv_gen::Data,
    id: i32,
    market: &str,
    q: &Query,
) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let en = xiv_gen_db::data();
    let shops = exchanges(id);
    let quests = leves(id);
    let trades = q.page_for("exchange-page", shops.len(), PER_PAGE);
    let rewards = q.page_for("leve-page", quests.len(), PER_PAGE);
    let link = |key: &str, page: usize, anchor: &str| {
        format!("{}#{anchor}", q.url(&[(key, &page.to_string())]))
    };
    let name = i18n::item_name_in(data, id);
    let target = Query::default().url(&[
        ("world", market),
        ("show", "all"),
        ("field", "item"),
        ("op", "eq"),
        ("bound", name),
    ]);
    let page_word = td_string!(locale, search_result_type_page);
    let prev_label = if is_en { "← Previous" } else { "←" };
    let next_label = if is_en { "Next →" } else { "→" };
    let compare_cta = format!("{} →", td_string!(locale, item_compare_action));
    let exchanges_heading = td_string!(locale, npc_exchanges_title);
    let leves_heading = if is_en {
        "Levequest rewards"
    } else {
        td_string!(locale, related_levequest_rewards_title)
    };
    let lvl_prefix = if is_en {
        "Lv. ".to_owned()
    } else {
        format!("{} ", td_string!(locale, related_leve_lvl_prefix))
    };
    let quest_giver_unknown = if is_en {
        "Quest giver unknown"
    } else {
        td_string!(locale, npc_quest_giver_unknown)
    };
    Ok(view! {
        if !shops.is_empty(){
            <section id="exchange-sources">
                <h2>(exchanges_heading)" · "(shops.len())</h2>
                <div class="tc-rewards">
                    for trade in shops.iter().skip((trades-1)*PER_PAGE).take(PER_PAGE) {
                        // Count against the pack that supplied the shop, even
                        // if a regional pack hasn't added its vendors yet.
                        let (catalog, vendors) = data
                            .special_shop_npcs
                            .get(&trade.shop.key_id)
                            .filter(|v| !v.is_empty())
                            .map(|v| (data, v.as_slice()))
                            .unwrap_or_else(|| {
                                let vendors = en.special_shop_npcs.get(&trade.shop.key_id);
                                (en, vendors.map(Vec::as_slice).unwrap_or_default())
                            });
                        let shop_name = data
                            .special_shops
                            .get(&trade.shop.key_id)
                            .map(|s| s.name.as_str())
                            .filter(|s| !s.is_empty())
                            .or_else(|| (!trade.shop.name.is_empty()).then_some(trade.shop.name.as_str()))
                            .unwrap_or_else(|| if is_en { "Exchange shop" } else { td_string!(locale, npc_shop_unnamed) });
                        let vendor_summary = if is_en {
                            format!("View {}{}", vendors.len(), if vendors.len() == 1 { " vendor" } else { " vendors" })
                        } else {
                            format!("{} · {}", td_string!(locale, item_explorer_vendor), vendors.len())
                        };
                        <article>
                            <div class="tc-reward-title">
                                <h3>(shop_name)</h3>
                                <span>"× "(i18n::gil_in(locale, trade.quantity))</span>
                            </div>
                            for &(cost,n) in &trade.cost{
                                <div class="tc-cost-item">
                                    <a data-topcoat-link="intent" href=(q.nav(format!("/item/{market}/{}",cost.0)))>
                                        <img alt="" src=(icon(cost.0)) width="24" height="24" loading="lazy">
                                        (i18n::gil_in(locale, n))" × "(i18n::item_name_in(data, cost.0))
                                    </a>
                                    if exchange::is_currency(cost.0){
                                        <a data-topcoat-link="intent" href=(q.nav(format!("/currency-exchange/{}{target}",cost.0)))>(&compare_cta)</a>
                                    }
                                </div>
                            }
                            if !vendors.is_empty(){
                                <details class="tc-issuers">
                                    <summary>(vendor_summary)</summary>
                                    for &npc in vendors {
                                        npc_locations(locale:locale,data:data,npc:npc,exchange:Some((catalog, ItemId(id))),q:q)
                                    }
                                </details>
                            }
                        </article>
                    }
                </div>
                if shops.len()>PER_PAGE{
                    <nav class="tc-pager" aria-label=(exchanges_heading)>
                        if trades>1{<a data-topcoat-link="intent" href=(link("exchange-page",trades-1,"exchange-sources"))>(prev_label)</a>}
                        if is_en {
                            <span>"Page "(trades)" of "(shops.len().div_ceil(PER_PAGE))</span>
                        } else {
                            <span>(page_word)" "(trades)" / "(shops.len().div_ceil(PER_PAGE))</span>
                        }
                        if trades*PER_PAGE<shops.len(){<a data-topcoat-link="intent" href=(link("exchange-page",trades+1,"exchange-sources"))>(next_label)</a>}
                    </nav>
                }
            </section>
        }
        if !quests.is_empty(){
            <section id="leve-sources">
                <h2>(leves_heading)" · "(quests.len())</h2>
                <p class="tc-dim">"Possible rewards vary. Check the offer before accepting."</p>
                <div class="tc-rewards">
                    for &leve in quests.iter().skip((rewards-1)*PER_PAGE).take(PER_PAGE) {
                        let issuers = data
                            .leve_issuers
                            .get(&leve.key_id)
                            .filter(|v| !v.is_empty())
                            .or_else(|| en.leve_issuers.get(&leve.key_id))
                            .map(Vec::as_slice)
                            .unwrap_or_default();
                        let leve_name = data
                            .leves
                            .get(&leve.key_id)
                            .map(|l| l.name.as_str())
                            .filter(|s| !s.is_empty())
                            .unwrap_or(&leve.name);
                        let issuer_summary = if is_en {
                            if issuers.len() == 1 { "Quest giver" } else { "Quest givers" }
                        } else {
                            td_string!(locale, npc_quest_giver)
                        };
                        <article>
                            <div class="tc-reward-title">
                                <h3>(leve_name)</h3>
                                <span>(&lvl_prefix)(leve.class_job_level)</span>
                            </div>
                            <div class="tc-dim">(job_in(locale, data, leve))</div>
                            if issuers.is_empty(){<span class="tc-dim">(quest_giver_unknown)</span>}
                            else{
                                <details class="tc-issuers">
                                    <summary>(issuer_summary)</summary>
                                    for &npc in issuers {npc_locations(locale:locale,data:data,npc:npc,exchange:None,q:q)}
                                </details>
                            }
                        </article>
                    }
                </div>
                if quests.len()>PER_PAGE{
                    <nav class="tc-pager" aria-label=(leves_heading)>
                        if rewards>1{<a data-topcoat-link="intent" href=(link("leve-page",rewards-1,"leve-sources"))>(prev_label)</a>}
                        if is_en {
                            <span>"Page "(rewards)" of "(quests.len().div_ceil(PER_PAGE))</span>
                        } else {
                            <span>(page_word)" "(rewards)" / "(quests.len().div_ceil(PER_PAGE))</span>
                        }
                        if rewards*PER_PAGE<quests.len(){<a data-topcoat-link="intent" href=(link("leve-page",rewards+1,"leve-sources"))>(next_label)</a>}
                    </nav>
                }
            </section>
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::topcoat::view::ViewExt;

    #[tokio::test]
    async fn exchange_vendors_show_the_localized_other_item_count_but_issuers_do_not() {
        let cx = &Cx::new();
        let q = &Query::default();
        let npc = ENpcResidentId(1001617);
        for locale in [Locale::en, Locale::ja] {
            let data = i18n::data_for_locale(locale);
            let count =
                ultros_app::game_sources::other_catalog_item_count(data, npc, ItemId(39595));
            assert!(count > 100);
            let label: &str = &td_string!(locale, npc_other_catalog_items, count = count);
            let html = view! {
                reward_sections(locale:locale,data:data,id:39595,market:"Gilgamesh",q:q)
            }
            .single()
            .await
            .unwrap()
            .render(cx);
            let vendor = html
                .split_once(r#"href="/npc/1001617#tc-locations""#)
                .expect("scrip exchange vendor")
                .1
                .split("</div>")
                .next()
                .unwrap();
            assert!(vendor.contains(label), "{vendor}");

            let issuer = view! {
                npc_locations(locale:locale,data:data,npc:npc,exchange:None,q:q)
            }
            .single()
            .await
            .unwrap()
            .render(cx);
            assert!(!issuer.contains(label), "{issuer}");
        }
    }
}
