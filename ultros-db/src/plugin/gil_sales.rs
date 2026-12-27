//! Attribute observed gil to sold stacks without changing the financial ledger.
//! Both upload paths hold the character lock. Recompute from the original
//! amounts when evidence arrives late, including after an outbox retry.
use super::{PluginError, Result, exec, query};
use chrono::{DateTime, Duration, Utc};
use sea_orm::DatabaseTransaction;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use ultros_api_types::{
    gil::{GilSaleReceipt, GilSaleSource},
    plugin::PrivateListing,
};

#[derive(Debug, Serialize, PartialEq)]
struct Line {
    item_id: Option<i32>,
    hq: Option<bool>,
    quantity: Option<i32>,
    amount: i64,
    source: Option<GilSaleSource>,
    sold_at: Option<DateTime<Utc>>,
}

struct Gain {
    id: i64,
    name: String,
    amount: i64,
    previous: Option<Value>,
    missing: Vec<PrivateListing>,
    receipts: Vec<GilSaleReceipt>,
}

struct Listings {
    at: DateTime<Utc>,
    stacks: Vec<PrivateListing>,
}

// Slots can move and several stacks can be identical. Cancel equal stacks
// before treating a remaining stack of the same shape as a price edit.
fn disappeared(before: &[PrivateListing], after: &[PrivateListing]) -> Vec<PrivateListing> {
    let mut missing = before.to_vec();
    let same_stack = |a: &PrivateListing, b: &PrivateListing| {
        (a.item_id, a.hq, a.quantity) == (b.item_id, b.hq, b.quantity)
    };
    let mut added = Vec::new();
    for new in after {
        if let Some(i) = missing
            .iter()
            .position(|old| same_stack(old, new) && old.unit_price == new.unit_price)
        {
            missing.swap_remove(i);
        } else {
            added.push(new);
        }
    }
    // Remaining matches at another price could be edits. If several
    // differently priced stacks could have been edited, omit the whole group.
    for new in added {
        let Some(i) = missing.iter().position(|old| same_stack(old, new)) else {
            continue;
        };
        if missing
            .iter()
            .any(|old| same_stack(old, new) && old.unit_price != missing[i].unit_price)
        {
            missing.retain(|old| !same_stack(old, new));
        } else {
            missing.swap_remove(i);
        }
    }
    missing
}

type Windows = BTreeMap<DateTime<Utc>, Vec<Gain>>;

fn attach_listings(windows: &mut Windows, name: &str, captures: &[Listings]) {
    for pair in captures.windows(2) {
        let [before, after] = pair else { continue };
        if before.at >= after.at {
            continue;
        }
        // If two visits saw gains between these captures we cannot decide
        // which visit a missing stack belongs to.
        let mut candidates = windows
            .range_mut((
                std::ops::Bound::Excluded(before.at),
                std::ops::Bound::Included(after.at),
            ))
            .flat_map(|(at, gains)| {
                gains
                    .iter_mut()
                    .filter(move |g| g.name == name)
                    .map(move |g| (*at, g))
            });
        if let Some((at, gain)) = candidates.next()
            && candidates.next().is_none()
            && after.at - at <= Duration::minutes(15)
        {
            gain.missing = disappeared(&before.stacks, &after.stacks);
        }
    }
}

fn consistent(stack: &PrivateListing, sale: &GilSaleReceipt) -> bool {
    stack.item_id == sale.item_id
        && stack.hq == sale.hq
        && sale.quantity.is_none_or(|q| q == stack.quantity)
        && {
            let gross = stack.unit_price * i64::from(stack.quantity);
            (gross * 95 / 100..=gross).contains(&sale.net_gil)
        }
}

