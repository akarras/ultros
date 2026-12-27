use crate::{
    m20261214_000001_drop_unused_active_listing_indexes::Migration as Listings,
    m20261214_000002_notification_event_id_indexes::Migration as Deliveries,
    m20261226_000001_drop_listing_last_updated_time_index::Migration as Markers,
};
use sea_orm_migration::{
    prelude::*,
    sea_orm::{ConnectOptions, Database, DbBackend, Statement, TransactionTrait},
};

#[test]
fn concurrent_index_operations_are_outside_transactions() {
    assert_eq!(Listings.use_transaction(), Some(false));
    assert_eq!(Deliveries.use_transaction(), Some(false));
    assert_eq!(Markers.use_transaction(), Some(false));
}

#[tokio::test]
#[ignore = "requires PostgreSQL via MIGRATION_TEST_DATABASE_URL"]
async fn listing_and_delivery_indexes_upgrade_retry_and_rollback() -> Result<(), DbErr> {
    let url = std::env::var("MIGRATION_TEST_DATABASE_URL").unwrap();
    let mut opts = ConnectOptions::new(url.clone());
    opts.max_connections(1).min_connections(1);
    let db = Database::connect(opts).await?;
    let manager = SchemaManager::new(&db);
    let schema = format!("listing_index_test_{}", std::process::id());
    // CONCURRENTLY cannot run inside a test transaction or against temporary
    // tables. Exclude public from the search path on this dedicated session.
    db.execute_unprepared(&format!(
        r#"
        CREATE SCHEMA {schema};
        SET search_path TO {schema};
        CREATE TABLE active_listing (id bigint UNIQUE, item_id int, world_id int);
        CREATE TABLE materia_listing (active_listing_id bigint UNIQUE
           REFERENCES active_listing (id) ON UPDATE CASCADE ON DELETE CASCADE);
        CREATE TABLE other_reference (a bigint REFERENCES active_listing(id));
        ALTER TABLE active_listing ADD PRIMARY KEY (id);
        CREATE INDEX "WorldItemIndex" ON active_listing (item_id, world_id);
        CREATE INDEX active_listing_item_id_index ON active_listing (item_id);
        CREATE INDEX idx_active_listing_world ON active_listing (world_id);
        INSERT INTO active_listing VALUES (3000000000, 1, 2);
        INSERT INTO materia_listing VALUES (3000000000);
        CREATE TABLE notification_outbox (id int, event_id bigint);
        CREATE TABLE plugin_delivery (id int, event_id bigint);
    "#
    ))
    .await?;

    let check = async |predicate: &str| {
        let row = db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                format!("SELECT ({predicate}) IS TRUE AS ok"),
            ))
            .await?
            .unwrap();
        assert!(row.try_get::<bool>("", "ok")?, "{predicate}");
        Ok::<_, DbErr>(())
    };
    // An unknown dependency must abort the whole FK change.
    assert!(Listings.up(&manager).await.is_err());
    check("EXISTS (SELECT FROM pg_constraint WHERE conrelid='materia_listing'::regclass AND conindid='active_listing_id_key'::regclass)").await?;
    db.execute_unprepared("DROP TABLE other_reference").await?;
    let blocker = Database::connect(url).await?;
    let tx = blocker.begin().await?;
    tx.execute_unprepared(&format!("SELECT * FROM {schema}.active_listing"))
        .await?;
    assert!(
        Listings
            .up(&manager)
            .await
            .unwrap_err()
            .to_string()
            .contains("lock timeout")
    );
    tx.rollback().await?;

    Listings.up(&manager).await?;
    Listings.up(&manager).await?;
    check("to_regclass('active_listing_id_key') IS NULL AND to_regclass('active_listing_item_id_index') IS NULL AND to_regclass('idx_active_listing_world') IS NOT NULL").await?;
    check("EXISTS (SELECT FROM pg_constraint WHERE conrelid='materia_listing'::regclass AND conindid='active_listing_pkey'::regclass AND convalidated)").await?;
    db.execute_unprepared("UPDATE active_listing SET id = 3000000001")
        .await?;
    check("EXISTS (SELECT FROM materia_listing WHERE active_listing_id=3000000001)").await?;

    // Cancel a real concurrent build while it waits on a writer. Verify
    // recovery from its invalid index as well as from a partially applied pair.
    let tx = blocker.begin().await?;
    tx.execute_unprepared(&format!(
        "INSERT INTO {schema}.notification_outbox VALUES (1, 1)"
    ))
    .await?;
    db.execute_unprepared("SET statement_timeout = '500ms'")
        .await?;
    assert!(Deliveries.up(&manager).await.is_err());
    db.execute_unprepared("RESET statement_timeout").await?;
    tx.rollback().await?;
    check("EXISTS (SELECT FROM pg_index WHERE indexrelid='idx_notification_outbox_event_id'::regclass AND NOT indisvalid)").await?;
    Deliveries.up(&manager).await?;
    db.execute_unprepared("DROP INDEX idx_plugin_delivery_event_id")
        .await?;
    Deliveries.up(&manager).await?;
    check("(SELECT count(*) FROM pg_index WHERE indexrelid IN ('idx_notification_outbox_event_id'::regclass, 'idx_plugin_delivery_event_id'::regclass) AND indisvalid AND indisready) = 2").await?;

    for _ in 0..2 {
        Deliveries.down(&manager).await?;
        Listings.down(&manager).await?;
    }
    check("to_regclass('idx_notification_outbox_event_id') IS NULL AND to_regclass('idx_plugin_delivery_event_id') IS NULL").await?;
    check("to_regclass('active_listing_item_id_index') IS NOT NULL AND EXISTS (SELECT FROM pg_constraint WHERE conrelid='active_listing'::regclass AND conname='active_listing_id_key' AND contype='u')").await?;
    db.execute_unprepared("DELETE FROM active_listing").await?;
    check("NOT EXISTS (SELECT FROM materia_listing)").await?;
    Listings.up(&manager).await?;
    Deliveries.up(&manager).await?;
    db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires PostgreSQL via MIGRATION_TEST_DATABASE_URL"]
