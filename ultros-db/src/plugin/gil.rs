//! Private per-account gil balance snapshots, categorized ledger events, and
//! indefinite daily rollups. Raw game content IDs are HMACed in memory and
//! never stored in Postgres.
use super::auth::{PluginPrincipal, authorize};
use super::crypto::{digest, equal};
use super::{
    PluginError, PluginKeys, Result, bounded_text, exec, lock_account, one, operation_id, query,
};
use crate::UltrosDb;
use chrono::{DateTime, Duration, NaiveDate, TimeZone, Utc};
use sea_orm::{DatabaseTransaction, TransactionTrait};
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use ultros_api_types::gil::*;

const MAX_SNAPSHOTS_PER_BATCH: usize = 64;
const MAX_EVENTS_PER_BATCH: usize = 200;
const MAX_DELTA_MAGNITUDE: i64 = 1_000_000_000;
const MAX_FUTURE_SKEW_MINUTES: i64 = 5;
const MAX_OUTBOX_AGE_DAYS: i64 = 30;
const MAX_LEDGER_LIMIT: i64 = 200;
const MAX_LEDGER_OFFSET: i64 = 100_000;

/// A ledger search is independent of the balance and category charts.
/// The server resolves translated item names, and Postgres matches owners'
/// character and retainer names before applying the page boundary.
#[derive(Default, Debug)]
pub struct GilLedgerPage {
    pub limit: i64,
    pub offset: i64,
    pub category: Option<GilCategory>,
    pub search: String,
    pub item_ids: Vec<i32>,
}

fn validate_timestamp(ts: DateTime<Utc>, now: DateTime<Utc>) -> Result<()> {
    if ts > now + Duration::minutes(MAX_FUTURE_SKEW_MINUTES)
        || ts < now - Duration::days(MAX_OUTBOX_AGE_DAYS)
    {
        return Err(PluginError::Invalid("invalid_gil_timestamp"));
    }
    Ok(())
}

pub(crate) fn validate_sync_batch(batch: &GilSyncBatch, now: DateTime<Utc>) -> Result<()> {
    if !operation_id(&batch.operation_id)
        || !bounded_text(&batch.character_name, 64)
        || batch.home_world <= 0
        || batch.character_content_id.trim().is_empty()
        || batch.character_content_id.len() > 64
        || (batch.snapshots.is_empty() && batch.events.is_empty())
        || batch.snapshots.len() > MAX_SNAPSHOTS_PER_BATCH
        || batch.events.len() > MAX_EVENTS_PER_BATCH
        || batch.gil_epoch.is_some_and(|e| e < 0)
    {
        return Err(PluginError::Invalid("invalid_gil_batch"));
    }

    for (i, snap) in batch.snapshots.iter().enumerate() {
        if !operation_id(&snap.snapshot_id)
            || !(0..=MAX_SINGLE_WALLET_GIL).contains(&snap.pocket_gil)
            || batch.snapshots[..i]
                .iter()
                .any(|other| other.snapshot_id == snap.snapshot_id)
        {
            return Err(PluginError::Invalid("invalid_gil_snapshot"));
        }
        validate_timestamp(snap.observed_at, now)?;
        if snap.sales.len() > 20
            || snap.sales.iter().any(|sale| {
                sale.item_id <= 0
                    || !(1..=MAX_SINGLE_WALLET_GIL).contains(&sale.net_gil)
                    || sale.quantity.is_some_and(|n| !(1..=999).contains(&n))
                    || sale.sold_at > snap.observed_at
                    || sale.sold_at < snap.observed_at - Duration::days(30)
                    || sale.retainer_name.as_ref().is_some_and(|name| {
                        sale.quantity.is_none()
                            || !snap
                                .retainers
                                .as_ref()
                                .is_some_and(|roster| roster.iter().any(|r| r.name == *name))
                    })
            })
        {
            return Err(PluginError::Invalid("invalid_gil_sale"));
        }
        if let Some(retainers) = &snap.retainers {
            if retainers.len() > 10 {
                return Err(PluginError::Invalid("invalid_gil_retainer"));
            }
            for (j, retainer) in retainers.iter().enumerate() {
                if !bounded_text(&retainer.name, 64)
                    || retainer.content_id.trim().is_empty()
                    || retainer.content_id.len() > 64
                    || !(0..=MAX_SINGLE_WALLET_GIL).contains(&retainer.gil)
                    || retainers[..j]
                        .iter()
                        .any(|other| other.content_id == retainer.content_id)
                {
                    return Err(PluginError::Invalid("invalid_gil_retainer"));
                }
            }
        }
    }

    for (i, event) in batch.events.iter().enumerate() {
        if !operation_id(&event.event_id)
            || !(-MAX_DELTA_MAGNITUDE..=MAX_DELTA_MAGNITUDE).contains(&event.pocket_delta)
            || !(-MAX_DELTA_MAGNITUDE..=MAX_DELTA_MAGNITUDE).contains(&event.retainer_delta)
            || (event.pocket_delta == 0 && event.retainer_delta == 0)
            || event
                .retainer_name
                .as_deref()
                .is_some_and(|name| !bounded_text(name, 64))
            || event.item_id.is_some_and(|id| id <= 0)
            || event
                .quantity
                .is_some_and(|qty| !(1..=999_999).contains(&qty))
            || batch.events[..i]
                .iter()
                .any(|other| other.event_id == event.event_id)
        {
            return Err(PluginError::Invalid("invalid_gil_event"));
        }
        validate_timestamp(event.observed_at, now)?;
    }
    Ok(())
}

async fn gil_receipt(
    txn: &DatabaseTransaction,
    owner: i64,
    id: &str,
    hash: &[u8],
) -> Result<Option<Json>> {
    let rows = query(
        txn,
        "SELECT body_hash,response FROM plugin_operation WHERE owner=$1 AND kind='gil_sync' AND id=$2",
        vec![owner.into(), id.into()],
    )
    .await?;
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    if !equal(&row.try_get::<Vec<u8>>("", "body_hash")?, hash) {
        return Err(PluginError::Conflict("operation_id_reused"));
    }
    Ok(Some(row.try_get("", "response")?))
}

#[derive(Clone, Debug)]
pub(crate) struct CharacterSeriesInput {
    pub character_id: String,
    pub name: String,
    pub home_world: i32,
    pub baseline: Option<GilBalancePoint>,
    pub points: Vec<GilBalancePoint>,
}

/// Build per-character series and a carry-forward account-wide total series.
/// Characters without an observation at a given timestamp carry forward their
/// latest prior balance so account totals never dip artificially when only one
/// alt logs in.
pub(crate) fn build_balance_series(
    inputs: &[CharacterSeriesInput],
) -> (Vec<GilBalancePoint>, Vec<GilCharacterSeries>) {
    let mut timestamps = BTreeSet::new();
    for input in inputs {
        for pt in &input.points {
            timestamps.insert(pt.timestamp);
        }
    }
    if timestamps.is_empty() {
        // Still surface a single current point if every character only has a baseline.
        let mut latest_ts: Option<DateTime<Utc>> = None;
        let mut pocket = 0_i64;
        let mut retainer = 0_i64;
        let mut char_series = Vec::new();
        for input in inputs {
            if let Some(base) = &input.baseline {
                latest_ts = Some(latest_ts.map_or(base.timestamp, |t| t.max(base.timestamp)));
                pocket = pocket.saturating_add(base.pocket_gil);
                retainer = retainer.saturating_add(base.retainer_gil);
                char_series.push(GilCharacterSeries {
                    character_id: input.character_id.clone(),
                    name: input.name.clone(),
                    home_world: input.home_world,
                    points: vec![base.clone()],
                });
            }
        }
        let account = latest_ts
            .map(|ts| {
                vec![GilBalancePoint {
                    timestamp: ts,
                    pocket_gil: pocket,
                    retainer_gil: retainer,
                    total_gil: pocket.saturating_add(retainer),
                }]
            })
            .unwrap_or_default();
        return (account, char_series);
    }

    let ordered_ts: Vec<DateTime<Utc>> = timestamps.into_iter().collect();
    let mut account_points = Vec::with_capacity(ordered_ts.len());
    let mut per_char: Vec<(usize, Option<GilBalancePoint>, Vec<GilBalancePoint>)> = inputs
        .iter()
        .map(|input| (0, input.baseline.clone(), Vec::new()))
        .collect();

    for &ts in &ordered_ts {
        let mut total_pocket = 0_i64;
        let mut total_retainer = 0_i64;
        let mut any_active = false;
        for (idx, input) in inputs.iter().enumerate() {
            let (cursor, current, out) = &mut per_char[idx];
            while *cursor < input.points.len() && input.points[*cursor].timestamp <= ts {
                *current = Some(input.points[*cursor].clone());
                *cursor += 1;
            }
            if let Some(state) = current.as_ref() {
                any_active = true;
                total_pocket = total_pocket.saturating_add(state.pocket_gil);
                total_retainer = total_retainer.saturating_add(state.retainer_gil);
                out.push(GilBalancePoint {
                    timestamp: ts,
                    pocket_gil: state.pocket_gil,
                    retainer_gil: state.retainer_gil,
                    total_gil: state.total_gil,
                });
            }
        }
        if any_active {
            account_points.push(GilBalancePoint {
                timestamp: ts,
                pocket_gil: total_pocket,
                retainer_gil: total_retainer,
                total_gil: total_pocket.saturating_add(total_retainer),
            });
        }
    }

    let char_series = inputs
        .iter()
        .zip(per_char)
        .filter(|(_, (_, _, pts))| !pts.is_empty())
        .map(|(input, (_, _, points))| GilCharacterSeries {
            character_id: input.character_id.clone(),
            name: input.name.clone(),
            home_world: input.home_world,
            points,
        })
        .collect();

    (account_points, char_series)
}

