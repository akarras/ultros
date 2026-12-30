use super::*;
use migration::{Migrator, MigratorTrait};
use sea_orm::{ConnectOptions, ConnectionTrait, Database, TransactionTrait};
use ultros_store::StoreConfig;
use universalis::{ItemId, SaleView, WorldId};

fn sale() -> NativeSaleRow {
    NativeSaleRow {
        id: 1,
        pg_id: i32::MIN,
        sold_date: Utc::now().naive_utc(),
        item_id: 42,
        hq: true,
        world_id: 40,
        quantity: 2,
        price_per_item: 100,
        buying_character_id: -3,
    }
}

#[test]
fn projection_preserves_signed_ids_and_rejects_lossy_values() {
    let row = sale();
    let rec = record(&row).unwrap();
    assert_eq!(rec.pg_id, i32::MIN);
    assert_eq!(rec.buying_character_id, -3);
    assert_eq!(rec.item_key, PackedItemKey::new(42, true));
    for invalid in [
        NativeSaleRow {
            item_id: -1,
            ..sale()
        },
        NativeSaleRow {
            world_id: -1,
            ..sale()
        },
        NativeSaleRow {
            quantity: 65536,
            ..sale()
        },
        NativeSaleRow {
            price_per_item: -1,
            ..sale()
        },
        NativeSaleRow {
            sold_date: chrono::DateTime::from_timestamp(-1, 0).unwrap().naive_utc(),
            ..sale()
        },
        NativeSaleRow {
            sold_date: chrono::DateTime::from_timestamp(i64::from(u32::MAX), 0)
                .unwrap()
                .naive_utc(),
            ..sale()
        },
    ] {
        assert!(record(&invalid).is_err());
    }
}

