use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

/// `parent_id` and `seen_at` tell a lost refresh response apart from a stolen
/// token. `previous_device` keeps an alert destination when a client reconnects.
/// It is not a foreign key: revoked grants are deleted after a week.
#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "ALTER TABLE plugin_token ADD COLUMN parent_id TEXT, ADD COLUMN seen_at TIMESTAMPTZ;
                 CREATE INDEX plugin_token_parent ON plugin_token(parent_id) WHERE parent_id IS NOT NULL;
                 ALTER TABLE plugin_pairing ADD COLUMN previous_device TEXT;",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "ALTER TABLE plugin_pairing DROP COLUMN previous_device;
                 ALTER TABLE plugin_token DROP COLUMN seen_at, DROP COLUMN parent_id;",
            )
            .await?;
        Ok(())
    }
}