/// Net gil change for a single character within a timeframe.
/// If the character existed prior to the window (`baseline_before`), net is
/// `current - baseline_before`. If the character was first observed *inside*
/// the window (`first_in_window`), net is `current - first_in_window` so
/// enrolling a pre-existing alt does not look like freshly earned gil.
pub(crate) fn compute_character_period_net(
    current_total: i64,
    baseline_before: Option<i64>,
    first_in_window: Option<i64>,
) -> i64 {
    if let Some(base) = baseline_before {
        current_total.saturating_sub(base)
    } else if let Some(first) = first_in_window {
        current_total.saturating_sub(first)
    } else {
        0
    }
}

/// Downsample dense intraday series while always preserving the first and last
/// points.
fn downsample_points(points: Vec<GilBalancePoint>, max_points: usize) -> Vec<GilBalancePoint> {
    if points.len() <= max_points || max_points < 2 {
        return points;
    }
    let step = (points.len() - 1) as f64 / (max_points - 1) as f64;
    let mut out = Vec::with_capacity(max_points);
    for i in 0..max_points {
        let idx = ((i as f64 * step).round() as usize).min(points.len() - 1);
        out.push(points[idx].clone());
    }
    out
}

async fn claimed_character_map(
    txn: &DatabaseTransaction,
    owner: i64,
) -> Result<HashMap<(String, i32), i32>> {
    let rows = query(
        txn,
        "SELECT c.id, c.first_name, c.last_name, c.world_id
         FROM owned_ffxiv_character o
         JOIN final_fantasy_character c ON c.id = o.ffxiv_character_id
         WHERE o.discord_user_id = $1",
        vec![owner.into()],
    )
    .await?;
    let mut map = HashMap::new();
    for row in rows {
        let id: i32 = row.try_get("", "id")?;
        let first: String = row.try_get("", "first_name")?;
        let last: String = row.try_get("", "last_name")?;
        let world_id: i32 = row.try_get("", "world_id")?;
        let full = format!("{first} {last}").trim().to_lowercase();
        map.entry((full, world_id)).or_insert(id);
    }
    Ok(map)
}

async fn load_retainers_by_character(
    txn: &DatabaseTransaction,
    owner: i64,
) -> Result<HashMap<i64, Vec<GilRetainerSummary>>> {
    let rows = query(
        txn,
        "SELECT id, character_id, name, gil, observed_at
         FROM plugin_gil_retainer
         WHERE owner = $1
         ORDER BY gil DESC, name, id",
        vec![owner.into()],
    )
    .await?;
    let mut map: HashMap<i64, Vec<GilRetainerSummary>> = HashMap::new();
    for row in rows {
        let char_id: i64 = row.try_get("", "character_id")?;
        map.entry(char_id).or_default().push(GilRetainerSummary {
            id: row.try_get::<i64>("", "id")?.to_string(),
            name: row.try_get("", "name")?,
            gil: row.try_get("", "gil")?,
            observed_at: row.try_get("", "observed_at")?,
        });
    }
    Ok(map)
}

struct CharRow {
    id: i64,
    name: String,
    home_world: i32,
    gil_enabled: bool,
    gil_epoch: i64,
    pocket_gil: i64,
    retainer_gil: i64,
    gil_observed_at: Option<DateTime<Utc>>,
}

async fn load_gil_characters(txn: &DatabaseTransaction, owner: i64) -> Result<Vec<CharRow>> {
    let rows = query(
        txn,
        "SELECT id, name, home_world, gil_enabled, gil_epoch, pocket_gil, retainer_gil, gil_observed_at
         FROM plugin_character
         WHERE owner = $1 AND (gil_observed_at IS NOT NULL OR gil_epoch > 0 OR NOT gil_enabled)
         ORDER BY (pocket_gil + retainer_gil) DESC, name, id",
        vec![owner.into()],
    )
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        out.push(CharRow {
            id: row.try_get("", "id")?,
            name: row.try_get("", "name")?,
            home_world: row.try_get("", "home_world")?,
            gil_enabled: row.try_get("", "gil_enabled")?,
            gil_epoch: row.try_get("", "gil_epoch")?,
            pocket_gil: row.try_get("", "pocket_gil")?,
            retainer_gil: row.try_get("", "retainer_gil")?,
            gil_observed_at: row.try_get("", "gil_observed_at")?,
        });
    }
    Ok(out)
}

async fn period_net_for_window(
    txn: &DatabaseTransaction,
    owner: i64,
    chars: &[CharRow],
    cutoff: Option<DateTime<Utc>>,
    use_intraday: bool,
) -> Result<HashMap<i64, i64>> {
    if chars.is_empty() {
        return Ok(HashMap::new());
    }
    let mut baselines: HashMap<i64, i64> = HashMap::new();
    let mut firsts: HashMap<i64, i64> = HashMap::new();

    if let Some(since) = cutoff {
        if use_intraday {
            for row in query(
                txn,
                "SELECT DISTINCT ON (character_id) character_id, (pocket_gil + retainer_gil) AS total
                 FROM plugin_gil_snapshot
                 WHERE owner = $1 AND observed_at < $2
                 ORDER BY character_id, observed_at DESC",
                vec![owner.into(), since.into()],
            )
            .await?
            {
                baselines.insert(row.try_get("", "character_id")?, row.try_get("", "total")?);
            }
            for row in query(
                txn,
                "SELECT DISTINCT ON (character_id) character_id, (pocket_gil + retainer_gil) AS total
                 FROM plugin_gil_snapshot
                 WHERE owner = $1 AND observed_at >= $2
                 ORDER BY character_id, observed_at ASC",
                vec![owner.into(), since.into()],
            )
            .await?
            {
                firsts.insert(row.try_get("", "character_id")?, row.try_get("", "total")?);
            }
        } else {
            let since_day = since.date_naive();
            for row in query(
                txn,
                "SELECT DISTINCT ON (character_id) character_id, (pocket_gil + retainer_gil) AS total
                 FROM plugin_gil_daily_balance
                 WHERE owner = $1 AND day < $2
                 ORDER BY character_id, day DESC",
                vec![owner.into(), since_day.into()],
            )
            .await?
            {
                baselines.insert(row.try_get("", "character_id")?, row.try_get("", "total")?);
            }
            for row in query(
                txn,
                "SELECT DISTINCT ON (character_id) character_id, day, (pocket_gil + retainer_gil) AS total
                 FROM plugin_gil_daily_balance
                 WHERE owner = $1 AND day >= $2
                 ORDER BY character_id, day ASC",
                vec![owner.into(), since_day.into()],
            )
            .await?
            {
                firsts.insert(row.try_get("", "character_id")?, row.try_get("", "total")?);
            }
            // Prefer the earliest intraday opening balance for characters with no
            // prior-day baseline (e.g., Day 1 users) when snapshots are still retained.
            for row in query(
                txn,
                "SELECT DISTINCT ON (character_id) character_id, (pocket_gil + retainer_gil) AS total
                 FROM plugin_gil_snapshot
                 WHERE owner = $1 AND observed_at >= $2
                 ORDER BY character_id, observed_at ASC",
                vec![owner.into(), since.into()],
            )
            .await?
            {
                let cid: i64 = row.try_get("", "character_id")?;
                if !baselines.contains_key(&cid) {
                    firsts.insert(cid, row.try_get("", "total")?);
                }
            }
        }
    } else {
        // All-time: prefer the earliest daily record, refined by the earliest
        // retained intraday snapshot if it falls on or before the first daily day.
        let mut first_days: HashMap<i64, NaiveDate> = HashMap::new();
        for row in query(
            txn,
            "SELECT DISTINCT ON (character_id) character_id, day, (pocket_gil + retainer_gil) AS total
             FROM plugin_gil_daily_balance
             WHERE owner = $1
             ORDER BY character_id, day ASC",
            vec![owner.into()],
        )
        .await?
        {
            let cid: i64 = row.try_get("", "character_id")?;
            first_days.insert(cid, row.try_get("", "day")?);
            firsts.insert(cid, row.try_get("", "total")?);
        }
        for row in query(
            txn,
            "SELECT DISTINCT ON (character_id) character_id, (observed_at AT TIME ZONE 'UTC')::date AS day, (pocket_gil + retainer_gil) AS total
             FROM plugin_gil_snapshot
             WHERE owner = $1
             ORDER BY character_id, observed_at ASC",
            vec![owner.into()],
        )
        .await?
        {
            let cid: i64 = row.try_get("", "character_id")?;
            let snap_day: NaiveDate = row.try_get("", "day")?;
            if first_days.get(&cid).is_none_or(|d| snap_day <= *d) {
                firsts.insert(cid, row.try_get("", "total")?);
            }
        }
    }

    let mut result = HashMap::new();
    for c in chars {
        if c.gil_observed_at.is_none() {
            result.insert(c.id, 0);
            continue;
        }
        let current = c.pocket_gil.saturating_add(c.retainer_gil);
        let net = compute_character_period_net(
            current,
            baselines.get(&c.id).copied(),
            firsts.get(&c.id).copied(),
        );
        result.insert(c.id, net);
    }
    Ok(result)
}

