//! Opt-in comparison on an isolated copy. The inputs must have matching sales,
//! history, listing board, versioned game data and world membership. Never
//! copy a live worker's lease into this fixture. See the retirement runbook.
use super::shadow::Parity;
use super::*;
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::{
    env,
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
};
use ultros_api_types::floor_history::FloorInterval;
use ultros_clickhouse::{
    listing_snapshots::{self, Key},
    rollups,
};
use ultros_store::StoreError;

#[derive(serde::Deserialize)]
struct Fixture {
    at: u32,
    scopes: Vec<Vec<i32>>,
    items: Vec<i32>,
}

fn board_row(line: &str) -> Result<ListingObservation, StoreError> {
    let invalid = || StoreError::InvalidInput("malformed private listing row".into());
    let mut cols = line.split('\t');
    let mut next = || cols.next().ok_or_else(invalid);
    let item = next()?.parse::<i32>().map_err(|_| invalid())?;
    let hq = match next()? {
        "1" => true,
        "0" => false,
        _ => return Err(invalid()),
    };
    let listing = ListingObservation {
        world: next()?.parse().map_err(|_| invalid())?,
        key: PackedItemKey::new(item, hq),
        retainer: next()?.parse().map_err(|_| invalid())?,
        price: next()?.parse().map_err(|_| invalid())?,
        quantity: next()?.parse().map_err(|_| invalid())?,
        reviewed: next()?.parse().map_err(|_| invalid())?,
    };
    if cols.next().is_some() || item <= 0 || listing.world == 0 || listing.quantity == 0 {
        return Err(invalid());
    }
    Ok(listing)
}

/// The trailer comes from the same repeatable-read transaction as the COPY.
/// Propagate every error through the iterator before publishing any rows.
fn board(path: &Path) -> impl Iterator<Item = Result<ListingObservation, StoreError>> {
    let mut input = BufReader::new(File::open(path).expect("frozen board"));
    let mut line = String::new();
    let mut count = 0u64;
    let mut done = false;
    std::iter::from_fn(move || {
        if done {
            return None;
        }
        line.clear();
        match input.read_line(&mut line) {
            Err(e) => return Some(Err(e.into())),
            Ok(0) => {
                return Some(Err(StoreError::InvalidInput(
                    "missing board trailer".into(),
                )));
            }
            _ => {}
        }
        if line.starts_with("ultros-board-v1 ") {
            done = true;
            let valid = matches!(line.split_whitespace().collect::<Vec<_>>().as_slice(),
                ["ultros-board-v1", at, n, "complete"] if at.parse::<u32>().is_ok() && n.parse::<u64>()==Ok(count));
            if valid && input.fill_buf().is_ok_and(|buf| buf.is_empty()) {
                return None;
            }
            return Some(Err(StoreError::InvalidInput(
                "invalid board trailer".into(),
            )));
        }
        count += 1;
        Some(board_row(line.trim_end_matches(['\r', '\n'])))
    })
}

fn report<T: Parity>(
    name: &str,
    scope: usize,
    sample: usize,
    primary: Option<(std::result::Result<T, ClickHouseError>, Duration)>,
    candidate: Option<(std::result::Result<T, ClickHouseError>, Duration)>,
) {
    let stat = |r: &Option<(std::result::Result<T, ClickHouseError>, Duration)>| {
        r.as_ref().map(|(value, elapsed)| {
            json!({"us":elapsed.as_micros(),"size":value.as_ref().ok().map(Parity::weight),
            "error":value.as_ref().err().map(|e| format!("{:?}",e.kind()))})
        })
    };
    let ch = stat(&primary);
    let native = stat(&candidate);
    let diff = match (primary, candidate) {
        (Some((Ok(a), _)), Some((Ok(b), _))) => Some(a.compare(b)),
        _ => None,
    };
    println!(
        "REPLAY {}",
        json!({"query":name,"scope":scope,"sample":sample,"ch":ch,"native":native,"diff":diff})
    );
}

#[derive(Clone)]
struct Replay {
    primary: AnalyticsBackend,
    native: AnalyticsBackend,
    fixture: Arc<Fixture>,
    policy: String,
    only: Vec<String>,
}

