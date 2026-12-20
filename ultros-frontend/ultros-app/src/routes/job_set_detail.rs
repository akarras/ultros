//! Per-set detail page at `/items/jobset/:jobset/set/:ilvl`. Filters
//! the job's equippable items to the one [`JobSetGroup`] whose iLvl
//! matches the route, then renders a per-slot price grid plus side-
//! by-side totals for the user's current price zone and their home
//! world.

use crate::components::app_link::AppLink;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, LazyLock, RwLock};

use leptos::prelude::*;
use leptos_router::hooks::use_params_map;
use ultros_api_types::cheapest_listings::CheapestListingsMap;
use xiv_gen::{ClassJobCategoryId, ItemId};

use crate::CheapestPrices;
use crate::api::get_cheapest_listings;
use crate::components::ad::{Ad, slots as ad_slots};
use crate::components::add_set_to_list::AddSetToList;
use crate::components::cheapest_price::CheapestPrice;
use crate::components::clipboard::Clipboard;
use crate::components::crafting_cost::{CRYSTAL_SEARCH_CATEGORY, IngredientsIter};
use crate::components::gil::{Gil, GilOrDash};
use crate::components::item_icon::{IconSize, ItemIcon};
use crate::components::job_set_grouping::{GroupableItem, JobSetGroup, group_into_sets};
use crate::components::meta::{MetaCanonical, MetaDescription, MetaTitle};
use crate::components::tool_help::ToolHeader;
use crate::global_state::home_world::use_home_world;
use crate::global_state::xiv_data::tracked_data;
use crate::i18n::*;
use crate::routes::item_explorer::{job_category_lookup, resolve_jobset_param};
use crate::routes::item_explorer_toolbar::jobset_display_label;

/// Sum the cheapest-of-(NQ,HQ) price across every item in the set
/// using the given listings map. Mirrors the helper in `JobSetCard`
/// so the card-level total and the detail-page total stay in sync.
fn set_total(group: &JobSetGroup, prices: &CheapestListingsMap, hq_only: bool) -> Option<i64> {
    let mut total: i64 = 0;
    let mut had_any = false;
    for item in &group.items {
        let summary = prices.find_matching_listings(item.id.0);
        let price = if hq_only {
            summary.hq.map(|hq| hq.price)
        } else {
            summary.lowest_gil()
        };
        if let Some(p) = price {
            total += p as i64;
            had_any = true;
        }
    }
    had_any.then_some(total)
}

/// Sum the cheapest NQ unit price across `materials`, multiplied by the
/// per-entry amount. `include_shards` controls whether crystal/shard
/// rows contribute (the UI exposes a toggle so the user can see the
/// "ingredient cost minus crystals" total they actually buy from
/// market). Returns `None` when no material has a listing, so the UI
/// can render a `—` placeholder instead of a misleading 0.
pub(crate) fn materials_total(
    materials: &[MaterialEntry],
    prices: &CheapestListingsMap,
    include_shards: bool,
) -> Option<i64> {
    let mut total: i64 = 0;
    let mut had_any = false;
    for m in materials {
        if !include_shards && m.is_shard {
            continue;
        }
        let summary = prices.find_matching_listings(m.id.0);
        if let Some(unit) = summary.lowest_gil() {
            total += unit as i64 * m.amount as i64;
            had_any = true;
        }
    }
    had_any.then_some(total)
}

/// English-name heuristic for the slot a piece of gear occupies. Used
/// to label each tile on the detail page so a reader doesn't have to
/// squint at the icon. Returns `None` when the name doesn't match a
/// known pattern (non-English localisations, novelty items) — the
/// caller hides the chip rather than printing a misleading label.
///
/// Patterns are checked most-specific-first so accessory keywords don't
/// swallow matching armour names (e.g. "Temple Chain of Striking" is a
/// helmet despite the "chain" keyword).
pub fn slot_label_from_name(name: &str) -> Option<&'static str> {
    let lower = name.to_lowercase();

    // Two-handed weapons / off-hands first — "shield" is unambiguous.
    if lower.contains("shield") {
        return Some("OFF-HAND");
    }

    // Head pieces. Temple Chain is a circlet-style helm in modern
    // FFXIV sets, so check it before any neck patterns.
    const HEAD: &[&str] = &[
        "temple chain",
        "hairpin",
        "helm",
        "hat",
        "cap",
        "crown",
        "coronet",
        "visor",
        "mask",
        "turban",
        "hood",
        "circlet",
        "headgear",
        "spectacles",
        "goggles",
        "tiara",
    ];
    if HEAD.iter().any(|p| lower.contains(p)) {
        return Some("HEAD");
    }

    // Chest pieces. "Cloak of Striking" is a chest piece in Dawntrail
    // crafted sets (it's the body slot, not a back/shoulder item).
    const CHEST: &[&str] = &[
        "surcoat", "cuirass", "robe", "jerkin", "doublet", "tunic", "armor", "cloak", "smock",
        "jacket", "vest", "kurta", "haori", "top",
    ];
    if CHEST.iter().any(|p| lower.contains(p)) || lower.contains(" coat") || lower.ends_with("coat")
    {
        return Some("CHEST");
    }

    const HANDS: &[&str] = &[
        "gauntlet",
        "glove",
        "mitt",
        "armguard",
        "vambrace",
        "halfgloves",
    ];
    if HANDS.iter().any(|p| lower.contains(p)) {
        return Some("HANDS");
    }

    const LEGS: &[&str] = &[
        "trousers",
        "breeches",
        "brais",
        "tights",
        "hose",
        "slops",
        "tassets",
        "kecks",
        "bottoms",
        "pantaloons",
        "skirt",
    ];
    if LEGS.iter().any(|p| lower.contains(p)) {
        return Some("LEGS");
    }

    const FEET: &[&str] = &[
        "boots",
        "sabatons",
        "sandals",
        "greaves",
        "shoes",
        "crakows",
        "highboots",
    ];
    if FEET.iter().any(|p| lower.contains(p)) {
        return Some("FEET");
    }

    if lower.contains("earring") {
        return Some("EAR");
    }
    if lower.contains("choker")
        || lower.contains("necklace")
        || lower.contains("gorget")
        || lower.contains("neckband")
    {
        return Some("NECK");
    }
    if lower.contains("bracelet")
        || lower.contains("wristlet")
        || lower.contains("wristband")
        || lower.contains("armillae")
    {
        return Some("WRIST");
    }
    if lower.contains("ring") && !lower.contains("earring") {
        return Some("RING");
    }

    // Anything else with a weapon-shaped keyword. Kept last because the
    // armour patterns above are higher-specificity.
    const WEAPONS: &[&str] = &[
        "sword",
        "blade",
        "labrys",
        "axe",
        "partisan",
        "spear",
        "longbow",
        "bow",
        "cane",
        "scepter",
        "staff",
        "rod",
        "index",
        "codex",
        "tome",
        "grimoire",
        "pistol",
        "musketoon",
        "knuckles",
        "baghnakhs",
        "claws",
        "katana",
        "wakizashi",
        "tachi",
        "saber",
        "dagger",
        "war scythe",
        "scythe",
        "rapier",
        "gunblade",
        "war quoits",
        "twinfangs",
        "filbert brush",
        "brush",
        "pendulums",
        "astrometer",
        "globe",
        "orrery",
    ];
    if WEAPONS.iter().any(|p| lower.contains(p)) {
        return Some("WEAPON");
    }

    None
}

