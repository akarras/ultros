//! Market subjects, standard columns and ordering for catalog items.
use super::*;
pub(super) use crate::topcoat::report::Market;
use crate::topcoat::report::{self, Subject};
use ultros_app::{i18n::Locale, market_report::field};
use ultros_grid_core::{
    metrics::{GridValue, MetricFilters, ValueKind, compare_values},
    units::Unit,
};

impl From<&ExplorerRow> for Subject {
    fn from(row: &ExplorerRow) -> Self {
        Self {
            item_id: row.item_id,
            hq: row.cheapest.is_some_and(|l| l.hq),
            world: row.cheapest.map(|l| l.world_id),
            price: row.cheapest.map(|l| l.price),
            prices_loaded: row.prices_loaded,
        }
    }
}

pub(super) fn columns_in(locale: Locale) -> impl Iterator<Item = Column> {
    let id_label = if locale == Locale::en {
        "Item ID"
    } else {
        "ID"
    };
    report::columns_in(locale).chain([("key", id_label)])
}

pub(super) fn columns() -> impl Iterator<Item = Column> {
    report::columns().chain([("key", "Item ID")])
}
pub(super) fn label(id: &str) -> Option<Column> {
    COLUMNS
        .into_iter()
        .chain(columns())
        .chain([("item", "Item")])
        .find(|c| c.0 == id)
}
pub(super) fn kind(id: &str) -> Option<ValueKind> {
    if traces::is_chart(id) {
        return None;
    }
    Some(
        if matches!(id, "item" | "world") || field(id).is_some_and(|f| f.is_text()) {
            ValueKind::Text
        } else {
            label(id)?;
            ValueKind::Number
        },
    )
}
pub(super) fn unit(id: &str) -> Unit {
    match id {
        "price" | "hq" | "vendor" => Unit::Gil,
        _ => field(id).map_or(Unit::Plain, |f| f.unit()),
    }
}

pub(super) fn needs_prices(id: &str) -> bool {
    !matches!(
        id,
        "item" | "name" | "ilvl" | "lv" | "vendor" | "key" | "market-subject" | "market-scope"
    )
}

impl Market {
    pub(super) fn value(&self, row: &ExplorerRow, id: &str) -> GridValue {
        match id {
            "item" => GridValue::Text(row.item.name.clone()),
            "ilvl" => GridValue::Number(f64::from(row.item.level_item)),
            "lv" => GridValue::Number(f64::from(row.item.level_equip)),
            "price" => row.price_value(false),
            "hq" => row.price_value(true),
            "vendor" => row.vendor.map_or(GridValue::Missing, |price| {
                GridValue::Number(f64::from(price))
            }),
            "world" => self
                .place(row.cheapest.map(|c| c.world_id))
                .map_or(GridValue::Missing, |p| GridValue::Text(p.into())),
            "key" => GridValue::Number(f64::from(row.item_id)),
            _ => self.measure(row.into(), id),
        }
    }
    pub(super) fn cell(&self, row: &ExplorerRow, id: &str) -> (String, &'static str) {
        if id == "key" {
            return (row.item_id.to_string(), "tc-dim");
        }
        self.format(row.into(), id)
    }
    pub(super) fn matches(&self, row: &ExplorerRow, filters: &MetricFilters) -> bool {
        filters
            .iter()
            .all(|(key, filter)| filter.matches(&self.value(row, key), false) != Some(false))
    }
    pub(super) fn sort(
        &self,
        rows: Vec<ExplorerRow>,
        key: &str,
        ascending: bool,
    ) -> Vec<ExplorerRow> {
        // Resolve prices and labels once per item, outside the comparator.
        let mut ranked = rows
            .into_iter()
            .map(|r| (self.value(&r, key), r))
            .collect::<Vec<_>>();
        ranked.sort_by(|(left, a), (right, b)| {
            compare_values(left, right, ascending).then(a.item_id.cmp(&b.item_id))
        });
        ranked.into_iter().map(|(_, row)| row).collect()
    }
}
