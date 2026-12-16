//! Server form actions for the shared list document. Prepare expensive
//! estimates outside the transaction. Check the exact document version again
//! inside the same edit that publishes activity and websocket notifications.
use super::*;
use crate::web::oauth::AuthDiscordUser;
use axum::{
    Form,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Redirect, Response},
};
use ultros_api_types::world_helper::AnySelector;
use ultros_db::list_doc::ListDocError;
use ultros_list_doc::{DocError, TargetKey};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Input {
    viewer: u64,
    version: String,
    action: String,
    operation: Option<String>,
    selected: Option<String>,
    mode: String,
    recipe: Option<i32>,
    count: Option<i64>,
    complete: Option<i64>,
    item: Option<i32>,
    source: Option<i32>,
    stock: Option<i64>,
    crystals: Option<String>,
    vendors: Option<String>,
    proposal: Option<String>,
    row: Option<i32>,
    price: Option<String>,
    name: Option<String>,
    market: Option<String>,
    filter: Option<String>,
    travel: Option<String>,
    #[serde(rename = "excluded-worlds")]
    excluded_worlds: Option<String>,
    #[serde(rename = "excluded-datacenters")]
    excluded_datacenters: Option<String>,
}

enum Change {
    Batch(batch::Batch),
    Add(TargetKey, i64),
    Target(TargetKey, i64, i64),
    Remove(TargetKey),
    Options(CraftOptionsSnapshot),
    Source(i32, Option<i32>, i64, Option<i64>),
    Optimize(Revisions),
    Progress(RowKey, i64),
    Manual(RowKey, i64, Option<i64>),
    Settings(String, AnySelector),
}

impl Change {
    fn apply(self, doc: &ListDocument, expected: &str) -> Result<(), DocError> {
        if stamp(&doc.version()) != expected {
            return Err(DocError::Version);
        }
        match self {
            Self::Batch(batch) => batch.apply(doc),
            Self::Add(key, count) => doc.add_target(key, count),
            Self::Target(key, count, done) => {
                doc.set_target_count(&key, count)?;
                doc.set_target_completed(&key, done)
            }
            Self::Remove(key) => doc.remove_target(&key),
            Self::Options(options) => doc.set_craft_options(options),
            Self::Source(item, recipe, stock, crafted) => {
                let mode = if recipe.is_some() {
                    CraftMode::Craft
                } else {
                    CraftMode::Buy
                };
                doc.set_craft_choice(item, mode, recipe)?;
                doc.set_intermediate_on_hand(item, stock)?;
                if let Some(crafts) = crafted {
                    doc.set_intermediate_crafted(item, crafts)?;
                }
                Ok(())
            }
            Self::Optimize(revisions) => {
                for (item, mode, recipe) in revisions {
                    doc.set_craft_choice(item, mode, recipe)?;
                }
                Ok(())
            }
            Self::Progress(key, got) => {
                let before = doc.row(&key).map_or(0, |v| v.acquired);
                doc.add_acquired_or_create(
                    key,
                    got.checked_sub(before).ok_or(DocError::QuantityOverflow)?,
                )
            }
            Self::Manual(key, count, price) => {
                // A manual row may also track purchases for a recipe. Preserve
                // those purchases even when the manual requirement is removed.
                if count == 0 && doc.row(&key).is_some_and(|v| v.acquired == 0) {
                    return doc.remove_row(&key);
                }
                doc.set_need(&key, count)?;
                doc.set_target(&key, price)
            }
            Self::Settings(name, scope) => {
                if doc.meta().name != name {
                    doc.rename(&name)?;
                }
                if doc.meta().scope != Some(scope) {
                    doc.set_scope(scope)?;
                }
                Ok(())
            }
        }
    }
}

fn validated(value: Option<i64>, min: i64, max: i64) -> Result<i64, &'static str> {
    value.filter(|n| (min..=max).contains(n)).ok_or("invalid")
}