async fn load_overview_in_txn(txn: &DatabaseTransaction, owner: i64) -> Result<GilOverview> {
    let chars = load_gil_characters(txn, owner).await?;
    let has_data = chars.iter().any(|c| c.gil_observed_at.is_some());
    if chars.is_empty() {
        return Ok(GilOverview::default());
    }
    let now = Utc::now();
    let claimed = claimed_character_map(txn, owner).await?;
    let mut retainers_map = load_retainers_by_character(txn, owner).await?;
    let net_24h_map =
        period_net_for_window(txn, owner, &chars, Some(now - Duration::hours(24)), true).await?;
    let net_7d_map =
        period_net_for_window(txn, owner, &chars, Some(now - Duration::days(7)), true).await?;
    let net_30d_map =
        period_net_for_window(txn, owner, &chars, Some(now - Duration::days(30)), false).await?;

    // Per-character 30d earned/spent for overview cards.
    let since_day = (now - Duration::days(30)).date_naive();
    let mut char_flows: HashMap<i64, (i64, i64)> = HashMap::new();
    for row in query(
        txn,
        "SELECT character_id, category, SUM(earned)::bigint AS earned, SUM(spent)::bigint AS spent
         FROM plugin_gil_daily_category
         WHERE owner = $1 AND day >= $2
         GROUP BY character_id, category",
        vec![owner.into(), since_day.into()],
    )
    .await?
    {
        let cat_str: String = row.try_get("", "category")?;
        if GilCategory::from_db_str(&cat_str).is_some_and(GilCategory::is_transfer) {
            continue;
        }
        let cid: i64 = row.try_get("", "character_id")?;
        let earned: i64 = row.try_get("", "earned")?;
        let spent: i64 = row.try_get("", "spent")?;
        let entry = char_flows.entry(cid).or_insert((0, 0));
        entry.0 = entry.0.saturating_add(earned);
        entry.1 = entry.1.saturating_add(spent);
    }

    let mut total_pocket = 0_i64;
    let mut total_retainer = 0_i64;
    let mut net_24h = 0_i64;
    let mut net_7d = 0_i64;
    let mut net_30d = 0_i64;
    let mut summaries = Vec::with_capacity(chars.len());
    for c in chars {
        let total = c.pocket_gil.saturating_add(c.retainer_gil);
        if c.gil_observed_at.is_some() {
            total_pocket = total_pocket.saturating_add(c.pocket_gil);
            total_retainer = total_retainer.saturating_add(c.retainer_gil);
            net_24h = net_24h.saturating_add(*net_24h_map.get(&c.id).unwrap_or(&0));
            net_7d = net_7d.saturating_add(*net_7d_map.get(&c.id).unwrap_or(&0));
            net_30d = net_30d.saturating_add(*net_30d_map.get(&c.id).unwrap_or(&0));
        }
        let (earned, spent) = char_flows.get(&c.id).copied().unwrap_or((0, 0));
        let claimed_character_id = claimed
            .get(&(c.name.trim().to_lowercase(), c.home_world))
            .copied();
        summaries.push(GilCharacterSummary {
            id: c.id.to_string(),
            name: c.name,
            home_world: c.home_world,
            claimed_character_id,
            gil_enabled: c.gil_enabled,
            gil_epoch: c.gil_epoch,
            pocket_gil: c.pocket_gil,
            retainer_gil: c.retainer_gil,
            total_gil: total,
            retainers: retainers_map.remove(&c.id).unwrap_or_default(),
            period_net: *net_30d_map.get(&c.id).unwrap_or(&0),
            period_earned: earned,
            period_spent: spent,
            last_observed_at: c.gil_observed_at,
        });
    }

    Ok(GilOverview {
        has_data,
        total_gil: total_pocket.saturating_add(total_retainer),
        pocket_gil: total_pocket,
        retainer_gil: total_retainer,
        net_24h,
        net_7d,
        net_30d,
        characters: summaries,
    })
}

async fn update_gil_consent_in_txn(
    txn: &DatabaseTransaction,
    owner: i64,
    character_id: i64,
    update: &GilConsentUpdate,
) -> Result<GilOverview> {
    let row = one(
        txn,
        "SELECT gil_enabled FROM plugin_character WHERE owner=$1 AND id=$2 FOR UPDATE",
        vec![owner.into(), character_id.into()],
    )
    .await?;
    let current_enabled: bool = row.try_get("", "gil_enabled")?;
    if current_enabled != update.enabled || update.delete_history {
        exec(
            txn,
            "UPDATE plugin_character SET gil_enabled=$1, gil_epoch=gil_epoch+1 WHERE owner=$2 AND id=$3",
            vec![update.enabled.into(), owner.into(), character_id.into()],
        )
        .await?;
    }
    if update.delete_history {
        for sql in [
            "DELETE FROM plugin_gil_retainer WHERE owner=$1 AND character_id=$2",
            "DELETE FROM plugin_gil_snapshot WHERE owner=$1 AND character_id=$2",
            "DELETE FROM plugin_gil_event WHERE owner=$1 AND character_id=$2",
            "DELETE FROM plugin_gil_daily_balance WHERE owner=$1 AND character_id=$2",
            "DELETE FROM plugin_gil_daily_category WHERE owner=$1 AND character_id=$2",
        ] {
            exec(txn, sql, vec![owner.into(), character_id.into()]).await?;
        }
        exec(
            txn,
            "UPDATE plugin_character SET pocket_gil=0, retainer_gil=0, gil_observed_at=NULL WHERE owner=$1 AND id=$2",
            vec![owner.into(), character_id.into()],
        )
        .await?;
        exec(
            txn,
            "DELETE FROM plugin_operation WHERE owner=$1 AND kind='gil_sync'",
            vec![owner.into()],
        )
        .await?;
    }
    load_overview_in_txn(txn, owner).await
}

struct LedgerFilter {
    character: Option<i64>,
    since: Option<DateTime<Utc>>,
    include_transfers: bool,
    /// Empty means every category.
    categories: Vec<GilCategory>,
    search: String,
    item_ids: Vec<i32>,
    limit: i64,
    offset: i64,
}

