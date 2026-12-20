#[cfg(test)]
use crate::analyzer_service::AnalyzerQueryResult;
use crate::{
    analyzer_service::{AnalyzerService, ResaleOptions, ResaleStats, SoldWithin},
    market_client::MarketClient,
    web::{
        error::WebError,
        home_feed_cache::{HomeFeedCache, shared_error_into_result, swr_cache_control},
        json_cache::SwrLoad,
    },
};
#[cfg(test)]
use axum::Json;
use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderName, HeaderValue, header},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use ultros_db::world_data::world_cache::WorldCache;

const BEST_DEALS_FRESH_TTL: Duration = Duration::from_secs(30);
const BEST_DEALS_SWR_WINDOW: Duration = Duration::from_secs(120);
const BEST_DEALS_STALE_TTL: Duration = Duration::from_secs(150);

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct BestDealsQuery {
    /// Minimum post-tax profit in gil.
    pub(crate) min_profit: Option<i32>,
    /// Require at least one sale within this window (`Day`, `Week`, or `Month`).
    pub(crate) filter_sale: Option<String>, // "Day", "Week", etc.
    /// `1` or `true` skips the cross-cutting `ResaleQualityFilter` so
    /// suspicious rows (Unusable / high-launder) appear with a chip.
    /// Default false — these are the rows the Flip Finder used to surface
    /// gil-trader laundering on (e.g. Copper Wristlets 3 → 18.9M).
    #[serde(default, deserialize_with = "super::query::optional_flag")]
    pub(crate) show_suspicious: Option<bool>,
    /// Cap on returned rows. Default 50, clamped to [1, 200].
    pub(crate) limit: Option<u32>,
    /// Reject rows selling slower than this many per day. Derived from the
    /// recent-sales buffer, so it has 100% coverage — unlike the ClickHouse
    /// enrichment fields, which are absent on ~93% of items.
    pub(crate) min_velocity: Option<f32>,
    /// Reject rows with fewer than this many sales in the recent buffer.
    pub(crate) min_buffer_sales: Option<u8>,
    /// Reject rows above this ROI percentage.
    pub(crate) max_roi: Option<f32>,
}

#[derive(Debug, Deserialize, Serialize, Clone, utoipa::ToSchema)]
pub(crate) struct ResaleStatsDto {
    /// Post-tax gil: the estimated sale price net of the 5% marketboard cut,
    /// minus the buy price. Same math as the Flip Finder with its `include_tax`
    /// toggle in the default (on) position, so the home page's Top
    /// Opportunities card and the analyzer table agree on a given flip.
    pub(crate) profit: i32,
    pub(crate) item_id: i32,
    pub(crate) hq: bool,
    pub(crate) sold_within: String,
    /// `profit / buy_price * 100`, so it is post-tax too. Always finite:
    /// nonpositive-cost rows are dropped upstream and the value is clamped to
    /// ±100000 to match the frontend's display ceiling.
    pub(crate) return_on_investment: f32,
    /// Gil paid — the cheapest listing in the region. Sent explicitly so
    /// clients don't have to back-solve it out of `profit / roi`, which the
    /// ROI clamp makes wrong for very cheap buys.
    pub(crate) buy_price: i32,
    /// Gil to *list* at, before the marketboard's cut. Note that
    /// `buy_price + profit` is the post-tax take, which is a smaller number.
    pub(crate) est_sale_price: i32,
    pub(crate) world_id: i32,
    // Phase 2 deep-scan enrichment. All default to "unknown/zero" when the
    // ClickHouse rollup is missing — older API consumers ignore these
    // fields gracefully (Serde tolerates unknown fields by default).
    pub(crate) confidence_band: ultros_api_types::trends::ConfidenceBand,
    pub(crate) vwap_30d: i32,
    pub(crate) sample_size_30d: u32,
    pub(crate) launder_suspicion: f32,
    // Buffer-derived stats. Unlike the deep-scan fields above these are
    // present on every row, which is why the card's credibility signals are
    // built on them.
    pub(crate) velocity_per_day: Option<f32>,
    pub(crate) buffer_sale_count: u8,
    pub(crate) recent_price_low: i32,
    pub(crate) recent_price_high: i32,
}

