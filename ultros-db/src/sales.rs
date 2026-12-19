use std::{
    collections::{BTreeSet, HashMap},
    time::Instant,
};

use crate::{
    UltrosDb,
    common_type_conversions::SaleHistoryReturn,
    entity::{sale_history, unknown_final_fantasy_character},
};
use anyhow::Result;
use chrono::{Duration, NaiveDateTime, Utc};

use futures::Stream;
use metrics::histogram;
use migration::{
    DbErr,
    sea_orm::{ColumnTrait, EntityTrait, QueryFilter, Set},
};
use sea_orm::{
    ActiveValue, Condition, DatabaseTransaction, DbBackend, FromQueryResult, QueryOrder,
    QuerySelect, Select, Statement,
};
use tracing::{instrument, warn};
use ultros_api_types::{SaleHistory, UnknownCharacter};
use universalis::{ItemId, SaleView, WorldId};

/// Multi-world recent sale history query using `CROSS JOIN LATERAL`.
///
/// `sale_history_lookup_index` is `(sold_item_id, world_id, sold_date DESC)`.
/// A naive `WHERE sold_item_id = $1 AND world_id = ANY($2) ORDER BY sold_date DESC LIMIT $3`
/// cannot walk that index in `sold_date DESC` order across multiple worlds and
/// falls back to scanning and sorting all historical rows for the item.
/// Previously this module worked around that by fanning out one query per world
/// from Rust (up to ~32 queries for a region, buffered 8 concurrently), which
/// paid dozens of round-trips and held up to 8 pooled connections per page
/// render.
///
/// Driving the inner `LIMIT $3` subquery via `unnest($1::int4[]) CROSS JOIN LATERAL`
/// prevents PostgreSQL from flattening the subquery: the planner executes a
/// `Nested Loop` with one bounded forward index scan on `sale_history_lookup_index`
/// per world, then top-N heapsorts at most `worlds.len() * limit` rows — all in
/// a single connection checkout and single network round-trip.
///
/// Keep the inner `ORDER BY` strictly `sold_date DESC` so it stays aligned with
/// `sale_history_lookup_index` without introducing an inner sort.
const MULTI_WORLD_SALE_HISTORY_SQL: &str = "\
SELECT s.id, s.sold_item_id, s.quantity, s.price_per_item, s.buying_character_id, s.hq, s.world_id, s.sold_date \
FROM unnest($1::int4[]) AS w(world_id) \
CROSS JOIN LATERAL ( \
    SELECT id, sold_item_id, quantity, price_per_item, buying_character_id, hq, world_id, sold_date \
    FROM sale_history \
    WHERE sold_item_id = $2 AND world_id = w.world_id \
    ORDER BY sold_date DESC \
    LIMIT $3 \
) s \
ORDER BY s.sold_date DESC \
LIMIT $3";

/// Lean projection variant of [`MULTI_WORLD_SALE_HISTORY_SQL`] for chart
/// history endpoints that do not need `id`, `sold_item_id`, or buyer metadata.
const MULTI_WORLD_COMPACT_SALE_HISTORY_SQL: &str = "\
SELECT s.quantity, s.price_per_item, s.hq, s.sold_date, s.world_id \
FROM unnest($1::int4[]) AS w(world_id) \
CROSS JOIN LATERAL ( \
    SELECT quantity, price_per_item, hq, sold_date, world_id \
    FROM sale_history \
    WHERE sold_item_id = $2 AND world_id = w.world_id \
    ORDER BY sold_date DESC \
    LIMIT $3 \
) s \
ORDER BY s.sold_date DESC \
LIMIT $3";

/// Deduplicate and sort requested world IDs so `unnest($1::int4[])` never scans
/// the same world twice (which would duplicate rows) and walks
/// `sale_history_lookup_index (sold_item_id, world_id, sold_date DESC)` in
/// ascending `world_id` order.
fn normalize_world_ids(world_ids: impl Iterator<Item = i32>) -> Vec<i32> {
    let mut worlds: Vec<i32> = world_ids.collect();
    worlds.sort_unstable();
    worlds.dedup();
    worlds
}

/// Clamp a `u64` limit to PostgreSQL's signed `BIGINT` (`int8`) range.
///
/// `sea-query-sqlx` unwraps `i64::try_from(u64)` when binding `Value::BigUnsigned`
/// to Postgres, which would panic on values above `i64::MAX`.
fn postgres_limit(limit: u64) -> i64 {
    i64::try_from(limit).unwrap_or(i64::MAX)
}

fn single_world_sale_history_query(
    world_id: i32,
    item_id: i32,
    limit: u64,
) -> Select<sale_history::Entity> {
    sale_history::Entity::find()
        .filter(sale_history::Column::SoldItemId.eq(item_id))
        .filter(sale_history::Column::WorldId.eq(world_id))
        .order_by_desc(sale_history::Column::SoldDate)
        .limit(limit.min(i64::MAX as u64))
}

fn single_world_compact_sale_history_query(
    world_id: i32,
    item_id: i32,
    limit: u64,
) -> Select<sale_history::Entity> {
    sale_history::Entity::find()
        .select_only()
        .column(sale_history::Column::Quantity)
        .column(sale_history::Column::PricePerItem)
        .column(sale_history::Column::Hq)
        .column(sale_history::Column::SoldDate)
        .column(sale_history::Column::WorldId)
        .filter(sale_history::Column::SoldItemId.eq(item_id))
        .filter(sale_history::Column::WorldId.eq(world_id))
        .order_by_desc(sale_history::Column::SoldDate)
        .limit(limit.min(i64::MAX as u64))
}

fn multi_world_sale_history_statement(worlds: Vec<i32>, item_id: i32, limit: u64) -> Statement {
    Statement::from_sql_and_values(
        DbBackend::Postgres,
        MULTI_WORLD_SALE_HISTORY_SQL,
        [worlds.into(), item_id.into(), postgres_limit(limit).into()],
    )
}

fn multi_world_compact_sale_history_statement(
    worlds: Vec<i32>,
    item_id: i32,
    limit: u64,
) -> Statement {
    Statement::from_sql_and_values(
        DbBackend::Postgres,
        MULTI_WORLD_COMPACT_SALE_HISTORY_SQL,
        [worlds.into(), item_id.into(), postgres_limit(limit).into()],
    )
}

