//! Removes old sales from PostgreSQL once the native store has them.
//!
//! PostgreSQL held every sale ever made, and most of its disk reads went to
//! that one table. `ultros_db::sale_retention` says what stays. Here every
//! other row is looked up in the store first, and only goes if all its fields
//! are there too.
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};
use ultros_db::{UltrosDb, native_outbox::NativeSaleRow, sale_retention};
use ultros_store::{SaleFiles, UltrosStore, records::SaleRecord};

#[cfg(test)]
mod tests;

const _: () =
    assert!(sale_retention::NEWEST_SALES as usize == ultros_store::archive::postgres::NEWEST_SALES);

const CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// Time to rest after each batch, as a multiple of the time it took.
const REST: u32 = 4;

pub(crate) async fn run(
    db: UltrosDb,
    store: Arc<UltrosStore>,
    days: u32,
    token: CancellationToken,
) {
    loop {
        match token.run_until_cancelled(pass(&db, &store, days)).await {
            None => return,
            Some(Ok(())) => {}
            Some(Err(error)) => warn!(?error, "could not trim old sales, will try again"),
        }
        if token
            .run_until_cancelled(tokio::time::sleep(CHECK_INTERVAL))
            .await
            .is_none()
        {
            return;
        }
    }
}

/// The IDs of the rows that the store has with the same fields.
fn stored(store: &UltrosStore, rows: &[NativeSaleRow]) -> Result<Vec<i32>> {
    let wanted: HashMap<i32, SaleRecord> = rows
        .iter()
        .filter_map(|row| Some((row.pg_id, crate::native_sales::record(row).ok()?)))
        .collect();
    let times = || wanted.values().map(|sale| sale.sold_date);
    let (Some(first), Some(last)) = (times().min(), times().max()) else {
        return Ok(Vec::new());
    };
    let mut worlds: Vec<u16> = wanted.values().map(|sale| sale.world_id).collect();
    worlds.sort_unstable();
    worlds.dedup();
    let found = store.raw_sales(
        SaleFiles::Live,
        rows[0].item_id,
        None,
        &worlds,
        first,
        last + 1,
        0,
    )?;
    Ok(found
        .into_iter()
        .filter(|sale| wanted.get(&sale.pg_id) == Some(sale))
        .map(|sale| sale.pg_id)
        .collect())
}

/// Goes through all items once. A restart continues with the next item.
async fn pass(db: &UltrosDb, store: &Arc<UltrosStore>, days: u32) -> Result<()> {
    let Some(pass) = db.begin_sale_trim(days).await? else {
        return Ok(());
    };
    let (mut after, mut removed, mut missing) = (pass.after_item, 0, 0);
    while let Some(item) = db.next_sold_item(after).await? {
        loop {
            let started = Instant::now();
            let rows = db.old_sales(item, &pass).await?;
            let count = rows.len();
            let mut kept = 0;
            if count > 0 {
                let store = store.clone();
                let ids = tokio::task::spawn_blocking(move || stored(&store, &rows)).await??;
                kept = count - ids.len();
                let deleted = db.delete_sales(&ids).await?;
                removed += deleted;
                metrics::counter!("ultros_old_sales_removed_total").increment(deleted);
            }
            missing += kept;
            tokio::time::sleep(started.elapsed() * REST).await;
            // The next batch would start with the same missing rows again.
            if count < ultros_db::native_outbox::BATCH_SIZE || kept > 0 {
                break;
            }
        }
        after = item;
        db.save_sale_trim(Some(after)).await?;
    }
    db.save_sale_trim(None).await?;
    metrics::gauge!("ultros_old_sales_missing_from_store").set(missing as f64);
    if missing > 0 {
        error!(
            missing,
            "PostgreSQL has old sales that the native store does not have, so they stay"
        );
    }
    info!(removed, complete_since = %pass.complete_since, "trimmed old sales");
    Ok(())
}