/// Newest first, with one row per matched sale. The website and the plugin
/// read the same ledger through this query.
async fn ledger_events_in_txn(
    txn: &DatabaseTransaction,
    owner: i64,
    filter: LedgerFilter,
) -> Result<(Vec<GilLedgerEvent>, bool)> {
    // Keep every filter combination on the same owner-bound join. strpos
    // treats % and _ as literal name text.
    let rows = query(
        txn,
        "SELECT e.id, e.character_id, c.name AS character_name, c.home_world,
                e.observed_at, e.category, e.pocket_delta,
                coalesce(line.amount, e.retainer_delta) AS retainer_delta,
                coalesce(line.amount, e.net_delta) AS net_delta, e.retainer_name,
                coalesce(line.item_id, e.item_id) AS item_id, coalesce(line.hq, e.hq) AS hq,
                coalesce(line.quantity, e.quantity) AS quantity, line.source, line.sold_at, line.ordinality
         FROM plugin_gil_event e
         LEFT JOIN LATERAL ROWS FROM (jsonb_to_recordset(e.sale_lines) AS
             (amount bigint, item_id integer, hq boolean, quantity integer, source text, sold_at timestamptz))
             WITH ORDINALITY AS line ON true
         JOIN plugin_character c ON c.owner = e.owner AND c.id = e.character_id
         WHERE e.owner=$1
           AND ($2::bigint IS NULL OR e.character_id=$2)
           AND ($3::timestamptz IS NULL OR e.observed_at >= $3)
           AND ($4 OR e.category NOT IN ('retainer_transfer', 'fc_chest'))
           AND (cardinality($5::text[])=0 OR e.category=ANY($5))
           AND ($6::text='' OR strpos(lower(c.name), lower($6))>0
                OR strpos(lower(e.retainer_name), lower($6))>0
                OR coalesce(line.item_id, e.item_id)=ANY($7::integer[]))
         ORDER BY e.observed_at DESC, e.id DESC, line.ordinality
         LIMIT $8 OFFSET $9",
        vec![
            owner.into(),
            filter.character.into(),
            filter.since.into(),
            filter.include_transfers.into(),
            filter
                .categories
                .iter()
                .map(|c| c.as_str().to_owned())
                .collect::<Vec<_>>()
                .into(),
            filter.search.into(),
            filter.item_ids.into(),
            (filter.limit + 1).into(),
            filter.offset.into(),
        ],
    )
    .await?;
    let limit = filter.limit as usize;
    let has_more = rows.len() > limit;
    let mut events = Vec::with_capacity(rows.len().min(limit));
    for row in rows.into_iter().take(limit) {
        let cat_str: String = row.try_get("", "category")?;
        let category = GilCategory::from_db_str(&cat_str).unwrap_or(GilCategory::Other);
        let id = row.try_get::<i64>("", "id")?.to_string();
        events.push(GilLedgerEvent {
            id: match row.try_get::<Option<i64>>("", "ordinality")? {
                Some(index) => format!("{id}-{index}"),
                None => id,
            },
            sale_source: match row.try_get::<Option<String>>("", "source")?.as_deref() {
                Some("history") => Some(GilSaleSource::History),
                Some("notification") => Some(GilSaleSource::Notification),
                Some("inferred") => Some(GilSaleSource::Inferred),
                _ => None,
            },
            sold_at: row.try_get("", "sold_at")?,
            character_id: row.try_get::<i64>("", "character_id")?.to_string(),
            character_name: row.try_get("", "character_name")?,
            home_world: row.try_get("", "home_world")?,
            observed_at: row.try_get("", "observed_at")?,
            category,
            pocket_delta: row.try_get("", "pocket_delta")?,
            retainer_delta: row.try_get("", "retainer_delta")?,
            net_delta: row.try_get("", "net_delta")?,
            retainer_name: row.try_get("", "retainer_name")?,
            item_id: row.try_get("", "item_id")?,
            hq: row.try_get("", "hq")?,
            quantity: row.try_get("", "quantity")?,
        });
    }
    Ok((events, has_more))
}