/// Universalis identifies a sale at second precision. Price is part of that
/// identity: two purchases by the same buyer at different prices are distinct.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct SaleIdentity {
    hq: bool,
    buyer: i32,
    quantity: i32,
    price: i32,
    second: i64,
}

impl SaleIdentity {
    fn incoming(sale: &SaleView, buyer: i32) -> Self {
        Self {
            hq: sale.hq,
            buyer,
            quantity: sale.quantity,
            price: sale.price_per_unit,
            second: sale.timestamp.timestamp(),
        }
    }

    fn recorded(sale: &sale_history::Model) -> Self {
        Self {
            hq: sale.hq,
            buyer: sale.buying_character_id,
            quantity: sale.quantity,
            price: sale.price_per_item,
            second: sale.sold_date.and_utc().timestamp(),
        }
    }
}

impl UltrosDb {
    /// Stores a sale from a given sale view.
    /// Demands that a world name for the sale is provided as it is optional on the sale view, but can be determined other ways
    #[instrument(skip(self, sales))]
    pub async fn update_sales(
        &self,
        sales: Vec<SaleView>,
        item_id: ItemId,
        world_id: WorldId,
    ) -> Result<Vec<(SaleHistory, UnknownCharacter)>> {
        self.update_sales_with_receipt(sales, item_id, world_id, None)
            .await
    }

    /// Only the live websocket has an actual receipt timestamp. In particular
    /// a catch-up insert must never be used as evidence of a matching removal.
    pub async fn update_sales_with_receipt(
        &self,
        sales: Vec<SaleView>,
        item_id: ItemId,
        world_id: WorldId,
        received_at: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<Vec<(SaleHistory, UnknownCharacter)>> {
        let instant = Instant::now();
        // Resolve names before claiming a transaction connection. This avoids
        // waiting for a second pooled connection while holding the board lock.
        let _budget = self.ingest_budget.acquire().await?;
        let buyers = self.lookup_buyer_names(&sales).await?;
        let transaction = self.lock_listing_board(world_id, item_id, None).await?;
        let recorded_sales = self
            .insert_unrecorded_sales(sales, item_id, world_id, buyers, &transaction)
            .await?;
        if let Some(at) = received_at {
            crate::native_market::receipts(&transaction, &recorded_sales, at).await?;
        }
        // Only claim the item as ingested once the sales have actually landed.
        // `listing_last_updated` is the marker the catch-up service diffs against
        // Universalis' recently-updated feed, so bumping it ahead of a write that
        // then fails makes the resulting gap invisible to every later catch-up
        // pass -- the item looks fresher than their upload and is never retried.
        self.set_last_updated_on(&transaction, world_id, item_id)
            .await?;
        // Sales share the board's writer lock but do not replace listings, so
        // leave its snapshot revision unchanged.
        transaction.commit().await?;
        histogram!("ultrso_db_update_sales_duration_seconds").record(instant.elapsed());
        Ok(recorded_sales)
    }

    async fn insert_unrecorded_sales(
        &self,
        mut sales: Vec<SaleView>,
        item_id: ItemId,
        world_id: WorldId,
        buyers: HashMap<String, unknown_final_fantasy_character::Model>,
        transaction: &DatabaseTransaction,
    ) -> Result<Vec<(SaleHistory, UnknownCharacter)>> {
        use sale_history::*;
        // check if the sales have already been logged
        if sales.is_empty() {
            return Ok(vec![]);
        }

        // Query the incoming seconds, not the latest N sales. A late replay
        // can sit arbitrarily far behind the head. Separate one-second ranges
        // keep the existing (item,world,sold_date) index usable even for a batch
        // whose timestamps are far apart; do not scan the entire time span.
        let seconds: BTreeSet<_> = sales
            .iter()
            .map(|sale| sale.timestamp.timestamp())
            .collect();
        let mut times = Condition::any();
        for second in seconds {
            let start = chrono::DateTime::from_timestamp(second, 0)
                .ok_or_else(|| anyhow::anyhow!("sale timestamp out of range"))?
                .naive_utc();
            let end = start
                .checked_add_signed(Duration::seconds(1))
                .ok_or_else(|| anyhow::anyhow!("sale timestamp out of range"))?;
            times = times.add(
                Condition::all()
                    .add(Column::SoldDate.gte(start))
                    .add(Column::SoldDate.lt(end)),
            );
        }
        let already_recorded_sales = Entity::find()
            .filter(Column::WorldId.eq(world_id.0))
            .filter(Column::SoldItemId.eq(item_id.0))
            .filter(times)
            .all(transaction)
            .await?;
        let mut recorded_counts = HashMap::<SaleIdentity, usize>::new();
        for sale in &already_recorded_sales {
            *recorded_counts
                .entry(SaleIdentity::recorded(sale))
                .or_default() += 1;
        }
        // Match occurrences one by one. A set would incorrectly discard the
        // second identical sale in a batch after finding just one stored row.
        sales.retain(|sale| {
            let buyer = buyers
                .get(&sale.buyer_name)
                .expect("Should always have gotten a buyer model");
            if let Some(count) = recorded_counts.get_mut(&SaleIdentity::incoming(sale, buyer.id))
                && *count > 0
            {
                *count -= 1;
                false
            } else {
                true
            }
        });
        if sales.is_empty() {
            return Ok(vec![]);
        }
        // Insert with RETURNING so the rows we hand back carry their real
        // Postgres ids. `clickhouse_sale_outbox` and ClickHouse `sales` use
        // `sale_history.id` as the discriminator in the `sales` ORDER BY key,
        // so returning `id: 0` here would (a) collapse distinct same-second
        // sales of the same item/hq/world into one ClickHouse row and (b) make
        // the backfill -- which reads real ids straight out of Postgres --
        // write a *second*, never-merging copy of every sale the outbox wrote.
        let inserted = Entity::insert_many(sales.into_iter().map(|sale| {
            let buyer = buyers
                .get(&sale.buyer_name)
                .expect("Should always have a buyer model");
            let SaleView {
                hq,
                price_per_unit,
                quantity,
                ..
            } = sale;
            ActiveModel {
                id: Default::default(),
                quantity: Set(quantity),
                price_per_item: Set(price_per_unit),
                buying_character_id: Set(buyer.id),
                hq: Set(hq),
                sold_item_id: Set(item_id.0),
                sold_date: Set(sale.timestamp.naive_utc()),
                world_id: Set(world_id.0),
            }
        }))
        .exec_with_returning(transaction)
        .await?;
        crate::recent_sales::project_sales(transaction, &inserted, world_id, item_id).await?;
        let buyers_by_id: HashMap<i32, _> = buyers.into_values().map(|b| (b.id, b)).collect();
        let recorded = attach_buyers(inserted, &buyers_by_id);
        crate::clickhouse_outbox::enqueue_sales(transaction, &recorded).await?;
        Ok(recorded)
    }

    pub async fn get_sale_history_from_multiple_worlds(
        &self,
        world_ids: impl Iterator<Item = i32>,
        item_id: i32,
        limit: u64,
    ) -> Result<Vec<SaleHistoryReturn>, anyhow::Error> {
        let sales = self
            .get_sale_history_models_for_worlds(world_ids, item_id, limit)
            .await?;
        if sales.is_empty() {
            return Ok(Vec::new());
        }

        let buyers = self
            .buyers_by_ids(sales.iter().map(|s| s.buying_character_id))
            .await?
            .into_iter()
            .map(|c| (c.id, c))
            .collect::<HashMap<_, _>>();
        let sales = sales
            .into_iter()
            .map(|sale| {
                let buyer = buyers.get(&sale.buying_character_id).cloned();
                SaleHistoryReturn(sale, buyer)
            })
            .collect();
        Ok(sales)
    }

    async fn get_sale_history_models_for_worlds(
        &self,
        world_ids: impl Iterator<Item = i32>,
        item_id: i32,
        limit: u64,
    ) -> Result<Vec<sale_history::Model>, anyhow::Error> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let worlds = normalize_world_ids(world_ids);
        match worlds.as_slice() {
            [] => Ok(Vec::new()),
            &[world_id] => {
                self.get_sale_history_for_item(world_id, item_id, limit)
                    .await
            }
            _ => {
                let start = Instant::now();
                let sales = if self.db.get_database_backend() == DbBackend::Postgres {
                    sale_history::Entity::find()
                        .from_raw_sql(multi_world_sale_history_statement(worlds, item_id, limit))
                        .all(&self.db)
                        .await?
                } else {
                    // Non-Postgres test fixtures (in-memory SQLite) lack `unnest` and `LATERAL`.
                    sale_history::Entity::find()
                        .filter(sale_history::Column::SoldItemId.eq(item_id))
                        .filter(sale_history::Column::WorldId.is_in(worlds))
                        .order_by_desc(sale_history::Column::SoldDate)
                        .limit(limit.min(i64::MAX as u64))
                        .all(&self.db)
                        .await?
                };
                histogram!("ultros_db_query_sale_history_duration_seconds").record(start.elapsed());
                Ok(sales)
            }
        }
    }