// A notification does not name the retainer. First consume the corresponding
// history entries one for one, then require a unique possible seller.
fn attach_receipts(gains: &mut [Gain], mut receipts: Vec<GilSaleReceipt>) {
    receipts.sort_by_key(|sale| {
        (
            sale.retainer_name.is_none(),
            sale.sold_at,
            sale.item_id,
            sale.net_gil,
            sale.hq,
            sale.quantity,
        )
    });
    let mut history = Vec::<GilSaleReceipt>::new();
    for sale in receipts {
        let seller = if let Some(name) = &sale.retainer_name {
            history.push(sale.clone());
            let mut matching = gains.iter_mut().filter(|g| &g.name == name);
            matching.next().filter(|_| matching.next().is_none())
        } else {
            if let Some(i) = history.iter().position(|row| {
                row.item_id == sale.item_id
                    && row.hq == sale.hq
                    && row.net_gil == sale.net_gil
                    && sale.quantity.is_none_or(|q| Some(q) == row.quantity)
                    && (row.sold_at - sale.sold_at).abs() <= Duration::minutes(2)
            }) {
                history.swap_remove(i);
                continue;
            }
            let mut possible = gains
                .iter_mut()
                .filter(|g| g.amount >= sale.net_gil)
                .collect::<Vec<_>>();
            if possible.len() > 1 {
                possible.retain(|g| g.missing.iter().any(|s| consistent(s, &sale)));
            }
            if possible.len() == 1 {
                possible.pop()
            } else {
                None
            }
        };
        if let Some(gain) = seller {
            gain.receipts.push(sale);
        }
    }
}

// Require the entire remaining change to reconcile at a single seller fee.
// No subset search: manual delistings and competing explanations stay unknown.
fn infer(missing: &[PrivateListing], amount: i64) -> Vec<Line> {
    for percent in 0..=5 {
        let net = |s: &PrivateListing| {
            let gross = s.unit_price * i64::from(s.quantity);
            gross - gross * percent / 100
        };
        if missing.iter().map(net).sum::<i64>() == amount {
            return missing
                .iter()
                .map(|s| Line {
                    item_id: Some(s.item_id),
                    hq: Some(s.hq),
                    quantity: Some(s.quantity),
                    amount: net(s),
                    source: Some(GilSaleSource::Inferred),
                    sold_at: None,
                })
                .collect();
        }
    }
    vec![]
}

fn breakdown(gain: &mut Gain) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut remaining = gain.amount;
    for source in [GilSaleSource::History, GilSaleSource::Notification] {
        let group = gain
            .receipts
            .iter()
            .filter(|sale| sale.retainer_name.is_some() == (source == GilSaleSource::History));
        if group.clone().map(|s| s.net_gil).sum::<i64>() > remaining {
            // Conflicting observations cannot override a stronger source.
            gain.missing.clear();
            break;
        }
        for sale in group {
            let mut quantity = sale.quantity;
            if let Some(i) = gain.missing.iter().position(|s| consistent(s, sale)) {
                let matched = gain.missing.swap_remove(i);
                if quantity.is_none()
                    && !gain
                        .missing
                        .iter()
                        .any(|s| consistent(s, sale) && s.quantity != matched.quantity)
                {
                    quantity = Some(matched.quantity);
                }
            }
            lines.push(Line {
                item_id: Some(sale.item_id),
                hq: Some(sale.hq),
                quantity,
                amount: sale.net_gil,
                source: Some(source),
                sold_at: Some(sale.sold_at),
            });
            remaining -= sale.net_gil;
        }
    }
    if remaining > 0 {
        let inferred = infer(&gain.missing, remaining);
        if inferred.is_empty() && !lines.is_empty() {
            lines.push(Line {
                item_id: None,
                hq: None,
                quantity: None,
                amount: remaining,
                source: None,
                sold_at: None,
            });
        }
        lines.extend(inferred);
    }
    lines
}