async fn prepare(
    state: &WebState,
    id: i32,
    f: &Input,
    trip: Travel,
) -> Result<Change, &'static str> {
    let (auth, stored) = state
        .db
        .get_authorized_list_for_editor(id, f.viewer as i64)
        .await
        .map_err(|_| "failed")?;
    let (entry, items) = crate::web::list_view(auth).map_err(|_| "failed")?;
    if entry.permission < ListPermission::Write {
        return Err("failed");
    }
    let stored = stored.ok_or("changed")?;
    if stamp(&stored.version) != f.version {
        return Err("changed");
    }
    let input = Project::read(stored, id, f.viewer, trip)
        .await
        .ok_or("failed")?;
    let target = || {
        f.recipe
            .filter(|rid| input.targets.iter().any(|v| v.key.recipe_id == *rid))
            .map(TargetKey::new)
            .ok_or("changed")
    };
    match f.action.as_str() {
        "batch" if f.mode == "shop" => batch::Batch::read(
            f.operation.as_deref().ok_or("invalid")?,
            f.selected.as_deref().ok_or("invalid")?,
            &items,
            !input.targets.is_empty(),
        )
        .map(Change::Batch),
        "add" => {
            let rid = f
                .recipe
                .filter(|rid| {
                    xiv_gen_db::data()
                        .recipes
                        .get(&xiv_gen::RecipeId(*rid))
                        .is_some_and(|r| r.item_result > 0 && r.amount_result > 0)
                })
                .ok_or("invalid")?;
            Ok(Change::Add(
                TargetKey::new(rid),
                validated(f.count, 1, 9999)?,
            ))
        }
        "target" => {
            let count = validated(f.count, 1, 1_000_000)?;
            Ok(Change::Target(
                target()?,
                count,
                validated(f.complete, 0, count)?,
            ))
        }
        "remove" => Ok(Change::Remove(target()?)),
        "options" => Ok(Change::Options(CraftOptionsSnapshot {
            exclude_crystals: f.crystals.as_deref() == Some("exclude"),
            include_vendors: f.vendors.as_deref() == Some("include"),
        })),
        "source" => {
            let item = f.item.ok_or("invalid")?;
            let recipe = match f.source.ok_or("invalid")? {
                0 => None,
                n if xiv_gen_db::data()
                    .recipes
                    .get(&xiv_gen::RecipeId(n))
                    .is_some_and(|r| r.item_result == item && r.amount_result > 0) =>
                {
                    Some(n)
                }
                _ => return Err("invalid"),
            };
            let touched = tokio::task::spawn_blocking(move || {
                input
                    .estimate(&HashMap::new())
                    .steps
                    .into_iter()
                    .find(|s| s.item_id == item)
            })
            .await
            .map_err(|_| "failed")?
            .ok_or("invalid")?;
            let done = if f.complete.is_some() {
                Some(validated(f.complete, 0, touched.crafts)?)
            } else {
                None
            };
            Ok(Change::Source(
                item,
                recipe,
                validated(f.stock, 0, 1_000_000)?,
                done,
            ))
        }
        "optimize" => {
            let scope = state
                .world_helper
                .lookup_selector(entry.list.wdr_filter)
                .ok_or("failed")?;
            let worlds = input.trip.worlds(scope);
            let (_, _, proposal) = input.price(state, worlds, true).await.ok_or("failed")?;
            let proposal = proposal.ok_or("requote")?;
            if f.proposal.as_ref() != Some(&proposal.key) {
                return Err("requote");
            }
            Ok(Change::Optimize(proposal.revisions))
        }
        "progress" | "manual" => {
            let row = items
                .iter()
                .find(|r| Some(r.id) == f.row)
                .ok_or("changed")?;
            let key = RowKey::new(row.item_id, row.hq);
            if f.action == "progress" {
                return Ok(Change::Progress(
                    key,
                    validated(f.complete, 0, i64::from(row.quantity.unwrap_or(1)))?,
                ));
            }
            if !input.rows.iter().any(|r| r.key == key && r.need > 0) {
                return Err("invalid");
            }
            let count = validated(f.count, 0, i64::from(i32::MAX))?;
            let price = match f.price.as_deref().map(str::trim) {
                None | Some("") => None,
                Some(raw) => Some(validated(raw.parse().ok(), 1, i64::from(i32::MAX))?),
            };
            Ok(Change::Manual(key, count, price))
        }
        "settings" if entry.permission == ListPermission::Owner => {
            let name = f
                .name
                .as_deref()
                .map(str::trim)
                .filter(|n| {
                    !n.is_empty() && n.chars().count() <= 100 && !n.chars().any(char::is_control)
                })
                .ok_or("invalid")?;
            let place = state
                .world_helper
                .lookup_world_by_name(f.market.as_deref().ok_or("invalid")?)
                .ok_or("invalid")?;
            Ok(Change::Settings(name.to_owned(), (&place).into()))
        }
        _ => Err("invalid"),
    }
}

