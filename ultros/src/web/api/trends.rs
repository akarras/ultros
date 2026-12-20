use std::sync::Arc;
use std::time::Duration;

#[cfg(test)]
use axum::Json;
use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use tracing::instrument;
use ultros_api_types::trends::TrendsData;
use ultros_db::world_data::world_cache::{AnySelector, WorldCache};

use crate::{
    analyzer_service::{AnalyzerQueryResult, AnalyzerService},
    market_client::MarketClient,
    web::{
        error::WebError,
        home_feed_cache::{HomeFeedCache, shared_error_into_result, swr_cache_control},
        json_cache::SwrLoad,
    },
};

const TRENDS_FRESH_TTL: Duration = Duration::from_secs(60);
const TRENDS_SWR_WINDOW: Duration = Duration::from_secs(300);
const TRENDS_STALE_TTL: Duration = Duration::from_secs(360);

#[derive(Debug, Deserialize, Default, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct TrendsQuery {
    /// One of 7, 30, or 90 — selects the v2 CH-backed window aggregate.
    /// When omitted the endpoint returns the legacy pre-bucketed payload
    /// (`high_velocity` / `rising_price` / `falling_price`) for backward
    /// compatibility with any existing API consumer.
    pub window: Option<u16>,
    /// `1` / `true` bypasses the cross-cutting `ResaleQualityFilter` so
    /// suspicious rows surface with a chip. Default false.
    #[serde(default, deserialize_with = "super::query::optional_flag")]
    pub show_suspicious: Option<bool>,
}

fn trends_cache_key(
    world_id: i32,
    normalized_window: Option<u16>,
    include_suspicious: bool,
) -> String {
    match normalized_window {
        Some(window_days) => format!(
            "trends:{world_id}:v2:{window_days}:{}",
            u8::from(include_suspicious)
        ),
        None => format!("trends:{world_id}:v1"),
    }
}