    async fn lookup_buyer_names(
        &self,
        sales: &[SaleView],
    ) -> Result<HashMap<String, unknown_final_fantasy_character::Model>, anyhow::Error> {
        use unknown_final_fantasy_character::{ActiveModel, Column, Entity};
        let names: std::collections::BTreeSet<&str> =
            sales.iter().map(|s| s.buyer_name.as_str()).collect();
        let names: Vec<_> = names.into_iter().collect();
        let mut buyers = HashMap::new();
        for chunk in names.chunks(500) {
            buyers.extend(
                Entity::find()
                    .filter(Column::Name.is_in(chunk.iter().copied()))
                    .all(&self.db)
                    .await?
                    .into_iter()
                    .map(|b| (b.name.clone(), b)),
            );
            let missing: Vec<_> = chunk
                .iter()
                .filter(|&&name| !buyers.contains_key(name))
                .map(|name| ActiveModel {
                    name: ActiveValue::Set(name.to_string()),
                    ..Default::default()
                })
                .collect();
            if !missing.is_empty() {
                let inserted = Entity::insert_many(missing)
                    .on_conflict(
                        sea_orm::sea_query::OnConflict::column(Column::Name)
                            .update_column(Column::Name)
                            .to_owned(),
                    )
                    .exec_with_returning(&self.db)
                    .await?;
                buyers.extend(inserted.into_iter().map(|b| (b.name.clone(), b)));
            }
        }
        Ok(buyers)
    }