async fn marker_time_index_drops_retries_and_rolls_back() -> Result<(), DbErr> {
    let mut opts = ConnectOptions::new(std::env::var("MIGRATION_TEST_DATABASE_URL").unwrap());
    opts.max_connections(1).min_connections(1);
    let db = Database::connect(opts).await?;
    let manager = SchemaManager::new(&db);
    let schema = format!("marker_index_test_{}", std::process::id());
    db.execute_unprepared(&format!(
        "CREATE SCHEMA {schema};
         SET search_path TO {schema};
         CREATE TABLE listing_last_updated (item_id int, world_id int, date_time timestamp,
             PRIMARY KEY (item_id, world_id));
         CREATE INDEX listing_last_updated_world_id_date_time_idx
             ON listing_last_updated (world_id, date_time DESC);
         INSERT INTO listing_last_updated VALUES (1, 1, now());"
    ))
    .await?;
    let state = async || {
        let row = db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT to_regclass('listing_last_updated_world_id_date_time_idx') IS NOT NULL AS indexed,
                        reloptions IS NOT NULL AS roomy
                 FROM pg_class WHERE oid = 'listing_last_updated'::regclass",
            ))
            .await?
            .unwrap();
        Ok::<_, DbErr>((
            row.try_get::<bool>("", "indexed")?,
            row.try_get::<bool>("", "roomy")?,
        ))
    };
    for _ in 0..2 {
        Markers.up(&manager).await?;
        assert_eq!(state().await?, (false, true));
    }
    for _ in 0..2 {
        Markers.down(&manager).await?;
        assert_eq!(state().await?, (true, false));
    }
    db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await?;
    Ok(())
}