impl UltrosDb {
    /// Plugin bearer ingest: auto-enrolls logged-in character (bounded at 32
    /// characters/account), enforces `gil_enabled` and `gil_epoch`, deduplicates
    /// batches/snapshots/events, and maintains indefinite daily rollups.
    pub async fn sync_plugin_gil(
        &self,
        principal: &PluginPrincipal,
        keys: &PluginKeys,
        batch: &GilSyncBatch,
    ) -> Result<GilSyncReceipt> {
        let now = Utc::now();
        validate_sync_batch(batch, now)?;
        let hash = digest(
            &serde_json::to_vec(batch).map_err(|_| PluginError::Invalid("invalid_gil_batch"))?,
        );
        let txn = self.db.begin().await?;
        authorize(&txn, principal, Some("gil:write")).await?;

        if let Some(response) =
            gil_receipt(&txn, principal.owner, &batch.operation_id, &hash).await?
        {
            return serde_json::from_value(response).map_err(|_| PluginError::Storage);
        }

        let owner = principal.owner;
        let char_fp = keys.private_fingerprint(owner, "character", &batch.character_content_id)?;
        let existing = query(
            &txn,
            "SELECT id, gil_enabled, gil_epoch, pocket_gil, retainer_gil, gil_observed_at
             FROM plugin_character
             WHERE owner=$1 AND fingerprint=$2
             FOR UPDATE",
            vec![owner.into(), char_fp.clone().into()],
        )
        .await?;

        let (char_id, gil_epoch, mut latest_pocket, mut latest_retainer, mut latest_obs) =
            if let Some(row) = existing.first() {
                let id: i64 = row.try_get("", "id")?;
                let enabled: bool = row.try_get("", "gil_enabled")?;
                let epoch: i64 = row.try_get("", "gil_epoch")?;
                if !enabled {
                    return Err(PluginError::Conflict("gil_consent_paused"));
                }
                if batch.gil_epoch.is_some_and(|sent| sent != epoch) {
                    return Err(PluginError::Conflict("gil_consent_changed"));
                }
                exec(
                    &txn,
                    "UPDATE plugin_character SET name=$1, home_world=$2, observed_at=now() WHERE owner=$3 AND id=$4",
                    vec![
                        batch.character_name.clone().into(),
                        batch.home_world.into(),
                        owner.into(),
                        id.into(),
                    ],
                )
                .await?;
                (
                    id,
                    epoch,
                    row.try_get::<i64>("", "pocket_gil")?,
                    row.try_get::<i64>("", "retainer_gil")?,
                    row.try_get::<Option<DateTime<Utc>>>("", "gil_observed_at")?,
                )
            } else {
                if batch.gil_epoch.is_some_and(|sent| sent != 0) {
                    return Err(PluginError::Conflict("gil_consent_changed"));
                }
                let count: i64 = one(
                    &txn,
                    "SELECT count(*)::bigint AS n FROM plugin_character WHERE owner=$1",
                    vec![owner.into()],
                )
                .await?
                .try_get("", "n")?;
                if count >= 32 {
                    return Err(PluginError::Conflict("character_limit_reached"));
                }
                let id: i64 = one(
                    &txn,
                    "INSERT INTO plugin_character(owner, fingerprint, name, home_world)
                     VALUES($1, $2, $3, $4)
                     RETURNING id",
                    vec![
                        owner.into(),
                        char_fp.into(),
                        batch.character_name.clone().into(),
                        batch.home_world.into(),
                    ],
                )
                .await?
                .try_get("", "id")?;
                (id, 0_i64, 0_i64, 0_i64, None)
            };

        // Determine latest retainer observation timestamp so out-of-order older
        // bell snapshots never clobber newer per-retainer balances.
        let mut latest_retainer_obs: Option<DateTime<Utc>> = query(
            &txn,
            "SELECT max(observed_at) AS ts FROM plugin_gil_retainer WHERE owner=$1 AND character_id=$2",
            vec![owner.into(), char_id.into()],
        )
        .await?
        .first()
        .and_then(|r| r.try_get::<Option<DateTime<Utc>>>("", "ts").ok())
        .flatten();

        let mut sorted_snaps = batch.snapshots.clone();
        sorted_snaps.sort_by_key(|s| s.observed_at);

        let mut accepted_snapshots = 0usize;
        for snap in &sorted_snaps {
            let snap_retainer_total = if let Some(retainers) = &snap.retainers {
                let sum = retainers
                    .iter()
                    .try_fold(0_i64, |acc, r| acc.checked_add(r.gil))
                    .ok_or(PluginError::Invalid("invalid_gil_retainer"))?;
                if latest_retainer_obs.is_none_or(|ts| snap.observed_at >= ts) {
                    let first_retainer_discovery = latest_retainer_obs.is_none();
                    let mut fps = Vec::with_capacity(retainers.len());
                    for r in retainers {
                        let r_fp = keys.private_fingerprint(owner, "retainer", &r.content_id)?;
                        exec(
                            &txn,
                            "INSERT INTO plugin_gil_retainer(owner, character_id, fingerprint, name, gil, observed_at)
                             VALUES($1, $2, $3, $4, $5, $6)
                             ON CONFLICT(owner, character_id, fingerprint) DO UPDATE
                             SET name=excluded.name, gil=excluded.gil, observed_at=excluded.observed_at",
                            vec![
                                owner.into(),
                                char_id.into(),
                                r_fp.clone().into(),
                                r.name.clone().into(),
                                r.gil.into(),
                                snap.observed_at.into(),
                            ],
                        )
                        .await?;
                        fps.push(r_fp);
                    }
                    // Remove any retainers no longer in the complete bell roster.
                    let existing_retainers = query(
                        &txn,
                        "SELECT id, fingerprint FROM plugin_gil_retainer WHERE owner=$1 AND character_id=$2",
                        vec![owner.into(), char_id.into()],
                    )
                    .await?;
                    for er in existing_retainers {
                        let er_fp: Vec<u8> = er.try_get("", "fingerprint")?;
                        if !fps.iter().any(|fp| fp == &er_fp) {
                            let er_id: i64 = er.try_get("", "id")?;
                            exec(
                                &txn,
                                "DELETE FROM plugin_gil_retainer WHERE owner=$1 AND id=$2",
                                vec![owner.into(), er_id.into()],
                            )
                            .await?;
                        }
                    }
                    // When retainers are discovered for the very first time for a
                    // character, backfill their starting retainer balance onto prior
                    // pocket-only baselines so initial discovery isn't counted as earnings.
                    if first_retainer_discovery && sum > 0 {
                        exec(
                            &txn,
                            "UPDATE plugin_gil_snapshot SET retainer_gil=$1
                             WHERE owner=$2 AND character_id=$3 AND retainer_gil=0 AND observed_at < $4",
                            vec![sum.into(), owner.into(), char_id.into(), snap.observed_at.into()],
                        )
                        .await?;
                        exec(
                            &txn,
                            "UPDATE plugin_gil_daily_balance SET retainer_gil=$1
                             WHERE owner=$2 AND character_id=$3 AND retainer_gil=0 AND last_observed_at < $4",
                            vec![sum.into(), owner.into(), char_id.into(), snap.observed_at.into()],
                        )
                        .await?;
                    }
                    latest_retainer_obs = Some(snap.observed_at);
                }
                sum
            } else {
                latest_retainer
            };

            let inserted = query(
                &txn,
                "INSERT INTO plugin_gil_snapshot(owner, character_id, client_id, pocket_gil, retainer_gil, observed_at, bell, sale_evidence)
                 VALUES($1, $2, $3, $4, $5, $6, $7, $8)
                 ON CONFLICT(owner, character_id, client_id) DO NOTHING
                 RETURNING id",
                vec![
                    owner.into(),
                    char_id.into(),
                    snap.snapshot_id.clone().into(),
                    snap.pocket_gil.into(),
                    snap_retainer_total.into(),
                    snap.observed_at.into(),
                    snap.retainers.is_some().into(),
                    (!snap.sales.is_empty()).then(|| json!(snap.sales)).into(),
                ],
            )
            .await?;
            if !inserted.is_empty() {
                accepted_snapshots += 1;
            }

            let day = snap.observed_at.date_naive();
            exec(
                &txn,
                "INSERT INTO plugin_gil_daily_balance(owner, character_id, day, pocket_gil, retainer_gil, last_observed_at)
                 VALUES($1, $2, $3, $4, $5, $6)
                 ON CONFLICT(owner, character_id, day) DO UPDATE
                 SET pocket_gil = CASE WHEN excluded.last_observed_at >= plugin_gil_daily_balance.last_observed_at THEN excluded.pocket_gil ELSE plugin_gil_daily_balance.pocket_gil END,
                     retainer_gil = CASE WHEN excluded.last_observed_at >= plugin_gil_daily_balance.last_observed_at THEN excluded.retainer_gil ELSE plugin_gil_daily_balance.retainer_gil END,
                     last_observed_at = GREATEST(plugin_gil_daily_balance.last_observed_at, excluded.last_observed_at)",
                vec![
                    owner.into(),
                    char_id.into(),
                    day.into(),
                    snap.pocket_gil.into(),
                    snap_retainer_total.into(),
                    snap.observed_at.into(),
                ],
            )
            .await?;

            if latest_obs.is_none_or(|ts| snap.observed_at >= ts) {
                latest_pocket = snap.pocket_gil;
                latest_retainer = snap_retainer_total;
                latest_obs = Some(snap.observed_at);
            }
        }

        if let Some(ts) = latest_obs {
            exec(
                &txn,
                "UPDATE plugin_character
                 SET pocket_gil=$1, retainer_gil=$2, gil_observed_at=$3
                 WHERE owner=$4 AND id=$5",
                vec![
                    latest_pocket.into(),
                    latest_retainer.into(),
                    ts.into(),
                    owner.into(),
                    char_id.into(),
                ],
            )
            .await?;
        }

        let mut accepted_events = 0usize;
        for ev in &batch.events {
            let net_delta = ev
                .pocket_delta
                .checked_add(ev.retainer_delta)
                .ok_or(PluginError::Invalid("invalid_gil_event"))?;
            let cat = ev.category.as_str();
            let inserted = query(
                &txn,
                "INSERT INTO plugin_gil_event(owner, character_id, client_id, category, pocket_delta, retainer_delta, net_delta, retainer_name, item_id, hq, quantity, observed_at)
                 VALUES($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
                 ON CONFLICT(owner, character_id, client_id) DO NOTHING
                 RETURNING id",
                vec![
                    owner.into(),
                    char_id.into(),
                    ev.event_id.clone().into(),
                    cat.into(),
                    ev.pocket_delta.into(),
                    ev.retainer_delta.into(),
                    net_delta.into(),
                    ev.retainer_name.clone().into(),
                    ev.item_id.into(),
                    ev.hq.into(),
                    ev.quantity.into(),
                    ev.observed_at.into(),
                ],
            )
            .await?;
            if !inserted.is_empty() {
                accepted_events += 1;
                let day = ev.observed_at.date_naive();
                let earned = net_delta.max(0);
                let spent = (-net_delta).max(0);
                exec(
                    &txn,
                    "INSERT INTO plugin_gil_daily_category(owner, character_id, day, category, earned, spent, net, event_count)
                     VALUES($1, $2, $3, $4, $5, $6, $7, 1)
                     ON CONFLICT(owner, character_id, day, category) DO UPDATE
                     SET earned = plugin_gil_daily_category.earned + excluded.earned,
                         spent = plugin_gil_daily_category.spent + excluded.spent,
                         net = plugin_gil_daily_category.net + excluded.net,
                         event_count = plugin_gil_daily_category.event_count + 1",
                    vec![
                        owner.into(),
                        char_id.into(),
                        day.into(),
                        cat.into(),
                        earned.into(),
                        spent.into(),
                        net_delta.into(),
                    ],
                )
                .await?;
            }
        }

        if (accepted_snapshots > 0
            && batch
                .snapshots
                .iter()
                .any(|s| s.retainers.is_some() || !s.sales.is_empty()))
            || (accepted_events > 0
                && batch
                    .events
                    .iter()
                    .any(|e| e.category == GilCategory::RetainerSale))
        {
            super::gil_sales::reconcile(&txn, owner, char_id).await?;
        }

        let receipt = GilSyncReceipt {
            character_id: char_id.to_string(),
            gil_epoch,
            accepted_snapshots,
            accepted_events,
            pocket_gil: latest_pocket,
            retainer_gil: latest_retainer,
            total_gil: latest_pocket.saturating_add(latest_retainer),
        };

        exec(
            &txn,
            "INSERT INTO plugin_operation(owner, kind, id, body_hash, response) VALUES($1, 'gil_sync', $2, $3, $4)",
            vec![
                owner.into(),
                batch.operation_id.clone().into(),
                hash.into(),
                json!(receipt).into(),
            ],
        )
        .await?;

        txn.commit().await?;
        Ok(receipt)
    }

    pub async fn plugin_gil_overview(&self, principal: &PluginPrincipal) -> Result<GilOverview> {
        let txn = self.db.begin().await?;
        authorize(&txn, principal, Some("gil:read")).await?;
        let result = load_overview_in_txn(&txn, principal.owner).await?;
        txn.commit().await?;
        Ok(result)
    }

    /// A page of the ledger the website shows, for the in-game Gil tab.
    pub async fn plugin_gil_ledger(
        &self,
        principal: &PluginPrincipal,
        request: &GilLedgerRequest,
    ) -> Result<GilLedgerResponse> {
        let invalid = || PluginError::Invalid("invalid_gil_ledger_request");
        let limit = request.limit.unwrap_or(50);
        if !(1..=MAX_LEDGER_LIMIT).contains(&limit)
            || !(0..=MAX_LEDGER_OFFSET).contains(&request.offset)
            || request.categories.len() > GilCategory::ALL.len()
        {
            return Err(invalid());
        }
        let character = request
            .character_id
            .as_ref()
            .map(|id| id.parse::<i64>())
            .transpose()
            .map_err(|_| invalid())?;
        let txn = self.db.begin().await?;
        authorize(&txn, principal, Some("gil:read")).await?;
        let (events, has_more) = ledger_events_in_txn(
            &txn,
            principal.owner,
            LedgerFilter {
                character,
                since: None,
                include_transfers: request.include_transfers
                    || request.categories.iter().any(|c| c.is_transfer()),
                categories: request.categories.clone(),
                search: String::new(),
                item_ids: Vec::new(),
                limit,
                offset: request.offset,
            },
        )
        .await?;
        txn.commit().await?;
        Ok(GilLedgerResponse { events, has_more })
    }

    pub async fn set_plugin_gil_consent(
        &self,
        principal: &PluginPrincipal,
        character_id: i64,
        update: &GilConsentUpdate,
    ) -> Result<GilOverview> {
        let txn = self.db.begin().await?;
        authorize(&txn, principal, Some("gil:write")).await?;
        let result = update_gil_consent_in_txn(&txn, principal.owner, character_id, update).await?;
        txn.commit().await?;
        Ok(result)
    }

    /// The site's navigation only needs GilOverview::has_data. Avoid opening
    /// a transaction and rolling up three periods of balances for every page.
    pub async fn has_gil_history(&self, owner: i64) -> Result<bool> {
        let result = one(
            &self.db,
            "SELECT EXISTS(SELECT 1 FROM plugin_character
             WHERE owner=$1 AND gil_observed_at IS NOT NULL) AS has_data",
            vec![owner.into()],
        )
        .await?;
        Ok(result.try_get("", "has_data")?)
    }

