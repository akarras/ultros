//! Optimistic checks for editing a row from a rendered list snapshot.
//! A version is only a stale-data guard. Authorization still belongs to
//! the authenticated API and the list document transaction.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use ultros_api_types::list::ListItem;
use ultros_list_doc::{ListDocument, RowKey};

pub(crate) fn version(item: &ListItem) -> String {
    // Fixed primitive fields. Use a digest to keep personal quantities and
    // alert thresholds out of request URLs.
    let data = serde_json::to_vec(item).expect("list item contains only integers and a boolean");
    URL_SAFE_NO_PAD.encode(Sha256::digest(data))
}

pub(super) fn valid_edit(before: &ListItem, after: &ListItem) -> bool {
    before.id == after.id
        && before.list_id == after.list_id
        && before.item_id == after.item_id
        && after.quantity.is_some_and(|n| n > 0)
        // Buying a full stack can leave surplus stock. Keep the actual count
        // when the player edits a target or lowers the requested quantity.
        && after.acquired.is_some_and(|got| got >= 0)
        && after.target_price.is_none_or(|price| price >= 0)
        && (after.hq != Some(true)
            || xiv_gen_db::data()
                .items
                .get(&xiv_gen::ItemId(after.item_id))
                .is_some_and(|i| i.can_be_hq))
}

/// Recheck the row while holding the document edit. Craft projects can
/// combine derived demand with a manual need, and changing to an occupied
/// quality can merge two rows. Both require the full editor.
pub(super) fn unchanged(doc: &ListDocument, row: &ListItem, next_quality: Option<bool>) -> bool {
    let key = RowKey::new(row.item_id, row.hq);
    doc.targets().is_empty()
        && doc.row(&key).is_some_and(|value| {
            value.need == i64::from(row.quantity.unwrap_or(1))
                && value.acquired == i64::from(row.acquired.unwrap_or_default())
                && value.target == row.target_price
        })
        && (row.hq == next_quality || doc.row(&RowKey::new(row.item_id, next_quality)).is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_edit_refuses_concurrent_changes_and_quality_merges() {
        let doc = ListDocument::new();
        let row = ListItem {
            id: 10,
            list_id: 40,
            item_id: 5057,
            quantity: Some(12),
            acquired: Some(1),
            target_price: Some(50),
            hq: None,
        };
        let key = RowKey::new(row.item_id, None);
        assert!(!unchanged(&doc, &row, None));
        doc.add_row(key, 12, Some(50)).unwrap();
        doc.add_acquired(&key, 1).unwrap();
        assert!(unchanged(&doc, &row, Some(false)));
        doc.add_row(RowKey::new(row.item_id, Some(false)), 2, None)
            .unwrap();
        assert!(!unchanged(&doc, &row, Some(false)));
        assert!(unchanged(&doc, &row, None));
        for revised in [
            ListItem {
                acquired: Some(2),
                ..row.clone()
            },
            ListItem {
                quantity: Some(10),
                ..row.clone()
            },
            ListItem {
                hq: Some(false),
                ..row.clone()
            },
            ListItem {
                target_price: None,
                ..row.clone()
            },
        ] {
            assert_ne!(version(&row), version(&revised));
            assert!(!unchanged(&doc, &revised, revised.hq));
        }
        assert!(!valid_edit(
            &row,
            &ListItem {
                quantity: Some(0),
                ..row.clone()
            }
        ));
        assert!(!valid_edit(
            &row,
            &ListItem {
                target_price: Some(-1),
                ..row.clone()
            }
        ));
        for target in [0, i64::from(i32::MAX) + 1, i64::MAX] {
            assert!(valid_edit(
                &row,
                &ListItem {
                    target_price: Some(target),
                    ..row.clone()
                }
            ));
        }
        assert!(valid_edit(
            &row,
            &ListItem {
                acquired: Some(13),
                ..row.clone()
            }
        ));
        assert!(!valid_edit(
            &row,
            &ListItem {
                acquired: Some(-1),
                ..row.clone()
            }
        ));
        assert!(!valid_edit(
            &row,
            &ListItem {
                item_id: 1,
                ..row.clone()
            }
        ));
    }
}
