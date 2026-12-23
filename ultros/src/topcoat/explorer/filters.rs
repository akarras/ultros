//! The explorer accepts the classic grid's filter and layout URLs.
use super::super::fields::{Filters, Spec};
use super::*;
use std::sync::OnceLock;
use ultros_app::i18n::{Locale, td_string};

pub(super) const BOUNDS: &[(&str, &str, &str)] = &[
    ("min-ilvl", "Min iLvl", "iLvl ≥"),
    ("max-ilvl", "Max iLvl", "iLvl ≤"),
    ("min-lv", "Min level", "Level ≥"),
    ("max-price", "Max gil", "Gil ≤"),
];

pub(super) fn bound_fields(locale: Locale) -> [(&'static str, &'static str); 4] {
    if locale == Locale::en {
        [
            ("min-ilvl", "Min iLvl"),
            ("max-ilvl", "Max iLvl"),
            ("min-lv", "Min level"),
            ("max-price", "Max gil"),
        ]
    } else {
        [
            (
                "min-ilvl",
                td_string!(locale, item_explorer_filter_min_ilvl),
            ),
            (
                "max-ilvl",
                td_string!(locale, item_explorer_filter_max_ilvl),
            ),
            ("min-lv", td_string!(locale, item_explorer_filter_min_lv)),
            (
                "max-price",
                td_string!(locale, item_explorer_filter_max_price),
            ),
        ]
    }
}

/// Removing a criterion must keep the current market, columns, and ordering.
/// Page 1 also prevents the user's saved default from restoring a cleared filter.
pub(super) fn catalog_chips_in(
    locale: Locale,
    query: &Query,
    market: &str,
) -> Vec<(String, String)> {
    let is_en = locale == Locale::en;
    let mut chips = Vec::new();
    let mut add = |key: &str, label: String| {
        chips.push((
            label,
            query.url(&[(key, ""), ("world", market), ("page", "1")]),
        ));
    };
    let name = query.get("q").trim();
    if !name.is_empty() {
        add("q", format!("“{name}”"));
    }
    let kind = query.get("category");
    if !kind.is_empty() {
        let label = if is_en {
            format!("Type · {kind}")
        } else {
            format!("{} · {kind}", td_string!(locale, filter_category_label))
        };
        add("category", label);
    }
    for &(key, _, en_label) in BOUNDS {
        if let Some(Some(value)) = number(query, key) {
            let formatted = i18n::gil_in(locale, value);
            let label = if is_en {
                format!("{en_label} {formatted}")
            } else {
                match key {
                    "min-ilvl" => {
                        format!("{} ≥ {formatted}", td_string!(locale, item_explorer_ilvl))
                    }
                    "max-ilvl" => {
                        format!("{} ≤ {formatted}", td_string!(locale, item_explorer_ilvl))
                    }
                    "min-lv" => format!("{} ≥ {formatted}", td_string!(locale, level)),
                    _ => format!("{} ≤ {formatted}", td_string!(locale, market_movers_gil)),
                }
            };
            add(key, label);
        }
    }
    for (key, label) in filters_for(locale) {
        if query.get(key).trim() == "true" {
            add(key, label.into());
        }
    }
    chips
}

#[cfg(test)]
pub(super) fn catalog_chips(query: &Query, market: &str) -> Vec<(String, String)> {
    catalog_chips_in(Locale::en, query, market)
}

pub(super) fn clear(query: &Query, market: &str) -> String {
    let mut clean = query.clone();
    for key in ["q", "category", "gf"]
        .into_iter()
        .chain(BOUNDS.iter().map(|field| field.0))
        .chain(FILTERS.iter().map(|field| field.0))
    {
        clean.0.remove(key);
    }
    clean.url(&[("world", market), ("page", "1")])
}

