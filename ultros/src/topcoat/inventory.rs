//! Per-request stock deductions. Quantities stay out of URLs, cookies,
//! server-side caches and saved views. Never persist an inventory here.
use super::*;
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use std::collections::HashMap;

pub(super) type Stock = HashMap<i32, i32>;

pub(super) fn valid(stock: &Stock) -> bool {
    stock.len() <= 4096 && stock.iter().all(|(&key, &count)| key > 0 && count > 0)
}

pub(crate) async fn estimate(
    State(state): State<WebState>,
    Path(kind): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    Json(stock): Json<Stock>,
) -> Response {
    let response = render(&state, &kind, &uri, &headers, stock).await;
    (
        [
            (header::CACHE_CONTROL, "private, no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::VARY, "Cookie, Accept-Language"),
        ],
        response,
    )
        .into_response()
}

async fn render(
    state: &WebState,
    kind: &str,
    uri: &Uri,
    headers: &HeaderMap,
    stock: Stock,
) -> Response {
    if !Rollout::configured().selected(headers) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if preferences::save::from_site(headers).is_none() {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !valid(&stock) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    match kind {
        "recipe-analyzer.csv" | "fc-crafting-analyzer.csv" => {
            analysis::export::send(
                state,
                kind.trim_end_matches(".csv"),
                uri,
                headers,
                Some(stock),
            )
            .await
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

pub(super) async fn quote(
    state: &WebState,
    api: &SsrApi,
    kind: &str,
    uri: &Uri,
    headers: &HeaderMap,
    stock: Stock,
) -> Option<String> {
    if !valid(&stock) {
        return None;
    }
    match kind {
        "recipe-analyzer" | "fc-crafting-analyzer" => {
            analysis::with_stock(state, api, kind, headers, uri, stock).await
        }
        "craft" => verdicts::with_stock_in(state, uri, headers, stock).await,
        "basket" => basket::with_stock_in(state, uri, headers, stock).await,
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_bounded_positive_stock_counts() {
        assert!(valid(&Stock::from([(5057, 1)])));
        assert!(!valid(&Stock::from([(-1, 1)])));
        assert!(!valid(&Stock::from([(1, -1)])));
        assert!(!valid(&(1..=4097).map(|i| (i, 1)).collect()));
    }
}