#[instrument(skip(analyzer, world_cache, cache))]
pub(crate) async fn serve_trends(
    analyzer: &AnalyzerService,
    world_cache: &WorldCache,
    cache: &HomeFeedCache,
    world_name: &str,
    query: &TrendsQuery,
) -> Result<Response, WebError> {
    let selector = world_cache
        .lookup_value_by_name(world_name)
        .map_err(|_| WebError::NotFound)?;
    let selector = AnySelector::from(&selector);

    let world_id = match selector {
        AnySelector::World(id) => id,
        _ => return Err(WebError::BadRequest),
    };

    // V2 path: ?window= supplied → return a flat sorted list under
    // `items`. Clamp the window to the values the rollup actually
    // produces (7/30/90); anything else falls back to 30.
    let normalized_window = query.window.map(|raw_window| match raw_window {
        7 | 30 | 90 => raw_window,
        _ => 30,
    });
    let include_suspicious = query.show_suspicious.unwrap_or(false);
    let cache_key = trends_cache_key(world_id, normalized_window, include_suspicious);
    let analyzer = analyzer.clone();

    let loaded = match cache
        .get_or_load_swr(
            cache_key,
            TRENDS_FRESH_TTL,
            TRENDS_STALE_TTL,
            move || async move {
                let result = if let Some(window_days) = normalized_window {
                    analyzer
                        .get_trends_v2(world_id, window_days, include_suspicious)
                        .await
                        .map(|res| AnalyzerQueryResult {
                            data: TrendsData {
                                items: res.data,
                                high_velocity: vec![],
                                rising_price: vec![],
                                falling_price: vec![],
                            },
                            degraded: res.degraded,
                        })
                } else {
                    // Legacy v1 path — pre-bucketed lists, kept for any older client.
                    analyzer.get_trends(world_id).await
                };
                let (trends, cacheable) = match result {
                    Some(res) => (res.data, !res.degraded),
                    None => (
                        TrendsData {
                            items: vec![],
                            high_velocity: vec![],
                            rising_price: vec![],
                            falling_price: vec![],
                        },
                        false,
                    ),
                };
                let body = serde_json::to_vec(&trends).map_err(anyhow::Error::from)?;
                Ok(SwrLoad {
                    body: Bytes::from(body),
                    cacheable,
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
        "feed" => "trends",
        "disposition" => loaded.disposition.as_str()
    )
    .increment(1);

    let cache_control = swr_cache_control(&loaded, TRENDS_FRESH_TTL, TRENDS_SWR_WINDOW);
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

#[instrument(skip(market))]
pub async fn get_trends(
    State(market): State<Arc<dyn MarketClient>>,
    Path(world_name): Path<String>,
    Query(query): Query<TrendsQuery>,
) -> Result<Response, WebError> {
    market.trends(&world_name, &query).await
}

#[cfg(test)]
fn trends_response(result: Option<AnalyzerQueryResult<TrendsData>>) -> Response {
    let (trends, cacheable) = match result {
        Some(res) => (res.data, !res.degraded),
        None => (
            TrendsData {
                items: vec![],
                high_velocity: vec![],
                rising_price: vec![],
                falling_price: vec![],
            },
            false,
        ),
    };

    let cache_control = if cacheable {
        super::public_cache_control(60, 300, super::PUBLIC_STALE_IF_ERROR_SECS)
    } else {
        // Analyzer is warming up or ClickHouse enrichment failed; never cache
        // an empty or degraded fallback at the CDN.
        axum::http::HeaderValue::from_static("no-store")
    };

    let mut response = Json(trends).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, cache_control);
    response
}

#[cfg(test)]
mod tests {
    use super::{TrendsQuery, trends_response};
    use crate::analyzer_service::AnalyzerQueryResult;
    use axum::extract::Query;
    use axum::http::{Uri, header};
    use ultros_api_types::trends::TrendsData;

    fn extract(query: &str) -> Result<TrendsQuery, String> {
        let uri: Uri = format!("http://ultros.app/api/v1/trends/Sargatanas?{query}")
            .parse()
            .expect("test URI should parse");
        Query::<TrendsQuery>::try_from_uri(&uri)
            .map(|Query(q)| q)
            .map_err(|rejection| rejection.body_text())
    }

    /// The frontend sends `show_suspicious=0|1`, which `serde_urlencoded`
    /// rejects for a bare `Option<bool>` — and a `Query` rejection is a 400
    /// for the entire request, so the Trends page rendered nothing at all.
    #[test]
    fn numeric_show_suspicious_is_accepted() {
        let off = extract("window=30&show_suspicious=0").expect("`0` must extract");
        assert_eq!(off.window, Some(30));
        assert_eq!(off.show_suspicious, Some(false));

        let on = extract("window=30&show_suspicious=1").expect("`1` must extract");
        assert_eq!(on.show_suspicious, Some(true));
    }

    #[test]
    fn literal_show_suspicious_still_works() {
        assert_eq!(
            extract("window=7&show_suspicious=true")
                .expect("`true` must extract")
                .show_suspicious,
            Some(true)
        );
        assert_eq!(
            extract("window=90&show_suspicious=false")
                .expect("`false` must extract")
                .show_suspicious,
            Some(false)
        );
    }

    #[test]
    fn omitted_flag_defaults_to_none() {
        let q = extract("window=30").expect("omitted flag must extract");
        assert_eq!(q.show_suspicious, None);
        // The handler treats `None` as "filter suspicious rows out".
        assert!(!q.show_suspicious.unwrap_or(false));
    }

    #[test]
    fn nonsense_flag_is_still_rejected() {
        assert!(extract("window=30&show_suspicious=banana").is_err());
    }

    #[test]
    fn trends_response_sets_no_store_when_uninitialized_or_degraded() {
        let empty = TrendsData {
            items: vec![],
            high_velocity: vec![],
            rising_price: vec![],
            falling_price: vec![],
        };

        let uninitialized = trends_response(None);
        assert_eq!(
            uninitialized.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );

        let degraded = trends_response(Some(AnalyzerQueryResult {
            data: empty.clone(),
            degraded: true,
        }));
        assert_eq!(
            degraded.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );

        let healthy = trends_response(Some(AnalyzerQueryResult {
            data: empty,
            degraded: false,
        }));
        assert_eq!(
            healthy.headers().get(header::CACHE_CONTROL).unwrap(),
            "public, max-age=60, stale-while-revalidate=300, stale-if-error=600"
        );
    }

    async fn read_http_request(socket: &mut tokio::net::TcpStream) {
        use tokio::io::AsyncReadExt;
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

    fn encode_deep_scan_row(item_id: i32, hq: u8, world_id: i32, window_days: u16) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&item_id.to_le_bytes());
        out.push(hq);
        out.extend_from_slice(&world_id.to_le_bytes());
        out.extend_from_slice(&window_days.to_le_bytes());
        for v in [5000u32, 5000, 4500, 4800, 5200, 5500, 200] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for v in [25u32, 24, 1] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&50u64.to_le_bytes());
        out.extend_from_slice(&250_000u64.to_le_bytes());
        out.extend_from_slice(&12u32.to_le_bytes());
        out.push(90u8);
        out.push(4u8);
        out.extend_from_slice(b"high");
        out.extend_from_slice(&0.05f32.to_le_bytes());
        out
    }

    async fn spawn_mock_clickhouse_with_first_gate(
        responses: Vec<(u16, Vec<u8>)>,
        gate: Option<(
            tokio::sync::oneshot::Sender<()>,
            tokio::sync::oneshot::Receiver<()>,
        )>,
    ) -> (
        ultros_clickhouse::ClickHouseClient,
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
        tokio::task::JoinHandle<()>,
    ) {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        use tokio::io::AsyncWriteExt;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = Arc::clone(&hits);
        let handle = tokio::spawn(async move {
            let mut gate = gate;
            for (status, body) in responses {
                let (mut socket, _) = listener.accept().await.unwrap();
                read_http_request(&mut socket).await;
                hits_clone.fetch_add(1, Ordering::SeqCst);
                if let Some((started_tx, release_rx)) = gate.take() {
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
            }
        });
        let client = ultros_clickhouse::ClickHouseClient::from_client(
            clickhouse::Client::default()
                .with_url(url)
                .with_compression(clickhouse::Compression::None)
                .with_validation(false),
        );
        (client, hits, handle)
    }

    fn test_world_cache() -> std::sync::Arc<ultros_db::world_data::world_cache::WorldCache> {
        use std::sync::Arc;
        use ultros_db::{
            entity::{datacenter, region, world},
            world_data::world_cache::WorldCache,
        };
        Arc::new(WorldCache::from_models(
            vec![world::Model {
                id: 54,
                name: "Sargatanas".into(),
                datacenter_id: 10,
            }],
            vec![datacenter::Model {
                id: 10,
                name: "Aether".into(),
                region_id: 1,
            }],
            vec![region::Model {
                id: 1,
                name: "North-America".into(),
            }],
        ))
    }

    fn test_analyzer(
        ch: ultros_clickhouse::ClickHouseClient,
        initiated: bool,
    ) -> crate::analyzer_service::AnalyzerService {
        use crate::analyzer_service::{
            AnalyzerService, CheapestListingValue, CheapestListings, ItemKey, SaleHistory,
        };
        use std::collections::BTreeMap;
        use std::sync::Arc;
        use ultros_db::{entity::sale_history, world_data::world_cache::AnySelector};

        let now = chrono::Utc::now().naive_utc();
        let mut history = SaleHistory::default();
        for h in [1i64, 2, 3] {
            history.add_sale(&sale_history::Model {
                id: h as i32,
                quantity: 1,
                price_per_item: 5000,
                buying_character_id: h as i32,
                hq: false,
                sold_item_id: 1,
                sold_date: now - chrono::Duration::hours(h),
                world_id: 54,
            });
        }
        let mut cheapest = CheapestListings::default();
        cheapest.item_map.insert(
            ItemKey {
                item_id: 1,
                hq: false,
            },
            CheapestListingValue {
                price: 4900,
                world_id: 54,
            },
        );
        AnalyzerService::from_test_parts(
            BTreeMap::from([(54, history)]),
            BTreeMap::from([(AnySelector::World(54), cheapest)]),
            initiated,
            Arc::new(ch),
        )
    }

    #[tokio::test]
    async fn trends_v2_caches_and_coalesces_concurrent_misses_with_normalized_keys() {
        use crate::web::home_feed_cache::HomeFeedCache;
        use axum::http::StatusCode;
        use http_body_util::BodyExt;
        use std::sync::{Arc, atomic::Ordering};

        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let (ch, hits, server) = spawn_mock_clickhouse_with_first_gate(
            vec![(200, encode_deep_scan_row(1, 0, 54, 30)), (200, Vec::new())],
            Some((started_tx, release_rx)),
        )
        .await;
        let analyzer = test_analyzer(ch, true);
        let world_cache = test_world_cache();
        let cache = HomeFeedCache::new(16);

        // Both normalize to `trends:54:v2:30:0` (window=15 clamps to 30,
        // show_suspicious=None equals Some(false)).
        let q1 = TrendsQuery {
            window: Some(30),
            show_suspicious: None,
        };
        let q2 = TrendsQuery {
            window: Some(15),
            show_suspicious: Some(false),
        };

        let a1 = analyzer.clone();
        let wc1 = Arc::clone(&world_cache);
        let c1 = cache.clone();
        let first =
            tokio::spawn(
                async move { super::serve_trends(&a1, &wc1, &c1, "Sargatanas", &q1).await },
            );
        started_rx.await.unwrap();

        let a2 = analyzer.clone();
        let wc2 = Arc::clone(&world_cache);
        let c2 = cache.clone();
        let second =
            tokio::spawn(
                async move { super::serve_trends(&a2, &wc2, &c2, "sargatanas", &q2).await },
            );
        tokio::task::yield_now().await;
        release_tx.send(()).unwrap();

        let (r1, r2) = tokio::join!(first, second);
        let r1 = r1.unwrap().expect("first request succeeds");
        let r2 = r2.unwrap().expect("coalesced follower succeeds");
        server.await.unwrap();

        assert_eq!(
            hits.load(Ordering::SeqCst),
            2,
            "concurrent misses must coalesce into one deep_scan_batch + one sparklines_batch"
        );
        assert!(cache.get("trends:54:v2:30:0").is_some());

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
            let parsed: TrendsData =
                serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes())
                    .unwrap();
            assert_eq!(parsed.items.len(), 1);
            assert_eq!(parsed.items[0].item_id, 1);
        }

        // Warm hit does zero ClickHouse work.
        let cached = super::serve_trends(
            &analyzer,
            &world_cache,
            &cache,
            "Sargatanas",
            &TrendsQuery {
                window: Some(30),
                show_suspicious: Some(false),
            },
        )
        .await
        .expect("warm hit succeeds");
        assert_eq!(cached.status(), StatusCode::OK);
        assert_eq!(hits.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn trends_skips_cache_and_sets_no_store_when_degraded_or_uninitialized() {
        use crate::web::home_feed_cache::HomeFeedCache;
        use axum::http::StatusCode;

        let world_cache = test_world_cache();
        let query = TrendsQuery {
            window: Some(30),
            show_suspicious: Some(false),
        };

        // Case 1: sparklines_batch fails -> degraded 200, no-store, not cached.
        let (ch, _hits, server) = spawn_mock_clickhouse_with_first_gate(
            vec![
                (200, encode_deep_scan_row(1, 0, 54, 30)),
                (500, b"Code: 159. TIMEOUT_EXCEEDED".to_vec()),
            ],
            None,
        )
        .await;
        let analyzer = test_analyzer(ch, true);
        let cache = HomeFeedCache::new(16);
        let resp = super::serve_trends(&analyzer, &world_cache, &cache, "Sargatanas", &query)
            .await
            .expect("degraded response returns 200");
        server.await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        assert!(cache.get("trends:54:v2:30:0").is_none());

        // Case 2: uninitialized analyzer -> 200, no-store, not cached.
        let uninit = test_analyzer(ultros_clickhouse::ClickHouseClient::from_env(), false);
        let resp = super::serve_trends(&uninit, &world_cache, &cache, "Sargatanas", &query)
            .await
            .expect("uninitialized returns 200");
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        assert!(cache.get("trends:54:v2:30:0").is_none());
    }
}