    pub async fn get_sale_history_for_item(
        &self,
        world_id: i32,
        item_id: i32,
        limit: u64,
    ) -> Result<Vec<sale_history::Model>, anyhow::Error> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let start = Instant::now();
        let data = single_world_sale_history_query(world_id, item_id, limit)
            .all(&self.db)
            .await?;
        histogram!("ultros_db_query_sale_history_duration_seconds").record(start.elapsed());
        Ok(data)
    }

    /// Lean projection of recent sale history for charting. Returns up to `limit` rows
    /// across all `world_ids`, sorted newest-first. Skips the buyer-name join that
    /// `get_sale_history_from_multiple_worlds` performs, which is the dominant cost
    /// when callers don't need names (e.g. the chart).
    pub async fn get_compact_sale_history(
        &self,
        world_ids: impl Iterator<Item = i32>,
        item_id: i32,
        limit: u64,
    ) -> Result<Vec<CompactSaleRow>, anyhow::Error> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let worlds = normalize_world_ids(world_ids);
        match worlds.as_slice() {
            [] => Ok(Vec::new()),
            &[world_id] => {
                let start = Instant::now();
                let sales = single_world_compact_sale_history_query(world_id, item_id, limit)
                    .into_model::<CompactSaleRow>()
                    .all(&self.db)
                    .await?;
                histogram!("ultros_db_query_sale_history_duration_seconds").record(start.elapsed());
                Ok(sales)
            }
            _ => {
                let start = Instant::now();
                let sales = if self.db.get_database_backend() == DbBackend::Postgres {
                    CompactSaleRow::find_by_statement(multi_world_compact_sale_history_statement(
                        worlds, item_id, limit,
                    ))
                    .all(&self.db)
                    .await?
                } else {
                    // Non-Postgres test fixtures (in-memory SQLite) lack `unnest` and `LATERAL`.
                    sale_history::Entity::find()
                        .select_only()
                        .column(sale_history::Column::Quantity)
                        .column(sale_history::Column::PricePerItem)
                        .column(sale_history::Column::Hq)
                        .column(sale_history::Column::SoldDate)
                        .column(sale_history::Column::WorldId)
                        .filter(sale_history::Column::SoldItemId.eq(item_id))
                        .filter(sale_history::Column::WorldId.is_in(worlds))
                        .order_by_desc(sale_history::Column::SoldDate)
                        .limit(limit.min(i64::MAX as u64))
                        .into_model::<CompactSaleRow>()
                        .all(&self.db)
                        .await?
                };
                histogram!("ultros_db_query_sale_history_duration_seconds").record(start.elapsed());
                Ok(sales)
            }
        }
    }

    pub async fn last_n_sales(
        &self,
        n_sales: i32,
    ) -> Result<impl Stream<Item = Result<AbbreviatedSaleData, DbErr>> + '_, DbErr> {
        AbbreviatedSaleData::find_by_statement(self.recent_sales_statement(n_sales).await?)
            .stream(&self.db)
            .await
    }

    /// Stream up to `n_sales` recent sales per `(world, item, hq)` including
    /// each row's Postgres `pg_id` (from `recent_sale_history` when the
    /// backfill projection is complete, or from `sale_history` otherwise) so
    /// startup can deduplicate buffered live broadcast events on every boot
    /// path.
    pub async fn last_n_sales_with_ids(
        &self,
        n_sales: i32,
    ) -> Result<
        (
            bool,
            impl Stream<Item = Result<RecentProjectionSale, DbErr>> + '_,
        ),
        DbErr,
    > {
        let (complete, stmt) = self.recent_sales_with_ids_statement(n_sales).await?;
        let stream = RecentProjectionSale::find_by_statement(stmt)
            .stream(&self.db)
            .await?;
        Ok((complete, stream))
    }

    #[instrument(skip(self))]
    pub async fn stream_sales_within_days(
        &self,
        days: i64,
        world_id: i32,
    ) -> Result<impl Stream<Item = Result<sale_history::Model, DbErr>> + '_, anyhow::Error> {
        Ok(sale_history::Entity::find()
            .filter(sale_history::Column::WorldId.eq(world_id))
            .filter(sale_history::Column::SoldDate.gt(Utc::now() - Duration::days(days)))
            .stream(&self.db)
            .await?)
    }

    /// Stream sales for a single (world, half-open date range). Used by the
    /// ClickHouse backfill, which chunks history into `(world_id, year-month)`
    /// units for resumability.
    #[instrument(skip(self))]
    pub async fn stream_sales_in_range(
        &self,
        world_id: i32,
        start: NaiveDateTime,
        end: NaiveDateTime,
    ) -> Result<impl Stream<Item = Result<sale_history::Model, DbErr>> + '_, anyhow::Error> {
        Ok(sale_history::Entity::find()
            .filter(sale_history::Column::WorldId.eq(world_id))
            .filter(sale_history::Column::SoldDate.gte(start))
            .filter(sale_history::Column::SoldDate.lt(end))
            .stream(&self.db)
            .await?)
    }
}