impl From<ResaleStats> for ResaleStatsDto {
    fn from(stats: ResaleStats) -> Self {
        Self {
            profit: stats.profit,
            item_id: stats.item_id,
            hq: stats.hq,
            sold_within: stats.sold_within.to_string(),
            return_on_investment: stats.return_on_investment,
            buy_price: stats.buy_price,
            est_sale_price: stats.est_sale_price,
            world_id: stats.world_id,
            confidence_band: stats.confidence_band,
            vwap_30d: stats.vwap_30d,
            sample_size_30d: stats.sample_size_30d,
            launder_suspicion: stats.launder_suspicion,
            velocity_per_day: stats.velocity_per_day,
            buffer_sale_count: stats.buffer_sale_count,
            recent_price_low: stats.recent_price_low,
            recent_price_high: stats.recent_price_high,
        }
    }
}

fn canonical_opt_f32(value: Option<f32>) -> String {
    match value {
        None => "-".to_string(),
        Some(v) if v.is_nan() => "nan".to_string(),
        Some(v) => {
            let normalized = if v == 0.0 { 0.0f32 } else { v };
            format!("{:08x}", normalized.to_bits())
        }
    }
}

fn best_deals_cache_key(
    world_id: i32,
    min_profit: Option<i32>,
    filter_sale_tag: &'static str,
    include_suspicious: bool,
    min_velocity: Option<f32>,
    min_buffer_sales: Option<u8>,
    max_roi: Option<f32>,
) -> String {
    format!(
        "best_deals:{world_id}:{}:{filter_sale_tag}:{}:{}:{}:{}",
        min_profit.map_or_else(|| "-".to_string(), |v| v.to_string()),
        u8::from(include_suspicious),
        canonical_opt_f32(min_velocity),
        min_buffer_sales.map_or_else(|| "-".to_string(), |v| v.to_string()),
        canonical_opt_f32(max_roi),
    )
}

/// Encode the full (up to 200-row) `ResaleStatsDto` JSON array with a compact
/// little-endian offset table: `[count: u32][end_offset_0..count-1: u32][json]`.
///
/// Cache hits with `limit >= count` slice the JSON array zero-copy; smaller
/// limits (`limit=20` on Home sharing an entry loaded by `limit=200` on Flip
/// Finder) copy the pre-serialized prefix up to `end_offsets[limit - 1]` and
/// close with `]`, avoiding serde round-tripping while preserving exact
/// `x-total-count`.
fn encode_cached_deals(dtos: &[ResaleStatsDto]) -> anyhow::Result<Bytes> {
    let count =
        u32::try_from(dtos.len()).map_err(|_| anyhow::anyhow!("best_deals row count overflow"))?;
    let mut json = Vec::with_capacity(2 + dtos.len() * 256);
    let mut end_offsets = Vec::with_capacity(dtos.len());
    json.push(b'[');
    for (idx, dto) in dtos.iter().enumerate() {
        if idx > 0 {
            json.push(b',');
        }
        serde_json::to_writer(&mut json, dto)?;
        let end = u32::try_from(json.len())
            .map_err(|_| anyhow::anyhow!("best_deals payload size overflow"))?;
        end_offsets.push(end);
    }
    json.push(b']');

    let mut buf = Vec::with_capacity(4 + end_offsets.len() * 4 + json.len());
    buf.extend_from_slice(&count.to_le_bytes());
    for offset in end_offsets {
        buf.extend_from_slice(&offset.to_le_bytes());
    }
    buf.extend_from_slice(&json);
    Ok(Bytes::from(buf))
}

fn slice_cached_deals(encoded: &Bytes, limit: usize) -> Option<(usize, Bytes)> {
    let count_bytes: [u8; 4] = encoded.get(0..4)?.try_into().ok()?;
    let count = u32::from_le_bytes(count_bytes) as usize;
    let json_start = 4usize.checked_add(count.checked_mul(4)?)?;
    if encoded.len() < json_start {
        return None;
    }
    if limit >= count {
        return Some((count, encoded.slice(json_start..)));
    }
    if limit == 0 {
        return Some((count, Bytes::from_static(b"[]")));
    }
    let offset_pos = 4 + (limit - 1) * 4;
    let end_bytes: [u8; 4] = encoded.get(offset_pos..offset_pos + 4)?.try_into().ok()?;
    let end = u32::from_le_bytes(end_bytes) as usize;
    let json_slice = &encoded[json_start..];
    if end > json_slice.len() {
        return None;
    }
    let mut out = Vec::with_capacity(end + 1);
    out.extend_from_slice(&json_slice[..end]);
    out.push(b']');
    Some((count, Bytes::from(out)))
}