    pub async fn user_gil_overview(&self, owner: i64) -> Result<GilOverview> {
        let txn = self.db.begin().await?;
        let result = load_overview_in_txn(&txn, owner).await?;
        txn.commit().await?;
        Ok(result)
    }

    pub async fn set_user_gil_consent(
        &self,
        owner: i64,
        character_id: i64,
        update: &GilConsentUpdate,
    ) -> Result<GilOverview> {
        let txn = self.db.begin().await?;
        lock_account(&txn, owner).await?;
        let result = update_gil_consent_in_txn(&txn, owner, character_id, update).await?;
        txn.commit().await?;
        Ok(result)
    }

    pub async fn delete_all_user_gil_history(&self, owner: i64) -> Result<GilOverview> {
        let txn = self.db.begin().await?;
        lock_account(&txn, owner).await?;
        for sql in [
            "DELETE FROM plugin_gil_retainer WHERE owner=$1",
            "DELETE FROM plugin_gil_snapshot WHERE owner=$1",
            "DELETE FROM plugin_gil_event WHERE owner=$1",
            "DELETE FROM plugin_gil_daily_balance WHERE owner=$1",
            "DELETE FROM plugin_gil_daily_category WHERE owner=$1",
            "DELETE FROM plugin_operation WHERE owner=$1 AND kind='gil_sync'",
        ] {
            exec(&txn, sql, vec![owner.into()]).await?;
        }
        exec(
            &txn,
            "UPDATE plugin_character
             SET gil_enabled=false, gil_epoch=gil_epoch+1, pocket_gil=0, retainer_gil=0, gil_observed_at=NULL
             WHERE owner=$1 AND (gil_observed_at IS NOT NULL OR gil_epoch > 0 OR NOT gil_enabled)",
            vec![owner.into()],
        )
        .await?;
        let result = load_overview_in_txn(&txn, owner).await?;
        txn.commit().await?;
        Ok(result)
    }

    pub async fn user_gil_dashboard(
        &self,
        owner: i64,
        range: GilTimeframe,
        character_filter: Option<i64>,
        include_transfers: bool,
        limit: i64,
        offset: i64,
    ) -> Result<GilDashboardResponse> {
        self.user_gil_dashboard_filtered(
            owner,
            range,
            character_filter,
            include_transfers,
            GilLedgerPage {
                limit,
                offset,
                ..Default::default()
            },
        )
        .await
    }