impl Replay {
    async fn request(&self, sample: usize, scope: usize) -> Result<()> {
        let f = &self.fixture;
        let worlds = &f.scopes[scope];
        let world = worlds[0];
        let scope_id = if worlds.len() == 1 {
            world
        } else {
            -(scope as i32)
        };
        let mover_scope = if worlds.len() == 1 {
            MoverScope::World
        } else {
            MoverScope::Group
        };
        let group = match scope {
            0 => SeriesGroup::World,
            1 => SeriesGroup::Datacenter,
            _ => SeriesGroup::Region,
        };
        let groups = worlds.iter().map(|w| (*w, scope_id)).collect::<Vec<_>>();
        let at = i64::from(f.at);
        let from = at - 7 * 86400;
        let start = DateTime::from_timestamp(from, 0).context("start")?;
        let end = DateTime::from_timestamp(at, 0).context("end")?;
        let item = f.items[if sample % 2 == 0 {
            0
        } else {
            (sample / 2) % f.items.len()
        }];
        let quality = match sample % 5 {
            1 => HqFilter::Hq,
            3 => HqFilter::Nq,
            _ => HqFilter::Any,
        };
        let keys = f
            .items
            .iter()
            .take(32)
            .flat_map(|&item| [(item, 0u8), (item, 1u8)])
            .collect::<Vec<_>>();
        let batch = keys
            .iter()
            .flat_map(|&(item, hq)| worlds.iter().map(move |&w| (item, hq, w)))
            .collect::<Vec<_>>();
        // Alternate order to avoid consistently favouring one implementation.
        macro_rules! pair {
            ($name:literal, $method:ident($($args:expr),* $(,)?)) => {
                if self.only.is_empty() || self.only.iter().any(|v|v==$name) {
                    let measure = async |api: &AnalyticsBackend| {
                        let start_query=Instant::now();
                        let result=api.$method($($args),*).await;
                        (result,start_query.elapsed())
                    };
                    let mut primary=None;
                    let mut native=None;
                    if sample%2==0 && self.policy!="native" {primary=Some(measure(&self.primary).await);}
                    if self.policy!="clickhouse" {native=Some(measure(&self.native).await);}
                    if sample%2!=0 && self.policy!="native" {primary=Some(measure(&self.primary).await);}
                    report($name,scope,sample,primary,native);
                }
            }
        }
        pair!("raw", raw_sales(item, worlds, quality, start, end, 1000));
        pair!(
            "hourly",
            price_series(item, &groups, group, quality, start, end, 3600)
        );
        pair!(
            "daily",
            price_series(
                item,
                &groups,
                group,
                quality,
                end - chrono::Duration::days(90),
                end,
                86400
            )
        );
        pair!(
            "density",
            price_density_combined(item, worlds, quality, start, end, 3600, 32)
        );
        pair!("scan", deep_scan_batch(30, &batch));
        pair!("stats", bulk_sale_stats(worlds, 30));
        pair!("listings", bulk_listing_alive(worlds));
        pair!("active", active_listing_count(worlds));
        pair!("pulse", market_pulse(scope_id, worlds));
        pair!(
            "rising",
            top_movers(scope_id, worlds, mover_scope, MoverDirection::Rising, 20)
        );
        pair!(
            "volume",
            top_movers(scope_id, worlds, mover_scope, MoverDirection::Volume, 20)
        );
        pair!(
            "gil",
            top_movers(scope_id, worlds, mover_scope, MoverDirection::Gil, 20)
        );
        pair!(
            "falling",
            top_movers(scope_id, worlds, mover_scope, MoverDirection::Falling, 20)
        );
        pair!("sparklines", sparklines_batch(&batch, 24));
        pair!("folded", sparklines_folded(scope_id, worlds, &keys, 24));
        pair!("anchors", floor_anchors(worlds));
        pair!("floor", floor_history(item, worlds, quality, from, at));
        let request = FloorHistoryRequest {
            item_ids: f.items.iter().take(8).copied().collect(),
            from,
            to: at,
            interval: FloorInterval::Hourly,
            hq: None,
        };
        pair!("floors", floor_history_batch(worlds, &request));
        pair!("stock", listing_snapshot_and_stock(worlds, 7, at));
        if worlds.len() == 1 {
            pair!("category", category_heat(world));
            pair!("confidence", bulk_confidence(world));
            pair!(
                "undercuts",
                undercut_pressure(
                    item,
                    world,
                    quality,
                    PressureParams {
                        world_id: world,
                        from,
                        to: at,
                        bucket_seconds: 3600,
                        now: at,
                        anchor: Some(from - 86400)
                    }
                )
            );
        }
        Ok(())
    }
}

