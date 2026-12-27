use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(
            "ALTER TABLE plugin_gil_snapshot
                ADD COLUMN bell BOOLEAN NOT NULL DEFAULT false,
                ADD COLUMN sale_evidence JSONB;
             ALTER TABLE plugin_gil_event ADD COLUMN sale_lines JSONB;
             UPDATE plugin_gil_snapshot s SET bell=true
             FROM plugin_gil_retainer r
             WHERE r.owner=s.owner AND r.character_id=s.character_id
               AND r.observed_at=s.observed_at;
             CREATE INDEX plugin_gil_bell_time ON plugin_gil_snapshot(owner, character_id, observed_at)
                WHERE bell OR sale_evidence IS NOT NULL;",
        ).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "DROP INDEX plugin_gil_bell_time;
             ALTER TABLE plugin_gil_event DROP COLUMN sale_lines;
             ALTER TABLE plugin_gil_snapshot DROP COLUMN sale_evidence, DROP COLUMN bell;",
            )
            .await?;
        Ok(())
    }
}
