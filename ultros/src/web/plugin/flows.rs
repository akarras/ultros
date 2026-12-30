use super::{PluginApiError, PluginConfig, PluginUser};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::sync::Arc;
use ultros_api_types::gil::{
    GilConsentUpdate, GilLedgerRequest, GilLedgerResponse, GilOverview, GilSyncBatch,
    GilSyncReceipt,
};
use ultros_api_types::list::{List, ListPermission, ListWithPermission};
use ultros_api_types::plugin::*;
use ultros_db::UltrosDb;
use ultros_list_doc::{ListDocument, SyncPayload};

// Base64 snapshot/update payloads (8 MiB binary) and a wide causal version
// must fit together. Keep this envelope specific to list synchronization.
const MAX_SYNC_VERSION_BASE64: usize = 8 * 1024 * 1024;
const MAX_SYNC_BODY_BYTES: usize = 24 * 1024 * 1024;

pub(super) fn router() -> Router<super::WebState> {
    let lists = Router::new()
        .route("/api/v1/plugin/lists", get(lists))
        .route("/api/v1/plugin/lists/{id}/sync", post(sync_list))
        .route(
            "/api/v1/plugin/lists/{id}/stream",
            get(super::list_stream::stream),
        )
        .layer(DefaultBodyLimit::max(MAX_SYNC_BODY_BYTES));
    let gil = Router::new()
        .route("/api/v1/plugin/gil/summary", get(gil_summary))
        .route("/api/v1/plugin/gil/ledger", post(gil_ledger))
        .route("/api/v1/plugin/gil/sync", post(gil_sync))
        .route(
            "/api/v1/plugin/gil/characters/{id}/consent",
            post(gil_consent),
        )
        .layer(DefaultBodyLimit::max(256 * 1024));
    Router::new()
        .route("/api/v1/plugin/characters", get(characters))
        .route("/api/v1/plugin/lists/{id}/estimate", get(estimate))
        .route("/api/v1/plugin/characters/observe", post(observe))
        .route("/api/v1/plugin/retainers/register", post(register))
        .route("/api/v1/plugin/characters/{id}/uploads", post(consent))
        .route("/api/v1/plugin/characters/{id}/order", post(retainer_order))
        .route(
            "/api/v1/plugin/retainers/{id}/enabled",
            post(retainer_enabled),
        )
        .route("/api/v1/plugin/retainers/{id}/listings", post(upload))
        .route("/api/v1/plugin/retainers/{id}/prices", get(retainer_prices))
        .route("/api/v1/plugin/retainers/snapshots", get(snapshots))
        .route("/api/v1/plugin/notifications", get(notifications))
        .route(
            "/api/v1/plugin/notifications/stream",
            get(super::notifications::stream),
        )
        .route("/api/v1/plugin/notifications/ack", post(acknowledge))
        .route("/api/v1/plugin/notifications/read", post(mark_read))
        .route("/api/v1/plugin/notifications/test", post(test_notification))
        .layer(DefaultBodyLimit::max(32 * 1024))
        .merge(gil)
        .merge(lists)
}