#[tokio::test]
#[ignore = "requires a disposable ULTROS_PLUGIN_TEST_DATABASE_URL"]
async fn native_sale_delivery_survives_restart_and_ack_failure() -> Result<()> {
    let url = std::env::var("ULTROS_PLUGIN_TEST_DATABASE_URL")?;
    let local = url
        .strip_prefix("postgres://ultros_plugin@127.0.0.1:")
        .and_then(|s| s.split_once("/ultros_plugin_"));
    ensure!(
        local.is_some_and(|(port, db)| port.parse::<u16>().is_ok()
            && !db.is_empty()
            && db.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')),
        "disposable loopback database required"
    );
    let schema = format!("native_sales_{}", Uuid::new_v4().simple());
    let admin = Database::connect(url.clone()).await?;
    admin
        .execute_unprepared(&format!("CREATE SCHEMA {schema}"))
        .await?;
    let mut options = ConnectOptions::new(url);
    options
        .max_connections(5)
        .set_schema_search_path(schema.clone());
    let conn = Database::connect(options).await?;
    Migrator::up(&conn, None).await?;
    let db = UltrosDb::from_connection(conn.clone());
    conn.execute_unprepared(
        "INSERT INTO region(id,name) VALUES(30001,'NativeRegion');
        INSERT INTO datacenter(id,name,region_id) VALUES(30001,'NativeDC',30001);
        INSERT INTO world(id,name,datacenter_id) VALUES(30001,'NativeWorld',30001);",
    )
    .await?;
    let view = SaleView {
        hq: true,
        price_per_unit: 100,
        quantity: 2,
        timestamp: Utc::now().into(),
        on_mannequin: false,
        world_name: None,
        world_id: None,
        buyer_name: "NativeTest".into(),
        total: 200,
    };
    db.update_sales(vec![view.clone()], ItemId(41), WorldId(30001))
        .await?;
    assert!(db.native_sale_batch().await?.is_empty());
    let dir = tempfile::tempdir()?;
    let open = || UltrosStore::open(StoreConfig::new(dir.path()));
    let store = open()?;
    prepare(&db, store.clone()).await?;
    let wrong_dir = tempfile::tempdir()?;
    assert!(
        prepare(&db, UltrosStore::open(StoreConfig::new(wrong_dir.path()))?)
            .await
            .is_err()
    );
    let inserted = db
        .update_sales(vec![view], ItemId(42), WorldId(30001))
        .await?;
    let buyer = inserted[0].0.buying_character_id;
    let insert = |id: i32, qty: i32| {
        format!(
        "INSERT INTO sale_history (id,quantity,price_per_item,buying_character_id,hq,sold_item_id,sold_date,world_id)
         VALUES ({id},{qty},101,{buyer},true,42,now() AT TIME ZONE 'UTC',30001)")
    };
    let rollback = conn.begin().await?;
    rollback.execute_unprepared(&insert(-3, 9)).await?;
    rollback.rollback().await?;
    // Install the fault before the concurrent writer takes a row-exclusive lock.
    conn.execute_unprepared("CREATE TABLE ack_fault (enabled boolean);
        INSERT INTO ack_fault VALUES (true);
        CREATE FUNCTION reject_ack() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN
            IF EXISTS (SELECT FROM ack_fault WHERE enabled) THEN
                RAISE EXCEPTION 'injected ack failure';
            END IF;
            RETURN NULL;
        END $$;
        CREATE TRIGGER reject_ack BEFORE DELETE ON native_sale_outbox FOR EACH STATEMENT EXECUTE FUNCTION reject_ack()").await?;
    let late = conn.begin().await?;
    late.execute_unprepared(&insert(i32::MIN, 1)).await?;
    conn.execute_unprepared(&format!("{}; {}", insert(-1, 65536), insert(-2, 3)))
        .await?;
    // The lower outbox ID is still uncommitted. One bad row cannot block the good ones.
    let mut delivery = Delivery::new(db.clone(), store.clone());
    delivery.step().await?;
    assert_eq!(delivery.awaiting_ack.len(), 2);
    assert_eq!(db.native_sale_backlog().await?.quarantined_rows, 1);
    assert_eq!(store.market_pulse(&[30001], now_seconds()).sales_today, 2);
    assert!(delivery.step().await.is_err());
    assert!(delivery.step().await.is_err());
    assert_eq!(store.recover_live_sales()?.len(), 2);
    conn.execute_unprepared("UPDATE ack_fault SET enabled = false")
        .await?;
    drop(delivery);
    drop(store);
    // Death after fsync, before ACK. A restart acknowledges only matching records.
    let store = open()?;
    conn.execute_unprepared("UPDATE native_sale_outbox SET quantity = 8 WHERE pg_id = -2")
        .await?;
    assert!(prepare(&db, store.clone()).await.is_err());
    assert_eq!(db.native_sale_batch().await?.len(), 2);
    conn.execute_unprepared("UPDATE native_sale_outbox SET quantity = 3 WHERE pg_id = -2")
        .await?;
    prepare(&db, store.clone()).await?;
    assert!(db.native_sale_batch().await?.is_empty());
    assert_eq!(store.market_pulse(&[30001], now_seconds()).sales_today, 2);
    late.commit().await?;
    let mut delivery = Delivery::new(db.clone(), store.clone());
    delivery.step().await?;
    assert_eq!(store.recover_live_sales()?[0].pg_id, i32::MIN);
    // Simulate a successful DELETE with a lost response.
    assert_eq!(db.ack_native_sales(&delivery.awaiting_ack).await?, 1);
    delivery.step().await?;
    assert!(delivery.awaiting_ack.is_empty());
    assert_eq!(db.fetch_sale_outbox_batch(10).await?.len(), 2);
    drop(delivery);
    drop(store);
    // Death after ACK, before compaction. Pending sales accumulated while offline.
    conn.execute_unprepared(&insert(-4, 4)).await?;
    let store = open()?;
    prepare(&db, store.clone()).await?;
    let token = CancellationToken::new();
    let worker = tokio::spawn(run(db.clone(), store.clone(), token.clone()));
    tokio::time::timeout(Duration::from_secs(10), async {
        while !db.native_sale_batch().await.unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    token.cancel();
    worker.await?;
    assert_eq!(store.market_pulse(&[30001], now_seconds()).sales_today, 4);
    let files = store.all_sales_parquet_files()?;
    assert_eq!(
        store
            .raw_sales(&files, 42, None, &[30001], 0, u32::MAX, 0)?
            .len(),
        4
    );
    assert_eq!(db.native_sale_backlog().await?.approx_pending_rows, 0);
    // One statement can create several delivery batches. Stop while the first
    // is unacknowledged, then finish draining and compact after recovery.
    conn.execute_unprepared(&format!(
        "INSERT INTO sale_history (id,quantity,price_per_item,buying_character_id,hq,sold_item_id,sold_date,world_id)
         SELECT -100 - i,1,102,{buyer},false,43,now() AT TIME ZONE 'UTC',30001 FROM generate_series(1, 2001) i"
    )).await?;
    let mut delivery = Delivery::new(db.clone(), store.clone());
    delivery.step().await?;
    assert_eq!(delivery.awaiting_ack.len(), 1000);
    drop(delivery);
    drop(store);
    let store = open()?;
    prepare(&db, store.clone()).await?;
    let mut delivery = Delivery::new(db.clone(), store.clone());
    delivery.quarantined = false;
    // A full batch may have left rows behind. The partial one after it did not.
    for ready in [false, false, true, true] {
        delivery.step().await?;
        // Coverage begins with the next full second. Only freshness matters here.
        let fresh = store.sales_ready(i64::MAX, i64::from(now_seconds()));
        assert_eq!(fresh, ready);
    }
    assert!(db.native_sale_batch().await?.is_empty());
    delivery.last_flush -= FLUSH_INTERVAL;
    delivery.step().await?;
    assert!(store.recover_live_sales()?.is_empty());
    assert_eq!(
        store.market_pulse(&[30001], now_seconds()).sales_today,
        2005
    );
    assert_eq!(
        store
            .raw_sales(
                ultros_store::SaleFiles::Live,
                43,
                None,
                &[30001],
                0,
                u32::MAX,
                0
            )?
            .len(),
        2001
    );
    let migration = Migrator::migrations()
        .into_iter()
        .find(|m| m.name() == "m20261214_000003_native_sale_outbox")
        .unwrap();
    let manager = migration::SchemaManager::new(&conn);
    let events = Migrator::migrations()
        .into_iter()
        .find(|m| m.name() == "m20261214_000004_native_market_outbox")
        .unwrap();
    assert!(events.down(&manager).await.is_err());
    assert!(migration.down(&manager).await.is_err());
    conn.execute_unprepared("DELETE FROM native_sale_subscription")
        .await?;
    events.down(&manager).await?;
    assert!(
        migration.down(&manager).await.is_err(),
        "quarantine must block rollback"
    );
    conn.execute_unprepared("DELETE FROM native_sale_outbox")
        .await?;
    migration.down(&manager).await?;
    migration.up(&manager).await?;
    events.up(&manager).await?;
    admin
        .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await?;
    Ok(())
}