pub(crate) async fn serve_best_deals(
    analyzer: &AnalyzerService,
    world_cache: &Arc<WorldCache>,
    cache: &HomeFeedCache,
    world_name: &str,
    query: &BestDealsQuery,
) -> Result<Response, WebError> {
    let world = world_cache.lookup_value_by_name(world_name)?;
    let world_id = world.as_world()?.id;
    let region = world_cache
        .get_region(&world)
        .ok_or_else(|| anyhow::anyhow!("Region not found for world {}", world_name))?;
    let region_id = region.id;

    let (filter_sale, filter_sale_tag) = match query.filter_sale.as_deref() {
        Some("Day") => (
            Some(SoldWithin::Today(crate::analyzer_service::SoldAmount(1))),
            "D",
        ),
        Some("Week") => (
            Some(SoldWithin::Week(crate::analyzer_service::SoldAmount(1))),
            "W",
        ),
        Some("Month") => (
            Some(SoldWithin::Month(crate::analyzer_service::SoldAmount(1))),
            "M",
        ),
        _ => (None, "-"),
    };
    let include_suspicious = query.show_suspicious.unwrap_or(false);

    let options = ResaleOptions {
        minimum_profit: query.min_profit,
        filter_world: None,
        filter_datacenter: None,
        filter_sale,
        include_suspicious,
        min_velocity_per_day: query.min_velocity,
        min_buffer_sales: query.min_buffer_sales,
        max_roi: query.max_roi,
    };
    let limit = query.limit.unwrap_or(50).clamp(1, 200) as usize;
    let cache_key = best_deals_cache_key(
        world_id,
        query.min_profit,
        filter_sale_tag,
        include_suspicious,
        query.min_velocity,
        query.min_buffer_sales,
        query.max_roi,
    );
    let analyzer = analyzer.clone();
    let world_cache = Arc::clone(world_cache);

    let loaded = match cache
        .get_or_load_swr(
            cache_key,
            BEST_DEALS_FRESH_TTL,
            BEST_DEALS_STALE_TTL,
            move || async move {
                let result = analyzer
                    .get_best_resale(world_id, region_id, options, &world_cache)
                    .await;
                let (stats, cacheable) = match result {
                    Some(res) => (res.data, !res.degraded),
                    None => (Vec::new(), false),
                };
                let dtos: Vec<ResaleStatsDto> =
                    stats.into_iter().map(ResaleStatsDto::from).collect();
                let body = encode_cached_deals(&dtos)?;
                Ok(SwrLoad { body, cacheable })
            },
        )
        .await
    {
        Ok(loaded) => loaded,
        Err(err) => return shared_error_into_result(err),
    };

    metrics::counter!(
        "ultros_home_feed_cache_total",
        "feed" => "best_deals",
        "disposition" => loaded.disposition.as_str()
    )
    .increment(1);

    let (total, body) = slice_cached_deals(loaded.body.raw(), limit)
        .ok_or_else(|| anyhow::anyhow!("corrupt cached best_deals payload"))?;
    let cache_control = swr_cache_control(&loaded, BEST_DEALS_FRESH_TTL, BEST_DEALS_SWR_WINDOW);
    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            ),
            (
                HeaderName::from_static("x-total-count"),
                HeaderValue::from(total),
            ),
            (header::CACHE_CONTROL, cache_control),
        ],
        body,
    )
        .into_response())
}

pub(crate) async fn get_best_deals(
    State(market): State<Arc<dyn MarketClient>>,
    Path(world_name): Path<String>,
    Query(query): Query<BestDealsQuery>,
) -> Result<Response, WebError> {
    market.best_deals(&world_name, &query).await
}