    pub async fn user_gil_dashboard_filtered(
        &self,
        owner: i64,
        range: GilTimeframe,
        character_filter: Option<i64>,
        include_transfers: bool,
        ledger: GilLedgerPage,
    ) -> Result<GilDashboardResponse> {
        let limit = ledger.limit.clamp(1, MAX_LEDGER_LIMIT);
        let offset = ledger.offset.max(0);
        let txn = self.db.begin().await?;
        let all_chars = load_gil_characters(&txn, owner).await?;
        let has_data = all_chars.iter().any(|c| c.gil_observed_at.is_some());
        if all_chars.is_empty() {
            txn.commit().await?;
            return Ok(GilDashboardResponse {
                range,
                has_data: false,
                total_gil: 0,
                pocket_gil: 0,
                retainer_gil: 0,
                period_net: 0,
                period_earned: 0,
                period_spent: 0,
                daily_avg_net: 0,
                characters: vec![],
                account_series: vec![],
                character_series: vec![],
                daily_net: vec![],
                categories: vec![],
                events: vec![],
                has_more_events: false,
            });
        }

        let now = Utc::now();
        let cutoff = range.days().map(|d| now - Duration::days(d));
        let use_intraday = matches!(range, GilTimeframe::Day | GilTimeframe::Week);
        let claimed = claimed_character_map(&txn, owner).await?;
        let mut retainers_map = load_retainers_by_character(&txn, owner).await?;
        let period_net_map =
            period_net_for_window(&txn, owner, &all_chars, cutoff, use_intraday).await?;

        // Filtered set for charts, KPIs, categories, and ledger.
        let active_chars: Vec<&CharRow> = all_chars
            .iter()
            .filter(|c| character_filter.is_none_or(|cid| c.id == cid))
            .collect();

        // Build per-character & account balance series.
        let mut series_inputs = Vec::with_capacity(active_chars.len());
        if use_intraday {
            let since = cutoff.expect("intraday windows always have a cutoff");
            let mut base_map: HashMap<i64, GilBalancePoint> = HashMap::new();
            for row in query(
                &txn,
                "SELECT DISTINCT ON (character_id) character_id, pocket_gil, retainer_gil, observed_at
                 FROM plugin_gil_snapshot
                 WHERE owner=$1 AND observed_at < $2
                 ORDER BY character_id, observed_at DESC",
                vec![owner.into(), since.into()],
            )
            .await?
            {
                let cid: i64 = row.try_get("", "character_id")?;
                let pocket: i64 = row.try_get("", "pocket_gil")?;
                let retainer: i64 = row.try_get("", "retainer_gil")?;
                base_map.insert(
                    cid,
                    GilBalancePoint {
                        timestamp: row.try_get("", "observed_at")?,
                        pocket_gil: pocket,
                        retainer_gil: retainer,
                        total_gil: pocket.saturating_add(retainer),
                    },
                );
            }
            let mut pts_map: HashMap<i64, Vec<GilBalancePoint>> = HashMap::new();
            for row in query(
                &txn,
                "SELECT character_id, pocket_gil, retainer_gil, observed_at
                 FROM plugin_gil_snapshot
                 WHERE owner=$1 AND observed_at >= $2
                 ORDER BY observed_at ASC, id ASC",
                vec![owner.into(), since.into()],
            )
            .await?
            {
                let cid: i64 = row.try_get("", "character_id")?;
                let pocket: i64 = row.try_get("", "pocket_gil")?;
                let retainer: i64 = row.try_get("", "retainer_gil")?;
                pts_map.entry(cid).or_default().push(GilBalancePoint {
                    timestamp: row.try_get("", "observed_at")?,
                    pocket_gil: pocket,
                    retainer_gil: retainer,
                    total_gil: pocket.saturating_add(retainer),
                });
            }
            for c in &active_chars {
                if c.gil_observed_at.is_none() {
                    continue;
                }
                let mut baseline = base_map.remove(&c.id);
                let points = pts_map.remove(&c.id).unwrap_or_default();
                if baseline.is_none() && points.is_empty() {
                    baseline = c.gil_observed_at.map(|ts| GilBalancePoint {
                        timestamp: ts,
                        pocket_gil: c.pocket_gil,
                        retainer_gil: c.retainer_gil,
                        total_gil: c.pocket_gil.saturating_add(c.retainer_gil),
                    });
                }
                series_inputs.push(CharacterSeriesInput {
                    character_id: c.id.to_string(),
                    name: c.name.clone(),
                    home_world: c.home_world,
                    baseline,
                    points,
                });
            }
        } else {
            let since_day = cutoff.map(|ts| ts.date_naive());
            let mut base_map: HashMap<i64, GilBalancePoint> = HashMap::new();
            if let Some(day) = since_day {
                for row in query(
                    &txn,
                    "SELECT DISTINCT ON (character_id) character_id, pocket_gil, retainer_gil, last_observed_at
                     FROM plugin_gil_daily_balance
                     WHERE owner=$1 AND day < $2
                     ORDER BY character_id, day DESC",
                    vec![owner.into(), day.into()],
                )
                .await?
                {
                    let cid: i64 = row.try_get("", "character_id")?;
                    let pocket: i64 = row.try_get("", "pocket_gil")?;
                    let retainer: i64 = row.try_get("", "retainer_gil")?;
                    base_map.insert(
                        cid,
                        GilBalancePoint {
                            timestamp: row.try_get("", "last_observed_at")?,
                            pocket_gil: pocket,
                            retainer_gil: retainer,
                            total_gil: pocket.saturating_add(retainer),
                        },
                    );
                }
            }
            let daily_rows = if let Some(day) = since_day {
                query(
                    &txn,
                    "SELECT character_id, day, pocket_gil, retainer_gil
                     FROM plugin_gil_daily_balance
                     WHERE owner=$1 AND day >= $2
                     ORDER BY day ASC",
                    vec![owner.into(), day.into()],
                )
                .await?
            } else {
                query(
                    &txn,
                    "SELECT character_id, day, pocket_gil, retainer_gil
                     FROM plugin_gil_daily_balance
                     WHERE owner=$1
                     ORDER BY day ASC",
                    vec![owner.into()],
                )
                .await?
            };
            let mut pts_map: HashMap<i64, Vec<GilBalancePoint>> = HashMap::new();
            for row in daily_rows {
                let cid: i64 = row.try_get("", "character_id")?;
                let day: NaiveDate = row.try_get("", "day")?;
                let ts = Utc.from_utc_datetime(&day.and_hms_opt(12, 0, 0).expect("valid noon"));
                let pocket: i64 = row.try_get("", "pocket_gil")?;
                let retainer: i64 = row.try_get("", "retainer_gil")?;
                pts_map.entry(cid).or_default().push(GilBalancePoint {
                    timestamp: ts,
                    pocket_gil: pocket,
                    retainer_gil: retainer,
                    total_gil: pocket.saturating_add(retainer),
                });
            }
            for c in &active_chars {
                if c.gil_observed_at.is_none() {
                    continue;
                }
                let mut baseline = base_map.remove(&c.id);
                let points = pts_map.remove(&c.id).unwrap_or_default();
                if baseline.is_none() && points.is_empty() {
                    baseline = c.gil_observed_at.map(|ts| GilBalancePoint {
                        timestamp: ts,
                        pocket_gil: c.pocket_gil,
                        retainer_gil: c.retainer_gil,
                        total_gil: c.pocket_gil.saturating_add(c.retainer_gil),
                    });
                }
                series_inputs.push(CharacterSeriesInput {
                    character_id: c.id.to_string(),
                    name: c.name.clone(),
                    home_world: c.home_world,
                    baseline,
                    points,
                });
            }
        }

        let (raw_account_series, raw_character_series) = build_balance_series(&series_inputs);
        let account_series = downsample_points(raw_account_series, 180);
        let character_series = raw_character_series
            .into_iter()
            .map(|s| GilCharacterSeries {
                points: downsample_points(s.points, 180),
                ..s
            })
            .collect();

        // Daily net bars + category totals + per-character earned/spent.
        let cat_rows = if let Some(since) = cutoff {
            if matches!(range, GilTimeframe::Day) {
                query(
                    &txn,
                    "SELECT character_id, (observed_at AT TIME ZONE 'UTC')::date AS day, category,
                            SUM(GREATEST(net_delta, 0))::bigint AS earned,
                            SUM(GREATEST(-net_delta, 0))::bigint AS spent,
                            SUM(net_delta)::bigint AS net,
                            COUNT(*)::bigint AS event_count
                     FROM plugin_gil_event
                     WHERE owner=$1 AND observed_at >= $2
                     GROUP BY character_id, (observed_at AT TIME ZONE 'UTC')::date, category
                     ORDER BY day ASC",
                    vec![owner.into(), since.into()],
                )
                .await?
            } else {
                query(
                    &txn,
                    "SELECT character_id, day, category, earned, spent, net, event_count
                     FROM plugin_gil_daily_category
                     WHERE owner=$1 AND day >= $2
                     ORDER BY day ASC",
                    vec![owner.into(), since.date_naive().into()],
                )
                .await?
            }
        } else {
            query(
                &txn,
                "SELECT character_id, day, category, earned, spent, net, event_count
                 FROM plugin_gil_daily_category
                 WHERE owner=$1
                 ORDER BY day ASC",
                vec![owner.into()],
            )
            .await?
        };

        let mut char_flows: HashMap<i64, (i64, i64)> = HashMap::new();
        let mut daily_map: BTreeMap<NaiveDate, (i64, i64, i64, i64)> = BTreeMap::new();
        let mut cat_map: HashMap<GilCategory, (i64, i64, i64, i64)> = HashMap::new();

        for row in cat_rows {
            let cid: i64 = row.try_get("", "character_id")?;
            let day: NaiveDate = row.try_get("", "day")?;
            let cat_str: String = row.try_get("", "category")?;
            let Some(category) = GilCategory::from_db_str(&cat_str) else {
                continue;
            };
            let earned: i64 = row.try_get("", "earned")?;
            let spent: i64 = row.try_get("", "spent")?;
            let net: i64 = row.try_get("", "net")?;
            let count: i64 = row.try_get("", "event_count")?;

            if include_transfers || !category.is_transfer() {
                let cf = char_flows.entry(cid).or_insert((0, 0));
                cf.0 = cf.0.saturating_add(earned);
                cf.1 = cf.1.saturating_add(spent);
            }

            if character_filter.is_some_and(|filter_id| filter_id != cid) {
                continue;
            }

            let d_entry = daily_map.entry(day).or_insert((0, 0, 0, 0));
            if category.is_transfer() {
                d_entry.3 = d_entry.3.saturating_add(net);
                if include_transfers {
                    d_entry.0 = d_entry.0.saturating_add(net);
                    d_entry.1 = d_entry.1.saturating_add(earned);
                    d_entry.2 = d_entry.2.saturating_add(spent);
                }
            } else {
                d_entry.0 = d_entry.0.saturating_add(net);
                d_entry.1 = d_entry.1.saturating_add(earned);
                d_entry.2 = d_entry.2.saturating_add(spent);
            }

            if include_transfers || !category.is_transfer() {
                let c_entry = cat_map.entry(category).or_insert((0, 0, 0, 0));
                c_entry.0 = c_entry.0.saturating_add(earned);
                c_entry.1 = c_entry.1.saturating_add(spent);
                c_entry.2 = c_entry.2.saturating_add(net);
                c_entry.3 = c_entry.3.saturating_add(count);
            }
        }

        let daily_net: Vec<GilDailyNet> = daily_map
            .into_iter()
            .map(|(day, (net, earned, spent, transfer_net))| GilDailyNet {
                day: day.format("%Y-%m-%d").to_string(),
                net,
                earned,
                spent,
                transfer_net,
            })
            .collect();

        let mut categories: Vec<GilCategoryTotal> = cat_map
            .into_iter()
            .map(|(category, (earned, spent, net, count))| GilCategoryTotal {
                category,
                earned,
                spent,
                net,
                count,
            })
            .collect();
        categories.sort_by(|a, b| {
            (b.earned + b.spent)
                .cmp(&(a.earned + a.spent))
                .then_with(|| a.category.as_str().cmp(b.category.as_str()))
        });

        let period_earned: i64 = categories
            .iter()
            .fold(0_i64, |acc, c| acc.saturating_add(c.earned));
        let period_spent: i64 = categories
            .iter()
            .fold(0_i64, |acc, c| acc.saturating_add(c.spent));

        let (events, has_more_events) = ledger_events_in_txn(
            &txn,
            owner,
            LedgerFilter {
                character: character_filter,
                since: cutoff,
                include_transfers,
                categories: ledger.category.into_iter().collect(),
                search: ledger.search,
                item_ids: ledger.item_ids,
                limit,
                offset,
            },
        )
        .await?;

        let mut total_pocket = 0_i64;
        let mut total_retainer = 0_i64;
        let mut period_net = 0_i64;
        let mut characters = Vec::with_capacity(all_chars.len());
        for c in all_chars {
            let cid = c.id;
            let total = c.pocket_gil.saturating_add(c.retainer_gil);
            let c_net = *period_net_map.get(&cid).unwrap_or(&0);
            if character_filter.is_none_or(|f| f == cid) && c.gil_observed_at.is_some() {
                total_pocket = total_pocket.saturating_add(c.pocket_gil);
                total_retainer = total_retainer.saturating_add(c.retainer_gil);
                period_net = period_net.saturating_add(c_net);
            }
            let (earned, spent) = char_flows.get(&cid).copied().unwrap_or((0, 0));
            let claimed_character_id = claimed
                .get(&(c.name.trim().to_lowercase(), c.home_world))
                .copied();
            characters.push(GilCharacterSummary {
                id: cid.to_string(),
                name: c.name,
                home_world: c.home_world,
                claimed_character_id,
                gil_enabled: c.gil_enabled,
                gil_epoch: c.gil_epoch,
                pocket_gil: c.pocket_gil,
                retainer_gil: c.retainer_gil,
                total_gil: total,
                retainers: retainers_map.remove(&cid).unwrap_or_default(),
                period_net: c_net,
                period_earned: earned,
                period_spent: spent,
                last_observed_at: c.gil_observed_at,
            });
        }

        let span_days = if let Some(first) = account_series.first() {
            let elapsed = (now - first.timestamp).num_days().max(1);
            match range.days() {
                Some(d) => elapsed.min(d).max(1),
                None => elapsed.max(1),
            }
        } else {
            1
        };
        let daily_avg_net = period_net / span_days;

        txn.commit().await?;
        Ok(GilDashboardResponse {
            range,
            has_data,
            total_gil: total_pocket.saturating_add(total_retainer),
            pocket_gil: total_pocket,
            retainer_gil: total_retainer,
            period_net,
            period_earned,
            period_spent,
            daily_avg_net,
            characters,
            account_series,
            character_series,
            daily_net,
            categories,
            events,
            has_more_events,
        })
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    fn ts(secs: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_760_000_000 + secs, 0).unwrap()
    }

