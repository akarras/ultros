//! Runs the integrity sampler's system-table queries against a real server, so
//! a column rename or type change in `system.errors` / `system.part_log`
//! fails here rather than as a warning on the production leader.
//!
//!   ULTROS_CH_INTEGRATION=1 cargo test -p ultros-clickhouse --test integrity_smoke
//!
//! See `listing_alive_smoke.rs` for a throwaway-container recipe.

use ultros_clickhouse::{ClickHouseClient, integrity};

fn integration_enabled() -> bool {
    std::env::var("ULTROS_CH_INTEGRATION").is_ok()
}

#[tokio::test]
async fn integrity_sample_decodes_against_a_real_server() {
    if !integration_enabled() {
        eprintln!("skipped: set ULTROS_CH_INTEGRATION=1 to run");
        return;
    }
    let _ = dotenvy::from_filename("../.env");
    let _ = dotenvy::dotenv();
    let ch = ClickHouseClient::from_env();
    ch.migrate().await.expect("migrate");
    // `system.part_log` only exists once the server has logged a part event;
    // make sure there is one so the merge query is exercised too.
    ch.client()
        .query("SYSTEM FLUSH LOGS")
        .execute()
        .await
        .expect("flush logs");

    let first = integrity::sample(&ch, None).await.expect("first sample");
    assert!(first.server_now > 0);
    let merges = first
        .failing_merges
        .as_ref()
        .expect("part_log exists after migrate + flush");
    for merge in merges {
        eprintln!("failing merge: {merge:?}");
        assert!(!merge.table.is_empty());
        assert!(merge.failures > 0);
    }

    // The monitor carries the window forward from the server's own clock.
    let mut monitor = integrity::IntegrityMonitor::new();
    monitor.observe(&first);
    assert_eq!(monitor.since(), Some(first.server_now));
    let second = integrity::sample(&ch, monitor.since())
        .await
        .expect("second sample");
    assert!(second.server_now >= first.server_now);
    assert!(second.corruption_errors >= first.corruption_errors);
}
