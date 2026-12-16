//! Shared release controls. The empty document cannot schedule a launch.
//! There are no references to accounts, characters, worlds, URLs or listings.
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "CREATE TABLE topcoat_control (
                singleton BOOLEAN PRIMARY KEY DEFAULT true CHECK (singleton),
                revision BIGINT NOT NULL DEFAULT 0,
                rules JSONB NOT NULL DEFAULT '[]' CHECK (jsonb_typeof(rules) = 'array'),
                changed_at TIMESTAMPTZ NOT NULL DEFAULT now()
            );
            INSERT INTO topcoat_control DEFAULT VALUES;

            CREATE TABLE topcoat_hourly (
                hour TIMESTAMPTZ NOT NULL,
                tool TEXT NOT NULL,
                source TEXT NOT NULL,
                outcome TEXT NOT NULL,
                events BIGINT NOT NULL,
                bytes BIGINT NOT NULL,
                elapsed_us BIGINT NOT NULL,
                PRIMARY KEY (hour, tool, source, outcome)
            );

            CREATE TABLE topcoat_exposure (
                id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
                study TEXT NOT NULL,
                subject BYTEA NOT NULL CHECK (octet_length(subject) = 32),
                arm TEXT NOT NULL CHECK (arm IN ('control','variant')),
                assigned_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                result TEXT CHECK (result IN ('price','empty','timeout','hidden')),
                elapsed_ms INTEGER CHECK (elapsed_ms BETWEEN 0 AND 60000),
                delivery TEXT,
                delivery_us BIGINT,
                UNIQUE (study, subject)
            );
            CREATE INDEX topcoat_exposure_expiry ON topcoat_exposure(assigned_at)",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(
            "DROP TABLE topcoat_exposure; DROP TABLE topcoat_hourly; DROP TABLE topcoat_control"
        ).await?;
        Ok(())
    }
}