async fn estimate(
    State(state): State<super::WebState>,
    PluginUser(user): PluginUser,
    Path(id): Path<i32>,
) -> Result<Json<serde_json::Value>, PluginApiError> {
    use ultros_calc::list_estimate::{LineRequest, estimate_cart};
    use ultros_db::plugin::PluginError as E;
    let stored = state
        .db
        .plugin_list_snapshot(&user, id)
        .await
        .map_err(list_error)?;
    let doc = ListDocument::from_snapshot(&stored.snapshot).map_err(|_| E::Storage)?;
    let scope = doc.meta().scope.ok_or(E::Invalid("list_scope_required"))?;
    let selector = match scope {
        ultros_api_types::world_helper::AnySelector::World(v) => {
            ultros_db::world_data::world_cache::AnySelector::World(v)
        }
        ultros_api_types::world_helper::AnySelector::Datacenter(v) => {
            ultros_db::world_data::world_cache::AnySelector::Datacenter(v)
        }
        ultros_api_types::world_helper::AnySelector::Region(v) => {
            ultros_db::world_data::world_cache::AnySelector::Region(v)
        }
    };
    let resolved = state
        .world_cache
        .lookup_selector(&selector)
        .map_err(|_| E::Invalid("invalid_list_scope"))?;
    let worlds = state
        .world_cache
        .get_all_worlds_in(&resolved)
        .ok_or(E::Invalid("invalid_list_scope"))?;
    let rows = ultros_db::list_doc::projected_rows(&doc, state.db.recipe_catalog());
    if rows.len() > 1000 {
        return Err(E::Invalid("list_too_large_for_estimate").into());
    }
    let ids = rows.iter().map(|r| r.key.item_id).collect::<Vec<_>>();
    let raw = state
        .db
        .get_listings_for_items_in_worlds(&worlds, &ids)
        .await
        .map_err(|_| E::Storage)?;
    let listings = raw
        .into_iter()
        .map(ultros_api_types::ActiveListing::from)
        .collect::<Vec<_>>();
    let requests = rows
        .iter()
        .enumerate()
        .map(|(index, row)| LineRequest {
            row_id: index as i32,
            item_id: row.key.item_id,
            hq: row.key.quality.into(),
            requested: row.need.clamp(0, i32::MAX as i64) as i32,
            acquired: row.acquired.clamp(0, i32::MAX as i64) as i32,
        })
        .collect::<Vec<_>>();
    let result = estimate_cart(requests.into_iter().map(|r| (r, listings.as_slice())));
    Ok(Json(estimate_payload(
        &STANDARD.encode(doc.version()),
        resolved.get_name(),
        chrono::Utc::now(),
        result,
    )))
}

