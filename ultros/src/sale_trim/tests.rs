use super::*;
use anyhow::ensure;
use chrono::{Duration as Days, NaiveDateTime, Utc};
use migration::{Migrator, MigratorTrait};
use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseConnection, FromQueryResult};
use std::process::{Command, Stdio};
use ultros_api_types::market_event::MarketEvent;
use ultros_store::{StoreConfig, archive::postgres, backup};
use universalis::{ItemId, SaleView, WorldId};
use uuid::Uuid;

const A: i32 = 30001;
const B: i32 = 30002;

struct Fixture {
    url: String,
    admin: DatabaseConnection,
}

impl Fixture {
    async fn new() -> Result<Self> {
        let url = std::env::var("ULTROS_PLUGIN_TEST_DATABASE_URL")?;
        ensure!(
            url.strip_prefix("postgres://ultros_plugin@127.0.0.1:")
                .and_then(|s| s.split_once("/ultros_plugin_"))
                .is_some_and(|(port, db)| port.parse::<u16>().is_ok()
                    && !db.is_empty()
                    && db.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')),
            "disposable loopback database required"
        );
        let admin = Database::connect(url.clone()).await?;
        Ok(Self { url, admin })
    }

    /// An empty site in a schema of its own.
    async fn site(&self) -> Result<(String, DatabaseConnection)> {
        let schema = format!("sale_trim_{}", Uuid::new_v4().simple());
        self.admin
            .execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await?;
        let mut options = ConnectOptions::new(self.url.clone());
        options
            .max_connections(5)
            .set_schema_search_path(schema.clone());
        let conn = Database::connect(options).await?;
        Migrator::up(&conn, None).await?;
        conn.execute_unprepared(
            "INSERT INTO region(id,name) VALUES(30001,'TrimRegion');
             INSERT INTO datacenter(id,name,region_id) VALUES(30001,'TrimDC',30001);
             INSERT INTO world(id,name,datacenter_id) VALUES
                 (30001,'TrimWorldA',30001), (30002,'TrimWorldB',30001);
             INSERT INTO unknown_final_fantasy_character(id,name) VALUES (77,'TrimBuyer');",
        )
        .await?;
        Ok((schema, conn))
    }

    fn psql(&self, schema: &str, script: &[u8]) -> Result<Vec<u8>> {
        use std::io::Write;
        let mut child =
            Command::new(std::env::var_os("ULTROS_PSQL").unwrap_or_else(|| "psql".into()))
                .args(["-Xq", "--no-password", &self.url])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?;
        let mut stdin = child.stdin.take().unwrap();
        let mut input = format!("SET search_path TO {schema};\n").into_bytes();
        input.extend_from_slice(script);
        let feed = std::thread::spawn(move || stdin.write_all(&input));
        let out = child.wait_with_output()?;
        // psql stops reading at the first error, which is the one to report.
        let fed = feed.join().unwrap();
        ensure!(
            out.status.success(),
            "psql failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        fed?;
        Ok(out.stdout)
    }
}

/// `count` sales a second apart from `first`, alternating between qualities.
fn insert(first_id: i32, count: i32, item: i32, world: i32, first: NaiveDateTime) -> String {
    format!(
        "INSERT INTO sale_history
             (id,quantity,price_per_item,buying_character_id,hq,sold_item_id,sold_date,world_id)
         SELECT {first_id}+n, 1+n%3, 100+n, 77, n%2=0, {item},
                TIMESTAMP '{first}' + n * INTERVAL '1 second', {world}
         FROM generate_series(0, {count}-1) n;"
    )
}

#[derive(Debug, PartialEq, FromQueryResult)]
struct Row {
    id: i32,
    quantity: i32,
    price_per_item: i32,
    buying_character_id: i32,
    hq: bool,
    sold_item_id: i32,
    sold_date: NaiveDateTime,
    world_id: i32,
}

async fn rows(conn: &DatabaseConnection) -> Result<Vec<Row>> {
    Ok(Row::find_by_statement(sea_orm::Statement::from_string(
        sea_orm::DbBackend::Postgres,
        "SELECT * FROM sale_history ORDER BY id",
    ))
    .all(conn)
    .await?)
}

fn ids(rows: &[Row]) -> Vec<i32> {
    rows.iter().map(|row| row.id).collect()
}

async fn deliver(db: &UltrosDb, store: &Arc<UltrosStore>) -> Result<()> {
    let token = CancellationToken::new();
    let worker = tokio::spawn(crate::native_sales::run(
        db.clone(),
        store.clone(),
        token.clone(),
    ));
    let done = tokio::time::timeout(Duration::from_secs(60), async {
        while db.native_sale_backlog().await?.approx_pending_rows > 0 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await;
    token.cancel();
    worker.await?;
    done?
}

#[tokio::test]
#[ignore = "requires psql and a disposable ULTROS_PLUGIN_TEST_DATABASE_URL"]
async fn old_sales_leave_postgres_without_changing_a_page_or_coming_back() -> Result<()> {
    let fixture = Fixture::new().await?;
    let (schema, conn) = fixture.site().await?;
    let db = UltrosDb::from_connection(conn.clone());
    let dir = tempfile::tempdir()?;
    let open = || UltrosStore::open(StoreConfig::new(dir.path()));
    let store = open()?;
    crate::native_sales::prepare(&db, store.clone()).await?;

    let now = chrono::DateTime::from_timestamp(Utc::now().timestamp(), 0)
        .unwrap()
        .naive_utc();
    let long_ago = now - Days::days(400);
    let last_week = now - Days::days(7);
    // A quiet board. Sale 101 is the 201st newest, and two more share the
    // second of sale 102, the 200th.
    conn.execute_unprepared(&insert(2, 300, 5, A, long_ago))
        .await?;
    conn.execute_unprepared(&insert(901, 1, 5, A, long_ago + Days::seconds(100)))
        .await?;
    conn.execute_unprepared(&insert(902, 1, 5, A, long_ago + Days::seconds(100)))
        .await?;
    // The same item sells rarely on the other world.
    conn.execute_unprepared(&insert(1_001, 10, 5, B, long_ago))
        .await?;
    // A busy board, with some old sales too.
    conn.execute_unprepared(&insert(2_001, 250, 7, A, last_week))
        .await?;
    conn.execute_unprepared(&insert(3_001, 40, 7, A, long_ago))
        .await?;
    deliver(&db, &store).await?;
    store.flush_live_sales()?;
    drop(store);

    // Certify the store against PostgreSQL, as an operator would.
    let year = |at: NaiveDateTime| at.format("%Y").to_string().parse::<i32>().unwrap();
    let export = postgres::history_sql(year(long_ago), year(now))?;
    let export = fixture.psql(&schema, export.as_bytes())?;
    postgres::certify_history(dir.path(), &export[..], |year, result| {
        result.unwrap_or_else(|e| panic!("{year}: {e}"));
    })?;

    let store = open()?;
    crate::native_sales::prepare(&db, store.clone()).await?;
    let page = async |limit| {
        db.get_sale_history_from_multiple_worlds([A, B].into_iter(), 5, limit)
            .await
            .map(|sales| {
                let mut at: Vec<_> = sales.iter().map(|s| s.0.sold_date).collect();
                at.sort_unstable();
                at
            })
    };
    let before = page(200).await?;
    let all = rows(&conn).await?;
    assert_eq!(all.len(), 602);

    pass(&db, &store, 90).await?;
    let refused = postgres::history_sql(year(long_ago), year(now))?;
    assert!(fixture.psql(&schema, refused.as_bytes()).is_err());
    let refused = postgres::snapshot_sql(year(now), false)?;
    assert!(fixture.psql(&schema, refused.as_bytes()).is_err());
    let kept = rows(&conn).await?;
    let expected: Vec<i32> = (102..=301)
        .chain([901, 902])
        .chain(1_001..=1_010)
        .chain(2_001..=2_250)
        .collect();
    assert_eq!(ids(&kept), expected);
    assert_eq!(page(200).await?, before);
    // Beyond that the quiet world would be over-represented.
    assert_eq!(page(1_000).await?.len(), 200);
    let busy = db
        .get_compact_sale_history([A, B].into_iter(), 7, 1_000)
        .await?;
    assert_eq!(busy.len(), 250);
    assert!(db.begin_sale_trim(90).await?.is_none(), "the pass is over");

    // Universalis repeats sales. Only the board with all of its history can
    // tell that one is new.
    let view = |second: i64, price: i32| SaleView {
        hq: false,
        price_per_unit: price,
        quantity: 1,
        timestamp: (long_ago + Days::seconds(second)).and_utc().into(),
        on_mannequin: false,
        world_name: None,
        world_id: None,
        buyer_name: "TrimBuyer".into(),
        total: price,
    };
    let removed = &all[3];
    assert_eq!((removed.id, removed.hq, removed.quantity), (5, false, 1));
    let repeat = view(3, removed.price_per_item);
    let sell = async |world, sale: &SaleView| {
        db.update_sales(vec![sale.clone()], ItemId(5), WorldId(world))
            .await
            .map(|sales| sales.len())
    };
    assert_eq!(sell(A, &repeat).await?, 0);
    let late = view(5_000, 9);
    assert_eq!(sell(A, &late).await?, 1, "newer than the oldest one kept");
    assert_eq!(sell(A, &late).await?, 0);
    let first = view(-5_000, 8);
    assert_eq!(sell(B, &first).await?, 1, "this board never lost a sale");
    assert_eq!(sell(B, &first).await?, 0);
    conn.execute_unprepared("DELETE FROM sale_history WHERE price_per_item IN (8, 9)")
        .await?;
    conn.execute_unprepared("DELETE FROM native_sale_outbox")
        .await?;
    drop(store);

    // A new server filled from the store has exactly the same table.
    let (target, copy) = fixture.site().await?;
    conn.execute_unprepared(&format!(
        "INSERT INTO {target}.sale_retention (complete_since) VALUES (now())"
    ))
    .await?;
    let since = u32::try_from((now - Days::days(90)).and_utc().timestamp())?;
    let mut script = Vec::new();
    assert_eq!(
        postgres::new_server_sql(dir.path(), since, &mut script)?,
        kept.len() as u64
    );
    assert!(fixture.psql(&target, &script).is_err(), "already trimmed");
    copy.execute_unprepared(
        "DELETE FROM sale_retention;
         INSERT INTO native_sale_subscription (store_id) VALUES ('another');
         INSERT INTO native_sale_outbox
             (pg_id,sold_date,item_id,hq,world_id,price_per_item,quantity,buying_character_id)
         VALUES (5000,now() AT TIME ZONE 'UTC',5,true,30002,1,1,77);
         INSERT INTO clickhouse_sale_outbox
             (pg_id,sold_date,item_id,hq,world_id,price_per_item,quantity,buying_character_id)
         VALUES (5000,now() AT TIME ZONE 'UTC',5,true,30002,1,1,77);",
    )
    .await?;
    assert!(fixture.psql(&target, &script).is_err(), "another store");
    let id = std::fs::read_to_string(dir.path().join("native-sale-store-id"))?;
    copy.execute_unprepared(&format!(
        "UPDATE native_sale_subscription SET store_id = '{}'",
        id.trim()
    ))
    .await?;
    fixture.psql(&target, &script)?;
    let mut filled = rows(&copy).await?;
    assert_eq!(filled.pop().map(|row| row.id), Some(5_000), "still queued");
    assert_eq!(filled, kept);
    let new_db = UltrosDb::from_connection(copy.clone());
    let subscription = new_db.analytics_subscription().await?;
    assert_eq!(subscription.map(|(_, clickhouse)| clickhouse), Some(false));
    assert!(!new_db.has_clickhouse_backlog().await?);
    assert_eq!(
        new_db.native_sale_batch().await?.len(),
        1,
        "filling the table must not queue its sales again"
    );
    assert_eq!(
        new_db
            .update_sales(vec![repeat], ItemId(5), WorldId(A))
            .await?
            .len(),
        0
    );
    assert!(fixture.psql(&target, &script).is_err(), "only once");

    // A row stays if the store does not have it, or not with these fields.
    conn.execute_unprepared(&format!(
        "ALTER TABLE sale_history DISABLE TRIGGER USER;
         {}
         ALTER TABLE sale_history ENABLE TRIGGER USER;
         UPDATE sale_retention SET pass_started_at = now() - INTERVAL '8 days';",
        insert(3_001, 40, 7, A, long_ago)
            + "UPDATE sale_history SET price_per_item = 1 WHERE id = 3002;"
            + &insert(4_001, 1, 7, A, long_ago)
    ))
    .await?;
    let store = open()?;
    pass(&db, &store, 90).await?;
    let left: Vec<i32> = ids(&rows(&conn).await?)
        .into_iter()
        .filter(|id| *id > 3_000)
        .collect();
    assert_eq!(left, [3_002, 4_001]);

    for schema in [schema, target] {
        fixture
            .admin
            .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await?;
    }
    Ok(())
}

/// Runs the worker's two deliveries until PostgreSQL has nothing left to send.
async fn work(db: &UltrosDb, store: &Arc<UltrosStore>) -> Result<()> {
    crate::native_sales::prepare(db, store.clone()).await?;
    let market = crate::native_market::Delivery::recover(db.clone(), store.clone()).await?;
    let token = CancellationToken::new();
    let market = tokio::spawn(market.run(token.clone()));
    let sales = deliver(db, store).await;
    let events = tokio::time::timeout(Duration::from_secs(60), async {
        while db.native_market_backlog().await?.approx_pending_rows > 0 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await;
    token.cancel();
    market.await?;
    sales.and(events?)
}

#[tokio::test]
#[ignore = "requires psql and a disposable ULTROS_PLUGIN_TEST_DATABASE_URL"]
async fn a_store_from_a_backup_catches_up_with_postgres() -> Result<()> {
    let fixture = Fixture::new().await?;
    let (schema, conn) = fixture.site().await?;
    let db = UltrosDb::from_connection(conn.clone());
    let dir = tempfile::tempdir()?;
    let [live, cold, restored] = ["live", "cold", "restored"].map(|name| dir.path().join(name));
    let open = |root: &std::path::Path| UltrosStore::open(StoreConfig::new(root));

    let now = chrono::DateTime::from_timestamp(Utc::now().timestamp(), 0)
        .unwrap()
        .naive_utc();
    let seconds = now.and_utc().timestamp();
    let long_ago = now - Days::days(400);
    let sell = async |count: i32, first: NaiveDateTime| {
        conn.execute_unprepared(&format!(
            "INSERT INTO sale_history
                 (quantity,price_per_item,buying_character_id,hq,sold_item_id,sold_date,world_id)
             SELECT 1+n%3, 100+n, 77, n%2=0, 5, TIMESTAMP '{first}' + n * INTERVAL '1 second', {A}
             FROM generate_series(0, {count}-1) n"
        ))
        .await
    };
    let observe = async |at: i64| {
        db.enqueue_native_floors(&[MarketEvent::Anchor { at, world: A }])
            .await
    };

    // The first hundred sales get the last numbers before they turn negative.
    conn.execute_unprepared("SELECT setval('sale_history_id_seq', 2147483547)")
        .await?;
    let store = open(&live)?;
    work(&db, &store).await?;
    sell(100, now - Days::days(7)).await?;
    observe(seconds - 1_000).await?;
    work(&db, &store).await?;
    drop(store);
    backup::backup(&live, &cold)?;

    let store = open(&live)?;
    sell(50, now - Days::days(6)).await?;
    sell(3, long_ago).await?;
    observe(seconds - 500).await?;
    work(&db, &store).await?;
    drop(store);

    // That store is lost. Its backup lacks 53 sales and one observation, and
    // more are waiting. It has one of those, but never got to say so.
    backup::restore(&cold, &restored)?;
    sell(5, now - Days::hours(1)).await?;
    observe(seconds - 1).await?;
    let store = open(&restored)?;
    assert!(work(&db, &store).await.is_err(), "it is behind");
    let waiting = db.native_sale_batch().await?;
    assert_eq!(waiting.len(), 5);
    store.append_sales(&[crate::native_sales::record(&waiting[0])?])?;
    drop(store);

    postgres::catch_up_sql(&restored, seconds - 1, std::io::sink())?;
    let mut script = Vec::new();
    let gap = postgres::catch_up_sql(&restored, seconds, &mut script)?;
    assert_eq!((gap.from, gap.to), (seconds - 1_000 - 3_600, seconds));
    for (harm, mend, reason) in [
        (
            "UPDATE native_sale_subscription SET store_id = 'x' || store_id",
            "UPDATE native_sale_subscription SET store_id = substr(store_id, 2)",
            "another store",
        ),
        (
            "UPDATE native_sale_subscription SET sales_acknowledged = sales_acknowledged - 100",
            "UPDATE native_sale_subscription SET sales_acknowledged = sales_acknowledged + 100",
            "ahead of this database",
        ),
        (
            "UPDATE native_sale_subscription SET sales_acknowledged = sales_acknowledged - 1",
            "UPDATE native_sale_subscription SET sales_acknowledged = sales_acknowledged + 1",
            "lacks 53 sales, but only 52",
        ),
    ] {
        conn.execute_unprepared(harm).await?;
        let refused = fixture.psql(&schema, &script).unwrap_err().to_string();
        assert!(refused.contains(reason), "{refused}");
        conn.execute_unprepared(mend).await?;
    }
    fixture.psql(&schema, &script)?;
    assert_eq!(db.native_sale_backlog().await?.quarantined_rows, 0);
    assert_eq!(db.native_sale_batch().await?.len(), 58);

    let store = open(&restored)?;
    work(&db, &store).await?;
    let snapshot = store.event_snapshot();
    assert_eq!(snapshot.delivered_rows(), 2, "one observation is lost");
    assert_eq!(snapshot.gaps.len(), 1);
    drop(store);

    // Row for row, as an operator would.
    let all = rows(&conn).await?;
    assert_eq!(all.len(), 158);
    assert!(all[0].id < 0 && all[157].id == i32::MAX);
    let year = |at: NaiveDateTime| at.format("%Y").to_string().parse::<i32>().unwrap();
    let export = postgres::history_sql(year(long_ago), year(now))?;
    let export = fixture.psql(&schema, export.as_bytes())?;
    postgres::certify_history(&restored, &export[..], |year, result| {
        result.unwrap_or_else(|e| panic!("{year}: {e}"));
    })?;

    fixture
        .admin
        .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await?;
    Ok(())
}
