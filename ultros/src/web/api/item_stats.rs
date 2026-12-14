//! `/api/v1/item_stats/{world}/{item_id}` — per-item analyzer stats for
//! the item view's confidence chip.
//!
//! `{world}` may name a world, a datacenter, or a region; a multi-world scope
//! is folded together by
//! [`ultros_clickhouse::queries::aggregate_item_stats_variants`], which
//! documents how each field combines.
//!
//! Returns deep-scan rollup data for both HQ and NQ variants in one request.
//! The frontend renders a ConfidenceBadge that summarises sample size +
//! launder suspicion for the user.

use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
    http::header,
    response::{IntoResponse, Response},
};
use ultros_api_types::{
    item_stats::ItemStatsResponse,
    world_helper::{AnySelector, WorldHelper},
};

use crate::{analytics::AnalyticsBackend, market_client::MarketClient, web::error::WebError};

pub(crate) async fn load_item_stats_data(
    analytics: &AnalyticsBackend,
    world_helper: &WorldHelper,
    world_name: &str,
    item_id: i32,
) -> Result<ItemStatsResponse, WebError> {
    let scope = world_helper
        .lookup_world_by_name(world_name)
        .ok_or(WebError::NotFound)?;
    let world_ids: Vec<i32> = scope.all_worlds().map(|w| w.id).collect();
    if world_ids.is_empty() {
        return Err(WebError::NotFound);
    }

    let requests: Vec<(i32, u8, i32)> = world_ids
        .iter()
        .flat_map(|world_id| [(item_id, 0u8, *world_id), (item_id, 1u8, *world_id)])
        .collect();
    let scans = analytics
        .deep_scan_batch(30, &requests)
        .await
        .map_err(|e| {
            tracing::warn!(error = ?e, item_id, world_name, "item_stats analytics query failed");
            crate::web::error::ClickHouseQueryError::new("item_stats", e)
        })?;

    let variants = ultros_clickhouse::queries::aggregate_item_stats_variants(&scans);
    Ok(ItemStatsResponse {
        world_id: AnySelector::from(&scope).as_world_id(),
        item_id,
        variants,
    })
}

pub(crate) async fn serve_item_stats(
    analytics: &AnalyticsBackend,
    world_helper: &WorldHelper,
    world_name: &str,
    item_id: i32,
) -> Result<Response, WebError> {
    let payload = load_item_stats_data(analytics, world_helper, world_name, item_id).await?;
    let mut response = Json(payload).into_response();
    // Rollup refreshes every ~5 min worst case (1d window); a 60s browser
    // cache is comfortable and matches the cadence the user sees.
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        super::public_cache_control(60, 300, super::PUBLIC_STALE_IF_ERROR_SECS),
    );
    Ok(response)
}

pub(crate) async fn get_item_stats(
    State(market): State<Arc<dyn MarketClient>>,
    Path((world_name, item_id)): Path<(String, i32)>,
) -> Result<Response, WebError> {
    market.item_stats(&world_name, item_id).await
}
