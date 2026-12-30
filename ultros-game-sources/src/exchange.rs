//! The identity of a special-shop trade, independent of shop, locale and market.
use std::collections::BTreeMap;
use xiv_gen::{ItemId, SpecialShopEntry};

/// Both exchange grids break ties by token cost, reward ID and reward quantity
/// within a currency. Additional costs and rewards distinguish otherwise equal rows.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Trade {
    pub currency_id: i32,
    pub currency: u32,
    pub item: i32,
    pub receives: u32,
    pub extras: Vec<(i32, u32)>,
    pub bonus: Vec<(i32, u32)>,
}

fn merge(items: &[(ItemId, u32)]) -> Option<BTreeMap<i32, u32>> {
    let mut values = BTreeMap::<i32, u32>::new();
    for &(item, n) in items {
        if item.0 <= 0 || n == 0 {
            continue;
        }
        let amount = values.entry(item.0).or_default();
        *amount = amount.checked_add(n)?;
    }
    Some(values)
}

impl Trade {
    /// Pick the first marketable reward in sheet order before merging slots by
    /// ID. Only this reward is priced. Each side's remaining items are sorted.
    pub fn from_entry(
        row: &SpecialShopEntry,
        currency_id: i32,
        marketable: impl Fn(ItemId) -> bool,
    ) -> Option<Self> {
        let mut costs = merge(&row.cost)?;
        let currency = costs.remove(&currency_id)?;
        let item = row
            .receive
            .iter()
            .find(|(id, count)| id.0 > 0 && *count > 0 && marketable(*id))?
            .0
            .0;
        let mut rewards = merge(&row.receive)?;
        Some(Self {
            currency_id,
            currency,
            item,
            receives: rewards.remove(&item)?,
            extras: costs.into_iter().collect(),
            bonus: rewards.into_iter().collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_includes_item_ids_on_both_sides_and_the_selected_currency() {
        let trade = |currency, extra, bonus| {
            let row = SpecialShopEntry {
                slot: 0,
                cost: vec![(ItemId(currency), 5), (ItemId(extra), 1)],
                receive: vec![(ItemId(70), 2), (ItemId(bonus), 1)],
            };
            Trade::from_entry(&row, currency, |_| true).unwrap()
        };
        let base = trade(50, 40, 30);
        assert_eq!(base.item, 70, "primary reward follows sheet order");
        assert_ne!(base, trade(51, 40, 30));
        assert_ne!(base, trade(50, 41, 30));
        assert_ne!(base, trade(50, 40, 31));
    }

    #[test]
    fn malformed_slots_cannot_create_zero_cost_or_overflowing_offers() {
        let mut row = SpecialShopEntry {
            slot: 0,
            cost: vec![(ItemId(50), 0)],
            receive: vec![(ItemId(70), 1)],
        };
        assert!(Trade::from_entry(&row, 50, |_| true).is_none());
        row.cost = vec![(ItemId(50), 5), (ItemId(40), u32::MAX), (ItemId(40), 1)];
        assert!(Trade::from_entry(&row, 50, |_| true).is_none());
        row.cost.truncate(1);
        row.receive.push((ItemId(70), u32::MAX));
        assert!(Trade::from_entry(&row, 50, |_| true).is_none());
    }
}
