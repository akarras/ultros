//! A long window must fit the query memory cap however many parts hold it.
use ultros_clickhouse::{ClickHouseClient, listing_history};

const WORLD: i32 = 63;
const ITEMS: usize = 1000;
// Merging this many parts takes 745 MB with two threads; the cap is 512 MiB.
const PARTS: u64 = 200;
const ROWS_PER_PART: u64 = 100_000;

#[tokio::test]
async fn a_long_window_over_many_sale_parts_fits_the_memory_cap() {
    if std::env::var("ULTROS_CH_INTEGRATION").is_err() {
        return;
    }
    assert!(
        std::env::var("CLICKHOUSE_URL")
            .unwrap()
            .starts_with("http://127.0.0.1:")
    );
    // Its own database, because it stops merges and stores millions of sales.
    let database = format!("ultros_t12_parts_{}", std::process::id());
    let server = ClickHouseClient::from_env();
    server
        .client()
        .query(&format!("CREATE DATABASE {database}"))
        .execute()
        .await
        .unwrap();
    let ch =
        ClickHouseClient::from_client(server.client().clone().with_database(database.as_str()));
    ch.migrate().await.unwrap();
    ch.client()
        .query("SYSTEM STOP MERGES sales")
        .execute()
        .await
        .unwrap();
    let to = ch
        .client()
        .query("SELECT toInt64(now())")
        .fetch_one::<i64>()
        .await
        .unwrap();
    // Every sale is stored twice, in different parts, as a retried insert does.
    for part in 0..PARTS {
        let first_id = part / 2 * ROWS_PER_PART + 1;
        ch.client()
            .query(&format!(
                "INSERT INTO sales (pg_id,sold_date,item_id,hq,world_id,price_per_item,quantity,buying_character_id)
                SELECT toInt32({first_id}+number),toDateTime({to}-3600-number*50),toInt32(1+number%{ITEMS}),0,{WORLD},100,1,1
                FROM numbers({ROWS_PER_PART})"
            ))
            .execute()
            .await
            .unwrap();
    }

    let window = listing_history::window(&ch, &[WORLD], 90, to).await;

    // Before the asserts, so a failure does not leave the rows behind.
    server
        .client()
        .query(&format!("DROP DATABASE {database} SYNC"))
        .execute()
        .await
        .unwrap();
    let window = window.expect("the window must be built within the memory cap");
    assert_eq!(window.len(), ITEMS);
    let sales: u64 = window
        .values()
        .map(|stats| stats.matches.sales_without_receipt)
        .sum();
    assert_eq!(
        sales,
        PARTS / 2 * ROWS_PER_PART,
        "a sale stored twice counts once"
    );
}