/// Run the alert reader and the real rule evaluator on the same private board.
/// Only aggregate outcomes leave the test. No database or notification sender.
async fn alerts(
    root: &Path,
    fixture: &Fixture,
    primary: AnalyticsBackend,
    native: AnalyticsBackend,
) -> Result<()> {
    use ultros_alerts::median_cache::{AnalyticsBaselineSource, BaselineSource};
    use ultros_api_types::{
        ActiveListing,
        alert::{MedianRule, QualityBaselines, below_median_matches},
        world_helper::AnySelector,
    };

    let now = DateTime::from_timestamp(i64::from(fixture.at), 0).context("invalid fixture time")?;
    let worlds = Arc::new(WorldHelper::new(serde_json::from_reader(File::open(
        root.join("worlds.json"),
    )?)?));
    let primary = AnalyticsBaselineSource::new(Arc::new(primary), worlds.clone());
    let native = AnalyticsBaselineSource::new(Arc::new(native), worlds.clone());
    let mut pairs = HashMap::new();
    for (i, members) in fixture.scopes.iter().enumerate() {
        let mut sorted = members.clone();
        sorted.sort_unstable();
        let selector = worlds
            .get_inner_data()
            .regions
            .iter()
            .flat_map(|r| {
                std::iter::once(AnySelector::Region(r.id)).chain(
                    r.datacenters
                        .iter()
                        .map(|dc| AnySelector::Datacenter(dc.id)),
                )
            })
            .chain(members.iter().copied().map(AnySelector::World))
            .find(|&s| {
                let mut ids: Vec<_> = worlds
                    .lookup_selector(s)
                    .unwrap()
                    .all_worlds()
                    .map(|w| w.id)
                    .collect();
                ids.sort_unstable();
                ids == sorted
            })
            .context("unrecognized world scope")?;
        for chunk in fixture.items.chunks(20) {
            let keys = chunk
                .iter()
                .map(|&item| (item, selector))
                .collect::<Vec<_>>();
            let started = Instant::now();
            let mut left = primary.fetch(&keys).await?;
            let a = started.elapsed();
            let started = Instant::now();
            let mut right = native.fetch(&keys).await?;
            let b = started.elapsed();
            println!(
                "ALERT_FETCH {}",
                json!({"scope":i,"keys":chunk.len(),"ch_us":a.as_micros(),"native_us":b.as_micros()})
            );
            for key in keys {
                let pair = (
                    i,
                    selector,
                    left.remove(&key).unwrap_or_default(),
                    right.remove(&key).unwrap_or_default(),
                );
                pairs.entry(key.0).or_insert_with(Vec::new).push(pair);
            }
        }
    }
    let mut decisions = vec![[0u64; 4]; fixture.scopes.len()];
    for listing in board(&root.join("board.tsv")) {
        let row = listing?;
        let item = row.key.item_id();
        let Some(baselines) = pairs.get(&item) else {
            continue;
        };
        let listing = ActiveListing {
            id: 0,
            item_id: item,
            world_id: i32::from(row.world),
            hq: row.key.hq(),
            quantity: row.quantity.try_into()?,
            price_per_unit: row.price.try_into()?,
            retainer_id: 0,
            timestamp: now.naive_utc(),
        };
        for (i, selector, a, b) in baselines {
            if !fixture.scopes[*i].contains(&listing.world_id) {
                continue;
            }
            for percent_below in [10, 25, 50] {
                let rule = MedianRule {
                    item_id: item,
                    world_selector: *selector,
                    percent_below,
                    hq_only: false,
                    cooldown_seconds: 60,
                    last_fired_at: None,
                };
                let fire = |v: &QualityBaselines| {
                    usize::from(below_median_matches(&rule, &listing, v, &worlds, now))
                };
                decisions[*i][fire(a) + 2 * fire(b)] += 1;
            }
        }
    }
    for (i, [silent, primary_only, native_only, fire]) in decisions.iter().enumerate() {
        println!(
            "ALERT {}",
            json!({"scope":i,"both_silent":silent,"primary_only":primary_only,"native_only":native_only,"both_fire":fire})
        );
    }
    Ok(())
}

