//! Compact, immutable client-side search index for Topcoat's global search box.
//!
//! Built once from the embedded English game data plus Topcoat's static tools
//! and help topics, then served under a content-hashed immutable URL with
//! pre-compressed `zstd` / `br` / `gzip` variants via [`EncodedBody`].
//!
//! Deterministic across processes and replicas: every map/table is sorted
//! before string-table interning and SHA-256 hashing so two web replicas always
//! emit the exact same URL and bytes.

use crate::web::encoded_body::EncodedBody;
use axum::extract::Path;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::sync::{Arc, LazyLock};
use ultros_game_sources::{
    ScripType, VentureReward, exchange_currencies, npc_zone, scrip_item, scrip_turn_ins, shop_npcs,
    venture_rewards,
};
use xiv_gen::{
    ClassJobId, Data, ItemId, ItemSearchCategoryId, ItemUiCategoryId, Recipe, RecipeId,
    RecipeLevelTableId,
};

struct SearchIndexAsset {
    version: String,
    url: String,
    body: Arc<EncodedBody>,
}

static SEARCH_INDEX: LazyLock<SearchIndexAsset> = LazyLock::new(build_asset);

pub(super) fn search_index_url() -> &'static str {
    &SEARCH_INDEX.url
}

/// Serves `/static/search-index/{version}/en.json`.
///
/// Mirrors `item_names` and `get_xiv_detail`: never serve new index bytes at an
/// old immutable URL; a mismatched version returns `409 Conflict` with
/// `no-store` so stale tabs fall back to the live server shard.
pub(crate) async fn serve_search_index(
    Path(version): Path<String>,
    headers: HeaderMap,
) -> Response {
    let asset = &*SEARCH_INDEX;
    if version != asset.version {
        return (StatusCode::CONFLICT, [(header::CACHE_CONTROL, "no-store")]).into_response();
    }
    asset
        .body
        .into_json_response(
            &headers,
            HeaderValue::from_static("public, max-age=31536000, immutable"),
            &[],
        )
        .await
}

struct CatTable {
    list: Vec<String>,
    index: HashMap<String, i32>,
}

impl CatTable {
    fn new() -> Self {
        let mut table = Self {
            list: Vec::new(),
            index: HashMap::new(),
        };
        // Reserve index 0 for empty string so `mc >= 0` unambiguously marks a
        // marketable item and `-1` marks an untradeable item.
        table.intern("");
        table
    }

    fn intern(&mut self, value: &str) -> i32 {
        if let Some(&idx) = self.index.get(value) {
            return idx;
        }
        let idx = self.list.len() as i32;
        let owned = value.to_owned();
        self.index.insert(owned.clone(), idx);
        self.list.push(owned);
        idx
    }
}

fn carpenter_row(data: &Data) -> Option<i32> {
    data.class_jobs
        .iter()
        .find(|(_, job)| job.abbreviation == "CRP")
        .map(|(id, _)| id.0)
}

fn recipe_label(data: &Data, carpenter: Option<i32>, recipe: &Recipe) -> String {
    let job = carpenter
        .filter(|_| (0..8).contains(&recipe.craft_type))
        .and_then(|carpenter| {
            data.class_jobs
                .get(&ClassJobId(carpenter + recipe.craft_type))
        })
        .map(|job| job.abbreviation.as_str())
        .filter(|abbreviation| !abbreviation.is_empty())
        .unwrap_or("Recipe");
    match data
        .recipe_level_tables
        .get(&RecipeLevelTableId(recipe.recipe_level_table))
        .map(|level| level.class_job_level)
    {
        Some(level) if level > 0 => format!("{job} Lv. {level}"),
        _ => job.to_string(),
    }
}

