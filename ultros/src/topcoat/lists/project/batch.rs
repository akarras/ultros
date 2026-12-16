//! Selection applies to one page of one verified projection. Recipe demand
//! and manual demand can refer to the same item. Only change progress when
//! both may be present, so a shopping action cannot drop a recipe input.
use super::*;
use std::collections::BTreeSet;
use ultros_list_doc::{DocError, Quality};

pub(super) struct Batch {
    operation: Operation,
    rows: Vec<(RowKey, i64)>,
}

#[derive(Clone, Copy)]
enum Operation {
    Progress(bool),
    Move(Quality),
    Remove,
}

impl Batch {
    pub(super) fn read(
        op: &str,
        selection: &str,
        items: &[ListItem],
        has_targets: bool,
    ) -> Result<Self, &'static str> {
        let operation = match op {
            "done" => Operation::Progress(true),
            "clear" => Operation::Progress(false),
            "hq" if !has_targets => Operation::Move(Quality::from(Some(true))),
            "nq" if !has_targets => Operation::Move(Quality::from(Some(false))),
            "either" if !has_targets => Operation::Move(Quality::from(None)),
            "remove" if !has_targets => Operation::Remove,
            _ => return Err("invalid"),
        };
        let mut ids = BTreeSet::new();
        for value in selection.split(',') {
            let id = value.parse::<i32>().map_err(|_| "invalid")?;
            if id <= 0 || !ids.insert(id) || ids.len() > 50 {
                return Err("invalid");
            }
        }
        let mut rows = Vec::with_capacity(ids.len());
        for item in items.iter().filter(|row| ids.contains(&row.id)) {
            if op == "hq" && list_quality(item.item_id, None) == "plain" {
                return Err("invalid");
            }
            rows.push((
                RowKey::new(item.item_id, item.hq),
                i64::from(item.quantity.unwrap_or(1).max(1)),
            ));
        }
        if rows.len() != ids.len() {
            return Err("changed");
        }
        Ok(Self { operation, rows })
    }

    pub(super) fn apply(self, doc: &ListDocument) -> Result<(), DocError> {
        for (key, required) in self.rows {
            match self.operation {
                Operation::Progress(done) => {
                    let have = doc.row(&key).map_or(0, |r| r.acquired);
                    let next = if done { have.max(required) } else { 0 };
                    if next != have {
                        doc.add_acquired_or_create(
                            key,
                            next.checked_sub(have).ok_or(DocError::QuantityOverflow)?,
                        )?;
                    }
                }
                Operation::Move(quality) if key.quality != quality => {
                    doc.set_quality(&key, quality)?;
                }
                Operation::Move(_) => {}
                Operation::Remove => doc.remove_row(&key)?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn items() -> [ListItem; 2] {
        [
            ListItem {
                id: 2,
                item_id: 5111,
                quantity: Some(7),
                ..Default::default()
            },
            ListItem {
                id: 3,
                item_id: 5057,
                quantity: Some(5),
                ..Default::default()
            },
        ]
    }

    #[test]
    fn selection_must_be_unique_bounded_and_present_in_the_projection() {
        for invalid in ["", "2,2", "2,", "2,0", "-1", "3,b", "4", "2,4"] {
            assert!(Batch::read("done", invalid, &items(), false).is_err());
        }
        let rows = (1..=51)
            .map(|id| ListItem {
                id,
                ..Default::default()
            })
            .collect::<Vec<_>>();
        let ids = rows
            .iter()
            .map(|r| r.id.to_string())
            .collect::<Vec<_>>()
            .join(",");
        assert!(Batch::read("remove", &ids, &rows, false).is_err());
        for op in ["remove", "either", "hq", "nq"] {
            assert!(Batch::read(op, "2,3", &items(), true).is_err());
        }
    }

    #[test]
    fn acquired_uses_combined_need_and_preserves_extra_stock() {
        let doc = ListDocument::try_new().unwrap();
        let ore = RowKey::new(5111, None);
        let ingot = RowKey::new(5057, None);
        doc.add_acquired_or_create(ingot, 8).unwrap();
        Batch::read("done", "2,3", &items(), true)
            .unwrap()
            .apply(&doc)
            .unwrap();
        let row = doc.row(&ore).unwrap();
        assert_eq!((row.need, row.acquired), (0, 7));
        assert_eq!(doc.row(&ingot).unwrap().acquired, 8);
        Batch::read("clear", "2", &items(), true)
            .unwrap()
            .apply(&doc)
            .unwrap();
        assert_eq!(doc.row(&ore).unwrap().acquired, 0);
        assert_eq!(doc.row(&ingot).unwrap().acquired, 8);
    }
}