    #[test]
    fn carry_forward_series_avoids_dips_when_only_one_alt_logs_in() {
        let char_a = CharacterSeriesInput {
            character_id: "1".into(),
            name: "Alpha".into(),
            home_world: 63,
            baseline: Some(GilBalancePoint {
                timestamp: ts(0),
                pocket_gil: 10_000_000,
                retainer_gil: 0,
                total_gil: 10_000_000,
            }),
            points: vec![GilBalancePoint {
                timestamp: ts(300),
                pocket_gil: 12_000_000,
                retainer_gil: 0,
                total_gil: 12_000_000,
            }],
        };
        let char_b = CharacterSeriesInput {
            character_id: "2".into(),
            name: "Beta".into(),
            home_world: 63,
            baseline: None,
            points: vec![
                GilBalancePoint {
                    timestamp: ts(100),
                    pocket_gil: 5_000_000,
                    retainer_gil: 0,
                    total_gil: 5_000_000,
                },
                GilBalancePoint {
                    timestamp: ts(200),
                    pocket_gil: 6_000_000,
                    retainer_gil: 0,
                    total_gil: 6_000_000,
                },
            ],
        };
        let (account, per_char) = build_balance_series(&[char_a, char_b]);
        assert_eq!(account.len(), 3);
        assert_eq!(account[0].total_gil, 15_000_000); // ts 100: A=10M carried, B=5M
        assert_eq!(account[1].total_gil, 16_000_000); // ts 200: A=10M carried, B=6M
        assert_eq!(account[2].total_gil, 18_000_000); // ts 300: A=12M, B=6M carried
        assert_eq!(per_char.len(), 2);
        assert_eq!(per_char[0].points.len(), 3);
        assert_eq!(per_char[1].points.len(), 3);
    }

    #[test]
    fn period_net_does_not_inflate_when_enrolling_existing_alt_mid_window() {
        // Char A existed prior to window at 50M, now 52M -> +2M
        assert_eq!(
            compute_character_period_net(52_000_000, Some(50_000_000), Some(51_000_000)),
            2_000_000
        );
        // Char B enrolled mid-window at 30M, now 31M -> +1M (NOT +31M!)
        assert_eq!(
            compute_character_period_net(31_000_000, None, Some(30_000_000)),
            1_000_000
        );
        // Transfer 10M from Char A to Char B -> A: -10M, B: +10M -> Account net 0!
        let a_net = compute_character_period_net(40_000_000, Some(50_000_000), None);
        let b_net = compute_character_period_net(40_000_000, Some(30_000_000), None);
        assert_eq!(a_net + b_net, 0);
    }

    #[test]
    fn sync_batch_validation_enforces_bounds_and_timestamps() {
        let now = Utc::now();
        let valid_batch = GilSyncBatch {
            operation_id: "0123456789abcdef0123456789abcdef".into(),
            character_content_id: "1234567890".into(),
            character_name: "Test Warrior".into(),
            home_world: 63,
            gil_epoch: Some(0),
            snapshots: vec![GilSnapshotUpload {
                sales: vec![],
                snapshot_id: "snap0123456789abcdef".into(),
                observed_at: now,
                pocket_gil: 1_500_000,
                retainers: Some(vec![ObservedRetainerGil {
                    content_id: "ret1".into(),
                    name: "Retainer One".into(),
                    gil: 5_000_000,
                }]),
            }],
            events: vec![GilEventUpload {
                event_id: "evnt0123456789abcdef".into(),
                observed_at: now,
                category: GilCategory::MarketPurchase,
                pocket_delta: -50_000,
                retainer_delta: 0,
                retainer_name: None,
                item_id: Some(5056),
                hq: Some(true),
                quantity: Some(10),
            }],
        };
        assert!(validate_sync_batch(&valid_batch, now).is_ok());

        let mut sale = valid_batch.clone();
        sale.snapshots[0].sales.push(GilSaleReceipt {
            item_id: 5057,
            hq: true,
            quantity: Some(10),
            net_gil: 19_000,
            sold_at: now,
            retainer_name: Some("Retainer One".into()),
        });
        assert!(validate_sync_batch(&sale, now).is_ok());
        sale.snapshots[0].sales[0].retainer_name = Some("Unknown".into());
        assert!(validate_sync_batch(&sale, now).is_err());
        sale.snapshots[0].sales[0].retainer_name = None;
        sale.snapshots[0].sales[0].net_gil = 0;
        assert!(validate_sync_batch(&sale, now).is_err());
        sale.snapshots[0].sales[0].net_gil = 1;
        sale.snapshots[0].sales[0].sold_at = now + Duration::seconds(1);
        assert!(validate_sync_batch(&sale, now).is_err());

        let mut empty = valid_batch.clone();
        empty.snapshots.clear();
        empty.events.clear();
        assert!(validate_sync_batch(&empty, now).is_err());

        let mut future = valid_batch.clone();
        future.snapshots[0].observed_at = now + Duration::minutes(10);
        assert!(validate_sync_batch(&future, now).is_err());

        let mut too_rich = valid_batch.clone();
        too_rich.snapshots[0].pocket_gil = MAX_SINGLE_WALLET_GIL + 1;
        assert!(validate_sync_batch(&too_rich, now).is_err());

        let mut zero_delta = valid_batch.clone();
        zero_delta.events[0].pocket_delta = 0;
        zero_delta.events[0].retainer_delta = 0;
        assert!(validate_sync_batch(&zero_delta, now).is_err());
    }
}
