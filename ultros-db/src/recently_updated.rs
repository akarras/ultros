use chrono::{NaiveDateTime, Utc};
use sea_orm::{
    ActiveValue, ColumnTrait, ConnectionTrait, DbBackend, EntityTrait, QueryFilter, QuerySelect,
    Statement, TransactionTrait, sea_query::OnConflict,
};
use universalis::{ItemId, WorldId};

use crate::{UltrosDb, common::NO_PARALLEL_WORKERS, entity::listing_last_updated};

impl UltrosDb {
    pub(crate) async fn set_last_updated_on<C: ConnectionTrait>(
        &self,
        connection: &C,
        world_id: WorldId,
        item_id: ItemId,
    ) -> Result<(), anyhow::Error> {
        let model = listing_last_updated::ActiveModel {
            item_id: ActiveValue::Set(item_id.0),
            world_id: ActiveValue::Set(world_id.0),
            date_time: ActiveValue::Set(Utc::now().naive_utc()),
        };
        listing_last_updated::Entity::insert(model)
            .on_conflict(
                OnConflict::columns([
                    listing_last_updated::Column::ItemId,
                    listing_last_updated::Column::WorldId,
                ])
                .update_column(listing_last_updated::Column::DateTime)
                .to_owned(),
            )
            .exec(connection)
            .await?;
        Ok(())
    }

    /// [`Self::set_last_updated_on`] after a whole snapshot's sales were stored.
    pub(crate) async fn set_sales_fingerprint<C: ConnectionTrait>(
        &self,
        connection: &C,
        world_id: WorldId,
        item_id: ItemId,
        fingerprint: i64,
    ) -> Result<(), anyhow::Error> {
        connection
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "INSERT INTO listing_last_updated (item_id, world_id, date_time, sales_fingerprint)
                 VALUES ($1, $2, $3, $4)
                 ON CONFLICT (item_id, world_id) DO UPDATE SET
                     date_time = excluded.date_time,
                     sales_fingerprint = excluded.sales_fingerprint",
                [
                    item_id.0.into(),
                    world_id.0.into(),
                    Utc::now().naive_utc().into(),
                    fingerprint.into(),
                ],
            ))
            .await?;
        Ok(())
    }

    /// Marks a board as ingested if its last stored snapshot had these sales.
    /// `false` means they still have to be compared and stored.
    pub(crate) async fn mark_unchanged_sales(
        &self,
        world_id: WorldId,
        item_id: ItemId,
        fingerprint: i64,
    ) -> Result<bool, anyhow::Error> {
        let updated = self
            .db
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE listing_last_updated SET date_time = $3
                 WHERE item_id = $1 AND world_id = $2 AND sales_fingerprint = $4",
                [
                    item_id.0.into(),
                    world_id.0.into(),
                    Utc::now().naive_utc().into(),
                    fingerprint.into(),
                ],
            ))
            .await?;
        Ok(updated.rows_affected() == 1)
    }

    /// Newest `listing_last_updated` row per world, i.e. the last time anything
    /// at all was ingested for that world.
    ///
    /// Worlds we have never ingested for are simply absent from the result.
    pub async fn get_last_ingest_per_world(
        &self,
    ) -> Result<Vec<(i32, NaiveDateTime)>, anyhow::Error> {
        // The health check asks once a minute on whichever connection is free, so
        // with workers it would leave every connection holding shared memory.
        let transaction = self.db.begin().await?;
        if transaction.get_database_backend() == DbBackend::Postgres {
            transaction.execute_unprepared(NO_PARALLEL_WORKERS).await?;
        }
        let newest = listing_last_updated::Entity::find()
            .select_only()
            .column(listing_last_updated::Column::WorldId)
            .column_as(listing_last_updated::Column::DateTime.max(), "last_ingest")
            .group_by(listing_last_updated::Column::WorldId)
            .into_tuple::<(i32, NaiveDateTime)>()
            .all(&transaction)
            .await?;
        transaction.commit().await?;
        Ok(newest)
    }

    /// Returns the ingest markers for one item across the given worlds — i.e.
    /// when Ultros last stored market data for the item on each world. Worlds
    /// that have never been ingested simply have no row.
    pub async fn get_listing_last_updated_for_worlds(
        &self,
        item_id: ItemId,
        world_ids: &[i32],
    ) -> Result<Vec<listing_last_updated::Model>, anyhow::Error> {
        if world_ids.is_empty() {
            return Ok(vec![]);
        }
        Ok(listing_last_updated::Entity::find()
            .filter(listing_last_updated::Column::ItemId.eq(item_id.0))
            .filter(listing_last_updated::Column::WorldId.is_in(world_ids.iter().copied()))
            .all(&self.db)
            .await?)
    }

    /// Returns one world's ingest markers for the given items. Items that have
    /// never been ingested on that world simply have no row.
    ///
    /// This reads the primary key once per item. Do not replace it with "the
    /// newest N markers of the world": that needs an index on `date_time`, and
    /// such an index makes every ingested board rewrite both indexes of this
    /// table (see `m20261226_000001_drop_listing_last_updated_time_index`).
    pub async fn get_listing_last_updated_for_items(
        &self,
        world_id: i32,
        item_ids: &[i32],
    ) -> Result<Vec<listing_last_updated::Model>, anyhow::Error> {
        if item_ids.is_empty() {
            return Ok(vec![]);
        }
        Ok(listing_last_updated::Entity::find()
            .filter(listing_last_updated::Column::ItemId.is_in(item_ids.iter().copied()))
            .filter(listing_last_updated::Column::WorldId.eq(world_id))
            .all(&self.db)
            .await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::test_db::{connect, seed_market};

    #[tokio::test]
    #[ignore = "requires explicit disposable PostgreSQL via ULTROS_PLUGIN_TEST_DATABASE_URL"]
    async fn markers_are_found_by_item_and_updated_in_place() {
        let db = connect().await;
        seed_market(&db).await;
        let world = WorldId(30001);
        for item in [9001, 9002, 9003] {
            db.set_last_updated_on(db.get_connection(), world, ItemId(item))
                .await
                .unwrap();
        }
        let mut found: Vec<i32> = db
            .get_listing_last_updated_for_items(world.0, &[9003, 9001, 9999])
            .await
            .unwrap()
            .into_iter()
            .map(|marker| marker.item_id)
            .collect();
        found.sort_unstable();
        assert_eq!(found, [9001, 9003]);
        for (world, items) in [(world.0, &[][..]), (30002, &[9001][..])] {
            assert!(
                db.get_listing_last_updated_for_items(world, items)
                    .await
                    .unwrap()
                    .is_empty()
            );
        }
        // An index on `date_time` would make every update write to all indexes.
        let indexed = db
            .get_connection()
            .query_all_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT indexname FROM pg_indexes
                 WHERE tablename = 'listing_last_updated' AND indexdef LIKE '%date_time%'",
            ))
            .await
            .unwrap();
        assert!(indexed.is_empty());
    }
}