pub(super) fn schema_in(locale: Locale) -> &'static [Spec] {
    static SCHEMAS: [OnceLock<Vec<Spec>>; 7] = [
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
    ];
    SCHEMAS[i18n::locale_index(locale)].get_or_init(|| {
        std::iter::once(("item", td_string!(locale, item)))
            .chain(default_columns(locale))
            .chain(metrics::columns_in(locale))
            .filter_map(|(key, label)| {
                Some(Spec {
                    key,
                    label,
                    kind: metrics::kind(key)?,
                    unit: metrics::unit(key),
                })
            })
            .collect()
    })
}

pub(super) fn schema() -> &'static [Spec] {
    schema_in(Locale::en)
}
pub(super) fn read_in(locale: Locale, q: &Query, specs: &[Spec]) -> Option<Filters> {
    Filters::read_in(
        locale,
        q,
        specs,
        &[
            ("item", "q"),
            ("ilvl", "min-ilvl"),
            ("ilvl", "max-ilvl"),
            ("lv", "min-lv"),
            ("vendor", "vendor-only"),
            ("market-listing", "max-price"),
            ("market-listing", "listed"),
        ],
    )
}

#[cfg(test)]
pub(super) fn read(q: &Query, specs: &[Spec]) -> Option<Filters> {
    read_in(Locale::en, q, specs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_filters_preserves_display_settings_and_market() {
        let q = Query::parse(
            &"/items?q=iron%26gold&category=Metal&listed=true&max-price=50000&world=Aether&metrics=hq,price&col-widths=hq.145&sort=hq&dir=asc&lang=en&page=4"
                .parse().unwrap(),
        );
        let chips = catalog_chips(&q, "Aether");
        assert_eq!(chips.len(), 4);
        assert_eq!(chips[0].0, "“iron&gold”");
        assert_eq!(chips[2].0, "Gil ≤ 50,000");
        let read = |query: &str| Query::parse(&format!("/items{query}").parse().unwrap());
        let no_price = read(&chips[2].1);
        assert_eq!(no_price.get("q"), "iron&gold");
        assert_eq!(no_price.get("max-price"), "");
        assert_eq!(no_price.get("listed"), "true");
        assert_eq!(no_price.get("page"), "1");
        let clear = read(&clear(&q, "Aether"));
        assert!(catalog_chips(&clear, "Aether").is_empty());
        assert_eq!(clear.get("page"), "1");
        for key in ["metrics", "col-widths", "sort", "dir", "lang", "world"] {
            assert_eq!(clear.get(key), q.get(key));
        }
    }

    #[test]
    fn typed_forms_round_trip_into_classic_grid_rules_and_remove_cleanly() {
        let q=Query::parse(&"/items?world=Gilgamesh&max-price=50&field=market-listing&op=range&bound=1.5k&upper=2k".parse().unwrap());
        let filter = read(&q, schema()).unwrap();
        assert_eq!(filter.raw["market-listing"].value, "1500,2000");
        assert!(filter.query.get("max-price").is_empty());
        assert_eq!(
            filter.chips_in(Locale::en, schema())[0].1,
            "?world=Gilgamesh&page=1"
        );
        let saved = Query::parse(&format!("/items{}", filter.query.url(&[])).parse().unwrap());
        assert_eq!(read(&saved, schema()).unwrap().raw, filter.raw);
    }
    #[test]
    fn invalid_bounds_keep_other_filters_and_show_feedback() {
        let q = Query::parse(
            &"/items?max-price=50&field=market-listing&op=range&bound=300&upper=2"
                .parse()
                .unwrap(),
        );
        let filter = read(&q, schema()).unwrap();
        assert!(filter.problem.is_some());
        assert_eq!(filter.query.get("max-price"), "50");
    }
    #[test]
    fn classic_column_order_and_widths_apply_to_visible_fields() {
        let mut columns = COLUMNS;
        let q = Query::parse(
            &"/items?col-order=hq.price&col-widths=hq.190"
                .parse()
                .unwrap(),
        );
        let widths = fields::layout(&q, &mut columns);
        assert_eq!(columns[0].0, "hq");
        assert_eq!(widths["hq"], 190.);
    }
}
