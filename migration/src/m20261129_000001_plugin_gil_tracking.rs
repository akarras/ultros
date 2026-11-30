use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "ALTER TABLE plugin_character
                    ADD COLUMN gil_enabled BOOLEAN NOT NULL DEFAULT true,
                    ADD COLUMN gil_epoch BIGINT NOT NULL DEFAULT 0,
                    ADD COLUMN pocket_gil BIGINT NOT NULL DEFAULT 0 CHECK (pocket_gil >= 0),
                    ADD COLUMN retainer_gil BIGINT NOT NULL DEFAULT 0 CHECK (retainer_gil >= 0),
                    ADD COLUMN gil_observed_at TIMESTAMPTZ;

                CREATE TABLE plugin_gil_retainer (
                    id BIGSERIAL PRIMARY KEY,
                    owner BIGINT NOT NULL,
                    character_id BIGINT NOT NULL,
                    fingerprint BYTEA NOT NULL,
                    name TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 64),
                    gil BIGINT NOT NULL CHECK (gil >= 0),
                    observed_at TIMESTAMPTZ NOT NULL,
                    UNIQUE (owner, character_id, fingerprint),
                    FOREIGN KEY (owner, character_id) REFERENCES plugin_character(owner, id) ON DELETE CASCADE
                );
                CREATE INDEX plugin_gil_retainer_char ON plugin_gil_retainer(owner, character_id);

                CREATE TABLE plugin_gil_snapshot (
                    id BIGSERIAL PRIMARY KEY,
                    owner BIGINT NOT NULL,
                    character_id BIGINT NOT NULL,
                    client_id TEXT NOT NULL,
                    pocket_gil BIGINT NOT NULL CHECK (pocket_gil >= 0),
                    retainer_gil BIGINT NOT NULL CHECK (retainer_gil >= 0),
                    observed_at TIMESTAMPTZ NOT NULL,
                    received_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                    UNIQUE (owner, character_id, client_id),
                    FOREIGN KEY (owner, character_id) REFERENCES plugin_character(owner, id) ON DELETE CASCADE
                );
                CREATE INDEX plugin_gil_snapshot_owner_time ON plugin_gil_snapshot(owner, observed_at DESC);
                CREATE INDEX plugin_gil_snapshot_char_time ON plugin_gil_snapshot(owner, character_id, observed_at DESC);

                CREATE TABLE plugin_gil_event (
                    id BIGSERIAL PRIMARY KEY,
                    owner BIGINT NOT NULL,
                    character_id BIGINT NOT NULL,
                    client_id TEXT NOT NULL,
                    category TEXT NOT NULL,
                    pocket_delta BIGINT NOT NULL,
                    retainer_delta BIGINT NOT NULL,
                    net_delta BIGINT NOT NULL,
                    retainer_name TEXT,
                    item_id INTEGER,
                    hq BOOLEAN,
                    quantity INTEGER,
                    observed_at TIMESTAMPTZ NOT NULL,
                    received_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                    UNIQUE (owner, character_id, client_id),
                    FOREIGN KEY (owner, character_id) REFERENCES plugin_character(owner, id) ON DELETE CASCADE
                );
                CREATE INDEX plugin_gil_event_owner_time ON plugin_gil_event(owner, observed_at DESC);
                CREATE INDEX plugin_gil_event_char_time ON plugin_gil_event(owner, character_id, observed_at DESC);
                CREATE INDEX plugin_gil_event_cat ON plugin_gil_event(owner, category, observed_at DESC);

                CREATE TABLE plugin_gil_daily_balance (
                    owner BIGINT NOT NULL,
                    character_id BIGINT NOT NULL,
                    day DATE NOT NULL,
                    pocket_gil BIGINT NOT NULL CHECK (pocket_gil >= 0),
                    retainer_gil BIGINT NOT NULL CHECK (retainer_gil >= 0),
                    last_observed_at TIMESTAMPTZ NOT NULL,
                    PRIMARY KEY (owner, character_id, day),
                    FOREIGN KEY (owner, character_id) REFERENCES plugin_character(owner, id) ON DELETE CASCADE
                );
                CREATE INDEX plugin_gil_daily_balance_owner_day ON plugin_gil_daily_balance(owner, day);

                CREATE TABLE plugin_gil_daily_category (
                    owner BIGINT NOT NULL,
                    character_id BIGINT NOT NULL,
                    day DATE NOT NULL,
                    category TEXT NOT NULL,
                    earned BIGINT NOT NULL DEFAULT 0,
                    spent BIGINT NOT NULL DEFAULT 0,
                    net BIGINT NOT NULL DEFAULT 0,
                    event_count BIGINT NOT NULL DEFAULT 0,
                    PRIMARY KEY (owner, character_id, day, category),
                    FOREIGN KEY (owner, character_id) REFERENCES plugin_character(owner, id) ON DELETE CASCADE
                );
                CREATE INDEX plugin_gil_daily_category_owner_day ON plugin_gil_daily_category(owner, day);",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "DROP TABLE IF EXISTS plugin_gil_daily_category;
                 DROP TABLE IF EXISTS plugin_gil_daily_balance;
                 DROP TABLE IF EXISTS plugin_gil_event;
                 DROP TABLE IF EXISTS plugin_gil_snapshot;
                 DROP TABLE IF EXISTS plugin_gil_retainer;
                 ALTER TABLE plugin_character
                    DROP COLUMN IF EXISTS gil_observed_at,
                    DROP COLUMN IF EXISTS retainer_gil,
                    DROP COLUMN IF EXISTS pocket_gil,
                    DROP COLUMN IF EXISTS gil_epoch,
                    DROP COLUMN IF EXISTS gil_enabled;",
            )
            .await?;
        Ok(())
    }
}