fn estimate_payload(
    version: &str,
    scope: &str,
    observed_at: chrono::DateTime<chrono::Utc>,
    result: ultros_calc::list_estimate::CartEstimate,
) -> serde_json::Value {
    let incomplete = result.is_incomplete();
    let world_totals = result
        .world_totals()
        .into_iter()
        .map(|world| {
            serde_json::json!({
                "world_id": world.world_id,
                "total": world.total,
                "units": world.units,
                "listings": world.listings,
            })
        })
        .collect::<Vec<_>>();
    let lines = result
        .lines
        .into_iter()
        .map(|row| {
            let allocations = row
                .allocations
                .into_iter()
                .map(|alloc| {
                    serde_json::json!({
                        "world_id": alloc.world_id,
                        "price_per_unit": alloc.price_per_unit,
                        "hq": alloc.hq,
                        "units": alloc.units,
                    })
                })
                .collect::<Vec<_>>();
            serde_json::json!({
                "item_id": row.item_id,
                "hq": row.hq,
                "remaining": row.remaining,
                "priced_units": row.priced_units,
                "total": row.total,
                "unit_price": row.unit_price,
                "status": format!("{:?}", row.status),
                "allocations": allocations,
            })
        })
        .collect::<Vec<_>>();
    serde_json::json!({
        "version": version,
        "scope": scope,
        "observed_at": observed_at,
        "total": result.total,
        "incomplete": incomplete,
        "unpriced_units": result.unpriced_units,
        "lines": lines,
        "world_totals": world_totals,
    })
}
async fn characters(
    State(db): State<UltrosDb>,
    PluginUser(user): PluginUser,
) -> Result<Json<Vec<UnverifiedCharacter>>, PluginApiError> {
    Ok(Json(db.plugin_characters(&user).await?))
}
async fn observe(
    State(db): State<UltrosDb>,
    Extension(config): Extension<Arc<PluginConfig>>,
    PluginUser(user): PluginUser,
    Json(request): Json<ObserveCharacter>,
) -> Result<Json<Vec<UnverifiedCharacter>>, PluginApiError> {
    Ok(Json(
        db.observe_plugin_character(&user, &config.keys, &request)
            .await?,
    ))
}
async fn register(
    State(db): State<UltrosDb>,
    State(senders): State<crate::event::EventSenders>,
    Extension(config): Extension<Arc<PluginConfig>>,
    PluginUser(user): PluginUser,
    Json(request): Json<RegisterRetainers>,
) -> Result<Json<Vec<UnverifiedCharacter>>, PluginApiError> {
    let result = db
        .register_plugin_retainers(&user, &config.keys, &request)
        .await?;
    if let Ok(owner) = user.session.account_id.parse::<i64>() {
        let _ = senders.retainers.send(crate::event::EventType::updated(
            ultros_api_types::user::OwnedRetainer {
                id: 0,
                retainer_id: 0,
                discord_id: owner,
                character_id: None,
                weight: None,
            },
        ));
        db.notify_retainer_changed(owner).await;
    }
    Ok(Json(result))
}
async fn consent(
    State(db): State<UltrosDb>,
    PluginUser(user): PluginUser,
    Path(id): Path<i64>,
    Json(request): Json<UploadConsent>,
) -> Result<Json<Vec<UnverifiedCharacter>>, PluginApiError> {
    Ok(Json(
        db.set_plugin_upload_consent(&user, id, &request).await?,
    ))
}
async fn retainer_order(
    State(db): State<UltrosDb>,
    PluginUser(user): PluginUser,
    Path(id): Path<i64>,
    Json(request): Json<RetainerGameOrder>,
) -> Result<Json<Vec<UnverifiedCharacter>>, PluginApiError> {
    Ok(Json(
        db.set_plugin_retainer_order(&user, id, &request).await?,
    ))
}
async fn retainer_enabled(
    State(db): State<UltrosDb>,
    State(senders): State<crate::event::EventSenders>,
    PluginUser(user): PluginUser,
    Path(id): Path<i64>,
    Json(request): Json<RetainerEnabled>,
) -> Result<Json<Vec<UnverifiedCharacter>>, PluginApiError> {
    let result = db
        .set_plugin_retainer_enabled(&user, id, request.enabled)
        .await?;
    if let Ok(owner) = user.session.account_id.parse::<i64>() {
        let _ = senders.retainers.send(crate::event::EventType::updated(
            ultros_api_types::user::OwnedRetainer {
                id: 0,
                retainer_id: 0,
                discord_id: owner,
                character_id: None,
                weight: None,
            },
        ));
        db.notify_retainer_changed(owner).await;
    }
    Ok(Json(result))
}
async fn upload(
    State(db): State<UltrosDb>,
    PluginUser(user): PluginUser,
    Path(id): Path<i64>,
    Json(request): Json<ListingCapture>,
) -> Result<Json<CaptureReceipt>, PluginApiError> {
    Ok(Json(db.upload_plugin_listings(&user, id, &request).await?))
}
async fn snapshots(
    State(db): State<UltrosDb>,
    PluginUser(user): PluginUser,
) -> Result<Json<Vec<RetainerSnapshot>>, PluginApiError> {
    Ok(Json(db.plugin_retainer_snapshots(&user).await?))
}
async fn retainer_prices(
    State(db): State<UltrosDb>,
    PluginUser(user): PluginUser,
    Path(id): Path<i64>,
) -> Result<Json<RetainerPriceLookup>, PluginApiError> {
    if id <= 0 {
        return Err(ultros_db::plugin::PluginError::Invalid("invalid_retainer").into());
    }
    db.plugin_rate_limit(&format!("retainer-prices:{}", user.session.id), 30, 60)
        .await?;
    Ok(Json(db.plugin_retainer_prices(&user, id).await?))
}
async fn gil_summary(
    State(db): State<UltrosDb>,
    PluginUser(user): PluginUser,
) -> Result<Json<GilOverview>, PluginApiError> {
    Ok(Json(db.plugin_gil_overview(&user).await?))
}
async fn gil_ledger(
    State(db): State<UltrosDb>,
    PluginUser(user): PluginUser,
    Json(request): Json<GilLedgerRequest>,
) -> Result<Json<GilLedgerResponse>, PluginApiError> {
    db.plugin_rate_limit(&format!("gil-ledger:{}", user.session.id), 60, 60)
        .await?;
    Ok(Json(db.plugin_gil_ledger(&user, &request).await?))
}
async fn gil_sync(
    State(db): State<UltrosDb>,
    Extension(config): Extension<Arc<PluginConfig>>,
    PluginUser(user): PluginUser,
    Json(request): Json<GilSyncBatch>,
) -> Result<Json<GilSyncReceipt>, PluginApiError> {
    db.plugin_rate_limit(&format!("gil-sync:{}", user.session.id), 60, 60)
        .await?;
    Ok(Json(
        db.sync_plugin_gil(&user, &config.keys, &request).await?,
    ))
}
async fn gil_consent(
    State(db): State<UltrosDb>,
    PluginUser(user): PluginUser,
    Path(id): Path<i64>,
    Json(request): Json<GilConsentUpdate>,
) -> Result<Json<GilOverview>, PluginApiError> {
    if id <= 0 {
        return Err(ultros_db::plugin::PluginError::Invalid("invalid_character").into());
    }
    Ok(Json(db.set_plugin_gil_consent(&user, id, &request).await?))
}
async fn notifications(
    State(db): State<UltrosDb>,
    PluginUser(user): PluginUser,
) -> Result<Json<DeliveryBatch>, PluginApiError> {
    Ok(Json(db.pending_plugin_deliveries(&user).await?))
}
async fn acknowledge(
    State(db): State<UltrosDb>,
    PluginUser(user): PluginUser,
    Json(ids): Json<DeliveryIds>,
) -> Result<axum::http::StatusCode, PluginApiError> {
    db.acknowledge_plugin_deliveries(&user, &ids, false).await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}