#[cfg(test)]
fn best_deals_response(
    result: Option<AnalyzerQueryResult<Vec<ResaleStats>>>,
    limit: usize,
) -> Response {
    let (stats, cacheable) = match result {
        Some(res) => (res.data, !res.degraded),
        None => (Vec::new(), false),
    };

    let cache_control = if cacheable {
        super::public_cache_control(30, 120, super::PUBLIC_STALE_IF_ERROR_SECS)
    } else {
        // Analyzer is warming up or ClickHouse enrichment failed; never cache
        // an empty or unfiltered fallback at the CDN.
        axum::http::HeaderValue::from_static("no-store")
    };

    let total = stats.len();
    let dtos: Vec<ResaleStatsDto> = stats
        .into_iter()
        .take(limit)
        .map(ResaleStatsDto::from)
        .collect();

    let mut response = Json(dtos).into_response();
    response.headers_mut().insert("x-total-count", total.into());
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, cache_control);
    response
}

#[cfg(test)]
mod tests {
    use super::{BestDealsQuery, best_deals_response};
    use crate::analyzer_service::AnalyzerQueryResult;
    use axum::extract::Query;
    use axum::http::{Uri, header};

    fn extract(query: &str) -> Result<BestDealsQuery, String> {
        let uri: Uri = format!("http://ultros.app/api/v1/best_deals/Sargatanas?{query}")
            .parse()
            .expect("test URI should parse");
        Query::<BestDealsQuery>::try_from_uri(&uri)
            .map(|Query(q)| q)
            .map_err(|rejection| rejection.body_text())
    }

    /// `TopOpportunity` always sends `show_suspicious=0` alongside the other
    /// params; before the flexible flag parser that 400'd the request and the
    /// component silently rendered nothing.
    #[test]
    fn numeric_show_suspicious_is_accepted_with_other_params() {
        let q = extract("min_profit=1000&filter_sale=Week&limit=5&show_suspicious=0")
            .expect("`0` must extract");
        assert_eq!(q.min_profit, Some(1000));
        assert_eq!(q.filter_sale.as_deref(), Some("Week"));
        assert_eq!(q.limit, Some(5));
        assert_eq!(q.show_suspicious, Some(false));
    }

    #[test]
    fn literal_show_suspicious_still_works() {
        assert_eq!(
            extract("show_suspicious=true")
                .expect("`true` must extract")
                .show_suspicious,
            Some(true)
        );
    }

    /// The card sends all three eligibility gates alongside the legacy
    /// params; they must survive extraction together.
    #[test]
    fn eligibility_params_extract_alongside_existing_ones() {
        let q = extract(
            "min_profit=10000&filter_sale=Week&limit=20&show_suspicious=0\
             &min_velocity=0.2&min_buffer_sales=2&max_roi=5000",
        )
        .expect("eligibility params must extract");
        assert_eq!(q.min_profit, Some(10000));
        assert_eq!(q.min_velocity, Some(0.2));
        assert_eq!(q.min_buffer_sales, Some(2));
        assert_eq!(q.max_roi, Some(5000.0));
    }

    #[test]
    fn eligibility_params_are_optional() {
        let q = extract("limit=10").expect("omitted params must extract");
        assert_eq!(q.min_velocity, None);
        assert_eq!(q.min_buffer_sales, None);
        assert_eq!(q.max_roi, None);
    }

    #[test]
    fn omitted_flag_defaults_to_none() {
        assert_eq!(
            extract("limit=10")
                .expect("omitted flag must extract")
                .show_suspicious,
            None
        );
    }

    #[test]
    fn best_deals_response_sets_no_store_when_uninitialized_or_degraded() {
        let uninitialized = best_deals_response(None, 50);
        assert_eq!(
            uninitialized.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );

        let degraded = best_deals_response(
            Some(AnalyzerQueryResult {
                data: Vec::new(),
                degraded: true,
            }),
            50,
        );
        assert_eq!(
            degraded.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );

        let healthy = best_deals_response(
            Some(AnalyzerQueryResult {
                data: Vec::new(),
                degraded: false,
            }),
            50,
        );
        assert_eq!(
            healthy.headers().get(header::CACHE_CONTROL).unwrap(),
            "public, max-age=30, stale-while-revalidate=120, stale-if-error=600"
        );
    }

