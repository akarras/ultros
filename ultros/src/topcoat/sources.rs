//! The item source panel is requested separately from the listing book.
//! Only stable game data belongs in the reverse index.
use super::*;
use crate::web::agent::recipes_by_output;
use std::{collections::HashMap, sync::LazyLock};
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

pub(super) fn access(value: VendorAvailability) -> &'static str {
    match value {
        VendorAvailability::Open => "Open",
        VendorAvailability::Unlockable => "Requires unlock",
        VendorAvailability::SeasonalShop => "Seasonal vendor",
        VendorAvailability::SeasonalUnlock => "Past event required",
    }
}

// Some housing placements use coordinates outside the bounds of the
// published map. Show the area name instead of sending a player off-map.
pub(super) fn pin(data: &xiv_gen::Data, placement: &xiv_gen::NpcPlacement) -> Option<(f32, f32)> {
    let map = data.maps.get(&placement.map)?;
    let (x, y) = (map.fraction(placement.x), map.fraction(placement.y));
    (map.size_factor > 0 && (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y))
        .then_some((x * 100., y * 100.))
}

pub(super) fn location(data: &xiv_gen::Data, placement: &xiv_gen::NpcPlacement) -> String {
    let mut label = if pin(data, placement).is_some() {
        ultros_app::placement_text(data, placement)
    } else {
        ultros_app::game_sources::placement_label(data, placement)
    };
    if label.is_empty() {
        label.push_str("Location unknown");
    }
    if placement.festival_id != 0 {
        label.push_str(" · Seasonal");
    }
    label
}

