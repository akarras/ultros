//! Query formats and project inputs shared with the server recipe planner.
use std::collections::{BTreeMap, BTreeSet};
use ultros_api_types::list::{AddCraftTarget, AddCraftTargetsRequest, CraftChoiceInput};
use ultros_calc::recipe_planner::{Material, Recipe};
use ultros_crafting::cost::IngredientsIter;

pub fn catalog(data: &xiv_gen::Data) -> BTreeMap<i32, Recipe> {
    data.recipes
        .values()
        .map(|r| {
            (
                r.key_id.0,
                Recipe {
                    id: r.key_id.0,
                    output: r.item_result,
                    yield_amount: i64::from(r.amount_result),
                    ingredients: IngredientsIter::new(r)
                        .filter(|(id, n)| id.0 > 0 && *n > 0)
                        .map(|(id, n)| (id.0, i64::from(n)))
                        .collect(),
                },
            )
        })
        .collect::<BTreeMap<_, _>>()
}

/// `item:world,...` pairs reported as "not here". Unlike `pairs`, an item can
/// appear with several worlds.
pub fn pair_set(raw: Option<String>) -> BTreeSet<(i32, i32)> {
    raw.unwrap_or_default()
        .split(',')
        .take(128)
        .filter_map(|p| {
            let (item, world) = p.split_once(':')?;
            let item: i32 = item.parse().ok()?;
            let world: i32 = world.parse().ok()?;
            (item > 0 && world > 0).then_some((item, world))
        })
        .collect()
}

pub fn write_pair_set(set: &BTreeSet<(i32, i32)>) -> Option<String> {
    (!set.is_empty()).then(|| {
        set.iter()
            .map(|(item, world)| format!("{item}:{world}"))
            .collect::<Vec<_>>()
            .join(",")
    })
}

const HOME_ROUTE: &str = "home";

/// The selected route: `None` when the link leaves the choice to the ranking,
/// an empty set for `home`, otherwise the non-home world ids to visit.
pub fn route_set(raw: Option<&str>) -> Option<BTreeSet<i32>> {
    let raw = raw?.trim();
    if raw.is_empty() {
        return None;
    }
    if raw == HOME_ROUTE {
        return Some(BTreeSet::new());
    }
    Some(
        raw.split(',')
            .take(32)
            .filter_map(|w| w.parse::<i32>().ok())
            .filter(|w| *w > 0)
            .collect(),
    )
}

pub fn write_route(worlds: &BTreeSet<i32>) -> String {
    if worlds.is_empty() {
        HOME_ROUTE.into()
    } else {
        worlds
            .iter()
            .map(i32::to_string)
            .collect::<Vec<_>>()
            .join(",")
    }
}

pub fn pairs(raw: Option<String>) -> BTreeMap<i32, i64> {
    raw.unwrap_or_default()
        .split(',')
        .take(128)
        .filter_map(|p| {
            let (id, amount) = p.split_once(':')?;
            let id: i32 = id.parse().ok()?;
            let amount: i64 = amount.parse().ok()?;
            (id > 0 && (0..=1_000_000_000).contains(&amount)).then_some((id, amount))
        })
        .collect()
}

pub fn write_pair(raw: Option<String>, id: i32, value: i64) -> Option<String> {
    let mut values = pairs(raw);
    if value == 0 {
        values.remove(&id);
    } else {
        values.insert(id, value);
    }
    (!values.is_empty()).then(|| {
        values
            .into_iter()
            .map(|(k, v)| format!("{k}:{v}"))
            .collect::<Vec<_>>()
            .join(",")
    })
}

/// Finished purchases use requested units, never rounded craft yield.
pub fn output_demand(item: i32, quantity: i64) -> Vec<Material> {
    vec![Material {
        item,
        needed: quantity.clamp(1, 9999),
        ..Default::default()
    }]
}

/// Output has an exact quality; ingredients retain the existing Any/HQ rule.
pub fn plan_quality(
    item: i32,
    output: i32,
    output_hq: bool,
    ingredient_hq: bool,
    can_be_hq: bool,
) -> Option<bool> {
    if item == output {
        Some(output_hq && can_be_hq)
    } else if ingredient_hq && can_be_hq {
        Some(true)
    } else {
        None
    }
}