async fn mark_read(
    State(db): State<UltrosDb>,
    PluginUser(user): PluginUser,
    Json(ids): Json<DeliveryIds>,
) -> Result<axum::http::StatusCode, PluginApiError> {
    db.acknowledge_plugin_deliveries(&user, &ids, true).await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}
async fn test_notification(
    State(db): State<UltrosDb>,
    PluginUser(user): PluginUser,
    Json(request): Json<OperationRequest>,
) -> Result<axum::http::StatusCode, PluginApiError> {
    db.test_plugin_delivery(&user, &request.operation_id)
        .await?;
    super::wake_notifications(
        &db,
        user.session
            .account_id
            .parse()
            .map_err(|_| ultros_db::plugin::PluginError::Unauthorized)?,
    )
    .await;
    Ok(axum::http::StatusCode::ACCEPTED)
}

pub(super) fn list_error(error: ultros_db::list_doc::ListDocError) -> PluginApiError {
    use ultros_db::plugin::PluginError as P;
    use ultros_db::{list_doc::ListDocError as E, lists::ListError};
    PluginApiError(match error {
        E::Plugin(e) => e,
        E::List(ListError::NotFound) => P::Conflict("list_not_found"),
        E::List(ListError::Forbidden(_)) => P::Conflict("list_forbidden"),
        E::MetaForbidden => P::Conflict("metadata_forbidden"),
        E::MissingHistory => P::Conflict("missing_history"),
        E::InvalidUpdate | E::Doc(_) => P::Invalid("invalid_document_update"),
        _ => P::Storage,
    })
}
async fn lists(
    State(db): State<UltrosDb>,
    PluginUser(user): PluginUser,
) -> Result<Json<Vec<ListWithPermission>>, PluginApiError> {
    let session = db.plugin_session(&user).await?;
    if !session.scopes.iter().any(|s| s == "lists:read") {
        return Err(ultros_db::plugin::PluginError::Forbidden.into());
    }
    let mut result = Vec::new();
    let ceiling = if session.scopes.iter().any(|s| s == "lists:write") {
        ListPermission::Write
    } else {
        ListPermission::Read
    };
    for (list, owner_name, grant) in db
        .get_lists_with_permissions(
            session
                .account_id
                .parse()
                .map_err(|_| ultros_db::plugin::PluginError::Unauthorized)?,
        )
        .await
        .map_err(|_| ultros_db::plugin::PluginError::Storage)?
    {
        let permission = grant.min(ceiling);
        if permission >= ListPermission::Read {
            result.push(ListWithPermission {
                list: List::try_from(list).map_err(|_| ultros_db::plugin::PluginError::Storage)?,
                permission,
                owner_name,
            });
        }
    }
    Ok(Json(result))
}
async fn sync_list(
    State(state): State<super::WebState>,
    PluginUser(user): PluginUser,
    Path(id): Path<i32>,
    Json(request): Json<SyncList>,
) -> Result<Json<SyncedList>, PluginApiError> {
    let version = decode_sync_version(&request.version)?;
    if let Some(update) = request.update {
        if update.len() > 8 * 1024 * 1024 / 3 * 4 + 8 {
            return Err(ultros_db::plugin::PluginError::Invalid("update_too_large").into());
        }
        let update = STANDARD
            .decode(update)
            .map_err(|_| ultros_db::plugin::PluginError::Invalid("invalid_update"))?;
        state
            .list_sync
            .apply_plugin_update(id, &user, &update)
            .await
            .map_err(list_error)?;
    }
    let stored = state
        .db
        .plugin_list_snapshot(&user, id)
        .await
        .map_err(list_error)?;
    let document = ListDocument::from_snapshot(&stored.snapshot)
        .map_err(|_| ultros_db::plugin::PluginError::Storage)?;
    let (kind, payload) = match document
        .sync_payload(&version)
        .map_err(|_| ultros_db::plugin::PluginError::Invalid("invalid_version"))?
    {
        SyncPayload::Snapshot(p) => ("snapshot", p),
        SyncPayload::Updates(p) => ("updates", p),
        SyncPayload::UpToDate => ("up_to_date", Vec::new()),
    };
    Ok(Json(SyncedList {
        version: STANDARD.encode(document.version()),
        kind: kind.into(),
        payload: STANDARD.encode(payload),
    }))
}