/// Pick the gear set at `target_ilvl` for a job, using the same item
/// filters the parent `JobItems` route applies by default (market-listable,
/// non-zero iLvl). Without the market filter, non-market items at the
/// same iLvl (raid drops, quest rewards) pollute the bucket and break
/// the LCP-based grouping — that's the bug where `/jobset/SAM/set/770`
/// rendered empty even though the parent page showed the card.
pub(crate) fn find_set_for_job<'a, I, F>(
    items: I,
    is_job_match: F,
    target_ilvl: i32,
) -> Option<JobSetGroup>
where
    I: IntoIterator<Item = &'a xiv_gen::Item>,
    F: Fn(&xiv_gen::Item) -> bool,
{
    let mut projections: Vec<GroupableItem> = items
        .into_iter()
        .filter(|item| is_job_match(item))
        .filter(|item| item.level_item == target_ilvl)
        .filter(|item| item.item_search_category > 0)
        .map(|item| GroupableItem {
            id: item.key_id,
            name: item.name.clone(),
            ilvl: item.level_item,
            level_equip: item.level_equip,
        })
        .collect();
    projections.sort_by(|a, b| {
        a.ilvl
            .cmp(&b.ilvl)
            .then(a.name.cmp(&b.name))
            .then(a.id.0.cmp(&b.id.0))
    });

    let (groups, _) = group_into_sets(projections);
    groups.into_iter().next()
}

struct JobSetIndex {
    items_by_category: HashMap<ClassJobCategoryId, Vec<(ItemId, &'static xiv_gen::Item)>>,
    sets_by_job: RwLock<HashMap<String, Arc<[JobSetGroup]>>>,
}

impl JobSetIndex {
    fn build(data: &'static xiv_gen::Data) -> Self {
        let mut items_by_category: HashMap<
            ClassJobCategoryId,
            Vec<(ItemId, &'static xiv_gen::Item)>,
        > = HashMap::new();
        for (id, item) in &data.items {
            if item.item_search_category > 0 && item.level_item > 0 {
                items_by_category
                    .entry(ClassJobCategoryId(item.class_job_category))
                    .or_default()
                    .push((*id, item));
            }
        }
        Self {
            items_by_category,
            sets_by_job: RwLock::new(HashMap::new()),
        }
    }

    fn sets_for_canonical_job(
        &self,
        data: &'static xiv_gen::Data,
        abbr: &str,
    ) -> Arc<[JobSetGroup]> {
        if let Some(groups) = self
            .sets_by_job
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(abbr)
        {
            return Arc::clone(groups);
        }

        let mut items: Vec<(ItemId, &'static xiv_gen::Item)> = Vec::new();
        for (cat_id, cat) in &data.class_job_categorys {
            if job_category_lookup(cat, abbr)
                && let Some(cat_items) = self.items_by_category.get(cat_id)
            {
                items.extend_from_slice(cat_items);
            }
        }
        items.sort_by_key(|(id, _)| id.0);
        let projections = items
            .into_iter()
            .map(|(id, item)| GroupableItem {
                id,
                name: item.name.clone(),
                ilvl: item.level_item,
                level_equip: item.level_equip,
            })
            .collect();
        let built: Arc<[JobSetGroup]> = group_into_sets(projections).0.into();

        let mut guard = self.sets_by_job.write().unwrap_or_else(|e| e.into_inner());
        Arc::clone(guard.entry(abbr.to_string()).or_insert(built))
    }
}

type CachedByData<T> = LazyLock<RwLock<Vec<(usize, Arc<T>)>>>;

static JOB_SET_INDEXES: CachedByData<JobSetIndex> = LazyLock::new(|| RwLock::new(Vec::new()));

fn job_set_index(data: &'static xiv_gen::Data) -> Arc<JobSetIndex> {
    let key = std::ptr::from_ref(data).addr();
    if let Some((_, index)) = JOB_SET_INDEXES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(k, _)| *k == key)
    {
        return Arc::clone(index);
    }
    let built = Arc::new(JobSetIndex::build(data));
    let mut guard = JOB_SET_INDEXES.write().unwrap_or_else(|e| e.into_inner());
    if let Some((_, existing)) = guard.iter().find(|(k, _)| *k == key) {
        return Arc::clone(existing);
    }
    guard.push((key, Arc::clone(&built)));
    built
}

fn marketable_job_sets_for_canonical(
    data: &'static xiv_gen::Data,
    abbr: &str,
) -> Arc<[JobSetGroup]> {
    job_set_index(data).sets_for_canonical_job(data, abbr)
}

fn find_cached_set_for_job(
    data: &'static xiv_gen::Data,
    abbr: &str,
    target_ilvl: i32,
) -> Option<JobSetGroup> {
    if target_ilvl > 0 {
        let mut group = marketable_job_sets_for_canonical(data, abbr)
            .iter()
            .find(|g| g.ilvl == target_ilvl)?
            .clone();
        group.items.sort_by(|a, b| {
            a.ilvl
                .cmp(&b.ilvl)
                .then(a.name.cmp(&b.name))
                .then(a.id.0.cmp(&b.id.0))
        });
        return Some(group);
    }
    let job_categories: HashSet<_> = data
        .class_job_categorys
        .iter()
        .filter(|(_id, c)| job_category_lookup(c, abbr))
        .map(|(id, _)| *id)
        .collect();
    find_set_for_job(
        data.items.values(),
        |item| job_categories.contains(&ClassJobCategoryId(item.class_job_category)),
        target_ilvl,
    )
}

/// Use the same grouping for the sitemap and server-rendered gear browser.
pub fn marketable_job_sets(
    data: &'static xiv_gen::Data,
    job: &str,
) -> Option<(String, Vec<JobSetGroup>)> {
    let abbr = resolve_jobset_param(data, job)?;
    let groups = marketable_job_sets_for_canonical(data, &abbr);
    Some((abbr, groups.to_vec()))
}

/// Every `/items/jobset/{ACRONYM}/set/{ilvl}` path that resolves to a non-empty
/// marketable gear set, sorted deterministically for sitemap generation.
pub fn job_set_sitemap_paths(data: &'static xiv_gen::Data) -> Vec<String> {
    use crate::routes::item_explorer::canonical_job_acronym;
    let mut acronyms: Vec<&'static str> = data
        .class_jobs
        .keys()
        .filter_map(|id| canonical_job_acronym(*id))
        .collect();
    acronyms.sort_unstable();
    acronyms.dedup();

    let mut paths = Vec::new();
    for abbr in acronyms {
        let Some((_, groups)) = marketable_job_sets(data, abbr) else {
            continue;
        };
        let mut ilvls: Vec<i32> = groups.into_iter().map(|g| g.ilvl).collect();
        ilvls.sort_unstable();
        ilvls.dedup();
        for ilvl in ilvls {
            paths.push(format!("/items/jobset/{abbr}/set/{ilvl}"));
        }
    }
    paths
}

/// Aggregated crafting material entry across every craftable item in
/// the set. Each piece contributes its selected recipe once per craft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterialEntry {
    pub id: ItemId,
    pub name: String,
    pub amount: i32,
    /// True for crystal/shard/cluster (see `CRYSTAL_SEARCH_CATEGORY`) —
    /// the UI groups these visually since they're cheap and not really
    /// part of the "ingredient shopping list" most users care about.
    pub is_shard: bool,
}

/// Sum ingredients for the same recipe per wearable piece as Add Project.
/// Several jobs can make the same item. Adding every alternative would
/// overstate the bill of materials. Returns entries sorted
/// non-shards first, then by descending total amount so the busiest
/// material rises to the top.
pub fn aggregate_materials(
    set: &JobSetGroup,
    recipes: &xiv_gen::IdMap<xiv_gen::RecipeId, xiv_gen::Recipe>,
    items: &xiv_gen::IdMap<ItemId, xiv_gen::Item>,
) -> Vec<MaterialEntry> {
    let targets = aggregate_set_targets(set, recipes);
    materials_for_targets(&targets, recipes, items)
}

pub fn materials_for_targets(
    targets: &[(i32, i32)],
    recipes: &xiv_gen::IdMap<xiv_gen::RecipeId, xiv_gen::Recipe>,
    items: &xiv_gen::IdMap<ItemId, xiv_gen::Item>,
) -> Vec<MaterialEntry> {
    let mut totals: BTreeMap<i32, i32> = BTreeMap::new();
    for &(rid, quantity) in targets {
        let Some(recipe) = recipes.get(&xiv_gen::RecipeId(rid)) else {
            continue;
        };
        if quantity <= 0 {
            continue;
        }
        let yield_amount = recipe.amount_result.max(1);
        let runs = (quantity - 1) / yield_amount + 1;
        for (id, amount) in IngredientsIter::new(recipe) {
            *totals.entry(id.0).or_insert(0) += amount * runs;
        }
    }
    let mut entries: Vec<MaterialEntry> = totals
        .into_iter()
        .filter_map(|(id, amount)| {
            let item = items.get(&ItemId(id))?;
            Some(MaterialEntry {
                id: ItemId(id),
                name: item.name.clone(),
                amount,
                is_shard: item.item_search_category == CRYSTAL_SEARCH_CATEGORY,
            })
        })
        .collect();
    entries.sort_by(|a, b| {
        a.is_shard
            .cmp(&b.is_shard)
            .then(b.amount.cmp(&a.amount))
            .then(a.name.cmp(&b.name))
    });
    entries
}

type LowestRecipeByOutput = HashMap<i32, i32>;
static LOWEST_RECIPE_BY_OUTPUT: CachedByData<LowestRecipeByOutput> =
    LazyLock::new(|| RwLock::new(Vec::new()));

fn build_lowest_recipe_by_output(
    recipes: &xiv_gen::IdMap<xiv_gen::RecipeId, xiv_gen::Recipe>,
) -> LowestRecipeByOutput {
    let mut by_item: LowestRecipeByOutput = HashMap::new();
    for recipe in recipes.values() {
        if recipe.item_result <= 0 {
            continue;
        }
        by_item
            .entry(recipe.item_result)
            .and_modify(|existing| {
                if recipe.key_id.0 < *existing {
                    *existing = recipe.key_id.0;
                }
            })
            .or_insert(recipe.key_id.0);
    }
    by_item
}

fn lowest_recipe_by_output(
    recipes: &'static xiv_gen::IdMap<xiv_gen::RecipeId, xiv_gen::Recipe>,
) -> Arc<LowestRecipeByOutput> {
    let key = std::ptr::from_ref(recipes).addr();
    if let Some((_, index)) = LOWEST_RECIPE_BY_OUTPUT
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(k, _)| *k == key)
    {
        return Arc::clone(index);
    }
    let built = Arc::new(build_lowest_recipe_by_output(recipes));
    let mut guard = LOWEST_RECIPE_BY_OUTPUT
        .write()
        .unwrap_or_else(|e| e.into_inner());
    if let Some((_, existing)) = guard.iter().find(|(k, _)| *k == key) {
        return Arc::clone(existing);
    }
    guard.push((key, Arc::clone(&built)));
    built
}

