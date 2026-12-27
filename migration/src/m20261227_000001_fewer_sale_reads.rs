use sea_orm_migration::prelude::*;

/// Two things that keep reads of `sale_history` rare and short. It is over
/// 200 GB with its indexes, so nearly every read of it goes to the disk.
///
/// `sales_fingerprint` identifies the sales of the last snapshot stored for a
/// board. The market sweep can then skip a board with the same sales without
/// looking them up (see `UltrosDb::update_snapshot_sales`). The entity leaves it
/// out, so a build that does not know the column still reads the table.
///
/// Item pages ask the index of `sale_history` when an item's newest sales were,
/// which only works without the table where a vacuum has marked the page. Sales
/// are only ever added, and by default a vacuum waits until a fifth of the table
/// is new: 400 million sales, over a year. The newest sales are the ones people
/// look at, so vacuum after every 500,000, about twice a day. That reads only
/// the pages filled since the last time.
#[derive(DeriveMigrationName)]
pub struct Migration;

const UP: &str = "
    ALTER TABLE listing_last_updated ADD COLUMN IF NOT EXISTS sales_fingerprint BIGINT;
    ALTER TABLE sale_history SET (
        autovacuum_vacuum_insert_scale_factor = 0,
        autovacuum_vacuum_insert_threshold = 500000
    );";

const DOWN: &str = "
    ALTER TABLE sale_history RESET (
        autovacuum_vacuum_insert_scale_factor,
        autovacuum_vacuum_insert_threshold
    );
    ALTER TABLE listing_last_updated DROP COLUMN IF EXISTS sales_fingerprint;";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(UP).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(DOWN).await?;
        Ok(())
    }
}