pub fn recipe_project_request(
    recipe_id: i32,
    count: i64,
    craft_raw: Option<String>,
    owned_raw: Option<String>,
    exclude_crystals: bool,
    include_vendors: bool,
    catalog: &BTreeMap<i32, Recipe>,
) -> AddCraftTargetsRequest {
    // Shared links can contain choices from a previous version of the
    // recipe. Never apply unrelated choices to another target on the list.
    let mut craft_choices = pairs(craft_raw);
    craft_choices.retain(|item, id| {
        i32::try_from(*id)
            .ok()
            .and_then(|rid| catalog.get(&rid))
            .is_some_and(|recipe| recipe.output == *item && recipe.yield_amount > 0)
    });
    let owned_map = pairs(owned_raw);
    let mut default_recipes: BTreeMap<i32, i32> = BTreeMap::new();
    for (&rid, r) in catalog {
        if r.output <= 0 {
            continue;
        }
        default_recipes
            .entry(r.output)
            .and_modify(|existing| {
                if rid < *existing {
                    *existing = rid;
                }
            })
            .or_insert(rid);
    }

    // BFS over all reachable craftable intermediates so `/recipe/:id`'s
    // "Buy by default unless in ?craft=" polarity is preserved explicitly
    // when landing in `ultros-list-doc` (whose default is Craft).
    let mut seen_items: BTreeSet<i32> = BTreeSet::new();
    let mut visited_recipes: BTreeSet<i32> = BTreeSet::new();
    let mut queue: std::collections::VecDeque<i32> = std::collections::VecDeque::from([recipe_id]);
    let root_output = catalog
        .get(&recipe_id)
        .map(|r| r.output)
        .unwrap_or_default();

    while let Some(rid) = queue.pop_front() {
        if visited_recipes.len() >= 128 || !visited_recipes.insert(rid) {
            continue;
        }
        let Some(recipe) = catalog.get(&rid) else {
            continue;
        };
        for &(ing_id, _) in &recipe.ingredients {
            if ing_id == root_output {
                continue;
            }
            if let Some(&chosen) = craft_choices.get(&ing_id)
                && let Ok(next_rid) = i32::try_from(chosen)
                && catalog.contains_key(&next_rid)
            {
                seen_items.insert(ing_id);
                queue.push_back(next_rid);
            } else if let Some(&default_rid) = default_recipes.get(&ing_id) {
                seen_items.insert(ing_id);
                queue.push_back(default_rid);
            } else if owned_map.get(&ing_id).is_some_and(|n| *n > 0) {
                seen_items.insert(ing_id);
            }
        }
    }

    let craft_inputs = seen_items
        .into_iter()
        .map(|item_id| {
            let chosen = craft_choices
                .get(&item_id)
                .and_then(|v| i32::try_from(*v).ok());
            let buy = chosen.is_none();
            let rid = chosen.or_else(|| default_recipes.get(&item_id).copied());
            let on_hand = owned_map.get(&item_id).copied().unwrap_or(0).max(0);
            CraftChoiceInput {
                item_id,
                buy,
                recipe_id: rid,
                on_hand,
            }
        })
        .collect();

    AddCraftTargetsRequest {
        targets: vec![AddCraftTarget {
            recipe_id,
            count: count.clamp(1, 9999) as i32,
        }],
        exclude_crystals: Some(exclude_crystals),
        include_vendors: Some(include_vendors),
        craft_choices: craft_inputs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_a_project_only_writes_valid_choices_for_reachable_ingredients() {
        let recipe = |id, output, ingredients| Recipe {
            id,
            output,
            yield_amount: 1,
            ingredients,
        };
        let catalog = BTreeMap::from([
            (1, recipe(1, 10, vec![(20, 1), (30, 3)])),
            (2, recipe(2, 20, vec![(40, 1)])),
            (3, recipe(3, 50, vec![(60, 1)])),
        ]);
        let request = recipe_project_request(
            1,
            2,
            Some("20:3,50:3".into()),
            Some("30:2,60:1".into()),
            false,
            true,
            &catalog,
        );
        assert_eq!(request.craft_choices.len(), 2);
        let intermediate = &request.craft_choices[0];
        assert_eq!(
            (
                intermediate.item_id,
                intermediate.buy,
                intermediate.recipe_id
            ),
            (20, true, Some(2))
        );
        let raw = &request.craft_choices[1];
        assert_eq!((raw.item_id, raw.on_hand, raw.recipe_id), (30, 2, None));
    }
}