fn aggregate_set_targets_from_index(
    set: &JobSetGroup,
    by_item: &LowestRecipeByOutput,
) -> Vec<(i32, i32)> {
    let mut targets: BTreeMap<i32, i32> = BTreeMap::new();
    for piece in &set.items {
        if let Some(&recipe_id) = by_item.get(&piece.id.0) {
            *targets.entry(recipe_id).or_insert(0) += 1;
        }
    }
    targets.into_iter().collect()
}

fn aggregate_set_targets_linear(
    set: &JobSetGroup,
    recipes: &xiv_gen::IdMap<xiv_gen::RecipeId, xiv_gen::Recipe>,
) -> Vec<(i32, i32)> {
    let selected: HashSet<_> = set.items.iter().map(|p| p.id.0).collect();
    let mut by_item: BTreeMap<i32, i32> = BTreeMap::new();
    for recipe in recipes.values() {
        if recipe.item_result <= 0 || !selected.contains(&recipe.item_result) {
            continue;
        }
        by_item
            .entry(recipe.item_result)
            .and_modify(|existing| {
                if recipe.key_id.0 < *existing {
                    *existing = recipe.key_id.0;
                }
            })
            .or_insert(recipe.key_id.0);
    }
    let mut targets: BTreeMap<i32, i32> = BTreeMap::new();
    for piece in &set.items {
        if let Some(&recipe_id) = by_item.get(&piece.id.0) {
            *targets.entry(recipe_id).or_insert(0) += 1;
        }
    }
    targets.into_iter().collect()
}

fn aggregate_set_targets_cached(
    set: &JobSetGroup,
    recipes: &'static xiv_gen::IdMap<xiv_gen::RecipeId, xiv_gen::Recipe>,
) -> Vec<(i32, i32)> {
    let index = lowest_recipe_by_output(recipes);
    aggregate_set_targets_from_index(set, &index)
}

pub fn aggregate_set_targets(
    set: &JobSetGroup,
    recipes: &xiv_gen::IdMap<xiv_gen::RecipeId, xiv_gen::Recipe>,
) -> Vec<(i32, i32)> {
    // Only `&'static` recipe maps are ever inserted into `LOWEST_RECIPE_BY_OUTPUT`,
    // so an address hit here is guaranteed to refer to that exact immutable map.
    let key = std::ptr::from_ref(recipes).addr();
    if let Some((_, index)) = LOWEST_RECIPE_BY_OUTPUT
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(k, _)| *k == key)
    {
        let index = Arc::clone(index);
        return aggregate_set_targets_from_index(set, &index);
    }
    #[cfg(feature = "ssr")]
    {
        let default_recipes = &xiv_gen_db::data().recipes;
        if std::ptr::eq(recipes, default_recipes) {
            return aggregate_set_targets_cached(set, default_recipes);
        }
    }
    aggregate_set_targets_linear(set, recipes)
}

/// Compact row used by both the main materials grid and the shards
/// section. Inlines an icon, name, quantity, and cheapest NQ price so
/// the user can eyeball "how much will this set cost in ingredients?"
fn material_row(m: MaterialEntry) -> impl IntoView {
    let i18n = use_i18n();
    let id = m.id.0;
    let name = m.name.clone();
    let copy_name = m.name.clone();
    let amount = m.amount;
    view! {
        <div class="flex flex-row items-center gap-1 p-2 rounded-lg panel \
                    border border-white/5 hover:border-brand-500/30 transition-colors">
            <AppLink
                href=format!("/item/{}", id)
                attr:class="group flex flex-row items-center gap-2 min-w-0 flex-1"
            >
                <div class="shrink-0 flex items-center justify-center w-8 h-8">
                    <ItemIcon item_id=id icon_size=IconSize::Small />
                </div>
                <div class="flex flex-col min-w-0 flex-1">
                    <span class="font-medium text-xs leading-snug line-clamp-1 group-hover:text-brand-300 transition-colors">
                        {name}
                    </span>
                    <div class="flex flex-row items-center gap-1.5 text-[10px] text-[color:var(--color-text-muted)]">
                        <span>"× "{amount}</span>
                        <span>"•"</span>
                        <CheapestPrice item_id=xiv_gen::ItemId(id) show_hq=false />
                    </div>
                </div>
            </AppLink>
            <div
                class="shrink-0 p-1 rounded hover:bg-white/10 text-[color:var(--color-text-muted)] hover:text-[color:var(--color-text)] transition-colors"
                title=t_string!(i18n, item_explorer_copy_name).to_string()
            >
                <Clipboard clipboard_text=copy_name />
            </div>
        </div>
    }
    .into_any()
}