/// Pair freshly inserted `sale_history` rows back up with their buyers to form
/// the event payload.
///
/// The rows come straight out of `INSERT ... RETURNING`, so `model.id` is the
/// real Postgres id — that id is what the ClickHouse dual-write puts in
/// `SaleRow::pg_id`, and it is the discriminator in the `sales` ORDER BY key.
/// Anything that loses it here silently corrupts ClickHouse dedup.
///
/// Postgres doesn't promise RETURNING row order matches the VALUES order, so
/// buyers are re-attached by id rather than zipped positionally.
fn attach_buyers(
    inserted: Vec<sale_history::Model>,
    buyers_by_id: &HashMap<i32, unknown_final_fantasy_character::Model>,
) -> Vec<(SaleHistory, UnknownCharacter)> {
    inserted
        .into_iter()
        .filter_map(|model| {
            let Some(buyer) = buyers_by_id.get(&model.buying_character_id) else {
                // Unreachable: every id here came from a buyer we just looked
                // up or created. Skip rather than panic on the ingest path.
                warn!(
                    buying_character_id = model.buying_character_id,
                    "recorded sale references an unknown buyer; dropping from event payload"
                );
                return None;
            };
            let record: SaleHistory = SaleHistoryReturn(model, Some(buyer.clone())).into();
            Some((record, buyer.into()))
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, FromQueryResult)]
pub struct CompactSaleRow {
    pub quantity: i32,
    pub price_per_item: i32,
    pub hq: bool,
    pub sold_date: NaiveDateTime,
    pub world_id: i32,
}

#[derive(Debug, FromQueryResult)]
pub struct AbbreviatedSaleData {
    pub sold_item_id: i32,
    pub hq: bool,
    pub price_per_item: i32,
    pub sold_date: NaiveDateTime,
    pub world_id: i32,
}

#[derive(Debug, Clone, FromQueryResult)]
pub struct RecentProjectionSale {
    pub pg_id: i32,
    pub sold_item_id: i32,
    pub hq: bool,
    pub price_per_item: i32,
    pub sold_date: NaiveDateTime,
    pub world_id: i32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use sea_orm::{ConnectionTrait, Database, QueryTrait, Value, sea_query::ArrayType};

    fn incoming_sale(buyer: &str, price: i32, second: i64) -> SaleView {
        SaleView {
            hq: false,
            price_per_unit: price,
            quantity: 1,
            timestamp: chrono::DateTime::from_timestamp(second, 0).unwrap().into(),
            on_mannequin: false,
            world_name: None,
            world_id: None,
            buyer_name: buyer.into(),
            total: price,
        }
    }

    #[tokio::test]
    #[ignore = "requires ULTROS_PLUGIN_TEST_DATABASE_URL pointing at a disposable loopback database"]
    async fn sale_acceptance_is_idempotent_and_atomic_postgres() {
        let db = crate::common::test_db::connect().await;
        crate::common::test_db::seed_market(&db).await;
        let world = WorldId(30001);
        let item = ItemId(9003);
        sale_history::Entity::delete_many()
            .filter(sale_history::Column::WorldId.eq(world.0))
            .filter(sale_history::Column::SoldItemId.eq(item.0))
            .exec(&db.db)
            .await
            .unwrap();
        let second = 1_700_000_000;
        let first = incoming_sale("AuditSaleBuyer", 100, second);
        let a = db
            .update_sales(vec![first.clone()], item, world)
            .await
            .unwrap();
        let b = db
            .update_sales(
                vec![incoming_sale("AuditSaleBuyer", 200, second)],
                item,
                world,
            )
            .await
            .unwrap();
        assert_eq!(a.len(), 1);
        assert_eq!(
            b.len(),
            1,
            "same-second purchases at different prices are distinct"
        );
        assert_ne!(a[0].0.id, b[0].0.id);

        let newer = (1..=32)
            .map(|offset| incoming_sale("AuditSaleBuyer", 300, second + offset))
            .collect();
        assert_eq!(db.update_sales(newer, item, world).await.unwrap().len(), 32);
        assert!(
            db.update_sales(vec![first], item, world)
                .await
                .unwrap()
                .is_empty(),
            "replay is detected beyond the newest N rows"
        );

        let repeated = incoming_sale("AuditRepeatedBuyer", 700, second + 100);
        assert_eq!(
            db.update_sales(vec![repeated.clone()], item, world)
                .await
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            db.update_sales(vec![repeated.clone(), repeated.clone()], item, world)
                .await
                .unwrap()
                .len(),
            1,
            "one stored occurrence matches only one incoming occurrence"
        );
        assert!(
            db.update_sales(vec![repeated.clone(), repeated], item, world)
                .await
                .unwrap()
                .is_empty()
        );

        let concurrent = incoming_sale("AuditConcurrentBuyer", 800, second + 200);
        let batch = vec![concurrent.clone(), concurrent];
        let (left, right) = tokio::join!(
            db.update_sales(batch.clone(), item, world),
            db.update_sales(batch, item, world),
        );
        assert_eq!(
            left.unwrap().len() + right.unwrap().len(),
            2,
            "concurrent retries must not multiply a batch"
        );

        let count = db
            .get_sale_history_for_item(world.0, item.0, 1000)
            .await
            .unwrap()
            .len();
        let marker = db
            .get_listing_last_updated_for_worlds(item, &[world.0])
            .await
            .unwrap()[0]
            .date_time;
        db.db.execute_unprepared(
            "CREATE OR REPLACE FUNCTION ultros_audit_sale_marker_fail() RETURNS trigger
             LANGUAGE plpgsql AS $fixture$ BEGIN RAISE EXCEPTION 'sale marker fixture failure'; END; $fixture$;
             DROP TRIGGER IF EXISTS ultros_audit_sale_marker_fail ON listing_last_updated;
             CREATE TRIGGER ultros_audit_sale_marker_fail BEFORE INSERT OR UPDATE ON listing_last_updated
             FOR EACH ROW WHEN (NEW.world_id=30001 AND NEW.item_id=9003)
             EXECUTE FUNCTION ultros_audit_sale_marker_fail()"
        ).await.unwrap();
        let retry = incoming_sale("AuditRetryBuyer", 900, second + 300);
        let failed = db.update_sales(vec![retry.clone()], item, world).await;
        db.db
            .execute_unprepared(
                "DROP TRIGGER ultros_audit_sale_marker_fail ON listing_last_updated;
             DROP FUNCTION ultros_audit_sale_marker_fail()",
            )
            .await
            .unwrap();
        assert!(failed.is_err());
        assert_eq!(
            db.get_sale_history_for_item(world.0, item.0, 1000)
                .await
                .unwrap()
                .len(),
            count
        );
        assert_eq!(
            db.get_listing_last_updated_for_worlds(item, &[world.0])
                .await
                .unwrap()[0]
                .date_time,
            marker
        );
        assert_eq!(
            db.update_sales(vec![retry], item, world)
                .await
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    #[ignore = "requires an explicitly opted-in disposable PostgreSQL database"]
    async fn batched_buyers_handle_concurrent_first_creation() {
        let db = crate::common::test_db::connect().await;
        crate::common::test_db::seed_market(&db).await;
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let sales: Vec<_> = (0..600)
            .map(|i| incoming_sale(&format!("AuditBatch{nonce}_{i}"), 100 + i, 1_700_000_000))
            .collect();
        let world = WorldId(30001);
        let a = db.update_sales(sales.clone(), ItemId(9012), world);
        let b = db.update_sales(sales.clone(), ItemId(9013), world);
        let (a, b) = tokio::join!(a, b);
        let a = a.unwrap();
        let b = b.unwrap();
        assert_eq!(a.len(), 600);
        assert_eq!(b.len(), 600);
        let ids: HashMap<_, _> = a
            .iter()
            .map(|(sale, buyer)| (buyer.name.clone(), sale.buying_character_id))
            .collect();
        for (sale, buyer) in &b {
            assert_eq!(ids[&buyer.name], sale.buying_character_id);
        }
        assert!(
            db.update_sales(sales, ItemId(9012), world)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn normalize_world_ids_deduplicates_and_sorts() {
        assert_eq!(normalize_world_ids(std::iter::empty()), Vec::<i32>::new());
        assert_eq!(normalize_world_ids([73].into_iter()), vec![73]);
        assert_eq!(normalize_world_ids([73, 73, 73].into_iter()), vec![73]);
        assert_eq!(
            normalize_world_ids([79, 40, 73, 40, 79].into_iter()),
            vec![40, 73, 79]
        );
    }

    #[test]
    fn postgres_limit_clamps_to_i64_max() {
        assert_eq!(postgres_limit(0), 0);
        assert_eq!(postgres_limit(200), 200);
        assert_eq!(postgres_limit(i64::MAX as u64), i64::MAX);
        assert_eq!(postgres_limit(u64::MAX), i64::MAX);
    }

    #[test]
    fn multi_world_sale_history_statement_uses_lateral_index_scan_and_exact_params() {
        let stmt = multi_world_sale_history_statement(vec![40, 73, 79], 38262, 200);

        assert_eq!(stmt.db_backend, DbBackend::Postgres);
        assert_eq!(
            stmt.sql,
            "SELECT s.id, s.sold_item_id, s.quantity, s.price_per_item, s.buying_character_id, s.hq, s.world_id, s.sold_date \
             FROM unnest($1::int4[]) AS w(world_id) \
             CROSS JOIN LATERAL ( \
                 SELECT id, sold_item_id, quantity, price_per_item, buying_character_id, hq, world_id, sold_date \
                 FROM sale_history \
                 WHERE sold_item_id = $2 AND world_id = w.world_id \
                 ORDER BY sold_date DESC \
                 LIMIT $3 \
             ) s \
             ORDER BY s.sold_date DESC \
             LIMIT $3"
        );
        let values = stmt.values.expect("statement must bind parameters").0;
        assert_eq!(
            values,
            vec![
                Value::Array(
                    ArrayType::Int,
                    Some(Box::new(vec![
                        Value::Int(Some(40)),
                        Value::Int(Some(73)),
                        Value::Int(Some(79)),
                    ]))
                ),
                Value::Int(Some(38262)),
                Value::BigInt(Some(200)),
            ]
        );
        // Verify a region-sized scope (32 worlds) still produces a single statement
        // carrying all 32 world IDs in `$1`.
        let region_worlds: Vec<i32> = (1..=32).collect();
        let region_stmt = multi_world_sale_history_statement(region_worlds.clone(), 38262, 200);
        let region_values = region_stmt
            .values
            .expect("statement must bind parameters")
            .0;
        assert_eq!(region_values.len(), 3);
        assert_eq!(
            region_values[0],
            Value::Array(
                ArrayType::Int,
                Some(Box::new(
                    region_worlds
                        .into_iter()
                        .map(|w| Value::Int(Some(w)))
                        .collect()
                ))
            )
        );
    }

    #[test]
    fn multi_world_compact_sale_history_statement_projects_only_compact_columns() {
        let stmt = multi_world_compact_sale_history_statement(vec![40, 73], 38262, u64::MAX);

        assert_eq!(stmt.db_backend, DbBackend::Postgres);
        assert_eq!(
            stmt.sql,
            "SELECT s.quantity, s.price_per_item, s.hq, s.sold_date, s.world_id \
             FROM unnest($1::int4[]) AS w(world_id) \
             CROSS JOIN LATERAL ( \
                 SELECT quantity, price_per_item, hq, sold_date, world_id \
                 FROM sale_history \
                 WHERE sold_item_id = $2 AND world_id = w.world_id \
                 ORDER BY sold_date DESC \
                 LIMIT $3 \
             ) s \
             ORDER BY s.sold_date DESC \
             LIMIT $3"
        );
        assert!(!stmt.sql.contains("buying_character_id"));
        assert!(!stmt.sql.contains("s.id"));
        let values = stmt.values.expect("statement must bind parameters").0;
        assert_eq!(
            values,
            vec![
                Value::Array(
                    ArrayType::Int,
                    Some(Box::new(vec![Value::Int(Some(40)), Value::Int(Some(73))]))
                ),
                Value::Int(Some(38262)),
                Value::BigInt(Some(i64::MAX)),
            ]
        );
    }

    #[test]
    fn single_world_queries_avoid_unnest_and_lateral() {
        let full = single_world_sale_history_query(73, 38262, 200).build(DbBackend::Postgres);
        assert!(!full.sql.contains("unnest"), "got: {}", full.sql);
        assert!(!full.sql.contains("LATERAL"), "got: {}", full.sql);
        assert!(
            full.sql.contains(r#""sale_history"."sold_item_id" = $1"#),
            "got: {}",
            full.sql
        );
        assert!(
            full.sql.contains(r#""sale_history"."world_id" = $2"#),
            "got: {}",
            full.sql
        );
        assert!(
            full.sql
                .contains(r#"ORDER BY "sale_history"."sold_date" DESC LIMIT $3"#),
            "got: {}",
            full.sql
        );

        let compact =
            single_world_compact_sale_history_query(73, 38262, 1000).build(DbBackend::Postgres);
        assert!(!compact.sql.contains("unnest"), "got: {}", compact.sql);
        assert!(!compact.sql.contains("LATERAL"), "got: {}", compact.sql);
        assert!(
            compact.sql.starts_with(
                r#"SELECT "sale_history"."quantity", "sale_history"."price_per_item", "sale_history"."hq", "sale_history"."sold_date", "sale_history"."world_id" FROM "sale_history""#
            ),
            "got: {}",
            compact.sql
        );
        assert!(
            !compact.sql.contains("buying_character_id"),
            "got: {}",
            compact.sql
        );
        assert!(
            compact
                .sql
                .contains(r#"ORDER BY "sale_history"."sold_date" DESC LIMIT $3"#),
            "got: {}",
            compact.sql
        );
    }

    async fn sqlite_sales_db() -> UltrosDb {
        let connection = Database::connect("sqlite::memory:").await.unwrap();
        for sql in [
            "CREATE TABLE unknown_final_fantasy_character (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE)",
            "CREATE TABLE sale_history (
                id INTEGER PRIMARY KEY,
                quantity INTEGER NOT NULL,
                price_per_item INTEGER NOT NULL,
                buying_character_id INTEGER NOT NULL,
                hq BOOLEAN NOT NULL,
                sold_item_id INTEGER NOT NULL,
                sold_date TIMESTAMP NOT NULL,
                world_id INTEGER NOT NULL
            )",
            "INSERT INTO unknown_final_fantasy_character VALUES
                (1, 'Buyer One'),
                (2, CAST(X'4D6F67FF' AS TEXT)),
                (3, 'Buyer Three')",
            "INSERT INTO sale_history (id, quantity, price_per_item, buying_character_id, hq, sold_item_id, sold_date, world_id) VALUES
                (10, 2, 1000, 1, 0, 500, '2026-05-15 12:00:01', 40),
                (11, 5, 1100, 2, 1, 500, '2026-05-15 12:00:05', 40),
                (12, 1, 1200, 3, 0, 500, '2026-05-15 12:00:03', 73),
                (13, 3, 1300, 999, 1, 500, '2026-05-15 12:00:06', 73),
                (14, 4, 1400, 1, 0, 500, '2026-05-15 12:00:04', 79),
                (15, 9, 9999, 1, 1, 500, '2026-05-15 12:00:09', 99),
                (16, 7, 7777, 1, 0, 600, '2026-05-15 12:00:10', 40)",
        ] {
            connection.execute_unprepared(sql).await.unwrap();
        }
        UltrosDb::from_connection(connection)
    }

    #[tokio::test]
    async fn empty_worlds_and_zero_limit_return_empty_without_touching_db() {
        // No `sale_history` table exists in this database, so any query would fail.
        let connection = Database::connect("sqlite::memory:").await.unwrap();
        let db = UltrosDb::from_connection(connection);

        assert!(
            db.get_sale_history_from_multiple_worlds(std::iter::empty(), 500, 200)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            db.get_sale_history_from_multiple_worlds([40, 73].into_iter(), 500, 0)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            db.get_sale_history_for_item(40, 500, 0)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            db.get_compact_sale_history(std::iter::empty(), 500, 1000)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            db.get_compact_sale_history([40, 73].into_iter(), 500, 0)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn single_world_and_multi_world_queries_preserve_ordering_limit_and_lossy_buyers() {
        let db = sqlite_sales_db().await;

        // Single world (including duplicate world IDs collapsing to the single-world fast path).
        let single = db
            .get_sale_history_from_multiple_worlds([40, 40].into_iter(), 500, 10)
            .await
            .unwrap();
        let single_ids: Vec<i32> = single.iter().map(|SaleHistoryReturn(s, _)| s.id).collect();
        assert_eq!(single_ids, vec![11, 10]);
        assert_eq!(
            single[0].1.as_ref().map(|b| b.name.as_str()),
            Some("Mog\u{FFFD}")
        );
        assert_eq!(
            single[1].1.as_ref().map(|b| b.name.as_str()),
            Some("Buyer One")
        );

        // Multi-world with duplicates, limit truncation, lossy UTF-8 buyer, and missing buyer.
        let top_three = db
            .get_sale_history_from_multiple_worlds([79, 40, 73, 40].into_iter(), 500, 3)
            .await
            .unwrap();
        let top_ids: Vec<i32> = top_three
            .iter()
            .map(|SaleHistoryReturn(s, _)| s.id)
            .collect();
        assert_eq!(top_ids, vec![13, 11, 14]);
        assert!(top_three[0].1.is_none());
        assert_eq!(
            top_three[1].1.as_ref().map(|b| b.name.as_str()),
            Some("Mog\u{FFFD}")
        );
        assert_eq!(
            top_three[2].1.as_ref().map(|b| b.name.as_str()),
            Some("Buyer One")
        );

        // Item with no sales in the requested worlds returns empty cleanly.
        assert!(
            db.get_sale_history_from_multiple_worlds([40, 73].into_iter(), 99999, 10)
                .await
                .unwrap()
                .is_empty()
        );

        // Compact history: single-world fast path.
        let compact_single = db
            .get_compact_sale_history([40, 40].into_iter(), 500, 1)
            .await
            .unwrap();
        assert_eq!(
            compact_single,
            vec![CompactSaleRow {
                quantity: 5,
                price_per_item: 1100,
                hq: true,
                sold_date: NaiveDate::from_ymd_opt(2026, 5, 15)
                    .unwrap()
                    .and_hms_opt(12, 0, 5)
                    .unwrap(),
                world_id: 40,
            }]
        );

        // Compact history: multi-world ordering and limit.
        let compact_multi = db
            .get_compact_sale_history([79, 40, 73].into_iter(), 500, 4)
            .await
            .unwrap();
        let compact_prices: Vec<(i32, i32)> = compact_multi
            .iter()
            .map(|s| (s.world_id, s.price_per_item))
            .collect();
        assert_eq!(
            compact_prices,
            vec![(73, 1300), (40, 1100), (79, 1400), (73, 1200)]
        );

        // Limit larger than total matching rows (and u64::MAX) returns all rows newest-first without panicking.
        let all_matching = db
            .get_sale_history_from_multiple_worlds([79, 40, 73].into_iter(), 500, u64::MAX)
            .await
            .unwrap();
        let all_ids: Vec<i32> = all_matching
            .iter()
            .map(|SaleHistoryReturn(s, _)| s.id)
            .collect();
        assert_eq!(all_ids, vec![13, 11, 14, 12, 10]);

        let all_compact = db
            .get_compact_sale_history([79, 40, 73].into_iter(), 500, u64::MAX)
            .await
            .unwrap();
        assert_eq!(all_compact.len(), 5);
        assert!(
            all_compact
                .windows(2)
                .all(|w| w[0].sold_date >= w[1].sold_date)
        );

        // Same-timestamp ties across worlds respect exact `limit` and non-increasing `sold_date`.
        db.get_connection()
            .execute_unprepared(
                "INSERT INTO sale_history (id, quantity, price_per_item, buying_character_id, hq, sold_item_id, sold_date, world_id) VALUES
                    (17, 1, 2000, 1, 0, 500, '2026-05-15 12:00:20', 40),
                    (18, 1, 2100, 3, 1, 500, '2026-05-15 12:00:20', 73),
                    (19, 1, 2200, 1, 0, 500, '2026-05-15 12:00:20', 79)",
            )
            .await
            .unwrap();
        let tied_top_two = db
            .get_sale_history_from_multiple_worlds([40, 73, 79].into_iter(), 500, 2)
            .await
            .unwrap();
        assert_eq!(tied_top_two.len(), 2);
        let tie_ts = NaiveDate::from_ymd_opt(2026, 5, 15)
            .unwrap()
            .and_hms_opt(12, 0, 20)
            .unwrap();
        assert!(
            tied_top_two
                .iter()
                .all(|SaleHistoryReturn(s, _)| s.sold_date == tie_ts)
        );

        let tied_compact_one = db
            .get_compact_sale_history([40, 73, 79].into_iter(), 500, 1)
            .await
            .unwrap();
        assert_eq!(tied_compact_one.len(), 1);
        assert_eq!(tied_compact_one[0].sold_date, tie_ts);
    }

    #[tokio::test]
    #[ignore = "requires ULTROS_PLUGIN_TEST_DATABASE_URL pointing at a disposable loopback database"]
    async fn multi_world_lateral_sale_history_uses_lookup_index_postgres() {
        use sea_orm::TransactionTrait;

        let db = crate::common::test_db::connect().await;
        crate::common::test_db::seed_market(&db).await;
        db.db
            .execute_unprepared(
                "INSERT INTO world(id,name,datacenter_id) VALUES(30002,'AuditWorld2',30001) ON CONFLICT DO NOTHING",
            )
            .await
            .unwrap();
        let worlds = [WorldId(30001), WorldId(30002)];
        let item = ItemId(9021);
        for world in worlds {
            sale_history::Entity::delete_many()
                .filter(sale_history::Column::WorldId.eq(world.0))
                .filter(sale_history::Column::SoldItemId.eq(item.0))
                .exec(&db.db)
                .await
                .unwrap();
        }

        let base = 1_700_100_000;
        db.update_sales(
            vec![
                incoming_sale("LateralBuyerA", 100, base + 1),
                incoming_sale("LateralBuyerA", 300, base + 3),
                incoming_sale("LateralBuyerA", 500, base + 5),
            ],
            item,
            worlds[0],
        )
        .await
        .unwrap();
        db.update_sales(
            vec![
                incoming_sale("LateralBuyerB", 200, base + 2),
                incoming_sale("LateralBuyerB", 400, base + 4),
                incoming_sale("LateralBuyerB", 600, base + 6),
            ],
            item,
            worlds[1],
        )
        .await
        .unwrap();

        let world_ids = [worlds[0].0, worlds[1].0];
        let full = db
            .get_sale_history_from_multiple_worlds(world_ids.iter().copied(), item.0, 4)
            .await
            .unwrap();
        let full_prices: Vec<i32> = full
            .iter()
            .map(|SaleHistoryReturn(s, _)| s.price_per_item)
            .collect();
        assert_eq!(full_prices, vec![600, 500, 400, 300]);
        assert_eq!(
            full[0].1.as_ref().map(|b| b.name.as_str()),
            Some("LateralBuyerB")
        );
        assert_eq!(
            full[1].1.as_ref().map(|b| b.name.as_str()),
            Some("LateralBuyerA")
        );

        let compact = db
            .get_compact_sale_history(world_ids.iter().copied(), item.0, 4)
            .await
            .unwrap();
        let compact_prices: Vec<i32> = compact.iter().map(|s| s.price_per_item).collect();
        assert_eq!(compact_prices, vec![600, 500, 400, 300]);

        // Verify PostgreSQL plans the LATERAL subquery as a Nested Loop over
        // `sale_history_lookup_index` with no bitmap heap scan.
        let txn = db.db.begin().await.unwrap();
        txn.execute_unprepared("SET LOCAL enable_seqscan = off")
            .await
            .unwrap();
        for stmt in [
            multi_world_sale_history_statement(world_ids.to_vec(), item.0, 4),
            multi_world_compact_sale_history_statement(world_ids.to_vec(), item.0, 4),
        ] {
            let explain = Statement::from_sql_and_values(
                DbBackend::Postgres,
                format!("EXPLAIN (FORMAT JSON) {}", stmt.sql),
                stmt.values.unwrap().0,
            );
            let row = txn.query_one_raw(explain).await.unwrap().unwrap();
            let plan: serde_json::Value = row.try_get("", "QUERY PLAN").unwrap();
            let encoded = plan.to_string();
            assert!(
                encoded.contains("sale_history_lookup_index"),
                "expected sale_history_lookup_index in plan: {encoded}"
            );
            assert!(
                encoded.contains("Nested Loop"),
                "expected Nested Loop in plan: {encoded}"
            );
            assert!(
                !encoded.contains("Bitmap Heap Scan"),
                "unexpected Bitmap Heap Scan in plan: {encoded}"
            );
        }
        txn.rollback().await.unwrap();
    }

    fn buyer(id: i32, name: &str) -> unknown_final_fantasy_character::Model {
        unknown_final_fantasy_character::Model {
            id,
            name: name.to_string(),
        }
    }

    fn inserted_row(id: i32, buyer_id: i32, second: u32) -> sale_history::Model {
        sale_history::Model {
            id,
            quantity: 1,
            price_per_item: 1000,
            buying_character_id: buyer_id,
            hq: false,
            sold_item_id: 5,
            sold_date: NaiveDate::from_ymd_opt(2026, 5, 15)
                .unwrap()
                .and_hms_opt(12, 0, second)
                .unwrap(),
            world_id: 40,
        }
    }

    #[test]
    fn attach_buyers_preserves_the_postgres_ids() {
        // Regression guard: this used to hand back `id: 0` for every sale,
        // which made the ClickHouse `sales` ORDER BY key non-unique.
        let buyers = HashMap::from([(7, buyer(7, "Buyer One"))]);
        let rows = vec![inserted_row(101, 7, 0), inserted_row(102, 7, 1)];

        let attached = attach_buyers(rows, &buyers);

        let ids: Vec<i32> = attached.iter().map(|(sale, _)| sale.id).collect();
        assert_eq!(ids, vec![101, 102]);
        assert!(ids.iter().all(|id| *id != 0));
    }

    #[test]
    fn attach_buyers_keeps_same_second_sales_distinct() {
        // Two sales of the same item/hq/world in the same second: `id` is the
        // only thing telling them apart, both in PG and in the CH sort key.
        let buyers = HashMap::from([(7, buyer(7, "Buyer One"))]);
        let rows = vec![inserted_row(101, 7, 30), inserted_row(102, 7, 30)];

        let attached = attach_buyers(rows, &buyers);

        assert_eq!(attached.len(), 2);
        assert_ne!(attached[0].0.id, attached[1].0.id);
        assert_eq!(attached[0].0.sold_date, attached[1].0.sold_date);
    }

    #[test]
    fn attach_buyers_matches_by_id_not_position() {
        // RETURNING order isn't guaranteed to match the VALUES order.
        let buyers = HashMap::from([(7, buyer(7, "Buyer One")), (9, buyer(9, "Buyer Two"))]);
        let rows = vec![inserted_row(101, 9, 0), inserted_row(102, 7, 1)];

        let attached = attach_buyers(rows, &buyers);

        assert_eq!(attached[0].0.buyer_name.as_deref(), Some("Buyer Two"));
        assert_eq!(attached[1].0.buyer_name.as_deref(), Some("Buyer One"));
        assert_eq!(attached[0].1.name, "Buyer Two");
        assert_eq!(attached[1].1.name, "Buyer One");
    }

    #[test]
    fn attach_buyers_drops_rows_with_no_known_buyer() {
        let buyers = HashMap::from([(7, buyer(7, "Buyer One"))]);
        let rows = vec![inserted_row(101, 7, 0), inserted_row(102, 999, 1)];

        let attached = attach_buyers(rows, &buyers);

        assert_eq!(attached.len(), 1);
        assert_eq!(attached[0].0.id, 101);
    }
}
