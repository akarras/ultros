//! The explorer accepts the classic grid's filter and layout URLs.
use super::super::fields::{Filters, Spec};
use super::*;

pub(super) fn schema() -> Vec<Spec> {
    std::iter::once(("item", "Item"))
        .chain(COLUMNS)
        .chain(metrics::columns())
        .filter_map(|(key, label)| {
            Some(Spec {
                key,
                label,
                kind: metrics::kind(key)?,
                unit: metrics::unit(key),
            })
        })
        .collect()
}
pub(super) fn read(q: &Query, specs: &[Spec]) -> Option<Filters> {
    Filters::read(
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
mod tests {
    use super::*;

    #[test]
    fn typed_forms_round_trip_into_classic_grid_rules_and_remove_cleanly() {
        let q=Query::parse(&"/items?world=Gilgamesh&max-price=50&field=market-listing&op=range&bound=1.5k&upper=2k".parse().unwrap());
        let filter = read(&q, &schema()).unwrap();
        assert_eq!(filter.raw["market-listing"].value, "1500,2000");
        assert!(filter.query.get("max-price").is_empty());
        assert_eq!(filter.chips(&schema())[0].1, "?world=Gilgamesh");
        let saved = Query::parse(&format!("/items{}", filter.query.url(&[])).parse().unwrap());
        assert_eq!(read(&saved, &schema()).unwrap().raw, filter.raw);
    }
    #[test]
    fn invalid_bounds_keep_other_filters_and_show_feedback() {
        let q = Query::parse(
            &"/items?max-price=50&field=market-listing&op=range&bound=300&upper=2"
                .parse()
                .unwrap(),
        );
        let filter = read(&q, &schema()).unwrap();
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
