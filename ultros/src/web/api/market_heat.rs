//! `/api/v1/market_heat/{world}` — feeds the home-page Market Heat band.

use std::sync::Arc;
use std::time::Duration;

use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
};
use ultros_api_types::{
    market_heat::{CategoryHeat, HeatBand, MarketHeatResponse},
    world_helper::{AnySelector, WorldHelper},
};

use crate::{
    analytics::AnalyticsBackend,
    market_client::MarketClient,
    web::{
        error::WebError,
        home_feed_cache::{HomeFeedCache, shared_error_into_result, swr_cache_control},
        json_cache::SwrLoad,
    },
};

const MARKET_HEAT_FRESH_TTL: Duration = Duration::from_secs(60);
const MARKET_HEAT_SWR_WINDOW: Duration = Duration::from_secs(300);
const MARKET_HEAT_STALE_TTL: Duration = Duration::from_secs(360);

pub(crate) async fn serve_market_heat(
    analytics: &AnalyticsBackend,
    world_helper: &WorldHelper,
    cache: &HomeFeedCache,
    world_name: &str,
) -> Result<Response, WebError> {
    let world = world_helper
        .lookup_world_by_name(world_name)
        .ok_or(WebError::NotFound)?;
    let world_id = match AnySelector::from(&world) {
        AnySelector::World(id) => id,
        _ => return Err(WebError::BadRequest),
    };

    let cache_key = format!("market_heat:{world_id}");
    let analytics = analytics.clone();

    let loaded = match cache
        .get_or_load_swr(
            cache_key,
            MARKET_HEAT_FRESH_TTL,
            MARKET_HEAT_STALE_TTL,
            move || async move {
                let rows = analytics.category_heat(world_id).await.map_err(|e| {
                    tracing::warn!(error = ?e, world_id, "market_heat analytics query failed");
                    crate::web::error::ClickHouseQueryError::new("market_heat", e)
                })?;

                // The query returns only categories that had activity. We pad to the
                // full 5-category set so the frontend layout stays stable across
                // worlds with sparse data — a Cool/NoData row is more useful than a
                // missing slot.
                let mut by_id: std::collections::HashMap<u8, _> =
                    rows.into_iter().map(|r| (r.category_id, r)).collect();
                let categories: Vec<CategoryHeat> = (1u8..=5u8)
                    .map(|id| {
                        let r = by_id.remove(&id);
                        let (item_count, pct, vol) = match &r {
                            Some(r) => (r.item_count, r.avg_pct_change_24h, r.gil_volume_24h),
                            None => (0u32, 0.0, 0u64),
                        };
                        CategoryHeat {
                            category_id: id,
                            item_count,
                            avg_pct_change_24h: pct,
                            gil_volume_24h: vol,
                            band: HeatBand::from_pct(pct, item_count),
                        }
                    })
                    .collect();

                let body = serde_json::to_vec(&MarketHeatResponse {
                    world_id,
                    categories,
                })
                .map_err(anyhow::Error::from)?;
                Ok(SwrLoad {
                    body: Bytes::from(body),
                    cacheable: true,
                })
            },
        )
        .await
    {
        Ok(loaded) => loaded,
        Err(err) => return shared_error_into_result(err),
    };

    metrics::counter!(
        "ultros_home_feed_cache_total",
        "feed" => "market_heat",
        "disposition" => loaded.disposition.as_str()
    )
    .increment(1);

    let cache_control = swr_cache_control(&loaded, MARKET_HEAT_FRESH_TTL, MARKET_HEAT_SWR_WINDOW);
    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            ),
            (header::CACHE_CONTROL, cache_control),
        ],
        loaded.body.raw().clone(),
    )
        .into_response())
}

pub(crate) async fn get_market_heat(
    State(market): State<Arc<dyn MarketClient>>,
    Path(world_name): Path<String>,
) -> Result<Response, WebError> {
    market.market_heat(&world_name).await
}

#[cfg(test)]
mod tests {
    use super::serve_market_heat;
    use crate::{
        analytics::AnalyticsBackend,
        web::{error::WebError, home_feed_cache::HomeFeedCache},
    };
    use axum::{
        http::{StatusCode, header},
        response::IntoResponse,
    };
    use http_body_util::BodyExt;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use ultros_api_types::{
        market_heat::{HeatBand, MarketHeatResponse},
        world::{Datacenter, Region, World, WorldData},
        world_helper::WorldHelper,
    };
    use ultros_clickhouse::ClickHouseClient;