#[component]
pub fn JobSetDetail() -> impl IntoView {
    let i18n = use_i18n();
    let params = use_params_map();
    let data = tracked_data();
    let (home_world, _) = use_home_world();

    // Resolve the job acronym from the route, same as `JobItems` does.
    let canonical_abbr = Memo::new(move |_| {
        let raw = params().get("jobset").map(|s| s.to_string())?;
        resolve_jobset_param(data, &raw)
    });

    let target_ilvl = Memo::new(move |_| {
        params()
            .get("ilvl")
            .as_ref()
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(0)
    });

    let group = Memo::new(move |_| {
        let abbr = canonical_abbr.get()?;
        find_cached_set_for_job(data, &abbr, target_ilvl.get())
    });

    let materials = Memo::new(move |_| {
        let g = group.get()?;
        let _ = lowest_recipe_by_output(&data.recipes);
        Some(aggregate_materials(&g, &data.recipes, &data.items))
    });

    // Home-world-only listings: a separate Resource keyed off the
    // user's `use_home_world` selection. Lives behind a Suspense so
    // SSR works without forcing us to wait for the user's cookie to
    // flush. Returns `None` when the cookie isn't set, which the
    // view renders as a "—" placeholder.
    let home_world_listings = Resource::new(
        move || home_world.get().map(|w| w.name),
        move |world_name| async move {
            let world_name = world_name?;
            get_cheapest_listings(&world_name)
                .await
                .ok()
                .map(CheapestListingsMap::from)
        },
    );

    // Default-zone listings already live in app context — reuse them.
    let cheapest_prices = use_context::<CheapestPrices>();
    let default_zone_listings = cheapest_prices.map(|p| p.demand());

    let set_stem = Signal::derive(move || group.get().map(|g| g.stem).unwrap_or_default());
    // Show the visitor's localized abbreviation, not the canonical English
    // acronym the route is keyed on — a German player browsing Krieger gear
    // should not see the heading read "WAR".
    let job_name = Memo::new(move |_| {
        params()
            .get("jobset")
            .as_ref()
            .and_then(|raw| jobset_display_label(data, raw))
            .or_else(|| canonical_abbr.get())
            .unwrap_or_else(|| t_string!(i18n, job_set_default).to_string())
    });
    let back_href = Memo::new(move |_| {
        format!(
            "/items/jobset/{}",
            params()
                .get("jobset")
                .as_ref()
                .map(|s| s.to_string())
                .unwrap_or_default()
        )
    });

    // Add-to-list payloads. Set pieces: every item in the group at qty
    // 1. Materials: every aggregated (non-zero) ingredient at its summed
    // amount. Each is a Signal so the modal can snapshot it on open.
    let set_entries: Signal<Vec<(ItemId, i32)>> = Signal::derive(move || {
        group
            .get()
            .map(|g| g.items.into_iter().map(|i| (i.id, 1)).collect())
            .unwrap_or_default()
    });
    let set_craft_targets: Signal<Vec<(i32, i32)>> = Signal::derive(move || {
        group
            .get()
            .map(|g| aggregate_set_targets_cached(&g, &data.recipes))
            .unwrap_or_default()
    });
    let material_entries: Signal<Vec<(ItemId, i32)>> = Signal::derive(move || {
        materials
            .get()
            .map(|ms| ms.into_iter().map(|m| (m.id, m.amount)).collect())
            .unwrap_or_default()
    });
    let has_materials = Memo::new(move |_| materials.get().is_some_and(|m| !m.is_empty()));

    // Defer the price-resource-driven materials totals until after the first
    // client render. The default-zone column reads the shared `CheapestPrices`
    // resource (via `demand()`) and the home-world column reads
    // `home_world_listings`, both via `.with()`/`.get()` — which (same gotcha
    // as #740/#742) do NOT subscribe-and-suspend the wrapping `<Suspense>`. So
    // SSR renders the body with the resource pending (`total`/`shard_total`
    // both `None`, so the `match` arm collapses to `()`), while the first CSR
    // hydration render sees the serialised/resolved resource and may emit the
    // extra "with shards" `<div>`. That structural divergence trips tachys'
    // walker at `tachys-0.2.15/src/hydration.rs:227` (`failed_to_cast_text_node`,
    // the post-debug-strip `unreachable!()`) and cascades into the
    // `RefCell already borrowed` panic from the wasm-bindgen-futures executor —
    // the `/items/jobset/<JOB>/set/<ilvl>` mirror of the cluster #740
    // (`<CheapestPrice>`) and #742 (`<RelatedItems>`) already fixed. An
    // `Effect`-driven `hydrated` flag (effects run client-only, after the first
    // render) makes SSR and the first CSR render both emit the Suspense-fallback
    // shape, so the trees agree; a frame later the effect fires and the totals
    // swap in reactively. The sibling `set_total` columns below only render a
    // structurally-stable `<GilOrDash>`, so they don't need the gate.
    let hydrated = RwSignal::new(false);
    Effect::new(move |_| {
        hydrated.set(true);
    });

    let canonical_href = move || {
        let abbr = canonical_abbr
            .get()
            .or_else(|| params().get("jobset").map(|s| s.to_string()))
            .unwrap_or_default();
        format!(
            "https://ultros.app/items/jobset/{abbr}/set/{}",
            target_ilvl.get()
        )
    };

    view! {
        <MetaCanonical href=canonical_href />
        <MetaTitle title=move || t_string!(i18n, job_set_detail_title).to_string().replace("%set%", &set_stem()) />
        <MetaDescription text=move || t_string!(i18n, job_set_detail_desc).to_string().replace("%set%", &set_stem()) />

        <div class="flex flex-col gap-4">
            <div>
                <AppLink href=back_href attr:class="btn-ghost inline-flex text-sm">
                    {move || t_string!(i18n, job_set_detail_back).to_string().replace("%job%", &job_name())}
                </AppLink>
            </div>
            // Keep the header outside price boundaries, and refresh its static
            // text props when client navigation changes the set or locale.
            {move || {
                let stem = set_stem.get();
                let mut title = format!(
                    "{} · {} {}",
                    if stem.is_empty() { t_string!(i18n, job_set_default).to_string() } else { stem },
                    t_string!(i18n, item_explorer_ilvl_prefix),
                    target_ilvl.get(),
                );
                if let Some(level) = group.with(|g| g.as_ref().and_then(|g| g.level_equip)) {
                    title.push_str(" · ");
                    title.push_str(
                        &t_string!(i18n, job_set_card_equip_level)
                            .to_string()
                            .replace("%level%", &level.to_string()),
                    );
                }
                view! {
                    <ToolHeader
                        title=title
                        summary=t_string!(i18n, job_set_detail_tool_summary).to_string()
                        context=t_string!(i18n, job_set_detail_tool_context).to_string()
                    >
                        <Show when=move || !set_entries.get().is_empty()>
                            <AddSetToList
                                button_label=Signal::derive(move || t_string!(i18n, job_set_detail_add_set_button).to_string())
                                tooltip=Signal::derive(move || t_string!(i18n, job_set_detail_add_set_tooltip).to_string())
                                modal_title=Signal::derive(move || t_string!(i18n, job_set_detail_add_set_modal_title).to_string())
                                subject=Signal::derive(move || set_stem.get())
                                entries=set_entries
                                craft_targets=set_craft_targets
                            />
                        </Show>
                        <Show when=move || has_materials.get()>
                            <AddSetToList
                                button_label=Signal::derive(move || t_string!(i18n, job_set_detail_add_materials_button).to_string())
                                tooltip=Signal::derive(move || t_string!(i18n, job_set_detail_add_materials_tooltip).to_string())
                                modal_title=Signal::derive(move || t_string!(i18n, job_set_detail_add_materials_modal_title).to_string())
                                subject=Signal::derive(move || set_stem.get())
                                entries=material_entries
                            />
                        </Show>
                    </ToolHeader>
                }
            }}

            // Per-slot grid, every piece in the set with its NQ/HQ
            // cheapest from the user's active price zone.
            {move || match group.get() {
                None => view! { <div class="text-[color:var(--color-text-muted)] italic">"—"</div> }.into_any(),
                Some(g) => {
                    view! {
                        <div class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 2xl:grid-cols-4 gap-3">
                            {g.items.into_iter().map(|item| {
                                let item_id = item.id.0;
                                let item_name = item.name.clone();
                                let copy_name = item.name.clone();
                                let slot = slot_label_from_name(&item_name);
                                view! {
                                    <div class="flex flex-col p-3 rounded-lg panel border border-white/5">
                                        <div class="flex flex-row items-center gap-3 mb-2">
                                            <AppLink
                                                href=format!("/item/{}", item_id)
                                                attr:class="shrink-0 flex items-center justify-center w-12 h-12"
                                            >
                                                <ItemIcon item_id=item_id icon_size=IconSize::Medium />
                                            </AppLink>
                                            <div class="flex flex-col min-w-0">
                                                {if let Some(label) = slot {
                                                    view! {
                                                        <span class="text-[10px] font-bold uppercase tracking-wider px-1.5 py-0.5 rounded bg-brand-500/15 text-brand-300 self-start mb-1">
                                                            {label}
                                                        </span>
                                                    }.into_any()
                                                } else {
                                                    ().into_any()
                                                }}
                                                <div class="flex flex-row items-start gap-1 min-w-0">
                                                    <AppLink
                                                        href=format!("/item/{}", item_id)
                                                        attr:class="font-medium text-sm leading-snug \
                                                                   hover:text-brand-300 transition-colors line-clamp-2"
                                                    >
                                                        {item_name}
                                                    </AppLink>
                                                    <div
                                                        class="shrink-0 p-1 rounded hover:bg-white/10 text-[color:var(--color-text-muted)] hover:text-[color:var(--color-text)] transition-colors"
                                                        title=t_string!(i18n, item_explorer_copy_name).to_string()
                                                    >
                                                        <Clipboard clipboard_text=copy_name />
                                                    </div>
                                                </div>
                                            </div>
                                        </div>
                                        <div class="flex flex-col gap-1.5 mt-1 pt-2 border-t border-white/5 text-sm">
                                            <CheapestPrice item_id=xiv_gen::ItemId(item_id) show_hq=false label=t_string!(i18n, nq).to_string() />
                                            <CheapestPrice item_id=xiv_gen::ItemId(item_id) show_hq=true label=t_string!(i18n, hq).to_string() />
                                        </div>
                                    </div>
                                }
                            }).collect::<Vec<_>>()}
                        </div>
                    }
                    .into_any()
                }
            }}

            // Aggregated crafting materials across every craftable
            // piece in the set. Hidden entirely when no item in the
            // set has a recipe (raid drops, vendor gear, etc.).
            {move || {
                let entries = materials.get().unwrap_or_default();
                if entries.is_empty() {
                    return ().into_any();
                }
                let main: Vec<_> = entries.iter().filter(|e| !e.is_shard).cloned().collect();
                let shards: Vec<_> = entries.iter().filter(|e| e.is_shard).cloned().collect();
                let entries_for_default = entries.clone();
                let entries_for_home = entries.clone();
                view! {
                    <div class="mt-4">
                        <h4 class="text-base font-bold mb-2">{t!(i18n, job_set_detail_materials_heading)}</h4>
                        <p class="text-xs text-[color:var(--color-text-muted)] mb-3">
                            {t!(i18n, job_set_detail_materials_desc)}
                        </p>

                        <div class="grid grid-cols-1 md:grid-cols-2 gap-3 mb-3">
                            <div class="panel p-3 rounded-lg border border-white/5">
                                <div class="text-[10px] font-bold uppercase tracking-wider text-[color:var(--color-text-muted)] mb-1">
                                    {t!(i18n, job_set_detail_materials_total_default_zone)}
                                </div>
                                <Suspense fallback=move || view! { <span class="text-[color:var(--color-text-muted)]">"…"</span> }>
                                    {
                                        let entries_for_total = entries_for_default;
                                        move || {
                                            if !hydrated.get() {
                                                return view! { <span class="text-[color:var(--color-text-muted)]">"…"</span> }.into_any();
                                            }
                                            let entries = entries_for_total.clone();
                                            let total = default_zone_listings.and_then(|listings| {
                                                listings.with(|data| match data {
                                                    Some(Ok(map)) => materials_total(&entries, map, false),
                                                    _ => None,
                                                })
                                            });
                                            let shard_total = default_zone_listings.and_then(|listings| {
                                                listings.with(|data| match data {
                                                    Some(Ok(map)) => materials_total(&entries, map, true),
                                                    _ => None,
                                                })
                                            });
                                            view! {
                                                <div class="text-lg font-bold">
                                                    <GilOrDash amount=total.map(|t| t as i32) />
                                                </div>
                                                {match (shard_total, total) {
                                                    (Some(with_shards), Some(no_shards)) if with_shards > no_shards => view! {
                                                        <div class="text-[11px] text-[color:var(--color-text-muted)]">
                                                            {t!(i18n, job_set_detail_materials_total_with_crystals)} " "
                                                            <Gil amount=with_shards as i32 />
                                                        </div>
                                                    }.into_any(),
                                                    _ => ().into_any(),
                                                }}
                                            }.into_any()
                                        }
                                    }
                                </Suspense>
                            </div>
                            <div class="panel p-3 rounded-lg border border-white/5">
                                <div class="text-[10px] font-bold uppercase tracking-wider text-[color:var(--color-text-muted)] mb-1">
                                    {t!(i18n, job_set_detail_materials_total_home_world)}
                                </div>
                                <Suspense fallback=move || view! { <span class="text-[color:var(--color-text-muted)]">"…"</span> }>
                                    {
                                        let entries_for_total = entries_for_home;
                                        move || {
                                            if !hydrated.get() {
                                                return view! { <span class="text-[color:var(--color-text-muted)]">"…"</span> }.into_any();
                                            }
                                            let entries = entries_for_total.clone();
                                            let total = home_world_listings
                                                .get()
                                                .flatten()
                                                .as_ref()
                                                .and_then(|map| materials_total(&entries, map, false));
                                            let shard_total = home_world_listings
                                                .get()
                                                .flatten()
                                                .as_ref()
                                                .and_then(|map| materials_total(&entries, map, true));
                                            view! {
                                                <div class="text-lg font-bold">
                                                    <GilOrDash amount=total.map(|t| t as i32) />
                                                </div>
                                                {match (shard_total, total) {
                                                    (Some(with_shards), Some(no_shards)) if with_shards > no_shards => view! {
                                                        <div class="text-[11px] text-[color:var(--color-text-muted)]">
                                                            {t!(i18n, job_set_detail_materials_total_with_crystals)} " "
                                                            <Gil amount=with_shards as i32 />
                                                        </div>
                                                    }.into_any(),
                                                    _ => ().into_any(),
                                                }}
                                            }.into_any()
                                        }
                                    }
                                </Suspense>
                            </div>
                        </div>

                        <div class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 2xl:grid-cols-4 gap-2">
                            {main.into_iter().map(material_row).collect::<Vec<_>>()}
                        </div>
                        {if !shards.is_empty() {
                            view! {
                                <div class="mt-3 pt-3 border-t border-white/5">
                                    <div class="text-xs uppercase tracking-wider text-[color:var(--color-text-muted)] mb-2">
                                        {t!(i18n, job_set_detail_materials_crystals)}
                                    </div>
                                    <div class="grid grid-cols-2 sm:grid-cols-3 lg:grid-cols-4 2xl:grid-cols-6 gap-2">
                                        {shards.into_iter().map(material_row).collect::<Vec<_>>()}
                                    </div>
                                </div>
                            }.into_any()
                        } else {
                            ().into_any()
                        }}
                    </div>
                }.into_any()
            }}

            // Side-by-side totals. The default-zone column uses the
            // shared CheapestPrices resource; the home-world column
            // fetches its own listings keyed on `use_home_world()`.
            <div class="grid grid-cols-1 md:grid-cols-2 gap-4 mt-4">
                <div class="panel p-4 rounded-xl border border-white/5">
                    <div class="text-xs font-bold uppercase tracking-wider text-[color:var(--color-text-muted)] mb-1">
                        {t!(i18n, job_set_detail_set_total)}
                    </div>
                    <div class="text-xl font-bold">
                        <Suspense fallback=move || view! { <span class="text-[color:var(--color-text-muted)]">"…"</span> }>
                            {move || {
                                let total = group.get().and_then(|g| {
                                    let listings = default_zone_listings?;
                                    listings.with(|data| match data {
                                        Some(Ok(map)) => set_total(&g, map, false),
                                        _ => None,
                                    })
                                });
                                view! { <GilOrDash amount=total.map(|t| t as i32) /> }
                            }}
                        </Suspense>
                    </div>
                </div>
                <div class="panel p-4 rounded-xl border border-white/5">
                    <div class="text-xs font-bold uppercase tracking-wider text-[color:var(--color-text-muted)] mb-1">
                        {t!(i18n, job_set_detail_home_world_total)}
                    </div>
                    <div class="text-xl font-bold">
                        <Suspense fallback=move || view! { <span class="text-[color:var(--color-text-muted)]">"…"</span> }>
                            {move || {
                                let total = group.get().and_then(|g| {
                                    home_world_listings
                                        .get()
                                        .flatten()
                                        .as_ref()
                                        .and_then(|map| set_total(&g, map, false))
                                });
                                view! { <GilOrDash amount=total.map(|t| t as i32) /> }
                            }}
                        </Suspense>
                    </div>
                </div>
            </div>
            <div class="app-inline-ad mt-4">
                <div class="w-full flex justify-center">
                    <Ad
                        class="ad-banner-ins"
                        ad_slot=ad_slots::CONTENT_INLINE
                        placement="job_set_detail"
                        lazy=true
                    />
                </div>
            </div>
        </div>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ultros_api_types::cheapest_listings::{
        CheapestListingData, CheapestListingMapKey, CheapestListingsMap,
    };
    use xiv_gen::{Item, ItemId, Recipe, RecipeId};

    fn item(id: i32, name: &str) -> GroupableItem {
        GroupableItem {
            id: ItemId(id),
            name: name.to_string(),
            ilvl: 770,
            level_equip: 100,
        }
    }

    fn make_item(
        id: i32,
        name: &str,
        ilvl: i32,
        class_job_category: i32,
        item_search_category: i32,
    ) -> Item {
        Item {
            key_id: ItemId(id),
            name: name.to_string(),
            description: String::new(),
            icon: 0,
            item_ui_category: 0,
            item_search_category,
            base_param: [0; 6],
            base_param_value: [0; 6],
            base_param_special: [0; 6],
            base_param_value_special: [0; 6],
            item_sort_category: 0,
            level_item: ilvl,
            subcategory_sort: 0,
            level_equip: 0,
            can_be_hq: true,
            is_collectable: false,
            price_mid: 0,
            price_low: 0,
            stack_size: 1,
            class_job_category,
        }
    }

    fn map_with(rows: &[(i32, bool, i32)]) -> CheapestListingsMap {
        let mut map = HashMap::new();
        for (item_id, hq, price) in rows {
            map.insert(
                CheapestListingMapKey {
                    hq: *hq,
                    item_id: *item_id,
                },
                CheapestListingData {
                    price: *price,
                    world_id: 1,
                },
            );
        }
        CheapestListingsMap { map }
    }

    #[test]
    fn detail_set_total_picks_lowest_of_nq_and_hq_per_item() {
        // Same contract the JobSetCard total uses; keeping a copy
        // of the test here means the detail-page math is independently
        // covered if the helpers ever drift.
        let group = JobSetGroup {
            stem: "x".to_string(),
            ilvl: 770,
            level_equip: Some(100),
            items: vec![item(1, "a"), item(2, "b")],
        };
        let prices = map_with(&[(1, false, 100), (1, true, 200), (2, true, 50)]);
        assert_eq!(set_total(&group, &prices, false), Some(150));
    }

    #[test]
    fn detail_set_total_none_when_map_is_empty() {
        let group = JobSetGroup {
            stem: "x".to_string(),
            ilvl: 770,
            level_equip: Some(100),
            items: vec![item(1, "a")],
        };
        assert_eq!(set_total(&group, &map_with(&[]), false), None);
    }

    #[test]
    fn slot_label_recognises_courtly_lover_striking_set() {
        // The exact piece names from the FFXIV CSV at iLvl 770 SAM
        // gear. If any of these stop labelling we lose the per-tile
        // chip on the detail page, which is the whole point of the
        // feature.
        assert_eq!(
            slot_label_from_name("Courtly Lover's Temple Chain of Striking"),
            Some("HEAD")
        );
        assert_eq!(
            slot_label_from_name("Courtly Lover's Cloak of Striking"),
            Some("CHEST")
        );
        assert_eq!(
            slot_label_from_name("Courtly Lover's Armguards of Striking"),
            Some("HANDS")
        );
        assert_eq!(
            slot_label_from_name("Courtly Lover's Brais of Striking"),
            Some("LEGS")
        );
        assert_eq!(
            slot_label_from_name("Courtly Lover's Boots of Striking"),
            Some("FEET")
        );
    }

    #[test]
    fn slot_label_for_tank_fending_set() {
        // Surcoat + Hairpin + Gauntlets + Breeches + Boots is the
        // tank flavour of the Dawntrail crafted set.
        assert_eq!(
            slot_label_from_name("Courtly Lover's Hairpin of Fending"),
            Some("HEAD")
        );
        assert_eq!(
            slot_label_from_name("Courtly Lover's Surcoat of Fending"),
            Some("CHEST")
        );
        assert_eq!(
            slot_label_from_name("Courtly Lover's Gauntlets of Fending"),
            Some("HANDS")
        );
        assert_eq!(
            slot_label_from_name("Courtly Lover's Breeches of Fending"),
            Some("LEGS")
        );
        assert_eq!(
            slot_label_from_name("Courtly Lover's Boots of Fending"),
            Some("FEET")
        );
    }

    #[test]
    fn slot_label_accessories_and_weapons() {
        assert_eq!(
            slot_label_from_name("Courtly Lover's Shield"),
            Some("OFF-HAND")
        );
        assert_eq!(
            slot_label_from_name("Courtly Lover's Sword"),
            Some("WEAPON")
        );
        assert_eq!(
            slot_label_from_name("Courtly Lover's Blade"),
            Some("WEAPON")
        );
        assert_eq!(slot_label_from_name("Earring of Fending"), Some("EAR"));
        assert_eq!(slot_label_from_name("Choker of Slaying"), Some("NECK"));
        assert_eq!(slot_label_from_name("Bracelet of Striking"), Some("WRIST"));
        assert_eq!(slot_label_from_name("Ring of Casting"), Some("RING"));
    }

    #[test]
    fn slot_label_returns_none_for_unknown_pattern() {
        // Random non-equipment items shouldn't get a label. This
        // keeps the chip honest — better to omit than mislabel.
        assert_eq!(slot_label_from_name("Garlean Fiber"), None);
        assert_eq!(slot_label_from_name("Adamantite Ingot"), None);
    }

    #[test]
    fn find_set_skips_non_market_items_to_avoid_polluting_bucket() {
        // Regression for /items/jobset/SAM/set/770 rendering empty:
        // when items at the same iLvl are NOT on the market (raid
        // drops with item_search_category == 0), they used to leak
        // into the LCP-based grouping and either change the stem or
        // collapse it to whitespace, so the detail page's
        // `.find(|g| g.ilvl == 770)` returned None. The helper now
        // applies the same `item_search_category > 0` filter the
        // parent JobItems route uses by default.
        const SAM_CAT: i32 = 65; // Striking — anything SAM-equippable
        let items = [
            make_item(
                1,
                "Courtly Lover's Temple Chain of Striking",
                770,
                SAM_CAT,
                9820,
            ),
            make_item(2, "Courtly Lover's Cloak of Striking", 770, SAM_CAT, 9821),
            make_item(
                3,
                "Courtly Lover's Armguards of Striking",
                770,
                SAM_CAT,
                9822,
            ),
            make_item(4, "Courtly Lover's Brais of Striking", 770, SAM_CAT, 9823),
            make_item(5, "Courtly Lover's Boots of Striking", 770, SAM_CAT, 9824),
            // Non-market raid drops at the same iLvl with a totally
            // different name. Pre-fix, these were keeping the grouper
            // from picking up "Courtly Lover's" as the common prefix.
            make_item(101, "Sky Lemures' Mask of Striking", 770, SAM_CAT, 0),
            make_item(102, "Sky Lemures' Top of Striking", 770, SAM_CAT, 0),
            make_item(103, "Sky Lemures' Bottoms of Striking", 770, SAM_CAT, 0),
        ];

        let group = find_set_for_job(items.iter(), |it| it.class_job_category == SAM_CAT, 770)
            .expect("770 set must resolve");
        assert_eq!(group.stem, "Courtly Lover's");
        assert_eq!(group.items.len(), 5);
        let mut got_ids: Vec<i32> = group.items.iter().map(|i| i.id.0).collect();
        got_ids.sort();
        assert_eq!(got_ids, vec![1, 2, 3, 4, 5]);
    }

    #[test]
    fn find_set_returns_stable_item_order_for_hydration() {
        // If the detail grid order changes between the SSR render and
        // hydration, Leptos can pair an item's icon/link href with a
        // neighboring item's name — so the order must not depend on how the
        // caller happened to enumerate the items.
        const SAM_CAT: i32 = 65;
        let items = [
            make_item(5, "Courtly Lover's Boots of Striking", 770, SAM_CAT, 9824),
            make_item(2, "Courtly Lover's Cloak of Striking", 770, SAM_CAT, 9821),
            make_item(
                1,
                "Courtly Lover's Temple Chain of Striking",
                770,
                SAM_CAT,
                9820,
            ),
            make_item(4, "Courtly Lover's Brais of Striking", 770, SAM_CAT, 9823),
            make_item(
                3,
                "Courtly Lover's Armguards of Striking",
                770,
                SAM_CAT,
                9822,
            ),
        ];

        let group = find_set_for_job(items.iter(), |it| it.class_job_category == SAM_CAT, 770)
            .expect("770 set must resolve");
        let got_names: Vec<_> = group.items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(
            got_names,
            vec![
                "Courtly Lover's Armguards of Striking",
                "Courtly Lover's Boots of Striking",
                "Courtly Lover's Brais of Striking",
                "Courtly Lover's Cloak of Striking",
                "Courtly Lover's Temple Chain of Striking",
            ]
        );
    }

    #[test]
    fn find_set_excludes_ornate_variant_from_set_and_total() {
        // Regression for /items/jobset/samurai/set/770: the set carried
        // both "Courtly Lover's Cloak of Striking" AND "Ornate Courtly
        // Lover's Cloak of Striking" — two chest pieces, with the Ornate
        // one legitimately listed around 16M gil — so the set total read
        // ~16.7M instead of the ~760k a wearable set actually costs.
        const SAM_CAT: i32 = 65;
        let items = [
            make_item(1, "Courtly Lover's Cloak of Striking", 770, SAM_CAT, 9821),
            make_item(2, "Courtly Lover's Brais of Striking", 770, SAM_CAT, 9823),
            make_item(
                3,
                "Ornate Courtly Lover's Cloak of Striking",
                770,
                SAM_CAT,
                9821,
            ),
        ];

        let group = find_set_for_job(items.iter(), |it| it.class_job_category == SAM_CAT, 770)
            .expect("770 set must resolve");
        assert_eq!(group.stem, "Courtly Lover's");
        let mut got_ids: Vec<i32> = group.items.iter().map(|i| i.id.0).collect();
        got_ids.sort();
        assert_eq!(got_ids, vec![1, 2], "ornate variant must not join the set");

        // And the total only counts the wearable pieces.
        let prices = map_with(&[
            (1, true, 100_000),
            (2, true, 100_000),
            (3, true, 16_000_000),
        ]);
        assert_eq!(set_total(&group, &prices, false), Some(200_000));
    }

    #[test]
    fn find_set_returns_none_for_unknown_ilvl() {
        const SAM_CAT: i32 = 65;
        let items = [
            make_item(1, "Courtly Lover's Cloak of Striking", 770, SAM_CAT, 9821),
            make_item(2, "Courtly Lover's Brais of Striking", 770, SAM_CAT, 9823),
        ];
        // No 600-iLvl set in the fixture.
        assert!(
            find_set_for_job(items.iter(), |it| it.class_job_category == SAM_CAT, 600).is_none()
        );
    }

    #[test]
    fn find_set_ignores_items_outside_the_job() {
        // Tank items at 770 must NOT bleed into a SAM detail page.
        const SAM_CAT: i32 = 65;
        const TANK_CAT: i32 = 66;
        let items = [
            make_item(1, "Courtly Lover's Cloak of Striking", 770, SAM_CAT, 9821),
            make_item(2, "Courtly Lover's Brais of Striking", 770, SAM_CAT, 9823),
            // Fending pieces — different class_job_category, so the
            // job-filter rejects them before grouping runs.
            make_item(
                10,
                "Courtly Lover's Surcoat of Fending",
                770,
                TANK_CAT,
                9811,
            ),
            make_item(
                11,
                "Courtly Lover's Breeches of Fending",
                770,
                TANK_CAT,
                9813,
            ),
            make_item(12, "Courtly Lover's Boots of Fending", 770, TANK_CAT, 9814),
        ];

        let group = find_set_for_job(items.iter(), |it| it.class_job_category == SAM_CAT, 770)
            .expect("SAM 770 set");
        // The Fending pieces don't appear, even though they share the
        // "Courtly Lover's" stem at the same iLvl.
        assert_eq!(group.items.len(), 2);
        for item in &group.items {
            assert!(!item.name.contains("Fending"));
        }
    }

    fn make_recipe(id: i32, result: i32, ingredients: &[(i32, i32)]) -> Recipe {
        let mut ing = [0i32; 8];
        let mut amt = [0i32; 8];
        for (i, (iid, q)) in ingredients.iter().enumerate() {
            ing[i] = *iid;
            amt[i] = *q;
        }
        Recipe {
            key_id: RecipeId(id),
            item_result: result,
            amount_result: 1,
            ingredient: ing,
            amount_ingredient: amt,
            craft_type: 0,
            recipe_level_table: 0,
        }
    }

    #[test]
    fn aggregate_materials_sums_across_recipes_and_demotes_shards() {
        let set = JobSetGroup {
            stem: "Courtly Lover's".to_string(),
            ilvl: 770,
            level_equip: Some(100),
            items: vec![item(1, "Cloak"), item(2, "Brais")],
        };
        // Item 1 needs 2 fiber + 3 shards; item 2 needs 1 fiber + 5 shards.
        // Item 99 is a different set's recipe — must NOT contribute.
        let recipes: xiv_gen::IdMap<RecipeId, Recipe> = [
            (RecipeId(10), make_recipe(10, 1, &[(100, 2), (59, 3)])),
            (RecipeId(11), make_recipe(11, 2, &[(100, 1), (59, 5)])),
            (RecipeId(12), make_recipe(12, 99, &[(100, 1000)])),
            // A second recipe for the same piece must not double-charge it.
            (RecipeId(13), make_recipe(13, 1, &[(100, 999)])),
        ]
        .into_iter()
        .collect();
        let items: xiv_gen::IdMap<ItemId, Item> = [
            (ItemId(100), make_item(100, "Garlean Fiber", 0, 0, 51)),
            (
                ItemId(59),
                make_item(59, "Wind Shard", 0, 0, CRYSTAL_SEARCH_CATEGORY),
            ),
        ]
        .into_iter()
        .collect();

        let entries = aggregate_materials(&set, &recipes, &items);
        assert_eq!(entries.len(), 2);
        // Non-shards first, then by descending qty.
        assert_eq!(entries[0].id, ItemId(100));
        assert_eq!(entries[0].amount, 3);
        assert!(!entries[0].is_shard);
        assert_eq!(entries[1].id, ItemId(59));
        assert_eq!(entries[1].amount, 8);
        assert!(entries[1].is_shard);
    }

    #[test]
    fn aggregate_materials_empty_when_no_recipe_matches_set() {
        let set = JobSetGroup {
            stem: "Vendor".to_string(),
            ilvl: 100,
            level_equip: Some(100),
            items: vec![item(500, "Vendor Sword")],
        };
        let recipes: xiv_gen::IdMap<RecipeId, Recipe> = xiv_gen::IdMap::new();
        let items: xiv_gen::IdMap<ItemId, Item> = xiv_gen::IdMap::new();
        assert!(aggregate_materials(&set, &recipes, &items).is_empty());
    }

    fn material(id: i32, amount: i32, is_shard: bool) -> MaterialEntry {
        MaterialEntry {
            id: ItemId(id),
            name: format!("m{id}"),
            amount,
            is_shard,
        }
    }

    #[test]
    fn materials_total_sums_amount_times_unit_price_and_excludes_shards_by_default() {
        // 2 fiber @ 100g + 5 fiber @ 0g (missing) + 10 shards @ 5g.
        // Default (include_shards=false): 2*100 = 200. Missing items
        // contribute 0 but don't flip had_any to false on their own.
        let materials = vec![
            material(100, 2, false),
            material(101, 5, false),
            material(59, 10, true),
        ];
        let prices = map_with(&[(100, false, 100), (59, false, 5)]);
        assert_eq!(materials_total(&materials, &prices, false), Some(200));
        // With shards: 200 + 10*5 = 250.
        assert_eq!(materials_total(&materials, &prices, true), Some(250));
    }

    #[test]
    fn materials_total_none_when_no_listings() {
        // Every material is missing a listing — nothing to total.
        let materials = vec![material(100, 2, false), material(101, 5, false)];
        let prices = map_with(&[]);
        assert_eq!(materials_total(&materials, &prices, false), None);
    }

    fn marketable_job_sets_brute_force(
        data: &xiv_gen::Data,
        job: &str,
    ) -> Option<(String, Vec<JobSetGroup>)> {
        use crate::routes::item_explorer::{collect_job_items_sorted, resolve_jobset_param};
        let abbr = resolve_jobset_param(data, job)?;
        let projections = collect_job_items_sorted(data, &abbr, true)
            .into_iter()
            .filter(|(_, item)| item.level_item > 0)
            .map(|(id, item)| GroupableItem {
                id: *id,
                name: item.name.clone(),
                ilvl: item.level_item,
                level_equip: item.level_equip,
            })
            .collect();
        Some((abbr, group_into_sets(projections).0))
    }

    #[test]
    fn indexed_marketable_job_sets_match_brute_force_across_jobs_and_locales() {
        for lang in [
            xiv_gen::Language::En,
            xiv_gen::Language::Ja,
            xiv_gen::Language::De,
        ] {
            let data = xiv_gen_db::data_for(lang);
            for job in [
                "PLD", "SAM", "WHM", "BLM", "CRP", "MIN", "VPR", "PCT", "NOTAJOB",
            ] {
                let expected = marketable_job_sets_brute_force(data, job);
                let first = marketable_job_sets(data, job);
                let second = marketable_job_sets(data, job);
                assert_eq!(first, expected, "first call mismatch for {lang:?} {job}");
                assert_eq!(second, expected, "cached call mismatch for {lang:?} {job}");
            }
        }
    }

    #[test]
    fn cached_find_set_matches_brute_force_find_set_for_job() {
        let data = xiv_gen_db::data();
        for abbr in ["PLD", "SAM", "WHM", "CRP"] {
            let job_categories: HashSet<_> = data
                .class_job_categorys
                .iter()
                .filter(|(_id, c)| job_category_lookup(c, abbr))
                .map(|(id, _)| *id)
                .collect();
            let (_, groups) = marketable_job_sets(data, abbr).expect("valid job");
            let mut ilvls: Vec<i32> = groups.iter().map(|g| g.ilvl).take(12).collect();
            ilvls.extend([0, 9999]);
            for ilvl in ilvls {
                let expected = find_set_for_job(
                    data.items.values(),
                    |item| job_categories.contains(&ClassJobCategoryId(item.class_job_category)),
                    ilvl,
                );
                let got = find_cached_set_for_job(data, abbr, ilvl);
                assert_eq!(got, expected, "set mismatch for {abbr} ilvl {ilvl}");
            }
        }
    }

    #[test]
    fn indexed_aggregate_set_targets_matches_linear_scan() {
        let data = xiv_gen_db::data();
        for abbr in ["PLD", "SAM", "WHM", "CRP"] {
            let (_, groups) = marketable_job_sets(data, abbr).expect("valid job");
            for group in groups.iter().take(15) {
                let expected = aggregate_set_targets_linear(group, &data.recipes);
                assert_eq!(
                    aggregate_set_targets(group, &data.recipes),
                    expected,
                    "aggregate_set_targets mismatch for {abbr} ilvl {}",
                    group.ilvl
                );
                assert_eq!(
                    aggregate_set_targets_cached(group, &data.recipes),
                    expected,
                    "aggregate_set_targets_cached mismatch for {abbr} ilvl {}",
                    group.ilvl
                );
            }
        }
    }
}
