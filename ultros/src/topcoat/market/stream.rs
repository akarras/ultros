//! A live market refresh returns public market sections only. The browser
//! keeps its shell, advertisements, account tools, forms and history window.
use super::*;
use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
};
use ultros_api_types::{websocket::FilterPredicate, world_helper::AnySelector};

const HEADER: &str = "x-ultros-market";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) enum Refresh {
    #[default]
    Full,
    Book,
    Recent,
    Chart,
}

impl Refresh {
    pub(super) fn from(headers: &HeaderMap) -> Self {
        match headers.get(HEADER).and_then(|s| s.to_str().ok()) {
            Some("book") => Self::Book,
            Some("recent") => Self::Recent,
            Some("chart") => Self::Chart,
            _ => Self::Full,
        }
    }
}

pub(crate) fn requested(path: &str, headers: &HeaderMap) -> bool {
    path.starts_with("/item/") && Refresh::from(headers) != Refresh::Full
}

pub(super) fn watch(selector: AnySelector, id: i32) -> String {
    serde_json::to_string(&FilterPredicate::World(selector).and(FilterPredicate::Item(id)))
        .unwrap_or_default()
}

pub(crate) async fn fragment(frame: Option<Frame>) -> Response {
    let result = if let Some(page) = frame.and_then(|frame| frame.page) {
        let chart = match page.deferred {
            Some(markup) => markup.await,
            None => String::new(),
        };
        let mut html =
            String::with_capacity(page.content.len() + chart.len() + page.secondary.len());
        html.push_str(&page.content);
        html.push_str(&chart);
        html.push_str(&page.secondary);
        html.into_response()
    } else {
        StatusCode::CONFLICT.into_response()
    };
    (
        [
            (header::CACHE_CONTROL, "private, no-store"),
            (header::VARY, "Cookie, Accept-Language, X-Ultros-Market"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        result,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn valid_fragment_requests_only_apply_to_items() {
        let mut headers = HeaderMap::new();
        assert!(!requested("/item/5057", &headers));
        headers.insert(HEADER, "book".parse().unwrap());
        assert!(requested("/item/Gilgamesh/5057", &headers));
        assert!(!requested("/item", &headers));
        assert!(!requested("/profile/gil", &headers));
        headers.insert(HEADER, "chart".parse().unwrap());
        assert!(requested("/item/5057", &headers));
        headers.insert(HEADER, "all".parse().unwrap());
        assert!(!requested("/item/5057", &headers));
    }
}
