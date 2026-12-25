use sea_orm_migration::prelude::*;

/// An empty table means that `sale_history` holds every sale. A row says that
/// old sales may be gone, and it has to exist before the first one goes.
#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "CREATE TABLE sale_retention (
                     singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
                     complete_since timestamp NOT NULL,
                     after_item integer,
                     pass_started_at timestamptz NOT NULL DEFAULT now()
                 );
                 COMMENT ON COLUMN sale_retention.complete_since IS
                     'Every sale since then is here (UTC). Older ones only where a board has few newer ones.';
                 COMMENT ON COLUMN sale_retention.after_item IS
                     'The current pass has trimmed items up to this one. NULL between passes.';",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Without the row, a sale that was removed looks new when it is sent again.
        manager
            .get_connection()
            .execute_unprepared(
                "LOCK TABLE sale_retention IN ACCESS EXCLUSIVE MODE;
                 DO $$ BEGIN
                     IF EXISTS (SELECT FROM sale_retention) THEN
                         RAISE EXCEPTION 'Load the full sale history before removing sale retention';
                     END IF;
                 END $$;
                 DROP TABLE sale_retention;",
            )
            .await?;
        Ok(())
    }
}
