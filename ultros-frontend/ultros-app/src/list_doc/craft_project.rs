//! Game-data adapter shared by the hydrated editor and the server project.
use crate::components::crafting_cost::{
    CRYSTAL_SEARCH_CATEGORY, IngredientsIter, vendor_price_map,
};
use crate::global_state::xiv_data::tracked_data;
use std::{collections::HashMap, sync::OnceLock};
use ultros_api_types::ActiveListing;
pub use ultros_calc::project::*;
use ultros_calc::recipe_planner::{OptimizePlan, Recipe};
use ultros_list_doc::{CraftChoiceSnapshot, CraftOptionsSnapshot, RowSnapshot, TargetSnapshot};
use xiv_gen::{ItemId, RecipeId, RecipeLevelTableId};

const CRAFT_JOB_ABBRS: [&str; 8] = ["CRP", "BSM", "ARM", "GSM", "LTW", "WVR", "ALC", "CUL"];

pub struct XivCraftDataSource;

impl XivCraftDataSource {
    fn convert_recipe(recipe: &xiv_gen::Recipe) -> Recipe {
        Recipe {
            id: recipe.key_id.0,
            output: recipe.item_result,
            yield_amount: i64::from(recipe.amount_result.max(1)),
            ingredients: IngredientsIter::new(recipe)
                .filter(|(id, amt)| id.0 > 0 && *amt > 0)
                .map(|(id, amt)| (id.0, i64::from(amt)))
                .collect(),
        }
    }

    fn default_recipe_ids() -> &'static HashMap<i32, i32> {
        static DEFAULTS: OnceLock<HashMap<i32, i32>> = OnceLock::new();
        DEFAULTS.get_or_init(|| {
            let mut map = HashMap::<i32, i32>::new();
            for (&recipe_id, recipe) in &tracked_data().recipes {
                if recipe.item_result <= 0 {
                    continue;
                }
                map.entry(recipe.item_result)
                    .and_modify(|existing| {
                        if recipe_id.0 < *existing {
                            *existing = recipe_id.0;
                        }
                    })
                    .or_insert(recipe_id.0);
            }
            map
        })
    }
}

impl CraftDataSource for XivCraftDataSource {
    fn recipe(&self, recipe_id: i32) -> Option<Recipe> {
        tracked_data()
            .recipes
            .get(&RecipeId(recipe_id))
            .map(Self::convert_recipe)
    }

    fn default_recipe_for_item(&self, item_id: i32) -> Option<Recipe> {
        let id = Self::default_recipe_ids().get(&item_id).copied()?;
        self.recipe(id)
    }

    fn item_name(&self, item_id: i32) -> String {
        tracked_data()
            .items
            .get(&ItemId(item_id))
            .map(|item| item.name.to_string())
            .unwrap_or_else(|| format!("Item #{item_id}"))
    }

    fn is_crystal(&self, item_id: i32) -> bool {
        tracked_data()
            .items
            .get(&ItemId(item_id))
            .is_some_and(|item| item.item_search_category == CRYSTAL_SEARCH_CATEGORY)
    }

    fn recipe_job_and_level(&self, recipe_id: i32) -> (&'static str, i32) {
        let data = tracked_data();
        let Some(recipe) = data.recipes.get(&RecipeId(recipe_id)) else {
            return ("", 0);
        };
        let abbr = CRAFT_JOB_ABBRS
            .get(recipe.craft_type as usize)
            .copied()
            .unwrap_or("");
        let level = data
            .recipe_level_tables
            .get(&RecipeLevelTableId(recipe.recipe_level_table))
            .map(|lvl| lvl.class_job_level)
            .unwrap_or(0);
        (abbr, i32::from(level))
    }

    fn vendor_price(&self, item: i32) -> Option<i64> {
        vendor_price_map().get(&item).copied().map(i64::from)
    }
}
/// Pure craft-project state builder backed by the global game-data catalog.
pub fn build_craft_project(
    list_id: i32,
    raw_rows: &[RowSnapshot],
    targets: &[TargetSnapshot],
    craft_choices: &[CraftChoiceSnapshot],
    options: CraftOptionsSnapshot,
    listings: &HashMap<i32, Vec<ActiveListing>>,
) -> CraftProjectState {
    build_craft_project_with(
        list_id,
        raw_rows,
        targets,
        craft_choices,
        options,
        listings,
        &XivCraftDataSource,
    )
}

/// Optimize `Craft` vs `Buy` across intermediate sub-crafts using the current
/// market listings and vendor prices.
pub fn compute_optimize_plan(
    targets: &[TargetSnapshot],
    craft_choices: &[CraftChoiceSnapshot],
    options: CraftOptionsSnapshot,
    listings: &HashMap<i32, Vec<ActiveListing>>,
) -> Result<OptimizePlan, String> {
    compute_optimize_plan_with(
        targets,
        craft_choices,
        options,
        listings,
        &XivCraftDataSource,
    )
}

pub fn format_gil(amount: i64) -> String {
    use thousands::Separable;
    amount.separate_with_commas()
}
