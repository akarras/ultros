//! A MakePlace preview sends a bounded set of names. Never guess at a
//! partial match or inspect the player's private list to resolve an item.
use super::*;
use crate::web::agent::item_name_index;
use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};

fn lookup(input: &str) -> Option<serde_json::Value> {
    let key = input.trim().to_ascii_lowercase();
    if key.is_empty() {
        return None;
    }
    let names = item_name_index();
    let id = *names
        .get(&key)
        .or_else(|| names.get(&format!("{key} dye")))?;
    let item = xiv_gen_db::data().items.get(&xiv_gen::ItemId(id))?;
    Some(
        serde_json::json!({"id":id,"name":item_name(id),"canHq":item.can_be_hq,"market":item.item_search_category>0}),
    )
}

pub(crate) async fn matches(headers: HeaderMap, Json(names): Json<Vec<String>>) -> Response {
    if !Rollout::configured().selected(&headers) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if preferences::save::from_site(&headers).is_none() {
        return StatusCode::FORBIDDEN.into_response();
    }
    if names.is_empty() || names.len() > 512 || names.iter().any(|line| line.len() > 240) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let result = names.iter().map(|s| lookup(s)).collect::<Vec<_>>();
    ([(header::CACHE_CONTROL, "private, no-store")], Json(result)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn furniture_and_bare_dyes_resolve_without_fuzzy_guesses() {
        assert_eq!(lookup(" Eastern Indoor Pond ").unwrap()["id"], 33258);
        assert_eq!(lookup("iron ingot").unwrap()["id"], 5057);
        assert_eq!(lookup("Snow White").unwrap()["name"], "Snow White Dye");
        assert!(lookup("Eastern Indoor P").is_none());
        assert!(lookup(" ").is_none());
    }
}
