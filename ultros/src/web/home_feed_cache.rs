//! In-process TTL cache for the home-page and market-overview feeds
//! (`market_pulse`, `movers`, `market_heat`, `best_deals`, `trends`, and
//! `recentSales` for a datacenter/region).
//!
//! The logged-out home page shows the visitor's guessed *region*, so every
//! anonymous page view lands on one of a handful of identical requests.
//! Without a server-side cache each of those views paid a ClickHouse scan
//! (plus a Postgres count); `Cache-Control` alone only helps a browser that
//! already asked. Values are serialized JSON bodies keyed by the full request
//! (`"<feed>:<scope>:<params>"`), so a hit skips both the query and the
//! serialization.
//!
//! Shares [`super::json_cache::JsonCache`] with chart responses: overflow
//! drops expired entries first, then arbitrary ones. The key space is small
//! (feeds × scopes × directions), so eviction is a backstop, not a policy.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    http::HeaderValue,
    response::{IntoResponse, Response},
};

use super::{
    error::{SharedWebError, WebError},
    json_cache::SwrValue,
};

pub(crate) type HomeFeedCache = super::json_cache::JsonCache<String>;

/// Construct the production home-feed SWR cache (`market_pulse`, `movers`,
/// `market_heat`, `best_deals`, `trends`, region/DC `recentSales`). Runs up to
/// 32 coalesced jobs concurrently and falls back to inline execution on
/// overflow so cold bursts never 503 visitors.
pub(crate) fn new_home_feed_cache() -> HomeFeedCache {
    super::json_cache::JsonCache::with_swr_budget(512, 32 * 1024 * 1024, 32)
}

/// Convert a [`SharedWebError`] from [`HomeFeedCache::get_or_load_swr`] into
/// `Result<Response, WebError>` for endpoints whose
/// [`crate::market_client::MarketClient`] boundary returns `WebError`.
/// Preserves typed unit variants directly and renders multi-caller shared
/// errors via [`IntoResponse`].
pub(crate) fn shared_error_into_result(err: SharedWebError) -> Result<Response, WebError> {
    match Arc::try_unwrap(err.0) {
        Ok(web_err) => Err(web_err),
        Err(shared) => match shared.as_ref() {
            WebError::NotAuthenticated => Err(WebError::NotAuthenticated),
            WebError::NotFound => Err(WebError::NotFound),
            WebError::BadRequest => Err(WebError::BadRequest),
            WebError::TemporarilyUnavailable => Err(WebError::TemporarilyUnavailable),
            _ => Ok(SharedWebError(shared).into_response()),
        },
    }
}

/// Compute the `Cache-Control` header for an [`SwrValue`]: `no-store` when
/// degraded/uncacheable, or deadline-clamped public SWR directives matching
/// the origin TTL and SWR window.
pub(crate) fn swr_cache_control(
    loaded: &SwrValue,
    fresh_ttl: Duration,
    swr_window: Duration,
) -> HeaderValue {
    if loaded.cacheable {
        super::api::public_cache_control_for_deadlines(
            fresh_ttl,
            swr_window,
            super::api::PUBLIC_STALE_IF_ERROR_SECS,
            loaded.stored_at,
            loaded.fresh_until,
            loaded.stale_until,
            Instant::now(),
        )
    } else {
        HeaderValue::from_static("no-store")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn returns_a_stored_value_within_ttl() {
        let cache = HomeFeedCache::new(4);
        cache.insert("pulse:3".into(), "a", Duration::from_secs(60));
        assert_eq!(
            cache.get("pulse:3"),
            Some(axum::body::Bytes::from_static(b"a"))
        );
        assert_eq!(cache.get("pulse:4"), None);
    }

    #[test]
    fn expired_entries_are_not_returned() {
        let cache = HomeFeedCache::new(4);
        cache.insert("pulse:3".into(), "a", Duration::from_secs(0));
        assert_eq!(cache.get("pulse:3"), None);
    }

    #[test]
    fn insert_past_capacity_evicts_rather_than_growing_forever() {
        let cache = HomeFeedCache::new(2);
        for i in 0..5 {
            cache.insert(format!("k{i}"), i.to_string(), Duration::from_secs(60));
        }
        assert!(cache.len() <= 2, "capacity must bound the map");
    }
}