fn decode_sync_version(encoded: &str) -> Result<Vec<u8>, PluginApiError> {
    if encoded.len() > MAX_SYNC_VERSION_BASE64 {
        return Err(ultros_db::plugin::PluginError::Invalid("invalid_version").into());
    }
    STANDARD
        .decode(encoded)
        .map_err(|_| ultros_db::plugin::PluginError::Invalid("invalid_version").into())
}

#[cfg(test)]
mod version_bound_tests {
    use super::*;

    #[test]
    fn real_wide_versions_fit_the_bounded_sync_envelope() {
        let document = ListDocument::new();
        for peer in 1..=5000_u64 {
            document.inner().set_peer_id(u64::MAX - peer).unwrap();
            document
                .inner()
                .get_map("meta")
                .insert("name", if peer % 2 == 0 { "a" } else { "b" })
                .unwrap();
            document.commit();
        }
        let version = STANDARD.encode(document.version());
        assert!(version.len() > 65_536);
        assert_eq!(decode_sync_version(&version).unwrap(), document.version());
        assert!(matches!(
            document
                .sync_payload(&decode_sync_version(&version).unwrap())
                .unwrap(),
            SyncPayload::UpToDate
        ));
        // Check the maximum combination arithmetically, without allocating
        // a maximum-sized request or needing an authenticated database fixture.
        let maximum_payload_base64 = (8_usize * 1024 * 1024).div_ceil(3) * 4;
        let maximum_envelope = MAX_SYNC_VERSION_BASE64 + maximum_payload_base64 + 1024;
        assert!(maximum_envelope > 12 * 1024 * 1024);
        assert!(maximum_envelope < MAX_SYNC_BODY_BYTES);
        assert!(decode_sync_version("invalid!").is_err());
    }

    #[test]
    fn estimate_payload_includes_world_totals_and_line_allocations() {
        use ultros_calc::list_estimate::{
            estimate_cart,
            fixtures::{listing, request},
        };
        let mut world_a = listing(1, 8, false, 100, 2);
        world_a.world_id = 63;
        let mut world_b = listing(2, 8, false, 150, 5);
        world_b.world_id = 73;
        let result = estimate_cart([(request(1, 8, Some(false), 4, 0), &[world_a, world_b][..])]);
        let json = estimate_payload("ver1", "Aether", chrono::Utc::now(), result);
        assert_eq!(json["total"], 500);
        assert_eq!(json["lines"][0]["unit_price"], 100);
        assert_eq!(json["lines"][0]["allocations"].as_array().unwrap().len(), 2);
        assert_eq!(json["lines"][0]["allocations"][0]["world_id"], 63);
        assert_eq!(json["lines"][0]["allocations"][0]["units"], 2);
        assert_eq!(json["lines"][0]["allocations"][1]["world_id"], 73);
        assert_eq!(json["lines"][0]["allocations"][1]["units"], 2);
        let totals = json["world_totals"].as_array().unwrap();
        assert_eq!(totals.len(), 2);
        assert_eq!(totals[0]["world_id"], 73);
        assert_eq!(totals[0]["total"], 300);
        assert_eq!(totals[1]["world_id"], 63);
        assert_eq!(totals[1]["total"], 200);
    }