async fn fixture_connection(at: u32) -> Result<ClickHouseClient> {
    // Refuse the default credential fallback and require an out-of-band marker
    // in the local database *before* permitting migrations or any INSERT.
    let endpoint = env::var("CLICKHOUSE_URL")?;
    let url = endpoint
        .strip_prefix("http://127.0.0.1:")
        .context("local ClickHouse required")?;
    ensure!(url.parse::<u16>()? > 0 && !env::var("CLICKHOUSE_DATABASE")?.is_empty());
    let ch = ClickHouseClient::from_env().at_snapshot(at);
    #[derive(clickhouse::Row, serde::Deserialize)]
    struct Marker {
        at: u32,
    }
    let markers = ch
        .client()
        .query("SELECT at FROM _native_fixture_01 LIMIT 2")
        .fetch_all::<Marker>()
        .await?;
    ensure!(
        markers.len() == 1 && markers[0].at == at,
        "wrong or missing fixture marker"
    );
    Ok(ch)
}

fn setting<T: std::str::FromStr>(name: &str, default: T) -> Result<T> {
    match env::var(name) {
        Ok(value) => value.parse().map_err(|_| anyhow::anyhow!("invalid {name}")),
        Err(env::VarError::NotPresent) => Ok(default),
        Err(e) => Err(e.into()),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires an isolated, frozen pair of analytics stores"]
async fn frozen_replay() -> Result<()> {
    let root = PathBuf::from(env::var("ULTROS_REHEARSAL_ROOT")?).canonicalize()?;
    let fixture: Fixture = serde_json::from_reader(File::open(root.join("rehearsal.json"))?)?;
    let at = fixture.at;
    let now = i64::from(at);
    ensure!(
        at > 90 * 86400
            && !fixture.items.is_empty()
            && !fixture.scopes.is_empty()
            && fixture.scopes.iter().all(|s| !s.is_empty())
    );
    let phase = env::var("ULTROS_REHEARSAL_PHASE")?;
    let days = setting("ULTROS_REHEARSAL_DAYS", 30u16)?;
    let focus: Vec<usize> = match env::var("ULTROS_REHEARSAL_SCOPE") {
        Ok(value) => vec![value.parse()?],
        Err(_) => (0..fixture.scopes.len()).collect(),
    };
    ensure!(focus.iter().all(|i| *i < fixture.scopes.len()));
    let policy = env::var("ULTROS_REHEARSAL_POLICY").unwrap_or_else(|_| "both".into());
    ensure!(matches!(policy.as_str(), "native" | "clickhouse" | "both"));
    let ch = if phase.starts_with("ch-")
        || phase == "alerts"
        || (phase == "query" && policy != "native")
    {
        fixture_connection(at).await?
    } else {
        ClickHouseClient::from_client(clickhouse::Client::default().with_url("http://127.0.0.1:0"))
    };
    let start = Instant::now();
    match phase.as_str() {
        "ch-init" => {
            ch.migrate().await?;
            rollups::refresh_vendor_prices(&ch).await?;
            rollups::refresh_item_category_map(&ch).await?;
        }
        "ch-window" => {
            println!("windows {}", rollups::refresh_window(&ch, days).await?);
            if days == 30 {
                println!("quality {}", rollups::refresh_quality_scores(&ch).await?);
            }
        }
        "ch-stats" => {
            println!(
                "stats {}",
                rollups::refresh_sale_stats_window(&ch, days).await?
            );
        }
        "ch-live" => {
            rollups::refresh_sales_hourly(&ch).await?;
            rollups::refresh_world_kpi_5min(&ch).await?;
        }
        "ch-stock" => {
            for &i in &focus {
                let size = listing_snapshots::refresh(&ch, &fixture.scopes[i], days, now).await?;
                println!("stock scope {i} rows {size}");
            }
        }
        "window" | "live" | "stock" | "board" | "query" | "alerts" => {
            let mut primary = AnalyticsBackend::stateless_web(ch.clone());
            primary.as_of = Some(now);
            let mut native = AnalyticsBackend::stateless_web(ch);
            if policy != "clickhouse" || phase != "query" {
                let worlds = WorldHelper::new(serde_json::from_reader(File::open(
                    root.join("worlds.json"),
                )?)?);
                let (index, scopes) = build_scope_maps(&worlds);
                let (categories, prices) = build_xiv_lookup_maps();
                let dir = root.join("native").canonicalize()?;
                ensure!(
                    dir.parent() == Some(root.as_path())
                        && !dir.join("native-sale-store-id").try_exists()?,
                    "a bound worker volume cannot be used in a replay"
                );
                let store = UltrosStore::open(StoreConfig::new(&dir))?;
                // The verified fixture deliberately has no active subscription
                // or live clocks. Never bypass readiness on a bound volume.
                store.activate_sales(1)?;
                store.sales_progress(Some(now));
                match phase.as_str() {
                    "window" => {
                        let counts = store.refresh_window_rollup_with_scopes(
                            days,
                            SaleFiles::Live,
                            &prices,
                            &scopes,
                            at,
                        )?;
                        println!("window groups {counts:?}");
                    }
                    "board" => {
                        println!(
                            "board groups {}",
                            store.refresh_listing_alive(board(&root.join("board.tsv")), at)?
                        );
                    }
                    "stock" => {
                        for &i in &focus {
                            let key = Key::new(&fixture.scopes[i], days)?;
                            let size =
                                windows::generate(&store, &key, now, &CancellationToken::new())?;
                            println!("stock scope {i} rows {size}");
                        }
                    }
                    "live" | "query" | "alerts" => {
                        store.rebuild_live_rings(at)?;
                        native.as_of = Some(now);
                        native.readers = Readers::all(AnalyticsMode::Native);
                        native.item_categories = Arc::new(categories);
                        native.vendor_prices = Arc::new(prices);
                        native.scope_index = Arc::new(index);
                        native.materialized_scopes = Arc::new(scopes);
                        native.store = Some(store);
                    }
                    _ => unreachable!(),
                }
            }
            if phase == "alerts" {
                alerts(&root, &fixture, primary, native).await?;
            } else if phase == "query" {
                let only = env::var("ULTROS_REHEARSAL_ONLY")
                    .ok()
                    .map(|s| s.split(',').map(str::to_owned).collect())
                    .unwrap_or_default();
                let replay = Replay {
                    primary,
                    native,
                    fixture: Arc::new(fixture),
                    policy,
                    only,
                };
                let runs = setting("ULTROS_REHEARSAL_RUNS", 1usize)?;
                let parallel = setting("ULTROS_REHEARSAL_PARALLEL", 1usize)?;
                ensure!((1..=10000).contains(&runs) && (1..=32).contains(&parallel));
                let jobs = (0..runs).flat_map(|n| focus.iter().map(move |&i| (n, i)));
                println!("ready in {:.2}s", start.elapsed().as_secs_f64());
                futures::stream::iter(jobs.map(Ok))
                    .try_for_each_concurrent(parallel, |(n, i)| {
                        let run = replay.clone();
                        async move { tokio::spawn(async move { run.request(n, i).await }).await? }
                    })
                    .await?;
            }
        }
        _ => anyhow::bail!("unknown benchmark phase"),
    }
    println!(
        "phase {phase} complete in {:.2}s",
        start.elapsed().as_secs_f64()
    );
    Ok(())
}