    async fn read_http_request(socket: &mut tokio::net::TcpStream) {
        let mut buf = Vec::with_capacity(4096);
        let mut chunk = [0u8; 1024];
        let header_end = loop {
            let n = socket.read(&mut chunk).await.unwrap();
            if n == 0 {
                return;
            }
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let headers = String::from_utf8_lossy(&buf[..header_end]);
        let content_len = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        while buf.len() < header_end + content_len {
            let n = socket.read(&mut chunk).await.unwrap();
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
        }
    }

    fn encode_category_heat_row(
        category_id: u8,
        item_count: u32,
        avg_pct_change_24h: f32,
        gil_volume_24h: u64,
    ) -> Vec<u8> {
        let mut out = Vec::with_capacity(17);
        out.push(category_id);
        out.extend_from_slice(&item_count.to_le_bytes());
        out.extend_from_slice(&avg_pct_change_24h.to_le_bytes());
        out.extend_from_slice(&gil_volume_24h.to_le_bytes());
        out
    }

    async fn spawn_gated_clickhouse(
        status: u16,
        body: Vec<u8>,
        gate: Option<(
            tokio::sync::oneshot::Sender<()>,
            tokio::sync::oneshot::Receiver<()>,
        )>,
    ) -> (
        ClickHouseClient,
        Arc<AtomicUsize>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = Arc::clone(&hits);
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            read_http_request(&mut socket).await;
            hits_clone.fetch_add(1, Ordering::SeqCst);
            if let Some((started_tx, release_rx)) = gate {
                let _ = started_tx.send(());
                let _ = release_rx.await;
            }
            let reason = if status == 200 {
                "OK"
            } else {
                "Internal Server Error"
            };
            let head = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(&body).await.unwrap();
            let _ = socket.shutdown().await;
        });
        let client = ClickHouseClient::from_client(
            clickhouse::Client::default()
                .with_url(url)
                .with_compression(clickhouse::Compression::None)
                .with_validation(false),
        );
        (client, hits, handle)
    }

    fn test_world_helper() -> Arc<WorldHelper> {
        Arc::new(WorldHelper::from(WorldData {
            regions: vec![Region {
                id: 1,
                name: "North-America".into(),
                datacenters: vec![Datacenter {
                    id: 10,
                    name: "Aether".into(),
                    region_id: 1,
                    worlds: vec![World {
                        id: 54,
                        name: "Sargatanas".into(),
                        datacenter_id: 10,
                    }],
                }],
            }],
        }))
    }

    #[tokio::test]
    async fn market_heat_caches_healthy_response_and_coalesces_concurrent_misses() {
        let mut payload = Vec::new();
        payload.extend_from_slice(&encode_category_heat_row(1, 20, 12.5, 5_000_000));
        payload.extend_from_slice(&encode_category_heat_row(3, 15, -4.0, 2_000_000));

        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let (ch, hits, server) =
            spawn_gated_clickhouse(200, payload, Some((started_tx, release_rx))).await;
        let analytics = AnalyticsBackend::clickhouse_only(ch);
        let world_helper = test_world_helper();
        let cache = HomeFeedCache::new(16);

        let a1 = analytics.clone();
        let wh1 = Arc::clone(&world_helper);
        let c1 = cache.clone();
        let first =
            tokio::spawn(async move { serve_market_heat(&a1, &wh1, &c1, "Sargatanas").await });
        started_rx.await.unwrap();

        let a2 = analytics.clone();
        let wh2 = Arc::clone(&world_helper);
        let c2 = cache.clone();
        let second =
            tokio::spawn(async move { serve_market_heat(&a2, &wh2, &c2, "sargatanas").await });
        tokio::task::yield_now().await;
        release_tx.send(()).unwrap();

        let (r1, r2) = tokio::join!(first, second);
        let r1 = r1.unwrap().expect("first request succeeds");
        let r2 = r2.unwrap().expect("coalesced follower succeeds");
        server.await.unwrap();

        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "concurrent misses must coalesce into a single ClickHouse query"
        );
        assert!(
            cache.get("market_heat:54").is_some(),
            "healthy market_heat response must populate HomeFeedCache"
        );

        for resp in [r1, r2] {
            assert_eq!(resp.status(), StatusCode::OK);
            let cc = resp
                .headers()
                .get(header::CACHE_CONTROL)
                .unwrap()
                .to_str()
                .unwrap();
            assert!(
                cc == "public, max-age=60, stale-while-revalidate=300, stale-if-error=600"
                    || cc == "public, max-age=59, stale-while-revalidate=300, stale-if-error=600",
                "unexpected Cache-Control: {cc}"
            );
            let bytes = resp.into_body().collect().await.unwrap().to_bytes();
            let parsed: MarketHeatResponse = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(parsed.world_id, 54);
            assert_eq!(parsed.categories.len(), 5);
            assert_eq!(parsed.categories[0].item_count, 20);
            assert_eq!(parsed.categories[1].band, HeatBand::NoData);
            assert_eq!(parsed.categories[2].item_count, 15);
        }

        // Warm hit serves from HomeFeedCache with zero ClickHouse traffic.
        let cached = serve_market_heat(&analytics, &world_helper, &cache, "Sargatanas")
            .await
            .expect("warm cache hit succeeds");
        assert_eq!(cached.status(), StatusCode::OK);
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn market_heat_does_not_cache_clickhouse_failure_and_validates_scope() {
        let (ch, hits, server) =
            spawn_gated_clickhouse(500, b"Code: 159. TIMEOUT_EXCEEDED".to_vec(), None).await;
        let analytics = AnalyticsBackend::clickhouse_only(ch);
        let world_helper = test_world_helper();
        let cache = HomeFeedCache::new(16);

        let err_resp = serve_market_heat(&analytics, &world_helper, &cache, "Sargatanas")
            .await
            .into_response();
        server.await.unwrap();
        assert_eq!(err_resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            err_resp.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        assert!(cache.get("market_heat:54").is_none());
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        assert!(matches!(
            serve_market_heat(&analytics, &world_helper, &cache, "MissingWorld").await,
            Err(WebError::NotFound)
        ));
        assert!(matches!(
            serve_market_heat(&analytics, &world_helper, &cache, "North-America").await,
            Err(WebError::BadRequest)
        ));
    }
}