fn title_case(name: &str) -> String {
    name.split(' ')
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect::<String>(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn venture_label(data: &Data, reward: &VentureReward) -> String {
    let job = data
        .class_job_categorys
        .get(&reward.class_job_category)
        .map(|c| c.name.as_str())
        .filter(|name| !name.is_empty());
    match job {
        Some(job) => format!("{job} Lv. {}", reward.level),
        None => format!("Lv. {}", reward.level),
    }
}

struct ItemRecord {
    id: i32,
    name: String,
    market_cat: Option<String>,
    recipe: Option<(i32, String)>,
    venture: Option<String>,
    scrip: Option<String>,
}

fn write_json_str(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Builds the deterministic compact columnar JSON payload for the English
/// search catalog.
///
/// Storing sorted item titles in a contiguous array (separate from item IDs and
/// sparse recipe/venture/scrip metadata) lets Brotli/zstd compress shared name
/// prefixes cleanly without high-entropy numeric IDs breaking prefix runs.
///
/// Schema (`v: 2`):
/// - `cats`: shared string table (`cats[0] == ""`).
/// - `names`: alphabetically sorted item titles (one entry per unique item ID).
/// - `ids`: parallel `item_id` array.
/// - `mc`: parallel market category index (`>= 0` marketable, `-1` untradeable).
/// - `r`: sparse recipe triples `[itemIdx, recipeId, recipeCatIdx, ...]`.
/// - `vn`: sparse venture pairs `[itemIdx, ventureCatIdx, ...]`.
/// - `sc`: sparse scrip turn-in pairs `[itemIdx, scripCatIdx, ...]`.
/// - `other`: non-item entries `[kind, title, url, iconId?, catIdx?, keywords?]`
///   with `kind`: `0`=category, `1`=job equipment, `2`=currency, `3`=npc,
///   `4`=scrip currency, `5`=tool, `6`=guide.
fn build_index_json(data: &'static Data) -> String {
    let mut by_item: BTreeMap<i32, ItemRecord> = BTreeMap::new();

    // 1. Marketable items
    for (id, item) in &data.items {
        if item.item_search_category > 0 && !item.name.is_empty() {
            let category_name = data
                .item_search_categorys
                .get(&ItemSearchCategoryId(item.item_search_category))
                .map(|c| c.name.clone())
                .unwrap_or_default();
            by_item.insert(
                id.0,
                ItemRecord {
                    id: id.0,
                    name: item.name.clone(),
                    market_cat: Some(category_name),
                    recipe: None,
                    venture: None,
                    scrip: None,
                },
            );
        }
    }

    // 2. Recipes (lowest recipe id per result item, including untradeable crafts)
    let mut recipe_by_result: BTreeMap<i32, RecipeId> = BTreeMap::new();
    for (id, recipe) in &data.recipes {
        if recipe.item_result == 0 {
            continue;
        }
        let first = recipe_by_result.entry(recipe.item_result).or_insert(*id);
        if id.0 < first.0 {
            *first = *id;
        }
    }
    let carpenter = carpenter_row(data);
    for (item_id, recipe_id) in recipe_by_result {
        let (Some(item), Some(recipe)) = (
            data.items.get(&ItemId(item_id)),
            data.recipes.get(&recipe_id),
        ) else {
            continue;
        };
        if item.name.is_empty() {
            continue;
        }
        let label = recipe_label(data, carpenter, recipe);
        let entry = by_item.entry(item_id).or_insert_with(|| ItemRecord {
            id: item_id,
            name: item.name.clone(),
            market_cat: None,
            recipe: None,
            venture: None,
            scrip: None,
        });
        entry.recipe = Some((recipe_id.0, label));
    }

    // 3. Ventures (lowest task id per reward item)
    let mut venture_by_item: BTreeMap<i32, VentureReward> = BTreeMap::new();
    for reward in venture_rewards(data) {
        venture_by_item.entry(reward.item.0).or_insert(reward);
    }
    for (item_id, reward) in venture_by_item {
        let Some(item) = data.items.get(&ItemId(item_id)) else {
            continue;
        };
        if item.name.is_empty() {
            continue;
        }
        let label = venture_label(data, &reward);
        let entry = by_item.entry(item_id).or_insert_with(|| ItemRecord {
            id: item_id,
            name: item.name.clone(),
            market_cat: None,
            recipe: None,
            venture: None,
            scrip: None,
        });
        entry.venture = Some(label);
    }

    // 4. Scrip turn-ins (best payout per crafted collectable item)
    let mut best_turn_in: BTreeMap<i32, (ScripType, u32)> = BTreeMap::new();
    for turn_in in scrip_turn_ins(data) {
        if turn_in.scrip_type.is_gatherer() || turn_in.scrip_type.filter_key().is_none() {
            continue;
        }
        let entry = best_turn_in
            .entry(turn_in.item_id)
            .or_insert((turn_in.scrip_type, turn_in.scrip_amount));
        if turn_in.scrip_amount > entry.1 {
            *entry = (turn_in.scrip_type, turn_in.scrip_amount);
        }
    }
    for (item_id, (scrip, amount)) in best_turn_in {
        let Some(item) = data.items.get(&ItemId(item_id)) else {
            continue;
        };
        if item.name.is_empty() {
            continue;
        }
        let scrip_name = scrip_item(data, scrip)
            .and_then(|id| data.items.get(&id))
            .map(|i| i.name.as_str())
            .filter(|name| !name.is_empty())
            .or_else(|| scrip.item_name())
            .unwrap_or("Scrip");
        let label = format!("{amount} {scrip_name}");
        let entry = by_item.entry(item_id).or_insert_with(|| ItemRecord {
            id: item_id,
            name: item.name.clone(),
            market_cat: None,
            recipe: None,
            venture: None,
            scrip: None,
        });
        entry.scrip = Some(label);
    }

    // Sort items alphabetically so adjacent titles share long prefixes.
    let mut items: Vec<ItemRecord> = by_item.into_values().collect();
    items.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.id.cmp(&b.id))
    });

    // Collect non-item documents deterministically before interning strings.
    let mut categories: Vec<(i32, &str)> = data
        .item_search_categorys
        .values()
        .filter(|cat| !cat.name.is_empty())
        .map(|cat| (cat.key_id.0, cat.name.as_str()))
        .collect();
    categories.sort_by(|a, b| a.1.cmp(b.1).then_with(|| a.0.cmp(&b.0)));

    let mut jobs: Vec<(i32, String, String)> = data
        .class_jobs
        .values()
        .filter(|job| {
            (job.job_index > 0 || job.doh_dol_job_index >= 0)
                && (!job.name.is_empty() || !job.abbreviation.is_empty())
        })
        .map(|job| {
            let name = if job.abbreviation.is_empty() || job.abbreviation == job.name {
                job.name.clone()
            } else {
                format!("{} ({})", job.name, job.abbreviation)
            };
            let canonical_abbr = if !job.abbreviation.is_empty() {
                job.abbreviation.clone()
            } else {
                job.name.clone()
            };
            (job.key_id.0, name, canonical_abbr)
        })
        .collect();
    jobs.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));

    let mut currencies: Vec<(i32, &str, &str)> = exchange_currencies(data)
        .into_iter()
        .filter_map(|id| {
            let item = data.items.get(&id)?;
            if item.name.is_empty() || item.name == "Gil" || item.name == "MGP" {
                return None;
            }
            let cat = data
                .item_ui_categorys
                .get(&ItemUiCategoryId(item.item_ui_category))
                .map(|c| c.name.as_str())
                .unwrap_or("");
            Some((id.0, item.name.as_str(), cat))
        })
        .collect();
    currencies.sort_by(|a, b| a.1.cmp(b.1).then_with(|| a.0.cmp(&b.0)));

    let mut npcs: Vec<(i32, String, String)> = shop_npcs(data)
        .into_iter()
        .filter_map(|id| {
            let resident = data.e_npc_residents.get(&id)?;
            if resident.singular.is_empty() {
                return None;
            }
            Some((id.0, title_case(&resident.singular), npc_zone(data, id)))
        })
        .collect();
    npcs.sort_by(|a, b| {
        a.1.to_ascii_lowercase()
            .cmp(&b.1.to_ascii_lowercase())
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.0.cmp(&b.0))
    });

    let mut scrip_currencies: Vec<(i32, &str, &str)> = Vec::new();
    for scrip in [ScripType::OrangeCrafters, ScripType::PurpleCrafters] {
        let (Some(id), Some(key)) = (scrip_item(data, scrip), scrip.filter_key()) else {
            continue;
        };
        let Some(item) = data.items.get(&id) else {
            continue;
        };
        if item.name.is_empty() {
            continue;
        }
        scrip_currencies.push((id.0, item.name.as_str(), key));
    }

    let mut cats = CatTable::new();

    // Encode columnar item arrays while populating `cats` in deterministic order.
    let mut names_json = String::with_capacity(items.len() * 20);
    let mut ids_json = String::with_capacity(items.len() * 6);
    let mut mc_json = String::with_capacity(items.len() * 3);
    let mut recipes_json = String::with_capacity(items.len() * 6);
    let mut ventures_json = String::with_capacity(8 * 1024);
    let mut scrips_json = String::with_capacity(4 * 1024);

    names_json.push('[');
    ids_json.push('[');
    mc_json.push('[');
    recipes_json.push('[');
    ventures_json.push('[');
    scrips_json.push('[');

    let mut first_recipe = true;
    let mut first_venture = true;
    let mut first_scrip = true;

    for (idx, item) in items.iter().enumerate() {
        if idx > 0 {
            names_json.push(',');
            ids_json.push(',');
            mc_json.push(',');
        }
        write_json_str(&mut names_json, &item.name);
        let _ = write!(ids_json, "{}", item.id);
        let market_cat = item
            .market_cat
            .as_deref()
            .map(|c| cats.intern(c))
            .unwrap_or(-1);
        let _ = write!(mc_json, "{market_cat}");

        if let Some((recipe_id, label)) = &item.recipe {
            let recipe_cat = cats.intern(label);
            if !first_recipe {
                recipes_json.push(',');
            }
            first_recipe = false;
            let _ = write!(recipes_json, "{idx},{recipe_id},{recipe_cat}");
        }
        if let Some(label) = &item.venture {
            let venture_cat = cats.intern(label);
            if !first_venture {
                ventures_json.push(',');
            }
            first_venture = false;
            let _ = write!(ventures_json, "{idx},{venture_cat}");
        }
        if let Some(label) = &item.scrip {
            let scrip_cat = cats.intern(label);
            if !first_scrip {
                scrips_json.push(',');
            }
            first_scrip = false;
            let _ = write!(scrips_json, "{idx},{scrip_cat}");
        }
    }

    names_json.push(']');
    ids_json.push(']');
    mc_json.push(']');
    recipes_json.push(']');
    ventures_json.push(']');
    scrips_json.push(']');

    let mut other_json = String::with_capacity(96 * 1024);
    other_json.push('[');
    let mut first_other = true;
    let mut push_other = |kind: u8,
                          title: &str,
                          url: &str,
                          icon_id: i32,
                          cat: Option<&str>,
                          keywords: &str,
                          cats: &mut CatTable| {
        if !first_other {
            other_json.push(',');
        }
        first_other = false;
        let cat_idx = cat.map(|c| cats.intern(c)).unwrap_or(-1);
        let _ = write!(other_json, "[{kind},");
        write_json_str(&mut other_json, title);
        other_json.push(',');
        write_json_str(&mut other_json, url);
        if !keywords.is_empty() {
            let _ = write!(other_json, ",{icon_id},{cat_idx},");
            write_json_str(&mut other_json, keywords);
        } else if cat_idx >= 0 {
            let _ = write!(other_json, ",{icon_id},{cat_idx}");
        } else if icon_id > 0 {
            let _ = write!(other_json, ",{icon_id}");
        }
        other_json.push(']');
    };

    for (id, name) in categories {
        push_other(
            0,
            name,
            &format!("/items/category/{id}"),
            0,
            None,
            "",
            &mut cats,
        );
    }
    for (_, name, abbr) in jobs {
        push_other(
            1,
            &name,
            &format!("/items/jobset/{abbr}"),
            0,
            None,
            "",
            &mut cats,
        );
    }
    for (id, name, cat) in currencies {
        push_other(
            2,
            name,
            &format!("/currency-exchange/{id}"),
            id,
            (!cat.is_empty()).then_some(cat),
            "",
            &mut cats,
        );
    }
    for (id, title, zone) in npcs {
        push_other(
            3,
            &title,
            &format!("/npc/{id}"),
            0,
            (!zone.is_empty()).then_some(zone.as_str()),
            "",
            &mut cats,
        );
    }
    for (id, name, key) in scrip_currencies {
        push_other(
            4,
            name,
            &format!("/scrip-sources?scrip={key}"),
            id,
            Some("Scrip sources"),
            "",
            &mut cats,
        );
    }
    for &(title, url, kind, keywords) in super::controls::STATIC_TOOLS {
        push_other(5, title, url, 0, Some(kind), keywords, &mut cats);
    }
    for topic in ultros_app::HELP_TOPICS {
        push_other(
            6,
            topic.title,
            &format!("/help/{}", topic.slug),
            0,
            Some("Guide"),
            "",
            &mut cats,
        );
    }
    other_json.push(']');

    let mut out = String::with_capacity(
        names_json.len()
            + ids_json.len()
            + mc_json.len()
            + recipes_json.len()
            + ventures_json.len()
            + scrips_json.len()
            + other_json.len()
            + cats.list.len() * 24
            + 96,
    );
    out.push_str(r#"{"v":2,"cats":["#);
    for (i, c) in cats.list.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        write_json_str(&mut out, c);
    }
    out.push_str(r#"],"names":"#);
    out.push_str(&names_json);
    out.push_str(r#","ids":"#);
    out.push_str(&ids_json);
    out.push_str(r#","mc":"#);
    out.push_str(&mc_json);
    out.push_str(r#","r":"#);
    out.push_str(&recipes_json);
    out.push_str(r#","vn":"#);
    out.push_str(&ventures_json);
    out.push_str(r#","sc":"#);
    out.push_str(&scrips_json);
    out.push_str(r#","other":"#);
    out.push_str(&other_json);
    out.push('}');
    out
}

fn build_asset() -> SearchIndexAsset {
    let raw = build_index_json(xiv_gen_db::data());
    let digest = Sha256::digest(raw.as_bytes());
    let mut version = String::with_capacity(16);
    for byte in &digest[..8] {
        let _ = write!(version, "{byte:02x}");
    }
    let url = format!("/static/search-index/{version}/en.json");
    let body = EncodedBody::static_bytes(raw);
    SearchIndexAsset { version, url, body }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::header::{ACCEPT_ENCODING, CACHE_CONTROL, CONTENT_ENCODING, CONTENT_TYPE};
    use http_body_util::BodyExt;

    #[test]
    fn search_index_is_deterministic_valid_json_and_covers_all_document_kinds() {
        let data = xiv_gen_db::data();
        let a = build_index_json(data);
        let b = build_index_json(data);
        assert_eq!(a, b, "index JSON must be byte-identical across builds");

        let parsed: serde_json::Value = serde_json::from_str(&a).expect("valid JSON");
        assert_eq!(parsed["v"], 2);
        let cats = parsed["cats"].as_array().expect("cats array");
        assert_eq!(cats[0], "");
        let names = parsed["names"].as_array().expect("names array");
        let ids = parsed["ids"].as_array().expect("ids array");
        let mc = parsed["mc"].as_array().expect("mc array");
        let recipes = parsed["r"].as_array().expect("r array");
        let other = parsed["other"].as_array().expect("other array");
        assert_eq!(names.len(), ids.len());
        assert_eq!(names.len(), mc.len());
        assert_eq!(recipes.len() % 3, 0);
        assert!(
            names.len() > 10_000,
            "expected full item catalog, got {}",
            names.len()
        );
        let iron_pos = ids
            .iter()
            .position(|v| v == 5057)
            .expect("Iron Ingot id must be present");
        assert_eq!(names[iron_pos], "Iron Ingot");
        // Untradeable craftable items (mc == -1, referenced in r) must be included.
        assert!(
            recipes.as_chunks::<3>().0.iter().any(|chunk| {
                let idx = chunk[0].as_u64().unwrap() as usize;
                mc[idx] == -1 && chunk[1].as_i64().unwrap() > 0
            }),
            "untradeable recipes must be present"
        );
        // Every non-item kind 0..=6 must be represented.
        for kind in 0..=6u64 {
            assert!(
                other.iter().any(|row| row[0].as_u64() == Some(kind)),
                "missing other kind {kind}"
            );
        }
        // Every other entry URL must be local.
        assert!(other.iter().all(|row| {
            let url = row[2].as_str().unwrap_or("");
            url.starts_with('/') && !url.starts_with("//")
        }));
    }

    #[tokio::test]
    async fn search_index_endpoint_sets_immutable_cache_and_rejects_stale_versions() {
        let asset = &*SEARCH_INDEX;
        assert!(asset.url.starts_with("/static/search-index/"));
        assert!(asset.url.ends_with("/en.json"));

        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("br"));
        let res = serve_search_index(Path(asset.version.clone()), headers.clone()).await;
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers()[CONTENT_TYPE], "application/json");
        assert_eq!(res.headers()[CONTENT_ENCODING], "br");
        assert_eq!(
            res.headers()[CACHE_CONTROL],
            "public, max-age=31536000, immutable"
        );
        let br_bytes = res.into_body().collect().await.unwrap().to_bytes();

        let mut zstd_headers = HeaderMap::new();
        zstd_headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("zstd"));
        let zstd_res = serve_search_index(Path(asset.version.clone()), zstd_headers).await;
        assert_eq!(zstd_res.headers()[CONTENT_ENCODING], "zstd");
        let zstd_bytes = zstd_res.into_body().collect().await.unwrap().to_bytes();

        eprintln!(
            "Topcoat search index sizes: raw={} B, br={} B, zstd={} B",
            asset.body.raw_len(),
            br_bytes.len(),
            zstd_bytes.len(),
        );
        assert!(
            br_bytes.len() < 300 * 1024,
            "compressed search index unexpectedly large: {} bytes",
            br_bytes.len()
        );

        let stale = serve_search_index(Path("0000000000000000".into()), headers).await;
        assert_eq!(stale.status(), StatusCode::CONFLICT);
        assert_eq!(stale.headers()[CACHE_CONTROL], "no-store");
    }
}
