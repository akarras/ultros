use std::{sync::Arc, time::Duration};

use axum::{
    Json,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use ultros_api_types::recent_sales::{RecentSales, RecentSalesColumnar, SaleData, Sales};
use ultros_db::world_data::world_cache::{AnySelector, WorldCache};

use super::is_columnar;
use crate::{
    analyzer_service::AnalyzerService,
    market_client::MarketClient,
    web::{
        error::{SharedWebError, WebError},
        home_feed_cache::HomeFeedCache,
        json_cache::SwrLoad,
    },
};

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct RecentSalesQuery {
    /// `ticker` returns the last eight distinct item/quality pairs as rows.
    /// `columnar` selects [`RecentSalesColumnar`]; see [`is_columnar`].
    format: Option<String>,
}

/// The response body in either wire shape. Untagged so each variant
/// serializes as its own top-level object.
#[derive(Debug, Serialize)]
#[serde(untagged)]
enum Body {
    Rows(RecentSales),
    Columnar(RecentSalesColumnar),
}

fn body(sales: Vec<SaleData>, columnar: bool) -> Body {
    let rows = RecentSales { sales };
    if columnar {
        Body::Columnar(RecentSalesColumnar::from(rows))
    } else {
        Body::Rows(rows)
    }
}

/// How many newest items a datacenter/region response keeps. The ticker shows
/// eight; a per-world buffer is every recently traded item, but concatenating
/// that across a region's 30+ worlds would ship megabytes for eight rows.
const GROUP_RECENT_ITEMS: usize = 50;

pub(crate) async fn serve_recent_sales(
    analyzer: &AnalyzerService,
    world_cache: &WorldCache,
    cache: &HomeFeedCache,
    headers: &HeaderMap,
    world: &str,
    format: Option<&str>,
) -> Result<Response, SharedWebError> {
    let scope = world_cache
        .lookup_value_by_name(world)
        .map_err(WebError::from)?;
    let columnar = is_columnar(format);
    let ticker = format == Some("ticker");
    let ttl = if ticker {
        Duration::from_millis(500)
    } else {
        Duration::from_secs(30)
    };
    let sales: Vec<_> = match AnySelector::from(&scope) {
        selector @ AnySelector::World(_) if !ticker => analyzer
            .read_sale_history(&selector, |sales| {
                sales
                    .item_map
                    .iter()
                    .map(|(key, sales)| SaleData {
                        item_id: key.item_id,
                        hq: key.hq,
                        sales: sales
                            .into_iter()
                            .map(|sale| Sales {
                                price_per_unit: sale.price_per_item,
                                sale_date: sale.sale_date,
                            })
                            .collect(),
                    })
                    .collect()
            })
            .await
            .map_err(WebError::from)?,
        // The analyzer buffers sales per world, so a datacenter or region is
        // assembled here: each world's newest sale per item, newest first,
        // one row per (item, hq), capped. Served through SWR HomeFeedCache
        // because the logged-out home page sends every visitor in a region to
        // the same scope.
        _ => {
            // A short shared read absorbs simultaneous socket notifications.
            // Do not serve stale entries to the live ticker after an update.
            let limit = if ticker { 8 } else { GROUP_RECENT_ITEMS };
            let stale = if ticker {
                ttl
            } else {
                Duration::from_secs(150)
            };
            let cache_key = format!("recent_sales:{}:{columnar}:{limit}", scope.get_name());
            let world_ids = world_cache.get_all_worlds_in(&scope).unwrap_or_default();
            let analyzer = analyzer.clone();
            let loaded = cache
                .get_or_load_swr(cache_key, ttl, stale, move || async move {
                    let mut newest = Vec::new();
                    for world_id in world_ids {
                        let world_sales = analyzer
                            .read_sale_history(&AnySelector::World(world_id), |sales| {
                                newest_in_world(sales, limit)
                            })
                            .await;
                        // A world the analyzer never loaded is skipped rather than
                        // failing the whole region; an uninitialized analyzer still
                        // surfaces as the usual 503.
                        match world_sales {
                            Ok(rows) => newest.extend(rows),
                            Err(crate::analyzer_service::AnalyzerError::NotFound) => {}
                            Err(e) => return Err(e.into()),
                        }
                    }
                    let sales = newest_per_item(newest, limit);
                    let bytes =
                        serde_json::to_vec(&body(sales, columnar)).map_err(anyhow::Error::from)?;
                    Ok(SwrLoad {
                        body: Bytes::from(bytes),
                        cacheable: true,
                    })
                })
                .await?;
            metrics::counter!(
                "ultros_home_feed_cache_total",
                "feed" => "recent_sales",
                "disposition" => loaded.disposition.as_str()
            )
            .increment(1);
            return Ok(crate::web::cached_encoded_json(&loaded, headers, ttl).await);
        }
    };
    let mut response: Response = Json(body(sales, columnar)).into_response();
    let secs = ttl.as_secs();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        super::public_cache_control(secs, secs * 4, super::PUBLIC_STALE_IF_ERROR_SECS),
    );
    Ok(response)
}

pub(crate) async fn recent_sales(
    State(market): State<Arc<dyn MarketClient>>,
    headers: HeaderMap,
    Path(world): Path<String>,
    Query(query): Query<RecentSalesQuery>,
) -> Result<Response, SharedWebError> {
    market
        .recent_sales(&world, query.format.as_deref(), &headers)
        .await
}

