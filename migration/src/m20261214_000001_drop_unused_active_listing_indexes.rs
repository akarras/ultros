use crate::online_index::OnlineIndex;
use sea_orm_migration::prelude::*;

/// The old primary key included timestamp. Since 2023 the primary key alone
/// guarantees unique ids. WorldItemIndex covers item_id, but there is no
/// equivalent full world_id prefix for the world FK, so keep the world index.
#[derive(DeriveMigrationName)]
pub struct Migration;

const ITEM: OnlineIndex = OnlineIndex {
    name: "active_listing_item_id_index",
    table: "active_listing",
    column: "item_id",
    unique: false,
};
const ID: OnlineIndex = OnlineIndex {
    name: "active_listing_id_key",
    table: "active_listing",
    column: "id",
    unique: true,
};

// A constraint-backed index cannot be dropped concurrently. Rebind only the
// legacy FK that actually depends on it, preserving its name and definition.
// This single statement is atomic even though the concurrent DDL is separate.
// Unexpected dependencies cause DROP (RESTRICT) to abort the entire change.
const REBIND: &str = r#"DO $$
DECLARE
    duplicate oid;
    fk_name text;
    fk_definition text;
BEGIN
    PERFORM set_config('lock_timeout', '1s', true);
    LOCK TABLE active_listing IN ACCESS EXCLUSIVE MODE;
    SELECT conindid INTO duplicate FROM pg_constraint
      WHERE conrelid = 'active_listing'::regclass AND conname = 'active_listing_id_key'
        AND contype = 'u' AND pg_get_constraintdef(oid) = 'UNIQUE (id)';
    IF duplicate IS NULL THEN
        IF to_regclass('active_listing_id_key') IS NOT NULL THEN
            RAISE EXCEPTION 'unexpected active_listing_id_key definition';
        END IF;
        RETURN;
    END IF;
    IF NOT EXISTS (
        SELECT FROM pg_constraint c JOIN pg_index i ON i.indexrelid = c.conindid
        WHERE c.conrelid = 'active_listing'::regclass AND c.contype = 'p'
          AND pg_get_constraintdef(c.oid) = 'PRIMARY KEY (id)' AND i.indisvalid AND i.indimmediate
    ) THEN
        RAISE EXCEPTION 'expected active_listing primary key on id';
    END IF;
    SELECT conname, pg_get_constraintdef(oid) INTO fk_name, fk_definition
      FROM pg_constraint WHERE conrelid = to_regclass('materia_listing')
        AND contype = 'f' AND conindid = duplicate
        AND conkey = ARRAY[(SELECT attnum FROM pg_attribute
            WHERE attrelid = to_regclass('materia_listing') AND attname = 'active_listing_id')];
    IF fk_name IS NOT NULL THEN
        EXECUTE format('ALTER TABLE materia_listing DROP CONSTRAINT %I', fk_name);
    END IF;
    ALTER TABLE active_listing DROP CONSTRAINT active_listing_id_key RESTRICT;
    IF fk_name IS NOT NULL THEN
        EXECUTE format('ALTER TABLE materia_listing ADD CONSTRAINT %I %s', fk_name, fk_definition);
    END IF;
END $$"#;

const ATTACH_UNIQUE: &str = r#"DO $$
BEGIN
    PERFORM set_config('lock_timeout', '1s', true);
    IF NOT EXISTS (SELECT FROM pg_constraint WHERE conrelid = 'active_listing'::regclass
                   AND conname = 'active_listing_id_key' AND contype = 'u') THEN
        ALTER TABLE active_listing ADD CONSTRAINT active_listing_id_key
            UNIQUE USING INDEX active_listing_id_key;
    END IF;
END $$"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(false)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let conn = manager.get_connection();
        conn.execute_unprepared(
            r#"DO $$
        BEGIN
            IF NOT EXISTS (
                SELECT FROM pg_index WHERE indrelid = 'active_listing'::regclass
                AND indexrelid = to_regclass('"WorldItemIndex"')
                AND indisvalid AND indpred IS NULL
                AND pg_get_indexdef(indexrelid, 1, false) = 'item_id'
            ) THEN
                RAISE EXCEPTION 'missing valid WorldItemIndex with item_id prefix';
            END IF;
        END $$"#,
        )
        .await?;
        conn.execute_unprepared(REBIND).await?;
        ITEM.drop_index(manager).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Build both indexes online. The FK remains bound to the equivalent PK.
        ITEM.create(manager).await?;
        ID.create(manager).await?;
        manager
            .get_connection()
            .execute_unprepared(ATTACH_UNIQUE)
            .await?;
        Ok(())
    }
}
