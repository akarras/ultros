use leptos_router::params::ParamsMap;

/// A recipe planner link. `world` is `None` where the reader has not picked one:
/// the planner then finds its own, and the link stays the page's one address.
/// The language is left out for the same reason; it follows the reader anyway.
pub fn recipe_href(id: i32, world: Option<&str>, query: &ParamsMap) -> String {
    use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
    let settings = ["buy-scope", "require-hq", "subcrafts", "shards-exclude"];
    let mut url = format!("/recipe/{id}");
    let mut separator = '?';
    for (key, value) in world
        .map(|world| ("world", world.to_string()))
        .into_iter()
        .chain(
            settings
                .into_iter()
                .filter_map(|key| Some((key, query.get(key)?))),
        )
    {
        let value = utf8_percent_encode(&value, NON_ALPHANUMERIC);
        url.push_str(&format!("{separator}{key}={value}"));
        separator = '&';
    }
    url
}

/// Return from a recipe detail to the analyzer using its canonical world path.
pub fn recipe_analyzer_href(world: &str, query: &ParamsMap) -> String {
    use leptos_router::location::Url;
    let mut filters = ParamsMap::new();
    for key in [
        "buy-scope",
        "require-hq",
        "subcrafts",
        "shards-exclude",
        "lang",
    ] {
        if let Some(value) = query.get(key) {
            filters.insert(key, value);
        }
    }
    format!(
        "/recipe-analyzer/{}{}",
        Url::escape(world),
        filters.to_query_string()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipe_links_carry_only_what_the_reader_chose() {
        let mut query = ParamsMap::new();
        assert_eq!(recipe_href(7, None, &query), "/recipe/7");
        assert_eq!(
            recipe_href(7, Some("North-America"), &query),
            "/recipe/7?world=North%2DAmerica"
        );
        query.insert("require-hq", "true".to_string());
        query.insert("sort", "price".to_string());
        query.insert("lang", "en".to_string());
        assert_eq!(recipe_href(7, None, &query), "/recipe/7?require-hq=true");
        assert_eq!(
            recipe_href(7, Some("中国"), &query),
            "/recipe/7?world=%E4%B8%AD%E5%9B%BD&require-hq=true"
        );
    }
}