    fn sample_dto(item_id: i32, profit: i32) -> super::ResaleStatsDto {
        super::ResaleStatsDto {
            profit,
            item_id,
            hq: false,
            sold_within: "3 sold today".into(),
            return_on_investment: 120.0,
            buy_price: 1000,
            est_sale_price: 1000 + profit,
            world_id: 54,
            confidence_band: ultros_api_types::trends::ConfidenceBand::High,
            vwap_30d: 5000,
            sample_size_30d: 25,
            launder_suspicion: 0.05,
            velocity_per_day: Some(2.5),
            buffer_sale_count: 3,
            recent_price_low: 4800,
            recent_price_high: 5200,
        }
    }

    #[test]
    fn encode_and_slice_cached_deals_matches_serde_json_across_limits() {
        for dtos in [
            vec![],
            vec![sample_dto(1, 3000)],
            vec![
                sample_dto(1, 9000),
                sample_dto(2, 6000),
                sample_dto(3, 3000),
            ],
        ] {
            let encoded = super::encode_cached_deals(&dtos).unwrap();
            for limit in [1usize, 2, 3, 50, 200] {
                let (total, sliced) = super::slice_cached_deals(&encoded, limit).unwrap();
                assert_eq!(total, dtos.len());
                let expected = serde_json::to_vec(&dtos[..limit.min(dtos.len())]).unwrap();
                assert_eq!(sliced.as_ref(), expected.as_slice(), "limit={limit}");
            }
        }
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

    async fn spawn_gated_clickhouse(
        status: u16,
        body: Vec<u8>,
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
        let mut world_cheapest = CheapestListings::default();
        let mut region_cheapest = CheapestListings::default();

        // Use synthetic item IDs absent from xiv_gen_db so the NPC vendor
        // anchor does not filter out any test fixture row.
        for (item_id, sale_price, buy_price) in [
            (900_001, 50_000, 10_000),
            (900_002, 30_000, 10_000),
            (900_003, 20_000, 10_000),
        ] {
            for h in [1i64, 2, 3] {
                history.add_sale(&sale_history::Model {
                    id: item_id * 10 + h as i32,
                    quantity: 1,
                    price_per_item: sale_price,
                    buying_character_id: h as i32,
                    hq: false,
                    sold_item_id: item_id,
                    sold_date: now - chrono::Duration::hours(h),
                    world_id: 54,
                });
            }
            let key = ItemKey { item_id, hq: false };
            world_cheapest.item_map.insert(
                key,
                CheapestListingValue {
                    price: sale_price,
                    world_id: 54,
                },
            );
            region_cheapest.item_map.insert(
                key,
                CheapestListingValue {
                    price: buy_price,
                    world_id: 54,
                },
            );
        }

        AnalyzerService::from_test_parts(
            BTreeMap::from([(54, history)]),
            BTreeMap::from([
                (AnySelector::World(54), world_cheapest),
                (AnySelector::Region(1), region_cheapest),
            ]),
            initiated,
            Arc::new(ch),
        )
    }

    #[tokio::test]
    async fn best_deals_caches_coalesces_and_slices_different_limits() {
        use crate::web::home_feed_cache::HomeFeedCache;
        use axum::http::StatusCode;
        use http_body_util::BodyExt;
        use std::sync::{Arc, atomic::Ordering};

        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let (ch, hits, server) =
            spawn_gated_clickhouse(200, Vec::new(), Some((started_tx, release_rx))).await;
        let analyzer = test_analyzer(ch, true);
        let world_cache = test_world_cache();
        let cache = HomeFeedCache::new(16);

        let q_small = BestDealsQuery {
            min_profit: Some(5000),
            filter_sale: Some("Week".into()),
            show_suspicious: None,
            limit: Some(1),
            min_velocity: Some(0.0),
            min_buffer_sales: Some(2),
            max_roi: None,
        };
        let q_full = BestDealsQuery {
            min_profit: Some(5000),
            filter_sale: Some("Week".into()),
            show_suspicious: Some(false),
            limit: Some(200),
            min_velocity: Some(-0.0),
            min_buffer_sales: Some(2),
            max_roi: None,
        };

        let a1 = analyzer.clone();
        let wc1 = Arc::clone(&world_cache);
        let c1 = cache.clone();
        let first = tokio::spawn(async move {
            super::serve_best_deals(&a1, &wc1, &c1, "Sargatanas", &q_small).await
        });
        started_rx.await.unwrap();

        let a2 = analyzer.clone();
        let wc2 = Arc::clone(&world_cache);
        let c2 = cache.clone();
        let second = tokio::spawn(async move {
            super::serve_best_deals(&a2, &wc2, &c2, "sargatanas", &q_full).await
        });
        tokio::task::yield_now().await;
        release_tx.send(()).unwrap();

        let (r1, r2) = tokio::join!(first, second);
        let r1 = r1.unwrap().expect("first caller succeeds");
        let r2 = r2.unwrap().expect("coalesced caller succeeds");
        server.await.unwrap();

        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "concurrent callers with different limits must coalesce into one deep_scan_batch"
        );
        assert_eq!(cache.len(), 1);

        assert_eq!(r1.status(), StatusCode::OK);
        assert_eq!(r1.headers().get("x-total-count").unwrap(), "3");
        let cc = r1
            .headers()
            .get(header::CACHE_CONTROL)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(
            cc == "public, max-age=30, stale-while-revalidate=120, stale-if-error=600"
                || cc == "public, max-age=29, stale-while-revalidate=120, stale-if-error=600",
            "unexpected Cache-Control: {cc}"
        );
        let rows1: Vec<super::ResaleStatsDto> =
            serde_json::from_slice(&r1.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(rows1.len(), 1);
        assert_eq!(rows1[0].item_id, 900_001);

        assert_eq!(r2.status(), StatusCode::OK);
        assert_eq!(r2.headers().get("x-total-count").unwrap(), "3");
        let rows2: Vec<super::ResaleStatsDto> =
            serde_json::from_slice(&r2.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(rows2.len(), 3);

        // Warm hit with another limit slices from cache without hitting ClickHouse.
        let q_mid = BestDealsQuery {
            min_profit: Some(5000),
            filter_sale: Some("Week".into()),
            show_suspicious: Some(false),
            limit: Some(2),
            min_velocity: Some(0.0),
            min_buffer_sales: Some(2),
            max_roi: None,
        };
        let r3 = super::serve_best_deals(&analyzer, &world_cache, &cache, "Sargatanas", &q_mid)
            .await
            .expect("warm hit succeeds");
        assert_eq!(r3.headers().get("x-total-count").unwrap(), "3");
        let rows3: Vec<super::ResaleStatsDto> =
            serde_json::from_slice(&r3.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(rows3.len(), 2);
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn best_deals_skips_cache_and_sets_no_store_when_degraded_or_uninitialized() {
        use crate::web::home_feed_cache::HomeFeedCache;
        use axum::http::StatusCode;
        use http_body_util::BodyExt;

        let world_cache = test_world_cache();
        let query = BestDealsQuery {
            min_profit: None,
            filter_sale: None,
            show_suspicious: None,
            limit: Some(50),
            min_velocity: None,
            min_buffer_sales: None,
            max_roi: None,
        };

        // Case 1: ClickHouse deep_scan fails -> degraded 200, no-store, not cached.
        let (ch, _hits, server) =
            spawn_gated_clickhouse(500, b"Code: 159. TIMEOUT_EXCEEDED".to_vec(), None).await;
        let analyzer = test_analyzer(ch, true);
        let cache = HomeFeedCache::new(16);
        let resp = super::serve_best_deals(&analyzer, &world_cache, &cache, "Sargatanas", &query)
            .await
            .expect("degraded response still returns 200");
        server.await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        assert_eq!(resp.headers().get("x-total-count").unwrap(), "3");
        assert_eq!(cache.len(), 0);

        // Case 2: Analyzer uninitialized -> 200 empty, no-store, not cached.
        let uninit_ch = ultros_clickhouse::ClickHouseClient::from_env();
        let uninit = test_analyzer(uninit_ch, false);
        let resp = super::serve_best_deals(&uninit, &world_cache, &cache, "Sargatanas", &query)
            .await
            .expect("uninitialized returns 200");
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        assert_eq!(resp.headers().get("x-total-count").unwrap(), "0");
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(bytes.as_ref(), b"[]");
        assert_eq!(cache.len(), 0);
    }
}
