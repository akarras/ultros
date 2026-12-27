use sea_orm_migration::prelude::*;

/// Drop the `(world_id, date_time DESC)` index of `listing_last_updated`.
///
/// `date_time` is the only column an update changes, and every ingested board
/// updates it: 207 million times in the 20 days before this migration. While an
/// index holds that column, no update can be heap-only, so each one also wrote
/// to both indexes. In production on December 26, 2026, the index took 2.9 GB
/// for 2.2 million rows, against about 65 MB when fresh, and all 472 autovacuums
/// of the table read it from end to end.
///
/// In a benchmark with that update pattern, dropping it made over 90% of updates
/// heap-only. It cut the table's WAL by only about 10%.
///
/// Its only reader wanted the newest markers of one world, to compare them with
/// the items Universalis had just seen. It now looks those items up by primary
/// key (`get_listing_last_updated_for_items`).
///
/// `fillfactor` leaves room on each page for the new version of a row, which is
/// what a heap-only update needs. It applies to pages as they are written, so
/// nothing is rewritten here.
#[derive(DeriveMigrationName)]
pub struct Migration;

/// `CONCURRENTLY` keeps ingest running and is not allowed inside a transaction,
/// hence `use_transaction` below. It waits for transactions that already use the
/// table. If it is interrupted, the index stays behind as invalid and the next
/// start drops it.
const DROP_INDEX: &str =
    "DROP INDEX CONCURRENTLY IF EXISTS listing_last_updated_world_id_date_time_idx";
const SET_FILLFACTOR: &str = "ALTER TABLE listing_last_updated SET (fillfactor = 80)";

const RESET_FILLFACTOR: &str = "ALTER TABLE listing_last_updated RESET (fillfactor)";
const CREATE_INDEX: &str =
    "CREATE INDEX CONCURRENTLY IF NOT EXISTS listing_last_updated_world_id_date_time_idx
        ON listing_last_updated (world_id, date_time DESC)";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(false)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let connection = manager.get_connection();
        connection.execute_unprepared(DROP_INDEX).await?;
        connection.execute_unprepared(SET_FILLFACTOR).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let connection = manager.get_connection();
        connection.execute_unprepared(RESET_FILLFACTOR).await?;
        // An interrupted build leaves an invalid index that `IF NOT EXISTS`
        // would accept.
        connection.execute_unprepared(DROP_INDEX).await?;
        connection.execute_unprepared(CREATE_INDEX).await?;
        Ok(())
    }
}