pub(super) async fn render(
    site: &Site<'_>,
    entry: &Item,
    market: &str,
    full: &str,
) -> Option<String> {
    let q = &site.query;
    let id = entry.key_id.0;
    let data = xiv_gen_db::data();
    let recipes = recipes_by_output()
        .get(&ItemId(id))
        .map(Vec::as_slice)
        .unwrap_or_default();
    let uses = USES.get(&id).map(Vec::as_slice).unwrap_or_default();
    let vendors = ultros_app::vendor_sources_in(data, id);
    let related = ultros_app::related_item_ids(data, ItemId(id));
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
    let rows = vendors
        .iter()
        .skip((vendor_page - 1) * PER_PAGE)
        .take(PER_PAGE)
        .map(|source| {
            let name = if source.npc.singular.is_empty() {
                "NPC"
            } else {
                &source.npc.singular
            };
            let placements = data
                .npc_placements
                .get(&source.npc.key_id)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let point = placements
                .iter()
                .find_map(|place| Some((place, pin(data, place)?)));
            let label = point
                .map(|(place, _)| place)
                .or_else(|| placements.first())
                .map(|place| location(data, place))
                .unwrap_or_else(|| "Location unknown".to_string());
            (source, name, label, point)
        })
        .collect::<Vec<_>>();
    use ::topcoat::{
        context::Cx,
        view::{ViewExt, view},
    };
    let cx = &Cx::new();
    let html = view! {
        <div class="tc-sources" id="sources">
            <div class="tc-title">
                <div><h2>("Sources for ")(&entry.name)</h2>
                    <p class="tc-dim">"Stack limit "(gil(entry.stack_size))" · Sells for "<span class="tc-gil">(gil(entry.price_low))</span></p>
                </div>
                <a href=(format!("{full}#sources"))>"All sources in classic →"</a>
            </div>
            if !entry.description.is_empty(){<p>(&entry.description)</p>}
            <nav class="tc-links" aria-label="Item sources">
                <a href="#tc-vendors">"Vendors · "(vendor_count)</a>
                if trade_count>0 {<a href="#exchange-sources">"Exchanges · "(trade_count)</a>}
                if leve_count>0 {<a href="#leve-sources">"Levequests · "(leve_count)</a>}
                <a href="#tc-recipes">"Recipes · "(recipes.len())</a>
                <a href="#tc-uses">"Used in · "(uses.len())</a>
                <a href="#related">"Related · "(related.len())</a>
            </nav>
            <section id="tc-vendors">
                <div class="tc-title">
                    <h2>"Gil vendors"</h2>
                    if vendor_count>0{<span class="tc-price tc-gil">(gil(entry.price_mid))</span>}
                </div>
                if vendor_count==0{<p class="tc-dim">"No direct gil vendor recorded."</p>}
                else {
                    <div class="tc-scroll"><table class="tc-compact tc-vendors">
                        <thead><tr><th>"Vendor"</th><th>"Location"</th><th>"Access"</th></tr></thead>
                        <tbody>
                            for (i,(source,name,label,point)) in rows.iter().enumerate(){
                                <tr>
                                    <th scope="row">
                                        <a data-topcoat-link="intent" href=(format!("/npc/{}",source.npc.key_id.0))>
                                            (name)
                                        </a>
                                        if let Some(shop)=data.gil_shops.get(&source.shop).filter(|s| !s.name.is_empty()){
                                            <small>(&shop.name)</small>
                                        }
                                    </th>
                                    <td>
                                        if point.is_some() {
                                            <button type="button" class="tc-map-link" popovertarget=(format!("tc-vendor-map-{i}")) aria-label=(format!("Show map for {name} at {label}"))>
                                                <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><path d="M20 10c0 5-8 12-8 12S4 15 4 10a8 8 0 0 1 16 0Z"/><circle cx="12" cy="10" r="2.5"/></svg>
                                                (label)
                                            </button>
                                        } else { (label) }
                                    </td>
                                    <td>(access(source.availability))</td>
                                </tr>
                            }
                        </tbody>
                    </table></div>
                    for (i,(source,name,label,point)) in rows.iter().enumerate() {
                        if let Some((place,coords))=*point {
                            <div class="tc-map tc-map-panel" popover="auto" id=(format!("tc-vendor-map-{i}")) role="dialog" aria-labelledby=(format!("tc-vendor-name-{i}"))>
                                <div class="tc-map-heading">
                                    <h3 id=(format!("tc-vendor-name-{i}"))><a data-topcoat-link="intent" href=(format!("/npc/{}",source.npc.key_id.0))>(name)" →"</a></h3>
                                    <button type="button" class="tc-view-button" popovertarget=(format!("tc-vendor-map-{i}")) popovertargetaction="hide" autofocus="autofocus">"Close"</button>
                                    <p>(label)</p>
                                </div>
                                map_view(place:place,coords:coords,name:*name)
                            </div>
                        }
                    }
                    if vendor_count>PER_PAGE{
                        <nav class="tc-pager" aria-label="Vendor pages">
                            if vendor_page>1 {<a data-topcoat-link="intent" href=(link("vendor-page",vendor_page-1,"tc-vendors"))>"← Previous"</a>}
                            <span>"Page "(vendor_page)" of "(vendor_count.div_ceil(PER_PAGE))</span>
                            if vendor_page*PER_PAGE<vendor_count{<a data-topcoat-link="intent" href=(link("vendor-page",vendor_page+1,"tc-vendors"))>"Next →"</a>}
                        </nav>
                    }
                }
            </section>
            reward_sections(id:id,market:market,q:q)
            <section id="tc-recipes">
                <h2>"Crafting recipes"</h2>
                if recipes.is_empty(){<p class="tc-dim">"No direct recipe."</p>}
                for recipe in recipes {
                    <article>
                        <a href=(format!("/recipe/{}?market={market}",recipe.key_id.0))>"Plan recipe #"(recipe.key_id.0)" · makes "(recipe.amount_result)" →"</a>
                        <div class="tc-links">
                            for (ingredient,n) in recipe.ingredient.iter().zip(recipe.amount_ingredient).filter(|(i,n)|**i>0 && *n>0){
                                <a data-topcoat-link="intent" href=(format!("/item/{market}/{ingredient}"))><img src=(icon(*ingredient)) width="24" height="24" loading="lazy" alt="">(n)" × "(item_name(*ingredient))</a>
                            }
                        </div>
                    </article>
                }
            </section>
            <section id="tc-uses">
                <h2>"Used in "(uses.len())(if uses.len()==1{" recipe"}else{" recipes"})</h2>
                <div class="tc-source-grid">
                    for recipe in &visible_uses {
                        <a href=(format!("/recipe/{}?market={market}",recipe.key_id.0))>
                            <img src=(icon(recipe.item_result)) width="28" height="28" loading="lazy" alt="">
                            <span class="tc-source-name">(item_name(recipe.item_result))</span>
                            if let Some(price) = cheapest_unit(recipe.item_result) {
                                <small class="tc-gil tc-source-price">(gil(price))</small>
                            }
                        </a>
                    }
                </div>
                if uses.len()>PER_PAGE{
                    <nav class="tc-pager" aria-label="Recipe pages">
                        if uses_page>1{<a data-topcoat-link="intent" href=(link("uses-page",uses_page-1,"tc-uses"))>"← Previous"</a>}
                        <span>"Page "(uses_page)" of "(uses.len().div_ceil(PER_PAGE))</span>
                        if uses_page*PER_PAGE<uses.len(){<a data-topcoat-link="intent" href=(link("uses-page",uses_page+1,"tc-uses"))>"Next →"</a>}
                    </nav>
                }
            </section>
            <section id="related">
                <h2>"Related items · "(related.len())</h2>
                <div class="tc-source-grid">
                    for item in &visible_related {
                        <a data-topcoat-link="intent" href=(format!("/item/{market}/{}",item.0))>
                            <img src=(icon(item.0)) width="28" height="28" loading="lazy" alt="">
                            <span class="tc-source-name">(item_name(item.0))</span>
                            if let Some(price) = cheapest_unit(item.0) {
                                <small class="tc-gil tc-source-price">(gil(price))</small>
                            }
                        </a>
                    }
                </div>
                if related.len()>PER_PAGE {
                    <nav class="tc-pager" aria-label="Related item pages">
                        if related_page>1{<a data-topcoat-link="intent" href=(link("related-page",related_page-1,"related"))>"← Previous"</a>}
                        <span>"Page "(related_page)" of "(related.len().div_ceil(PER_PAGE))</span>
                        if related_page*PER_PAGE<related.len(){<a data-topcoat-link="intent" href=(link("related-page",related_page+1,"related"))>"Next →"</a>}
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
