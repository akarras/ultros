//! Bounded public lookups for offline projects. Quantities, acquired items,
//! list documents, list names, identities and choices are not accepted here.
use super::*;
use crate::web::agent::{recipes_by_output, shared_heavy_semaphore};
use std::collections::{BTreeSet, VecDeque};
use ultros_app::craft_project::{CraftDataSource, XivCraftDataSource};
use ultros_app::i18n::Locale;
use ultros_calc::project::portable::{Catalog, ItemInfo, RecipeInfo};
use xiv_gen::ItemId;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    #[serde(default)]
    recipes: Vec<i32>,
    item: Option<i32>,
}

fn lookup_in(locale: Locale, input: Request) -> Option<Catalog> {
    let data = xiv_gen_db::data();
    let localized = i18n::data_for_locale(locale);
    let source = XivCraftDataSource;
    let mut catalog = Catalog::default();
    let mut queue = VecDeque::from(input.recipes);
    if let Some(id) = input.item {
        if id <= 0 || !data.items.contains_key(&ItemId(id)) {
            return None;
        }
        if let Some(recipes) = recipes_by_output().get(&ItemId(id)) {
            queue.extend(recipes.iter().map(|r| r.key_id.0));
        }
    }
    while let Some(id) = queue.pop_front() {
        if catalog.recipes.contains_key(&id) {
            continue;
        }
        let recipe = source.recipe(id)?;
        if recipe.output <= 0 || catalog.recipes.len() >= 1024 {
            return None;
        }
        for item in std::iter::once(recipe.output).chain(recipe.ingredients.iter().map(|r| r.0)) {
            if catalog.items.contains_key(&item) {
                continue;
            }
            let entry = data.items.get(&ItemId(item))?;
            let default = source.default_recipe_for_item(item).map(|r| r.id);
            if let Some(next) = default {
                queue.push_back(next);
            }
            catalog.items.insert(
                item,
                ItemInfo {
                    name: i18n::item_name_in(localized, item).to_owned(),
                    vendor: source.vendor_price(item),
                    hq: entry.can_be_hq,
                    crystal: source.is_crystal(item),
                    recipe: default,
                },
            );
        }
        let job = data.recipes.get(&xiv_gen::RecipeId(id))?.craft_type;
        let (_, level) = source.recipe_job_and_level(id);
        catalog
            .recipes
            .insert(id, RecipeInfo { recipe, job, level });
    }
    Some(catalog)
}

#[cfg(test)]
fn lookup(input: Request) -> Option<Catalog> {
    lookup_in(Locale::en, input)
}

pub(crate) async fn catalog(uri: Uri, headers: HeaderMap, Json(input): Json<Request>) -> Response {
    if !Rollout::configured().selected(&headers) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if input.recipes.len() > 128
        || input.recipes.iter().any(|n| *n <= 0)
        || (input.item.is_none() && input.recipes.is_empty())
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let locale = request_locale(&uri, &headers);
    let Some(catalog) = lookup_in(locale, input) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    (
        [
            (header::CACHE_CONTROL, "private, no-store"),
            (header::VARY, "Cookie, Accept-Language"),
        ],
        Json(catalog),
    )
        .into_response()
}

pub(crate) async fn stacks(
    State(state): State<WebState>,
    headers: HeaderMap,
    Json(input): Json<Lookup>,
) -> Response {
    if !Rollout::configured().selected(&headers) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if input.ids.is_empty() || input.ids.len() > 128 || input.ids.iter().any(|n| *n <= 0) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Some(scope) = input
        .market
        .as_deref()
        .and_then(|v| state.world_helper.lookup_world_by_name(v))
    else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let worlds = scope.all_worlds().map(|w| w.id).collect::<Vec<_>>();
    let items = input
        .ids
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let Ok(_permit) = shared_heavy_semaphore().clone().acquire_owned().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Ok(books) = state
        .db
        .get_listings_for_items_in_worlds(&worlds, &items)
        .await
    else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    if books.len() > 50_000 {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    }
    let stacks = books
        .into_iter()
        .filter(|l| l.price_per_unit > 0 && l.quantity > 0)
        .map(|l| {
            (
                l.id.to_string(),
                l.world_id,
                l.item_id,
                l.price_per_unit,
                l.quantity,
                l.hq,
            )
        })
        .collect::<Vec<_>>();
    (
        [
            (header::CACHE_CONTROL, "private, no-store"),
            (header::VARY, "Cookie"),
        ],
        Json(stacks),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recipe_lookups_are_scoped_to_reachable_game_data() {
        let data = lookup(Request {
            recipes: vec![192],
            item: None,
        })
        .unwrap();
        assert!(
            data.recipes[&192]
                .recipe
                .ingredients
                .iter()
                .any(|(id, _)| *id == 5057)
        );
        assert_eq!(data.recipes[&43].recipe.output, 5057);
        assert!(data.items.contains_key(&5111));
        assert!(data.recipes.len() < 12);
        assert!(serde_json::from_str::<Request>(r#"{"recipes":[43],"owned":2}"#).is_err());
    }
}
