//! Disposable market for the optional Topcoat and classic browser comparisons.
//! See docs/architecture/topcoat-beta.md. Only creates fresh loopback databases.
//! Run this example explicitly. It never loads .env or starts an ingest worker.
use std::env;

use anyhow::{Context, Result, ensure};
use chrono::{Datelike, Days, Utc};
use sea_orm::{ConnectionTrait, Database};
use ultros_clickhouse::{
    ClickHouseClient,
    backfill::{BackfillOptions, backfill_sales_with_options},
    rollups::{refresh_sale_stats_window, refresh_sales_hourly, refresh_window},
};
use ultros_db::{UltrosDb, connect_single_session_for_migrations, run_migrations_locked};

fn local_port(value: &str) -> bool {
    value.strip_prefix("127.0.0.1:").is_some_and(|port| {
        port.bytes().all(|c| c.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|p| p > 0)
    })
}

// Reject options, socket paths and alternate hosts before opening either connection.
// Database names are intentionally restricted so CREATE DATABASE needs no escaping.
fn admin_url(pg: &str, ch: &str, name: &str) -> Result<String> {
    let suffix = name
        .strip_prefix("ultros_topcoat_")
        .context("Use a new ultros_topcoat_* database")?;
    ensure!(
        !suffix.is_empty()
            && name.len() <= 63
            && suffix
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_'),
        "Use a short lower-case database suffix with letters, digits and underscores"
    );
    ensure!(
        ch.strip_prefix("http://").is_some_and(local_port),
        "Use http://127.0.0.1:PORT for CLICKHOUSE_URL"
    );
    let address = pg
        .strip_prefix("postgres://")
        .context("Use postgres:// for DATABASE_URL")?;
    let (prefix, database) = address
        .split_once('/')
        .context("Expected a database name")?;
    let (login, host) = prefix
        .split_once('@')
        .context("Expected user@127.0.0.1:PORT")?;
    ensure!(
        !login.is_empty()
            && !login.contains(['?', '#', '\\'])
            && local_port(host)
            && database == name,
        "Use a local PostgreSQL URL without options and the same new database name for both stores"
    );
    Ok(format!("postgres://{prefix}/postgres"))
}

#[tokio::main]
async fn main() -> Result<()> {
    let pg_url = env::var("DATABASE_URL").context("Set DATABASE_URL explicitly")?;
    let name = env::var("CLICKHOUSE_DATABASE").context("Set CLICKHOUSE_DATABASE explicitly")?;
    let admin = admin_url(&pg_url, &env::var("CLICKHOUSE_URL")?, &name)?;
    let ch = ClickHouseClient::from_env();
    let ch_admin = ch.client().clone().with_database("default");
    let pg_admin = Database::connect(admin).await?;
    let exists = ch_admin
        .query("SELECT count() FROM system.databases WHERE name=?")
        .bind(&name)
        .fetch_one::<u64>()
        .await?;
    ensure!(
        exists == 0,
        "ClickHouse database already exists. Choose another suffix."
    );
    // No IF NOT EXISTS or DROP. A collision (including another seed process)
    // stops the run without loading a single row into the existing market.
    let create = format!("CREATE DATABASE {name}");
    pg_admin.execute_unprepared(&create).await?;
    pg_admin.close().await?;
    ch_admin.query(&create).execute().await?;
    println!("Created {name} in PostgreSQL and ClickHouse");

    let db = connect_single_session_for_migrations(&pg_url, None).await?;
    run_migrations_locked(&db).await?;
    let pg = UltrosDb::from_connection(db);
    ch.migrate().await?;
    pg.insert_default_retainer_cities().await?;
    pg.get_connection()
        .execute_unprepared(include_str!("topcoat_market/market.sql"))
        .await?;

    // Span the previous month when a run starts near a month or year boundary.
    // Use the normal loader and aggregations, not hand-authored expected metrics.
    let today = Utc::now().date_naive();
    let options = BackfillOptions {
        from: (today - Days::new(12)).with_day(1).unwrap(),
        through: today.with_day(1).unwrap(),
        worlds: vec![63, 54],
        replay: false,
    };
    let stats = backfill_sales_with_options(&pg, &ch, &options).await?;
    ensure!(
        stats.rows_streamed == 19588,
        "Expected all fixture sales, got {}",
        stats.rows_streamed
    );
    for days in [1, 7, 30, 90] {
        refresh_sale_stats_window(&ch, days).await?;
        refresh_window(&ch, days).await?;
    }
    let hours = refresh_sales_hourly(&ch).await?;
    ensure!(hours > 0, "No hourly sale buckets");

    // Give the detailed Iron Ingot chart a series of listing price cuts.
    ch.client()
        .query(
            "INSERT INTO listing_events
            (event_time,kind,source,item_id,hq,world_id,listing_id,pg_listing_id,retainer_id,
             price_per_unit,quantity,prev_price,prev_quantity,reviewed_at)
         SELECT now() - toIntervalMinute(5 + number*37), 'updated', 'websocket', 5057, 0, 63,
            'test-price', 1, 1, 866+number, 2, 867+number, 2, now()-toIntervalMinute(5 + number*37)
         FROM numbers(271)",
        )
        .execute()
        .await?;
    ch.client()
        .query(
            "INSERT INTO floor_changes
         SELECT event_time,item_id,hq,world_id,price_per_unit,'listing' FROM listing_events",
        )
        .execute()
        .await?;
    println!(
        "Loaded {} sales, {hours} hourly buckets and four pricing windows",
        stats.rows_streamed
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_fresh_named_local_targets() {
        let pg = "postgres://tester@127.0.0.1:5544/ultros_topcoat_one";
        let ch = "http://127.0.0.1:8123";
        let db = "ultros_topcoat_one";
        assert_eq!(
            admin_url(pg, ch, db).unwrap(),
            "postgres://tester@127.0.0.1:5544/postgres"
        );
        for url in [
            pg.replace("127.0.0.1", "example.com"),
            pg.replace("5544", "0"),
            pg.replace("tester", "tester@other.host"),
            format!("{pg}?host=other"),
            pg.replace("tester", "tester?host=other"),
            pg.replace("tester", "tester#other"),
            pg.replace("one", "two"),
        ] {
            assert!(admin_url(&url, ch, db).is_err());
        }
        for name in [
            "ultros",
            "ultros_topcoat_",
            "ultros_topcoat_one;",
            "ultros_topcoat_one/two",
        ] {
            assert!(admin_url(&pg.replace(db, name), ch, name).is_err());
        }
        for url in [
            "http://example.com:8123",
            "http://127.0.0.1:8123/?database=other",
            "http://127.0.0.1:65536",
        ] {
            assert!(admin_url(pg, url, db).is_err());
        }
    }
}
