//! The item source panel is requested separately from the listing book.
//! Only stable game data belongs in the reverse index.
use super::*;
use crate::web::agent::recipes_by_output;
use std::{collections::HashMap, sync::LazyLock};
use ultros_app::i18n::{Locale, td_string};
use xiv_gen::{Item, ItemId, Recipe, VendorAvailability};

mod rewards;
mod stats;
use rewards::reward_sections;
pub(super) use stats::item_stats;

const PER_PAGE: usize = 16;

static USES: LazyLock<HashMap<i32, Vec<&'static Recipe>>> = LazyLock::new(|| {
    let mut index: HashMap<_, Vec<_>> = HashMap::new();
    for recipe in xiv_gen_db::data()
        .recipes
        .values()
        .filter(|r| r.item_result > 0)
    {
        for (&item, quantity) in recipe.ingredient.iter().zip(recipe.amount_ingredient) {
            if item > 0 && quantity > 0 {
                index.entry(item).or_default().push(recipe);
            }
        }
    }
    for rows in index.values_mut() {
        rows.sort_unstable_by_key(|r| r.key_id.0);
        rows.dedup_by_key(|r| r.key_id.0);
    }
    index
});

#[allow(dead_code)]
pub(super) fn access(value: VendorAvailability) -> &'static str {
    access_in(Locale::en, value)
}

pub(super) fn access_in(locale: Locale, value: VendorAvailability) -> &'static str {
    let is_en = locale == Locale::en;
    match value {
        VendorAvailability::Open => {
            if is_en {
                "Open"
            } else {
                td_string!(locale, vendor_available)
            }
        }
        VendorAvailability::Unlockable => {
            if is_en {
                "Requires unlock"
            } else {
                td_string!(locale, vendor_gate_unlockable)
            }
        }
        VendorAvailability::SeasonalShop => {
            if is_en {
                "Seasonal vendor"
            } else {
                td_string!(locale, vendor_gate_seasonal_shop)
            }
        }
        VendorAvailability::SeasonalUnlock => {
            if is_en {
                "Past event required"
            } else {
                td_string!(locale, vendor_gate_seasonal_unlock)
            }
        }
    }
}

// Some housing placements use coordinates outside the bounds of the
// published map. Show the area name instead of sending a player off-map.
pub(super) fn pin(data: &xiv_gen::Data, placement: &xiv_gen::NpcPlacement) -> Option<(f32, f32)> {
    let map = data
        .maps
        .get(&placement.map)
        .or_else(|| xiv_gen_db::data().maps.get(&placement.map))?;
    let (x, y) = (map.fraction(placement.x), map.fraction(placement.y));
    (map.size_factor > 0 && (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y))
        .then_some((x * 100., y * 100.))
}

#[allow(dead_code)]
pub(super) fn location(data: &xiv_gen::Data, placement: &xiv_gen::NpcPlacement) -> String {
    location_in(Locale::en, data, placement)
}

pub(super) fn location_in(
    locale: Locale,
    data: &xiv_gen::Data,
    placement: &xiv_gen::NpcPlacement,
) -> String {
    let has_pin = pin(data, placement).is_some();
    let format_in = |pack: &xiv_gen::Data| {
        if has_pin {
            ultros_app::placement_text(pack, placement)
        } else {
            ultros_app::game_sources::placement_label(pack, placement)
        }
    };
    let mut label = if ultros_app::game_sources::placement_label(data, placement).is_empty() {
        format_in(xiv_gen_db::data())
    } else {
        format_in(data)
    };
    if label.is_empty() {
        label.push_str(if locale == Locale::en {
            "Location unknown"
        } else {
            td_string!(locale, npc_location_unknown)
        });
    }
    if placement.festival_id != 0 {
        label.push_str(" · ");
        label.push_str(if locale == Locale::en {
            "Seasonal"
        } else {
            td_string!(locale, npc_location_seasonal)
        });
    }
    label
}