pub(super) async fn reconcile(txn: &DatabaseTransaction, owner: i64, character: i64) -> Result<()> {
    let params = || vec![owner.into(), character.into()];
    let mut windows = Windows::new();
    for row in query(
        txn,
        "SELECT id, observed_at, retainer_name, retainer_delta, sale_lines FROM plugin_gil_event
         WHERE owner=$1 AND character_id=$2 AND category='retainer_sale'
           AND pocket_delta=0 AND retainer_delta>0 AND item_id IS NULL AND retainer_name IS NOT NULL
           AND observed_at >= now()-interval '30 days' ORDER BY observed_at, id",
        params(),
    )
    .await?
    {
        windows
            .entry(row.try_get("", "observed_at")?)
            .or_default()
            .push(Gain {
                id: row.try_get("", "id")?,
                name: row.try_get("", "retainer_name")?,
                amount: row.try_get("", "retainer_delta")?,
                previous: row.try_get("", "sale_lines")?,
                missing: vec![],
                receipts: vec![],
            });
    }
    if windows.is_empty() {
        return Ok(());
    }

    let mut bells = BTreeSet::<DateTime<Utc>>::new();
    let mut counts = HashMap::<GilSaleReceipt, usize>::new();
    for row in query(
        txn,
        "SELECT observed_at, bell, sale_evidence FROM plugin_gil_snapshot
         WHERE owner=$1 AND character_id=$2 AND (bell OR sale_evidence IS NOT NULL)
           AND observed_at >= now()-interval '60 days'",
        params(),
    )
    .await?
    {
        if row.try_get::<bool>("", "bell")? {
            bells.insert(row.try_get("", "observed_at")?);
        }
        if let Some(value) = row.try_get::<Option<Value>>("", "sale_evidence")? {
            let sales: Vec<GilSaleReceipt> =
                serde_json::from_value(value).map_err(|_| PluginError::Storage)?;
            // Reopening a history window repeats its rows. Keep the largest
            // multiplicity seen together, including identical same-second sales.
            let mut seen = HashMap::new();
            for sale in sales {
                let n = seen.entry(sale.clone()).or_insert(0usize);
                *n += 1;
                let count = counts.entry(sale).or_default();
                *count = (*count).max(*n);
            }
        }
    }
    let mut by_time = BTreeMap::<_, Vec<_>>::new();
    for (sale, count) in counts {
        // Only attribute between known bell observations. First discovery
        // (or an unchanged visit) cannot create income or shift it forward.
        if let Some(&end) = bells.range(sale.sold_at..).next()
            && bells.range(..sale.sold_at).next_back().is_some()
            && windows.contains_key(&end)
        {
            by_time
                .entry(end)
                .or_default()
                .extend(std::iter::repeat_n(sale, count));
        }
    }

    let mut listings = HashMap::<String, Vec<Listings>>::new();
    for row in query(
        txn,
        "SELECT r.name, s.observed_at, s.listings
         FROM plugin_retainer r JOIN plugin_snapshot s ON s.owner=r.owner AND s.retainer_id=r.id
         JOIN plugin_gil_retainer g ON g.owner=r.owner AND g.character_id=r.registered_character
              AND g.fingerprint=r.fingerprint AND g.name=r.name
         WHERE r.owner=$1 AND r.registered_character=$2 AND NOT r.disabled
           AND s.observed_at >= now()-interval '30 days' ORDER BY s.observed_at, s.revision",
        params(),
    )
    .await?
    {
        listings
            .entry(row.try_get("", "name")?)
            .or_default()
            .push(Listings {
                at: row.try_get("", "observed_at")?,
                stacks: serde_json::from_value(row.try_get("", "listings")?)
                    .map_err(|_| PluginError::Storage)?,
            });
    }
    for (name, captures) in &listings {
        attach_listings(&mut windows, name, captures);
    }
    for (at, mut gains) in windows {
        attach_receipts(&mut gains, by_time.remove(&at).unwrap_or_default());
        for gain in &mut gains {
            let lines = breakdown(gain);
            // An out-of-order bell can invalidate a previous assignment.
            // Preserve historical inferences if their listing snapshots aged
            // out, but never leave a receipt assigned to a second visit.
            if lines.is_empty()
                && listings
                    .get(&gain.name)
                    .and_then(|captures| captures.first())
                    .is_none_or(|first| first.at >= at)
                && gain.receipts.is_empty()
                && gain.previous.as_ref().is_some_and(|old| {
                    old.as_array()
                        .is_some_and(|items| items.iter().all(|line| line["source"] == "inferred"))
                })
            {
                continue;
            }
            let value = (!lines.is_empty())
                .then(|| serde_json::to_value(lines))
                .transpose()
                .map_err(|_| PluginError::Storage)?;
            if gain.previous != value {
                exec(txn, "UPDATE plugin_gil_event SET sale_lines=$1 WHERE owner=$2 AND character_id=$3 AND id=$4",
                    vec![value.into(), owner.into(), character.into(), gain.id.into()]).await?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack(item_id: i32, unit_price: i64) -> PrivateListing {
        PrivateListing {
            slot: 0,
            item_id,
            hq: true,
            quantity: 10,
            unit_price,
        }
    }

    fn gain(name: &str, amount: i64) -> Gain {
        Gain {
            id: 1,
            name: name.into(),
            amount,
            previous: None,
            missing: vec![],
            receipts: vec![],
        }
    }

    fn receipt(name: Option<&str>, net_gil: i64) -> GilSaleReceipt {
        GilSaleReceipt {
            item_id: 20,
            hq: true,
            quantity: Some(10),
            net_gil,
            sold_at: DateTime::from_timestamp(1_700_000_000, 0).unwrap(),
            retainer_name: name.map(str::to_owned),
        }
    }

    #[test]
    fn slot_changes_reprices_and_identical_stacks() {
        let rows = [stack(10, 200), stack(10, 200), stack(11, 500)];
        let after = [
            PrivateListing {
                slot: 2,
                ..stack(10, 200)
            },
            stack(11, 450),
        ];
        let missing = disappeared(&rows, &after);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].item_id, 10);
        assert!(disappeared(&[stack(10, 200), stack(10, 300)], &[stack(10, 150)]).is_empty());
        assert!(infer(&missing, 1870).is_empty());
        assert_eq!(
            infer(&missing, 1900)[0].source,
            Some(GilSaleSource::Inferred)
        );
    }

    #[test]
    fn cannot_reuse_listing_disappearance_across_bells() {
        let now = Utc::now();
        let before = Listings {
            at: now - Duration::hours(1),
            stacks: vec![stack(10, 200)],
        };
        let after = Listings {
            at: now + Duration::minutes(1),
            stacks: vec![],
        };
        let mut windows = Windows::from([
            (now - Duration::minutes(30), vec![gain("A", 1900)]),
            (now, vec![gain("A", 1900)]),
        ]);
        attach_listings(&mut windows, "A", &[before, after]);
        assert!(windows.values().flatten().all(|g| g.missing.is_empty()));
    }

    #[test]
    fn history_upgrades_chat_once_and_remaining_stacks_reconcile() {
        let mut gains = [gain("A", 5700)];
        gains[0].missing = vec![stack(20, 200), stack(20, 200), stack(21, 200)];
        attach_receipts(
            &mut gains,
            vec![
                receipt(None, 1900),
                receipt(Some("A"), 1900),
                receipt(None, 1900),
            ],
        );
        let lines = breakdown(&mut gains[0]);
        assert_eq!(
            lines.iter().map(|l| l.source.unwrap()).collect::<Vec<_>>(),
            [
                GilSaleSource::History,
                GilSaleSource::Notification,
                GilSaleSource::Inferred
            ]
        );
        assert_eq!(lines[2].item_id, Some(21));
        assert_eq!(lines.iter().map(|l| l.amount).sum::<i64>(), 5700);
    }

    #[test]
    fn ambiguous_sellers_conflicting_amounts_and_partial_receipts() {
        let mut gains = [gain("A", 3000), gain("B", 3000)];
        attach_receipts(&mut gains, vec![receipt(None, 1900)]);
        assert!(gains.iter().all(|g| g.receipts.is_empty()));
        gains[1].missing.push(stack(20, 200));
        attach_receipts(&mut gains, vec![receipt(None, 1900)]);
        let lines = breakdown(&mut gains[1]);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].amount, 1900);
        assert_eq!((lines[1].item_id, lines[1].amount), (None, 1100));
        attach_receipts(&mut gains, vec![receipt(Some("A"), 3100)]);
        assert!(breakdown(&mut gains[0]).is_empty());
    }
}
