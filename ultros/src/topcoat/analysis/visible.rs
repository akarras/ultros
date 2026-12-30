//! Optional data for the rows in view. Never rerun the cross-world scan
//! or send the whole history of every result for a listing event.
use super::*;
use axum::{
    Extension, Json,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};

#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Batch {
    Charts(Vec<(i32, bool)>),
    Quotes(Vec<(i32, bool, String)>),
}

const LIMIT: usize = 64;

pub(crate) async fn visible(
    State(state): State<WebState>,
    Extension(api): Extension<SsrApi>,
    uri: Uri,
    headers: HeaderMap,
    Json(batch): Json<Batch>,
) -> Result<Response, Response> {
    let query = Query::parse(&uri);
    let request = export::request(&state, "flip-finder", query, &headers, false)?;
    let world = &request.world;
    let invalid = || StatusCode::BAD_REQUEST.into_response();
    let unavailable = || StatusCode::SERVICE_UNAVAILABLE.into_response();
    let world_id = |name: &str| {
        state
            .world_helper
            .lookup_world_by_name(name)
            .and_then(|s| s.as_world())
            .map(|w| w.id)
            .ok_or_else(invalid)
    };
    let body = match batch {
        Batch::Charts(items) if (1..=LIMIT).contains(&items.len()) => {
            let columns = request
                .q
                .get("metrics")
                .split(',')
                .filter(|k| traces::is_chart(k))
                .map(|k| (k, ""))
                .collect::<Vec<_>>();
            if columns.is_empty() || items.iter().any(|(id, _)| *id <= 0) {
                return Err(invalid());
            }
            let rows = items
                .into_iter()
                .map(|(item_id, hq)| report::Subject {
                    item_id,
                    hq,
                    world: None,
                    price: None,
                    prices_loaded: true,
                })
                .collect::<Vec<_>>();
            let history =
                traces::History::load_in(request.locale, &state, &api, world, &columns, &rows)
                    .await;
            if history.unavailable {
                return Err(unavailable());
            }
            // Trend and drift share the same trace, including the localized
            // description, exact plot coordinates and prices for hover.
            Json(
                rows.into_iter()
                    .map(|row| {
                        (
                            row.item_id,
                            row.hq,
                            history.at(row, "market-trend-7"),
                            history.at(row, "market-floor-30"),
                        )
                    })
                    .collect::<Vec<_>>(),
            )
            .into_response()
        }
        Batch::Quotes(items) if (1..=LIMIT).contains(&items.len()) => {
            let mut offers = Vec::with_capacity(LIMIT);
            for (item, hq, source) in items {
                if item <= 0 {
                    return Err(invalid());
                }
                // Live prices only use the two floors. Counts stay with the ranked snapshot.
                offers.push(ultros_db::listings::FlipOffer {
                    item_id: item,
                    hq,
                    world_id: world_id(&source)?,
                    list_price: 0,
                    capped_price: 0,
                });
            }
            let quotes = state
                .db
                .flip_quotes(world_id(world)?, &offers)
                .await
                .map_err(|err| {
                    tracing::warn!(%err, "Live flip quotes unavailable");
                    unavailable()
                })?;
            Json(
                quotes
                    .into_iter()
                    .map(|q| {
                        (
                            q.item_id,
                            q.hq,
                            world_name_by_id(&state.world_helper, q.world_id),
                            q.price,
                            q.quantity,
                            q.home_floor,
                        )
                    })
                    .collect::<Vec<_>>(),
            )
            .into_response()
        }
        _ => return Err(invalid()),
    };
    Ok(([(header::CACHE_CONTROL, "private, no-store")], body).into_response())
}