pub(super) async fn render(
    site: &Site<'_>,
    entry: &Item,
    market: &str,
    full: &str,
) -> Option<String> {
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let q = &site.query;
    let id = entry.key_id.0;
    let data = site.data;
    let en = xiv_gen_db::data();
    let recipes = recipes_by_output()
        .get(&ItemId(id))
        .map(Vec::as_slice)
        .unwrap_or_default();
    let uses = USES.get(&id).map(Vec::as_slice).unwrap_or_default();
    let vendors = {
        let localized = ultros_app::vendor_sources_in(data, id);
        if localized.is_empty() {
            ultros_app::vendor_sources_in(en, id)
        } else {
            localized
        }
    };
    let related = ultros_app::related_item_ids(en, ItemId(id));
    let uses_page = q.page_for("uses-page", uses.len(), PER_PAGE);
    let related_page = q.page_for("related-page", related.len(), PER_PAGE);
    let visible_uses: Vec<_> = uses
        .iter()
        .skip((uses_page - 1) * PER_PAGE)
        .take(PER_PAGE)
        .copied()
        .collect();
    let visible_related: Vec<_> = related
        .iter()
        .skip((related_page - 1) * PER_PAGE)
        .take(PER_PAGE)
        .copied()
        .collect();
    let price_ids: Vec<i32> = visible_uses
        .iter()
        .map(|r| r.item_result)
        .chain(visible_related.iter().map(|i| i.0))
        .collect();
    let source_prices = if !price_ids.is_empty() {
        crate::web::agent::prices_for_items(site.state, market, price_ids)
            .await
            .ok()
    } else {
        None
    };
    let cheapest_unit = |item_id: i32| -> Option<i32> {
        let map = source_prices.as_ref()?;
        map.find_matching_listings(item_id)
            .chosen(false)
            .map(|l| l.price)
            .filter(|&p| p > 0)
    };
    let vendor_count = vendors.len();
    let trade_count = rewards::exchanges(id).len();
    let leve_count = rewards::leves(id).len();
    let vendor_page = q.page_for("vendor-page", vendor_count, PER_PAGE);
    let link = |key: &str, page: usize, anchor: &str| {
        format!("{}#{anchor}", q.url(&[(key, &page.to_string())]))
    };
    let unknown_loc = if is_en {
        "Location unknown"
    } else {
        td_string!(locale, npc_location_unknown)
    };
    let rows = vendors
        .iter()
        .skip((vendor_page - 1) * PER_PAGE)
        .take(PER_PAGE)
        .map(|source| {
            let name = data
                .e_npc_residents
                .get(&source.npc.key_id)
                .map(|r| r.singular.as_str())
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    en.e_npc_residents
                        .get(&source.npc.key_id)
                        .map(|r| r.singular.as_str())
                        .filter(|s| !s.is_empty())
                })
                .or_else(|| {
                    (!source.npc.singular.is_empty()).then_some(source.npc.singular.as_str())
                })
                .unwrap_or("NPC");
            let shop_name = data
                .gil_shops
                .get(&source.shop)
                .map(|s| s.name.as_str())
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    en.gil_shops
                        .get(&source.shop)
                        .map(|s| s.name.as_str())
                        .filter(|s| !s.is_empty())
                });
            let placements = data
                .npc_placements
                .get(&source.npc.key_id)
                .filter(|p| !p.is_empty())
                .or_else(|| en.npc_placements.get(&source.npc.key_id))
                .map(Vec::as_slice)
                .unwrap_or_default();
            let (groups, mut off_map) = maps::grouped_locations(locale, data, placements);
            if placements.is_empty() {
                off_map.push(unknown_loc.to_string());
            }
            (source, name, shop_name, groups, off_map)
        })
        .collect::<Vec<_>>();
    let close_label = td_string!(locale, close);
    let page_word = td_string!(locale, search_result_type_page);
    let prev_label = if is_en { "← Previous" } else { "←" };
    let next_label = if is_en { "Next →" } else { "→" };
    let classic_link_label = if is_en {
        "All sources in classic →".to_owned()
    } else {
        format!("{} →", td_string!(locale, labs_topcoat_return))
    };
    let nav_aria = if is_en {
        "Item sources"
    } else {
        td_string!(locale, item_view_nav_sources)
    };
    use ::topcoat::{
        context::Cx,
        view::{ViewExt, view},
    };
    let cx = &Cx::new();
    let html = view! {
        <div class="tc-sources" id="sources">
            <div class="tc-title">
                <div>
                    if is_en {
                        <h2>"Sources for "(&entry.name)</h2>
                    } else {
                        <h2>(td_string!(locale, item_view_nav_sources))" · "(&entry.name)</h2>
                    }
                    <p class="tc-dim">"Stack limit "(site.gil(entry.stack_size))" · "(if is_en{"Sells for"}else{td_string!(locale, sells_for)})" "<span class="tc-gil">(site.gil(entry.price_low))</span></p>
                </div>
                <a href=(format!("{full}#sources"))>(classic_link_label)</a>
            </div>
            if !entry.description.is_empty(){<p>(&entry.description)</p>}
            <nav class="tc-links" aria-label=(nav_aria)>
                <a href="#tc-vendors">(if is_en{"Vendors"}else{td_string!(locale, related_vendor_sources_title)})" · "(vendor_count)</a>
                if trade_count>0 {<a href="#exchange-sources">(td_string!(locale, npc_exchanges_title))" · "(trade_count)</a>}
                if leve_count>0 {<a href="#leve-sources">(if is_en{"Levequests"}else{td_string!(locale, related_levequest_rewards_title)})" · "(leve_count)</a>}
                <a href="#tc-recipes">(td_string!(locale, recipe_analyzer))" · "(recipes.len())</a>
                <a href="#tc-uses">"Used in · "(uses.len())</a>
                <a href="#related">(td_string!(locale, item_view_nav_related))" · "(related.len())</a>
            </nav>
            <section id="tc-vendors">
                <div class="tc-title">
                    <h2>(if is_en{"Gil vendors"}else{td_string!(locale, related_vendor_sources_title)})</h2>
                    if vendor_count>0{<span class="tc-price tc-gil">(site.gil(entry.price_mid))</span>}
                </div>
                if vendor_count==0{<p class="tc-dim">(if is_en{"No direct gil vendor recorded."}else{td_string!(locale, npc_no_items)})</p>}
                else {
                    <div class="tc-scroll"><table class="tc-compact tc-vendors">
                        <thead><tr><th>(if is_en{"Vendor"}else{td_string!(locale, item_explorer_vendor)})</th><th>(td_string!(locale, npc_location_title))</th><th>"Access"</th></tr></thead>
                        <tbody>
                            for (i,(source,name,shop_name,groups,off_map)) in rows.iter().enumerate(){
                                <tr>
                                    <th scope="row">
                                        <a data-topcoat-link="intent" href=(q.nav(format!("/npc/{}",source.npc.key_id.0)))>
                                            (name)
                                        </a>
                                        if let Some(shop)=*shop_name{
                                            <small>(shop)</small>
                                        }
                                    </th>
                                    <td>
                                        for (j,group) in groups.iter().enumerate() {
                                            let label = &group.area;
                                            let map_aria = if is_en {
                                                format!("Show map for {name} at {label}")
                                            } else {
                                                format!("{name} · {label}")
                                            };
                                            <button type="button" class="tc-map-link" popovertarget=(format!("tc-vendor-map-{i}-{j}")) aria-label=(map_aria)>
                                                <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><path d="M20 10c0 5-8 12-8 12S4 15 4 10a8 8 0 0 1 16 0Z"/><circle cx="12" cy="10" r="2.5"/></svg>
                                                (label)
                                            </button>
                                        }
                                        for label in off_map { <div>(label)</div> }
                                    </td>
                                    <td>(access_in(locale, source.availability))</td>
                                </tr>
                            }
                        </tbody>
                    </table></div>
                    for (i,(source,name,_shop_name,groups,_)) in rows.iter().enumerate() {
                        for (j,group) in groups.iter().enumerate() {
                            <div class="tc-map tc-map-panel" popover="auto" id=(format!("tc-vendor-map-{i}-{j}")) role="dialog" aria-labelledby=(format!("tc-vendor-name-{i}-{j}"))>
                                <div class="tc-map-heading">
                                    <h3 id=(format!("tc-vendor-name-{i}-{j}"))><a data-topcoat-link="intent" href=(q.nav(format!("/npc/{}",source.npc.key_id.0)))>(name)" →"</a></h3>
                                    <button type="button" class="tc-view-button" popovertarget=(format!("tc-vendor-map-{i}-{j}")) popovertargetaction="hide" autofocus="autofocus">(close_label)</button>
                                    <p>(&group.area)</p>
                                </div>
                                map_view(locale:locale,group:group,name:*name)
                            </div>
                        }
                    }
                    if vendor_count>PER_PAGE{
                        <nav class="tc-pager" aria-label=(page_word)>
                            if vendor_page>1 {<a data-topcoat-link="intent" href=(link("vendor-page",vendor_page-1,"tc-vendors"))>(prev_label)</a>}
                            if is_en {
                                <span>"Page "(vendor_page)" of "(vendor_count.div_ceil(PER_PAGE))</span>
                            } else {
                                <span>(page_word)" "(vendor_page)" / "(vendor_count.div_ceil(PER_PAGE))</span>
                            }
                            if vendor_page*PER_PAGE<vendor_count{<a data-topcoat-link="intent" href=(link("vendor-page",vendor_page+1,"tc-vendors"))>(next_label)</a>}
                        </nav>
                    }
                }
            </section>
            reward_sections(locale:locale,data:data,id:id,market:market,q:q)
            <section id="tc-recipes">
                <h2>(if is_en{"Crafting recipes"}else{td_string!(locale, related_crafting_recipes_title)})</h2>
                if recipes.is_empty(){<p class="tc-dim">"No direct recipe."</p>}
                for recipe in recipes {
                    let recipe_cta = if is_en {
                        format!("Plan recipe #{} · makes {} →", recipe.key_id.0, recipe.amount_result)
                    } else {
                        format!(
                            "{} #{} · {} →",
                            td_string!(locale, related_items_aria_open_recipe),
                            recipe.key_id.0,
                            td_string!(locale, related_recipe_yield_note, n = recipe.amount_result)
                        )
                    };
                    <article>
                        <a href=(q.nav(format!("/recipe/{}?market={market}",recipe.key_id.0)))>(recipe_cta)</a>
                        <div class="tc-links">
                            for (ingredient,n) in recipe.ingredient.iter().zip(recipe.amount_ingredient).filter(|(i,n)|**i>0 && *n>0){
                                <a data-topcoat-link="intent" href=(q.nav(format!("/item/{market}/{ingredient}")))><img src=(icon(*ingredient)) width="24" height="24" loading="lazy" alt="">(n)" × "(site.item_name(*ingredient))</a>
                            }
                        </div>
                    </article>
                }
            </section>
            <section id="tc-uses">
                <h2>"Used in "(uses.len())(if uses.len()==1{" recipe"}else{" recipes"})</h2>
                <div class="tc-source-grid">
                    for recipe in &visible_uses {
                        <a href=(q.nav(format!("/recipe/{}?market={market}",recipe.key_id.0)))>
                            <img src=(icon(recipe.item_result)) width="28" height="28" loading="lazy" alt="">
                            <span class="tc-source-name">(site.item_name(recipe.item_result))</span>
                            if let Some(price) = cheapest_unit(recipe.item_result) {
                                <small class="tc-gil tc-source-price">(site.gil(price))</small>
                            }
                        </a>
                    }
                </div>
                if uses.len()>PER_PAGE{
                    <nav class="tc-pager" aria-label=(page_word)>
                        if uses_page>1{<a data-topcoat-link="intent" href=(link("uses-page",uses_page-1,"tc-uses"))>(prev_label)</a>}
                        if is_en {
                            <span>"Page "(uses_page)" of "(uses.len().div_ceil(PER_PAGE))</span>
                        } else {
                            <span>(page_word)" "(uses_page)" / "(uses.len().div_ceil(PER_PAGE))</span>
                        }
                        if uses_page*PER_PAGE<uses.len(){<a data-topcoat-link="intent" href=(link("uses-page",uses_page+1,"tc-uses"))>(next_label)</a>}
                    </nav>
                }
            </section>
            <section id="related">
                <h2>(if is_en{"Related items"}else{td_string!(locale, related_items_title)})" · "(related.len())</h2>
                <div class="tc-source-grid">
                    for item in &visible_related {
                        <a data-topcoat-link="intent" href=(q.nav(format!("/item/{market}/{}",item.0)))>
                            <img src=(icon(item.0)) width="28" height="28" loading="lazy" alt="">
                            <span class="tc-source-name">(site.item_name(item.0))</span>
                            if let Some(price) = cheapest_unit(item.0) {
                                <small class="tc-gil tc-source-price">(site.gil(price))</small>
                            }
                        </a>
                    }
                </div>
                if related.len()>PER_PAGE {
                    <nav class="tc-pager" aria-label=(page_word)>
                        if related_page>1{<a data-topcoat-link="intent" href=(link("related-page",related_page-1,"related"))>(prev_label)</a>}
                        if is_en {
                            <span>"Page "(related_page)" of "(related.len().div_ceil(PER_PAGE))</span>
                        } else {
                            <span>(page_word)" "(related_page)" / "(related.len().div_ceil(PER_PAGE))</span>
                        }
                        if related_page*PER_PAGE<related.len(){<a data-topcoat-link="intent" href=(link("related-page",related_page+1,"related"))>(next_label)</a>}
                    </nav>
                }
            </section>
        </div>
    }.single().await.ok()?.render(cx);
    Some(html)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vendor_pins_stay_on_the_displayed_map() {
        let data = xiv_gen_db::data();
        let mut place = data.npc_placements[&xiv_gen::ENpcResidentId(1000216)][0];
        assert!(pin(data, &place).is_some());
        place.x = -3.;
        assert!(pin(data, &place).is_none());
        assert!(!location(data, &place).contains("-3."));
    }
    #[test]
    fn recipe_usage_matches_positive_ingredients_without_duplicates() {
        let data = xiv_gen_db::data();
        let mut expected = data
            .recipes
            .values()
            .filter(|r| {
                r.item_result > 0
                    && r.ingredient
                        .iter()
                        .zip(r.amount_ingredient)
                        .any(|(&id, n)| id == 5057 && n > 0)
            })
            .map(|r| r.key_id.0)
            .collect::<Vec<_>>();
        expected.sort_unstable();
        assert!(expected.len() > PER_PAGE);
        assert_eq!(
            USES[&5057].iter().map(|r| r.key_id.0).collect::<Vec<_>>(),
            expected
        );
    }
}