pub(crate) async fn update(
    State(state): State<WebState>,
    Path(id): Path<i32>,
    user: AuthDiscordUser,
    headers: HeaderMap,
    Form(input): Form<Input>,
) -> Response {
    if !Rollout::configured().selected(&headers) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if preferences::save::from_site(&headers).is_none()
        || ultros_server_core::lists_readonly::lists_readonly()
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if id <= 0 || !matches!(input.mode.as_str(), "shop" | "build" | "craft" | "optimize") {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Some(trip) = Travel::read(
        &state.world_helper,
        cookie(&headers, "HOME_WORLD").as_deref(),
        input.travel.as_deref().unwrap_or_default(),
        input.excluded_worlds.as_deref().unwrap_or_default(),
        input.excluded_datacenters.as_deref().unwrap_or_default(),
    ) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let suffix = trip.suffix.clone();
    let status = if user.id != input.viewer {
        "changed"
    } else {
        match prepare(&state, id, &input, trip).await {
            Ok(change) => {
                let actor = user.actor(crate::lists::Origin::Rest);
                match state
                    .list_sync
                    .edit_as_server(id, &actor, |doc| change.apply(doc, &input.version))
                    .await
                {
                    Ok(_) => "saved",
                    Err(ListDocError::Doc(DocError::Version)) => "changed",
                    Err(_) => "failed",
                }
            }
            Err(status) => status,
        }
    };
    let mode = if input.mode == "optimize" && status == "saved" {
        "craft"
    } else {
        input.mode.as_str()
    };
    let anchor = match input.action.as_str() {
        "target" | "add" => input.recipe.map(|id| format!("#tc-goal-{id}")),
        "source" => input.item.map(|id| format!("#tc-step-{id}")),
        "progress" | "manual" => input.row.map(|id| format!("#tc-line-{id}")),
        _ => None,
    }
    .filter(|_| status == "saved")
    .unwrap_or_default();
    let filter = match input.filter.as_deref() {
        Some("remaining") if mode == "shop" => "&remaining=1",
        Some("ready") => "&filter=ready",
        Some("open") => "&filter=open",
        Some("buy") => "&filter=buy",
        _ => "",
    };
    Redirect::to(&format!(
        "/list/{id}?mode={mode}&status={status}{filter}{suffix}{anchor}"
    ))
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_never_turns_a_derived_ingredient_into_a_manual_order() {
        let doc = ListDocument::try_new().unwrap();
        let key = RowKey::new(5111, None);
        let old = stamp(&doc.version());
        Change::Progress(key, 2).apply(&doc, &old).unwrap();
        let row = doc.row(&key).unwrap();
        assert_eq!((row.need, row.acquired), (0, 2));
        assert!(Change::Progress(key, 1).apply(&doc, &old).is_err());
        assert_eq!(doc.row(&key).unwrap().acquired, 2);
        Change::Progress(key, 1)
            .apply(&doc, &stamp(&doc.version()))
            .unwrap();
        assert_eq!(doc.row(&key).unwrap().acquired, 1);
    }
}