    #[test]
    fn estimate_projects_schema_v2_craft_targets_into_consolidated_leaves() {
        use std::collections::BTreeMap;
        use ultros_calc::list_estimate::{LineRequest, estimate_cart};
        use ultros_calc::recipe_planner::Recipe;
        use ultros_db::list_doc::{RecipeCatalog, projected_rows};
        use ultros_list_doc::{RowKey, TargetKey};

        #[derive(Debug)]
        struct TestCatalog(BTreeMap<i32, Recipe>);
        impl RecipeCatalog for TestCatalog {
            fn recipe(&self, recipe_id: i32) -> Option<Recipe> {
                self.0.get(&recipe_id).cloned()
            }
            fn default_recipe_for_item(&self, item_id: i32) -> Option<Recipe> {
                self.0.values().find(|r| r.output == item_id).cloned()
            }
            fn is_crystal(&self, item_id: i32) -> bool {
                item_id == 8
            }
        }

        // Target recipe 100 yields 1x item 5056 requiring 2x intermediate 200 (recipe 201, yields 1x 300 raw).
        let mut recipes = BTreeMap::new();
        recipes.insert(
            100,
            Recipe {
                id: 100,
                output: 5056,
                yield_amount: 1,
                ingredients: vec![(200, 2), (8, 5)],
            },
        );
        recipes.insert(
            201,
            Recipe {
                id: 201,
                output: 200,
                yield_amount: 1,
                ingredients: vec![(300, 3)],
            },
        );
        let catalog = TestCatalog(recipes);

        let doc = ListDocument::new();
        doc.add_target(TargetKey::new(100), 2).unwrap();
        // 1 intermediate already on hand -> remaining 3 intermediates * 3 raw = 9x item 300 needed.
        doc.set_intermediate_on_hand(200, 1).unwrap();
        // Exclude crystals -> item 8 omitted.
        doc.set_craft_options(ultros_list_doc::CraftOptionsSnapshot {
            exclude_crystals: true,
            include_vendors: false,
        })
        .unwrap();
        // 4x item 300 already acquired on dormant/manual row -> 5x remaining to buy.
        doc.add_acquired_or_create(RowKey::new(300, None), 4)
            .unwrap();

        let rows = projected_rows(&doc, Some(&catalog));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].key, RowKey::new(300, None));
        assert_eq!(rows[0].need, 9);
        assert_eq!(rows[0].acquired, 4);

        let listing = ultros_api_types::ActiveListing {
            id: 1,
            world_id: 63,
            item_id: 300,
            price_per_unit: 120,
            quantity: 10,
            hq: false,
            timestamp: chrono::Utc::now().naive_utc(),
            retainer_id: 1,
        };
        let req = LineRequest {
            row_id: 0,
            item_id: rows[0].key.item_id,
            hq: rows[0].key.quality.into(),
            requested: rows[0].need as i32,
            acquired: rows[0].acquired as i32,
        };
        let result = estimate_cart([(req, &[listing][..])]);
        let payload = estimate_payload("ver2", "Aether", chrono::Utc::now(), result);
        assert_eq!(payload["total"], 600);
        assert_eq!(payload["lines"][0]["item_id"], 300);
        assert_eq!(payload["lines"][0]["remaining"], 5);
        assert_eq!(payload["world_totals"][0]["world_id"], 63);
        assert_eq!(payload["world_totals"][0]["total"], 600);
    }
}