type LastSale = (i32, bool, crate::analyzer_service::SaleSummary);

/// Each world's buffer contains unique (item, quality) keys. A key below
/// the first k there cannot be in the global first k either. Keep just the
/// best k entries while each world is locked, including deterministic ties.
/// This bounds regional aggregation at k * world_count, even in peak hours.
fn newest_in_world(sales: &crate::analyzer_service::SaleHistory, limit: usize) -> Vec<LastSale> {
    use std::{cmp::Reverse, collections::BinaryHeap};
    let mut heap = BinaryHeap::with_capacity(limit);
    for (key, values) in &sales.item_map {
        let Some(sale) = values.first() else { continue };
        let rank = (
            Reverse(sale.sale_date),
            key.item_id,
            key.hq,
            sale.price_per_item,
        );
        if heap.len() < limit {
            heap.push(rank);
        } else if let Some(mut worst) = heap.peek_mut()
            && rank < *worst
        {
            *worst = rank;
        }
    }
    heap.into_iter()
        .map(|(Reverse(sale_date), id, hq, price_per_item)| {
            (
                id,
                hq,
                crate::analyzer_service::SaleSummary {
                    sale_date,
                    price_per_item,
                },
            )
        })
        .collect()
}

/// Newest-first, one row per `(item_id, hq)`, at most `limit` rows.
fn newest_per_item(
    rows: Vec<(i32, bool, crate::analyzer_service::SaleSummary)>,
    limit: usize,
) -> Vec<SaleData> {
    let mut newest_by_item = std::collections::HashMap::new();
    for (item_id, hq, sale) in rows {
        let key = (item_id, hq);
        newest_by_item
            .entry(key)
            .and_modify(|existing: &mut crate::analyzer_service::SaleSummary| {
                if sale.sale_date > existing.sale_date {
                    *existing = sale;
                }
            })
            .or_insert(sale);
    }

    let mut unique_rows: Vec<_> = newest_by_item
        .into_iter()
        .map(|((item_id, hq), sale)| (item_id, hq, sale))
        .collect();

    if unique_rows.len() > limit {
        unique_rows.select_nth_unstable_by_key(limit, |(id, hq, sale)| {
            (std::cmp::Reverse(sale.sale_date), *id, *hq)
        });
        unique_rows.truncate(limit);
    }
    unique_rows
        .sort_unstable_by_key(|(id, hq, sale)| (std::cmp::Reverse(sale.sale_date), *id, *hq));

    unique_rows
        .into_iter()
        .map(|(item_id, hq, sale)| SaleData {
            item_id,
            hq,
            sales: vec![Sales {
                price_per_unit: sale.price_per_item,
                sale_date: sale.sale_date,
            }],
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_rows_by_default_columnar_on_request() {
        let rows = vec![SaleData {
            item_id: 5,
            hq: false,
            sales: vec![Sales {
                price_per_unit: 7,
                sale_date: chrono::DateTime::from_timestamp(1_699_999_000, 0)
                    .unwrap()
                    .naive_utc(),
            }],
        }];
        let legacy = serde_json::to_string(&body(rows.clone(), false)).unwrap();
        assert!(legacy.starts_with(r#"{"sales":[{"item_id":5"#));
        let columnar = serde_json::to_string(&body(rows, true)).unwrap();
        assert_eq!(
            columnar,
            r#"{"item_id":[5],"hq":[false],"count":[1],"price":[7],"sold_unix":[1699999000]}"#
        );
    }

    fn sale(price: i32, unix: i64) -> crate::analyzer_service::SaleSummary {
        crate::analyzer_service::SaleSummary {
            price_per_item: price,
            sale_date: chrono::DateTime::from_timestamp(unix, 0)
                .unwrap()
                .naive_utc(),
        }
    }

    #[test]
    fn bounding_each_world_keeps_the_same_unique_ticker_even_with_ties() {
        use crate::analyzer_service::{ItemKey, SaleHistory};
        let mut all = Vec::new();
        let mut partial = Vec::new();
        for world in 0..12 {
            let mut history = SaleHistory::default();
            for i in 0..525 {
                let key = ItemKey {
                    item_id: i + 1,
                    hq: i % 3 == 0,
                };
                let s = sale(8 + world + i, 1_700_000_000 + i64::from((i * world) % 21));
                history.item_map.entry(key).or_default().push(s);
                all.push((i + 1, i % 3 == 0, s));
            }
            let mut subset = newest_in_world(&history, 8);
            assert_eq!(subset.len(), 8);
            partial.append(&mut subset);
        }
        assert_eq!(newest_per_item(partial, 8), newest_per_item(all, 8));
    }

    #[test]
    fn group_rows_are_newest_first_one_per_item_and_capped() {
        // Item 1 sold on two worlds: only the newer sale survives.
        let rows = vec![
            (1, false, sale(100, 1_000)),
            (2, false, sale(200, 3_000)),
            (1, false, sale(150, 4_000)),
            (1, true, sale(900, 2_000)),
            (3, false, sale(300, 500)),
        ];
        let out = newest_per_item(rows, 3);
        let got: Vec<_> = out
            .iter()
            .map(|d| (d.item_id, d.hq, d.sales[0].price_per_unit))
            .collect();
        assert_eq!(got, vec![(1, false, 150), (2, false, 200), (1, true, 900)]);
    }
}
