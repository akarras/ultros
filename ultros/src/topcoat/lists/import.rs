//! A MakePlace preview sends a bounded set of names. Never guess at a
//! partial match or inspect the player's private list to resolve an item.
use super::*;
use crate::web::agent::item_name_index;
use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use std::collections::HashMap;
use std::sync::OnceLock;
use ultros_app::i18n::Locale;

static LOCALE_NAME_INDEX: [OnceLock<HashMap<String, i32>>; 7] = [const { OnceLock::new() }; 7];

fn locale_item_name_index(locale: Locale) -> &'static HashMap<String, i32> {
    LOCALE_NAME_INDEX[i18n::locale_index(locale)].get_or_init(|| {
        let data = i18n::data_for_locale(locale);
        let mut index = HashMap::with_capacity(data.items.len());
        for (id, item) in &data.items {
            let name = item.name.trim();
            if name.is_empty() {
                continue;
            }
            let key = name.to_lowercase();
            let marketable = item.item_search_category > 0;
            match index.entry(key) {
                std::collections::hash_map::Entry::Vacant(slot) => {
                    slot.insert(id.0);
                }
                std::collections::hash_map::Entry::Occupied(mut slot) => {
                    let existing_marketable = data
                        .items
                        .get(&xiv_gen::ItemId(*slot.get()))
                        .is_some_and(|existing| existing.item_search_category > 0);
                    if marketable && !existing_marketable {
                        slot.insert(id.0);
                    }
                }
            }
        }
        index
    })
}

fn lookup_in(locale: Locale, input: &str) -> Option<serde_json::Value> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let id = if locale != Locale::en {
        locale_item_name_index(locale)
            .get(&trimmed.to_lowercase())
            .copied()
    } else {
        None
    }
    .or_else(|| {
        let key = trimmed.to_ascii_lowercase();
        let names = item_name_index();
        names
            .get(&key)
            .or_else(|| names.get(&format!("{key} dye")))
            .copied()
    })?;
    let item = xiv_gen_db::data().items.get(&xiv_gen::ItemId(id))?;
    let name = i18n::item_name_in(i18n::data_for_locale(locale), id);
    Some(
        serde_json::json!({"id":id,"name":name,"canHq":item.can_be_hq,"market":item.item_search_category>0}),
    )
}

#[cfg(test)]
fn lookup(input: &str) -> Option<serde_json::Value> {
    lookup_in(Locale::en, input)
}

pub(crate) async fn matches(
    uri: Uri,
    headers: HeaderMap,
    Json(names): Json<Vec<String>>,
) -> Response {
    if !Rollout::configured().selected(&headers) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if preferences::save::from_site(&headers).is_none() {
        return StatusCode::FORBIDDEN.into_response();
    }
    if names.is_empty() || names.len() > 512 || names.iter().any(|line| line.len() > 240) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let locale = request_locale(&uri, &headers);
    let result = names
        .iter()
        .map(|s| lookup_in(locale, s))
        .collect::<Vec<_>>();
    (
        [
            (header::CACHE_CONTROL, "private, no-store"),
            (header::VARY, "Cookie, Accept-Language"),
        ],
        Json(result),
    )
        .into_response()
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

    #[test]
    fn localized_japanese_names_resolve_and_return_japanese_label() {
        let ja_name = i18n::item_name_in(i18n::data_for_locale(Locale::ja), 5057);
        assert_ne!(ja_name, "Iron Ingot");
        let by_ja = lookup_in(Locale::ja, ja_name).expect("Japanese name should match");
        assert_eq!(by_ja["id"], 5057);
        assert_eq!(by_ja["name"], ja_name);
        let by_en = lookup_in(Locale::ja, "iron ingot").expect("English fallback should match");
        assert_eq!(by_en["id"], 5057);
        assert_eq!(by_en["name"], ja_name);
        let dye = lookup_in(Locale::ja, "カララント:ルビーレッド").unwrap();
        assert_eq!(dye["id"], 30116);
        assert_eq!(lookup_in(Locale::ja, "Ruby Red").unwrap(), dye);
    }
}
