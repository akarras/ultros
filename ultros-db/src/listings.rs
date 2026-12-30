use anyhow::Result;
use futures::Stream;
use itertools::Itertools;
use metrics::{counter, histogram};
use migration::DbErr;
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, DbBackend, DeleteMany, EntityTrait, ExprTrait,
    FromQueryResult, QueryFilter, QuerySelect, Statement,
};
use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};
use tracing::instrument;
use ultros_api_types::{ActiveListing, market_event::ListingSource, retainer::Retainer};
use universalis::{ItemId, ListingView, WorldId};

use crate::{
    UltrosDb,
    common::partial_diff_iterator::PartialDiffIterator,
    entity::{active_listing, retainer},
    long_read::yielding,
};

mod board_summary;
mod board_version;
pub use board_summary::{BoardSummary, FlipOffer, FlipQuote};
pub use board_version::{BoardVersion, StaleBoardSnapshot};

/// Delete the selected rows only if their state still matches the earlier
/// read. An add task can reprice a row after `listings_to_remove_with_identity`
/// checks it; deleting by primary key alone would then erase the new listing.
/// PostgreSQL rechecks this predicate after waiting for a concurrent update.
/// Keep the whole batch in one statement to avoid a pool acquisition per row.
fn delete_unchanged_listings(
    listings: &[active_listing::Model],
) -> Option<DeleteMany<active_listing::Entity>> {
    use active_listing::Column;

    if listings.is_empty() {
        // A no-op remove is the common case (the paired full-board update
        // already deleted the rows); it must not cost a round trip.
        return None;
    }
    let matches = listings
        .iter()
        .fold(Condition::any(), |condition, listing| {
            condition.add(
                Condition::all()
                    .add(Column::Id.eq(listing.id))
                    .add(Column::PricePerUnit.eq(listing.price_per_unit))
                    .add(Column::Quantity.eq(listing.quantity))
                    .add(Column::Hq.eq(listing.hq)),
            )
        });
    Some(active_listing::Entity::delete_many().filter(matches))
}

pub type ListingsWithRetainers = Vec<(active_listing::Model, Option<retainer::Model>)>;

/// What a listing write did to one `active_listing` row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListingChangeKind {
    /// A listing Ultros did not hold before.
    Added,
    /// A `listing_id` Ultros held whose price or quantity changed
    /// (the same predicate as [`view_state_matches_model`]).
    Updated,
    /// A row deleted from `active_listing`.
    Removed,
}

/// One change to the stored board, as observed by a write path. This is the
/// unit the ClickHouse `listing_events` mirror records; the bus payload
/// (`ListingEventData`) cannot serve because it carries no `listing_id` and
/// no previous state.
#[derive(Debug, Clone, PartialEq)]
pub struct ListingChange {
    pub kind: ListingChangeKind,
    /// When Ultros observed the change (stamped after the DB round-trip), not
    /// Universalis' `last_review_time` — that stays on `row.timestamp`.
    pub observed_at: chrono::DateTime<chrono::Utc>,
    /// Post-state for `Added`/`Updated`; the deleted row for `Removed`.
    pub row: active_listing::Model,
    /// Set only for `Updated`.
    pub prev_price_per_unit: Option<i32>,
    /// Set only for `Updated`.
    pub prev_quantity: Option<i32>,
}

impl ListingChange {
    pub fn added(row: active_listing::Model, observed_at: chrono::DateTime<chrono::Utc>) -> Self {
        Self {
            kind: ListingChangeKind::Added,
            observed_at,
            row,
            prev_price_per_unit: None,
            prev_quantity: None,
        }
    }

    pub fn removed(row: active_listing::Model, observed_at: chrono::DateTime<chrono::Utc>) -> Self {
        Self {
            kind: ListingChangeKind::Removed,
            observed_at,
            row,
            prev_price_per_unit: None,
            prev_quantity: None,
        }
    }

    /// `Updated` when the upsert replaced a stored row, `Added` otherwise.
    pub fn upserted(
        row: active_listing::Model,
        previous: Option<&active_listing::Model>,
        observed_at: chrono::DateTime<chrono::Utc>,
    ) -> Self {
        match previous {
            Some(prev) => Self {
                kind: ListingChangeKind::Updated,
                observed_at,
                row,
                prev_price_per_unit: Some(prev.price_per_unit),
                prev_quantity: Some(prev.quantity),
            },
            None => Self::added(row, observed_at),
        }
    }
}

/// Result of one listing write path. `added`/`removed` are the bus payloads
/// (unchanged shape); `changes` is the ClickHouse mirror's input.
#[derive(Debug, Default)]
pub struct ListingWrite {
    pub added: Vec<(ActiveListing, Retainer)>,
    pub removed: Vec<(ActiveListing, Retainer)>,
    pub changes: Vec<ListingChange>,
}

struct ListingData(active_listing::Model, retainer::Model);

/// Sort/compare key for `active_listing::Model`/`retainer::Model` pairs used by
/// `listings_to_remove`: retainer name, price, quantity, hq.
///
/// Deliberately **not** keyed on world. `remove_listings` queries the DB for a
/// single world before diffing, so every row here already shares that world and
/// including it would only add a field for the two sides to disagree about —
/// which is exactly what happened: the key used to lead with world id, and since
/// the websocket never populates it on the incoming side, no DB row ever matched.
fn remove_diff_key_model<'a>(
    listing: &active_listing::Model,
    retainer_name: &'a str,
) -> (&'a str, i32, i32, bool) {
    (
        retainer_name,
        listing.price_per_unit,
        listing.quantity,
        listing.hq,
    )
}

/// Same key, computed from the incoming websocket view.
///
/// Every `Option` here must resolve exactly like the insert path (`write_listing_batch`
/// in lib.rs stores `price_per_unit.unwrap_or(total)` and `quantity.unwrap_or(1)`),
/// otherwise a listing that arrived with a `None` field could never be matched for
/// removal and would linger as a phantom row.
///
/// This is why world id is gone rather than defaulted: Universalis' websocket
/// sends `worldID: null` on every listing in both `listings/add` and
/// `listings/remove` (the world is carried once, on the event envelope). So
/// `world_id.unwrap_or_default()` was always `0` while the DB side held the real
/// world, the tuples could never compare `Equal`, `PartialDiffIterator` never
/// yielded `Same`, and `remove_listings` deleted nothing at all.
fn remove_diff_key_view(listing: &ListingView) -> (&str, i32, i32, bool) {
    (
        listing.retainer_name.as_str(),
        listing.price_per_unit.unwrap_or(listing.total) as i32,
        listing.quantity.unwrap_or(1) as i32,
        listing.hq,
    )
}

// `PartialDiffIterator` drives its merge through these impls; deriving them from
// the same key functions the sorts use makes drift between sort order and merge
// comparator impossible.
impl PartialEq<ListingView> for ListingData {
    fn eq(&self, other: &ListingView) -> bool {
        remove_diff_key_model(&self.0, &self.1.name) == remove_diff_key_view(other)
        // timestamp intentionally ignored
    }
}

impl PartialOrd<ListingView> for ListingData {
    fn partial_cmp(&self, other: &ListingView) -> Option<std::cmp::Ordering> {
        Some(remove_diff_key_model(&self.0, &self.1.name).cmp(&remove_diff_key_view(other)))
    }
}

/// Diffs the DB's current listings against the incoming "listings that no longer
/// exist" view from the websocket, returning the DB rows to delete.
///
/// `PartialDiffIterator` assumes both inputs are already sorted by the same key;
/// duplicate/identical listings are legal (a retainer can have several identical
/// listings), so both sides are sorted here by the exact comparator key before
/// diffing, which also makes the match multiset-correct (each DB row pairs with
/// exactly one incoming row with a matching key, not just a positionally lucky one).
fn listings_to_remove(
    mut db_listings: Vec<(active_listing::Model, retainer::Model)>,
    mut remove_listings: Vec<ListingView>,
) -> Vec<active_listing::Model> {
    db_listings.sort_by(|(a, ar), (b, br)| {
        remove_diff_key_model(a, &ar.name).cmp(&remove_diff_key_model(b, &br.name))
    });
    remove_listings.sort_by(|a, b| remove_diff_key_view(a).cmp(&remove_diff_key_view(b)));

    // Note: when several DB rows share an identical key (a retainer can post
    // duplicate listings), WHICH of their ids get deleted is arbitrary — the
    // websocket stream doesn't carry our row ids, so any n of the m identical
    // rows are equally correct to remove.
    PartialDiffIterator::new(
        db_listings.into_iter().map(|(l, r)| ListingData(l, r)),
        remove_listings.into_iter(),
    )
    .filter_map(|listing| match listing {
        crate::common::partial_diff_iterator::DiffItem::Same(listing, _) => Some(listing.0),
        _ => None,
    })
    .collect()
}

/// Canonical sort/merge key for `update_listings`: hq, quantity, price, retainer
/// name. Used for the incoming-view sort, the existing-db-row sort, and the merge
/// loop's comparator alike, so all three agree on what "equal" means.
fn update_diff_key_view(listing: &ListingView) -> (bool, i32, i32, &str) {
    (
        listing.hq,
        listing.quantity.unwrap_or(1) as i32,
        listing.price_per_unit.unwrap_or(listing.total) as i32,
        listing.retainer_name.as_str(),
    )
}

/// Same key, computed from a DB row + its retainer's name.
fn update_diff_key_model<'a>(
    listing: &active_listing::Model,
    retainer_name: &'a str,
) -> (bool, i32, i32, &'a str) {
    (
        listing.hq,
        listing.quantity,
        listing.price_per_unit,
        retainer_name,
    )
}

struct ListingsDiff {
    added: Vec<ListingView>,
    removed: Vec<(active_listing::Model, Option<retainer::Model>)>,
}

/// Like [`ListingsDiff`], but each added view carries the stored row it
/// replaces when the board re-sent a known `listing_id` with new state.
struct BoardDiff {
    added: Vec<(ListingView, Option<active_listing::Model>)>,
    removed: Vec<(active_listing::Model, Option<retainer::Model>)>,
}

/// Selects the listings from an incremental `listings/add` payload that we don't
/// already hold for this item/world.
///
/// Universalis' `listings/add` is a *delta* — it carries the listings that newly
/// appeared on the board, not a snapshot of it — so this only ever yields rows to
/// insert. Matching reuses [`diff_update_listings`]' `added` side so the
/// "already have it" test is exactly the comparator the full-board path uses,
/// including its multiset handling: a retainer legitimately holding three
/// identical listings when we already store two yields exactly one insert.
///
/// This is the *legacy* content-keyed path: since the identity migration,
/// id-carrying listings are routed through [`listings_to_upsert`] and only
/// id-less views (and id-less DB rows) still go through this diff.
fn listings_to_add(
    listings: Vec<ListingView>,
    existing_items: Vec<(active_listing::Model, Option<retainer::Model>)>,
) -> Vec<ListingView> {
    diff_update_listings(listings, existing_items).added
}

/// Diffs the incoming full listing-board view against the DB's current rows for an
/// item/world, sorting both sides by the same canonical key before merging so the
/// merge loop's comparator matches the sort exactly (previously the merge loop
/// compared fields in a different order than the sort used, causing unchanged
/// listings to be misclassified as add+remove churn).
fn diff_update_listings(
    mut listings: Vec<ListingView>,
    mut existing_items: Vec<(active_listing::Model, Option<retainer::Model>)>,
) -> ListingsDiff {
    listings.sort_by(|a, b| update_diff_key_view(a).cmp(&update_diff_key_view(b)));
    existing_items.sort_by(|(listinga, retainera), (listingb, retainerb)| {
        let retainer_name_a = retainera
            .as_ref()
            .map(|m| m.name.as_str())
            .unwrap_or_default();
        let retainer_name_b = retainerb
            .as_ref()
            .map(|m| m.name.as_str())
            .unwrap_or_default();
        update_diff_key_model(listinga, retainer_name_a)
            .cmp(&update_diff_key_model(listingb, retainer_name_b))
    });

    let mut incoming_iter = listings.into_iter();
    let mut db_iter = existing_items.into_iter();
    // compare each item, then advance the list
    let mut incoming_list = incoming_iter.next();
    let mut db_value = db_iter.next();
    let mut added = vec![];
    let mut removed = vec![];
    loop {
        match (incoming_list, db_value) {
            (Some(list), None) => {
                added.push(list);
                incoming_list = incoming_iter.next();
                db_value = None;
            }
            (None, Some(model)) => {
                removed.push(model);
                incoming_list = None;
                db_value = db_iter.next();
            }
            (Some(list), Some((model, retainer))) => {
                let retainer_name = retainer
                    .as_ref()
                    .map(|r| r.name.as_str())
                    .unwrap_or_default();
                match update_diff_key_view(&list).cmp(&update_diff_key_model(&model, retainer_name))
                {
                    std::cmp::Ordering::Less => {
                        added.push(list);
                        incoming_list = incoming_iter.next();
                        db_value = Some((model, retainer));
                    }
                    std::cmp::Ordering::Equal => {
                        // item in list, keep checking list
                        db_value = db_iter.next();
                        incoming_list = incoming_iter.next();
                    }
                    std::cmp::Ordering::Greater => {
                        removed.push((model, retainer));
                        incoming_list = Some(list);
                        db_value = db_iter.next();
                    }
                }
            }
            (None, None) => {
                // lists exhausted, exit this loop
                break;
            }
        }
    }
    ListingsDiff { added, removed }
}

/// Whether a DB row and an incoming view describe the same listing *state*,
/// for rows already matched by `listing_id`.
///
/// Mirrors Universalis' own change detector, which compares exactly
/// (listingID, pricePerUnit, quantity) — a reprice keeps its listingID and
/// arrives as remove(old state) + add(new state). `hq` is immutable per
/// listing id and included only as a safety net. Cosmetic fields (materia,
/// dye, creator) are deliberately excluded: Universalis emits no events for
/// them, so requiring them to match would turn every REST-refreshed cosmetic
/// difference into spurious churn.
fn view_state_matches_model(view: &ListingView, model: &active_listing::Model) -> bool {
    model.price_per_unit == view.price_per_unit.unwrap_or(view.total) as i32
        && model.quantity == view.quantity.unwrap_or(1) as i32
        && model.hq == view.hq
}

/// Splits DB rows into (identity-carrying, legacy) by `listing_id` presence.
type RowsWithRetainers = Vec<(active_listing::Model, Option<retainer::Model>)>;
fn split_rows_by_identity(rows: RowsWithRetainers) -> (RowsWithRetainers, RowsWithRetainers) {
    rows.into_iter().partition(|(m, _)| m.listing_id.is_some())
}

/// One stable upstream identity has one final state in a payload. Normalize
/// before diffing so a final unchanged occurrence can supersede an earlier
/// reprice. Id-less identical stacks remain separate occurrences.
fn deduplicate_listing_ids(listings: Vec<ListingView>) -> Vec<ListingView> {
    let mut ids = HashSet::new();
    let mut unique: Vec<_> = listings
        .into_iter()
        .rev()
        .filter(|view| {
            view.listing_id
                .as_ref()
                .is_none_or(|id| ids.insert(id.clone()))
        })
        .collect();
    unique.reverse();
    unique
}

/// Selects the listings from a `listings/add` delta that need writing, keyed on
/// `listing_id` where available.
///
/// Per incoming view:
/// - id matches a stored row with identical state → already have it, skip;
/// - id matches a stored row with different state → a reprice; the upsert in
///   `write_listing_batch` updates the row in place;
/// - id matches nothing → fall back to the legacy content diff against rows
///   that have **no** stored id. This is the pre-migration bridge: a re-sent
///   listing we stored before ids existed must not be inserted a second time
///   just because the old row can't be matched by id. Genuinely new listings
///   fall through the content diff and insert (with their id).
///
/// Each entry pairs the view to write with the stored row it replaces —
/// `Some` for a state change on a known id, `None` for a genuinely new
/// listing — so the caller can record the previous price.
fn listings_to_upsert(
    listings: Vec<ListingView>,
    existing: RowsWithRetainers,
) -> Vec<(ListingView, Option<active_listing::Model>)> {
    let listings = deduplicate_listing_ids(listings);
    let (id_rows, legacy_rows) = split_rows_by_identity(existing);
    let by_id: HashMap<&str, &active_listing::Model> = id_rows
        .iter()
        .filter_map(|(m, _)| m.listing_id.as_deref().map(|id| (id, m)))
        .collect();

    let mut upserts = Vec::new();
    let mut fallback = Vec::new();
    for view in listings {
        match view.listing_id.as_deref().and_then(|id| by_id.get(id)) {
            Some(model) if view_state_matches_model(&view, model) => {}
            Some(model) => upserts.push((view, Some((*model).clone()))),
            None => fallback.push(view),
        }
    }
    upserts.extend(
        listings_to_add(fallback, legacy_rows)
            .into_iter()
            .map(|view| (view, None)),
    );
    upserts
}

/// Selects the DB rows a `listings/remove` payload should delete, keyed on
/// `listing_id` where available.
///
/// An id match alone is NOT enough to delete: a reprice is published as
/// remove(old state) + add(new state) with the same listingID, and neither
/// Universalis' bus nor our task-per-message ingest guarantees their order. If
/// the add lands first (upserting the row to the new price), the late remove —
/// which still describes the old price — must not kill the live row. So an
/// id-matched row is deleted only when its state also matches the remove view;
/// a state mismatch means "this removal was superseded" and keeps the row.
///
/// Views whose id matches no stored row fall back to the legacy content diff
/// against id-less rows, so removes still land on pre-migration data.
fn listings_to_remove_with_identity(
    db_listings: Vec<(active_listing::Model, retainer::Model)>,
    views: Vec<ListingView>,
) -> Vec<active_listing::Model> {
    let (id_rows, legacy_rows): (Vec<_>, Vec<_>) = db_listings
        .into_iter()
        .partition(|(m, _)| m.listing_id.is_some());
    let mut by_id: HashMap<String, active_listing::Model> = id_rows
        .into_iter()
        .filter_map(|(m, _)| m.listing_id.clone().map(|id| (id, m)))
        .collect();

    let mut removed = Vec::new();
    let mut fallback_views = Vec::new();
    for view in views {
        match view.listing_id.as_deref() {
            Some(id) => match by_id.remove(id) {
                Some(model) if view_state_matches_model(&view, &model) => removed.push(model),
                // state mismatch: superseded removal, put the row back and keep it
                Some(model) => {
                    by_id.insert(id.to_string(), model);
                }
                None => fallback_views.push(view),
            },
            None => fallback_views.push(view),
        }
    }
    removed.extend(listings_to_remove(legacy_rows, fallback_views));
    removed
}

/// Diffs a full REST board against the DB, keyed on `listing_id` where
/// available.
///
/// Identity-carrying rows are kept when the board re-sends the same state,
/// upserted when the state changed, and removed when their id is absent from
/// the board. Legacy (id-less) rows go through the old content diff against
/// whatever id-less views the board carries — in practice REST boards always
/// carry ids, so the legacy diff's job is to delete every pre-migration row
/// while the id side re-inserts the same listings with their identity. That
/// makes any full-board pass (catch-up, manual refresh, sweep) a one-shot
/// id-backfill for the item.
fn diff_board_with_identity(listings: Vec<ListingView>, existing: RowsWithRetainers) -> BoardDiff {
    let listings = deduplicate_listing_ids(listings);
    let (id_rows, legacy_rows) = split_rows_by_identity(existing);
    let (id_views, legacy_views): (Vec<_>, Vec<_>) =
        listings.into_iter().partition(|v| v.listing_id.is_some());

    let mut by_id: HashMap<String, (active_listing::Model, Option<retainer::Model>)> = id_rows
        .into_iter()
        .filter_map(|(m, r)| m.listing_id.clone().map(|id| (id, (m, r))))
        .collect();

    let mut added = Vec::new();
    for view in id_views {
        let id = view.listing_id.as_deref().expect("partitioned on is_some");
        match by_id.remove(id) {
            // board re-sends the same state: entry consumed = row kept as-is
            Some((model, _)) if view_state_matches_model(&view, &model) => {}
            // state changed: upsert, remembering what it replaces
            Some((model, _)) => added.push((view, Some(model))),
            // unknown id: plain insert
            None => added.push((view, None)),
        }
    }
    // ids the board no longer carries
    let mut removed: Vec<_> = by_id.into_values().collect();

    let legacy = diff_update_listings(legacy_views, legacy_rows);
    added.extend(legacy.added.into_iter().map(|view| (view, None)));
    removed.extend(legacy.removed);
    BoardDiff { added, removed }
}

impl UltrosDb {
    /// Resolves every retainer named in `listings` to a stored row, creating any
    /// we haven't seen before.
    ///
    /// Shared by the full-board and incremental ingest paths so both create
    /// retainers on exactly the same terms — a listing whose retainer we failed to
    /// store can't be inserted at all, since `write_listing_batch` needs the id.
    async fn resolve_retainers(
        &self,
        listings: &[ListingView],
        world_id: WorldId,
    ) -> Result<HashMap<String, retainer::Model>> {
        // Match store_retainer's (name, world) identity, not upstream ID.
        // Several listings can supply one name; the last known city wins.
        let mut desired = std::collections::BTreeMap::new();
        for listing in listings {
            let city = listing.retainer_city as i32;
            let known = desired.entry(listing.retainer_name.clone()).or_insert(city);
            if city > 0 {
                *known = city;
            }
        }
        let mut retainers: HashMap<String, _> = self
            .get_retainer_ids_from_name(desired.keys().map(String::as_str), world_id.0)
            .await?
            .into_iter()
            .map(|r| (r.name.clone(), r))
            .collect();
        let changed: Vec<_> = desired
            .into_iter()
            .filter(|(name, city)| {
                retainers
                    .get(name)
                    .is_none_or(|r| *city > 0 && r.retainer_city_id != *city)
            })
            .map(|(name, city)| retainer::ActiveModel {
                name: sea_orm::Set(name),
                world_id: sea_orm::Set(world_id.0),
                retainer_city_id: sea_orm::Set(city),
                ..Default::default()
            })
            .collect();
        // Sorted names keep overlapping metadata batches in the same lock order.
        for chunk in changed.chunks(500) {
            let rows = retainer::Entity::insert_many(chunk.iter().cloned())
                .on_conflict(sea_orm::sea_query::OnConflict::columns([
                    retainer::Column::Name, retainer::Column::WorldId,
                ]).value(retainer::Column::RetainerCityId, sea_orm::sea_query::Expr::cust(
                    "CASE WHEN excluded.retainer_city_id > 0 THEN excluded.retainer_city_id ELSE retainer.retainer_city_id END"
                )).to_owned()).exec_with_returning(&self.db).await?;
            retainers.extend(rows.into_iter().map(|r| (r.name.clone(), r)));
        }
        Ok(retainers)
    }

    /// Batched INSERT RETURNING. Associate previous state by stable identity;
    /// PostgreSQL does not promise RETURNING rows in input order. Legacy rows
    /// have no previous identity and retain their incoming multiplicity.
    async fn write_listing_batch<C: ConnectionTrait>(
        &self,
        incoming: Vec<(ListingView, Option<active_listing::Model>)>,
        item_id: ItemId,
        world_id: WorldId,
        retainers: &HashMap<String, retainer::Model>,
        connection: &C,
    ) -> Result<Vec<(active_listing::Model, Option<active_listing::Model>)>> {
        use active_listing::{Column, Entity};
        let previous: HashMap<_, _> = incoming
            .iter()
            .filter_map(|(view, row)| view.listing_id.as_ref().map(|id| (id.clone(), row.clone())))
            .collect();
        let models: Vec<_> = incoming
            .iter()
            .map(|(view, _)| {
                let retainer = retainers
                    .get(&view.retainer_name)
                    .ok_or_else(|| anyhow::anyhow!("listing retainer was not resolved"))?;
                Ok(Self::listing_model(view, item_id, world_id, retainer.id))
            })
            .collect::<Result<_>>()?;
        let mut written = Vec::with_capacity(models.len());
        for chunk in models.chunks(500) {
            let rows = Entity::insert_many(chunk.iter().cloned())
                .on_conflict(
                    sea_orm::sea_query::OnConflict::columns([
                        Column::WorldId,
                        Column::ItemId,
                        Column::ListingId,
                    ])
                    .target_and_where(
                        sea_orm::sea_query::Expr::col(Column::ListingId).is_not_null(),
                    )
                    .update_columns([
                        Column::RetainerId,
                        Column::PricePerUnit,
                        Column::Quantity,
                        Column::Hq,
                        Column::Timestamp,
                        Column::Materia,
                        Column::StainId,
                        Column::CreatorName,
                        Column::IsCrafted,
                        Column::OnMannequin,
                    ])
                    .to_owned(),
                )
                .exec_with_returning(connection)
                .await?;
            written.extend(rows.into_iter().map(|row| {
                let before = row
                    .listing_id
                    .as_ref()
                    .and_then(|id| previous.get(id))
                    .cloned()
                    .flatten();
                (row, before)
            }));
        }
        Ok(written)
    }

    /// Applies an incremental `listings/add` event: **insert-only**.
    ///
    /// Universalis' `listings/add` carries only the listings that newly appeared
    /// on the board — measured live, the median payload is a *single* listing —
    /// not a snapshot of the board. Routing it through [`Self::update_listings`],
    /// which deletes every row absent from its input, therefore truncated each
    /// world's board down to the delta: a 19-listing board became 1, and Ultros
    /// held ~31% of the listings that were really on the market.
    ///
    /// Disappearing listings arrive separately on `listings/remove` and are
    /// handled by [`Self::remove_listings`], so nothing here needs to delete.
    /// [`Self::update_listings`] stays the path for callers that genuinely fetch a
    /// whole board (the REST catch-up service and the manual refresh route).
    #[instrument(skip(self, listings), level = "trace")]
    pub async fn add_listings(
        &self,
        listings: Vec<ListingView>,
        item_id: ItemId,
        world_id: WorldId,
    ) -> Result<ListingWrite> {
        let _budget = self.ingest_budget.acquire().await?;
        use active_listing::*;
        let instant = Instant::now();
        let retainers = self.resolve_retainers(&listings, world_id).await?;
        let transaction = self.lock_listing_board(world_id, item_id, None).await?;

        let existing_items = Entity::find()
            .filter(
                Column::WorldId
                    .eq(world_id.0)
                    .and(Column::ItemId.eq(item_id.0)),
            )
            .find_also_related(retainer::Entity)
            .all(&transaction)
            .await?;

        let before = crate::native_market::BoardPrices::capture(&existing_items);
        let to_add = listings_to_upsert(listings, existing_items);
        let written = self
            .write_listing_batch(to_add, item_id, world_id, &retainers, &transaction)
            .await?;

        let observed_at = chrono::Utc::now();
        let changes: Vec<ListingChange> = written
            .iter()
            .map(|(row, previous)| {
                ListingChange::upserted(row.clone(), previous.as_ref(), observed_at)
            })
            .collect();

        let retainers_by_id: HashMap<i32, &retainer::Model> =
            retainers.values().map(|r| (r.id, r)).collect();
        let added: Vec<_> = written
            .into_iter()
            .map(|(l, _)| {
                let retainer = (*retainers_by_id.get(&l.retainer_id).unwrap())
                    .clone()
                    .into();
                (l.into(), retainer)
            })
            .collect();

        crate::native_market::listings(&transaction, &changes, ListingSource::Websocket, before)
            .await?;
        // Stamp the catch-up marker even when every listing in the payload was one
        // we already held: the event still reflects a real Universalis upload at
        // this moment, so our board is as current as the stream can make it. The
        // marker is compared against their upload time, so *not* stamping would
        // make every uploaded item read as permanently behind and drag the
        // catch-up sweep into refetching the whole market.
        self.commit_listing_board(transaction, world_id, item_id, true)
            .await?;
        counter!("ultros_db_inserted_items", "world_id" => world_id.0.to_string())
            .increment(added.len() as u64);
        histogram!("ultros_db_add_listings_duration_seconds").record(instant.elapsed());
        Ok(ListingWrite {
            added,
            removed: vec![],
            changes,
        })
    }

    pub async fn remove_listings(
        &self,
        remove_listings: Vec<ListingView>,
        item_id: ItemId,
        world_id: WorldId,
    ) -> Result<ListingWrite> {
        let _budget = self.ingest_budget.acquire().await?;
        let transaction = self.lock_listing_board(world_id, item_id, None).await?;
        let listings = active_listing::Entity::find()
            .filter(active_listing::Column::WorldId.eq(world_id.0))
            .filter(active_listing::Column::ItemId.eq(item_id.0))
            .find_also_related(retainer::Entity)
            .all(&transaction)
            .await?;
        let before = crate::native_market::BoardPrices::capture(&listings);
        let db_listings: Vec<(active_listing::Model, retainer::Model)> = listings
            .into_iter()
            .flat_map(|(listing, retainer)| retainer.map(|r| (listing, r)))
            .collect();

        let candidates = listings_to_remove_with_identity(db_listings, remove_listings);
        let Some(delete) = delete_unchanged_listings(&candidates) else {
            self.commit_listing_board(transaction, world_id, item_id, false)
                .await?;
            return Ok(ListingWrite::default());
        };
        // Only publish rows actually deleted. A concurrent reprice can make a
        // candidate fail the predicate; reporting it as removed would still
        // evict the live listing from the analyzer even though the DB kept it.
        let items = delete.exec_with_returning(&transaction).await?;
        if items.is_empty() {
            self.commit_listing_board(transaction, world_id, item_id, false)
                .await?;
            return Ok(ListingWrite::default());
        }
        let retainers = items.iter().map(|i| i.retainer_id).unique();
        let retainers: HashMap<i32, Retainer> = retainer::Entity::find()
            .filter(retainer::Column::Id.is_in(retainers))
            .all(&transaction)
            .await?
            .into_iter()
            .map(|r| (r.id, r.into()))
            .collect();
        // Only stamp the catch-up marker when we actually deleted rows. A no-op
        // remove (common: the paired full-board update already deleted them) must
        // not record "this item was ingested" — if a concurrent update_listings
        // failed, an unconditional stamp would hide the gap from catch-up forever
        // (the PR #986 bug class).
        let observed_at = chrono::Utc::now();
        let changes: Vec<_> = items
            .iter()
            .map(|row| ListingChange::removed(row.clone(), observed_at))
            .collect();
        crate::native_market::listings(&transaction, &changes, ListingSource::Websocket, before)
            .await?;
        self.commit_listing_board(transaction, world_id, item_id, true)
            .await?;
        let removed = items
            .into_iter()
            .flat_map(|i| retainers.get(&i.retainer_id).map(|r| (i.into(), r.clone())))
            .collect();
        Ok(ListingWrite {
            added: vec![],
            removed,
            changes,
        })
    }

    #[instrument(skip(self))]
    pub async fn get_all_listings_in_worlds_with_retainers(
        &self,
        worlds: &[i32],
        item: ItemId,
    ) -> Result<Vec<(active_listing::Model, Option<retainer::Model>)>> {
        let instant = Instant::now();
        // OPTIMIZATION: Fetch all listings in one query
        let listings = active_listing::Entity::find()
            .filter(active_listing::Column::ItemId.eq(item.0))
            .filter(active_listing::Column::WorldId.is_in(worlds.to_vec()))
            .all(&self.db)
            .await?;

        let retainers = self
            .retainers_by_ids(listings.iter().map(|l| l.retainer_id))
            .await?
            .into_iter()
            .map(|r| (r.id, r))
            .collect::<HashMap<_, _>>();
        let data = listings
            .into_iter()
            .map(|l| {
                let retainer = retainers.get(&l.retainer_id).cloned();
                (l, retainer)
            })
            .collect();
        histogram!("ultros_db_query_listings_all_world_with_retainers_duration_seconds")
            .record(instant.elapsed());
        Ok(data)
    }

    #[instrument(skip(self))]
    pub async fn get_listings_for_items(
        &self,
        worlds: &[i32],
        items: &[i32],
    ) -> Result<HashMap<i32, ListingsWithRetainers>> {
        let instant = Instant::now();
        // OPTIMIZATION: Fetch all listings in one query
        let listings = active_listing::Entity::find()
            .filter(active_listing::Column::ItemId.is_in(items.to_vec()))
            .filter(active_listing::Column::WorldId.is_in(worlds.to_vec()))
            .all(&self.db)
            .await?;

        let retainers = self
            .retainers_by_ids(listings.iter().map(|l| l.retainer_id))
            .await?
            .into_iter()
            .map(|r| (r.id, r))
            .collect::<HashMap<_, _>>();

        let mut result: HashMap<i32, ListingsWithRetainers> = HashMap::new();

        for listing in listings {
            let retainer = retainers.get(&listing.retainer_id).cloned();
            result
                .entry(listing.item_id)
                .or_default()
                .push((listing, retainer));
        }

        histogram!("ultros_db_query_multiple_listings_all_world_with_retainers_duration_seconds")
            .record(instant.elapsed());
        Ok(result)
    }

    #[instrument(skip(self))]
    pub async fn get_all_listings_in_worlds(
        &self,
        worlds: &[i32],
        item: ItemId,
    ) -> Result<Vec<active_listing::Model>> {
        // OPTIMIZATION: Fetch all listings in one query
        let listings = active_listing::Entity::find()
            .filter(active_listing::Column::ItemId.eq(item.0))
            .filter(active_listing::Column::WorldId.is_in(worlds.iter().copied()))
            .all(&self.db)
            .await?;
        Ok(listings)
    }

    pub async fn get_listings_for_world_items(
        &self,
        world: WorldId,
        items: impl Iterator<Item = ItemId>,
    ) -> Result<Vec<active_listing::Model>> {
        use active_listing::*;
        let listings = Entity::find()
            .filter(Column::ItemId.is_in(items.map(|i| i.0)))
            .filter(Column::WorldId.eq(world.0))
            .all(&self.db)
            .await?;
        Ok(listings)
    }

    fn listings_in_scope(worlds: &[i32], items: &[i32]) -> sea_orm::Select<active_listing::Entity> {
        active_listing::Entity::find()
            .filter(active_listing::Column::ItemId.is_in(items.to_vec()))
            .filter(active_listing::Column::WorldId.is_in(worlds.to_vec()))
    }

    #[instrument(skip(self))]
    pub async fn get_listings_for_items_in_worlds(
        &self,
        worlds: &[i32],
        items: &[i32],
    ) -> Result<Vec<active_listing::Model>> {
        Ok(Self::listings_in_scope(worlds, items).all(&self.db).await?)
    }

    /// Return a complete book or None. Probe one extra row in the same
    /// statement so an oversized market cannot be mistaken for a full quote.
    #[instrument(skip(self, items))]
    pub async fn bounded_listing_book(
        &self,
        worlds: &[i32],
        items: &[i32],
        max_rows: usize,
    ) -> Result<Option<Vec<active_listing::Model>>> {
        let listings = Self::listings_in_scope(worlds, items)
            .limit(max_rows.saturating_add(1) as u64)
            .all(&self.db)
            .await?;
        Ok((listings.len() <= max_rows).then_some(listings))
    }

    #[instrument(skip(self))]
    pub async fn get_listings_for_world(
        &self,
        world: WorldId,
        item: ItemId,
    ) -> Result<Vec<active_listing::Model>> {
        use active_listing::*;
        let listings = Entity::find()
            .filter(Column::ItemId.eq(item.0))
            .filter(Column::WorldId.eq(world.0))
            .all(&self.db)
            .await?;
        Ok(listings)
    }

    #[instrument(skip(self))]
    pub async fn get_all_listings(
        &self,
        world: i32,
        item: ItemId,
    ) -> Result<Vec<active_listing::Model>> {
        use active_listing::*;
        let instant = Instant::now();
        let listings = Entity::find()
            .filter(Column::ItemId.eq(item.0))
            .filter(Column::WorldId.eq(world))
            .all(&self.db)
            .await?;

        histogram!("ultros_db_query_listings_duration_seconds").record(instant.elapsed());
        Ok(listings)
    }

    /// Reconcile a complete board using a token captured before its HTTP fetch.
    /// The board, review evidence, and ingest marker commit atomically; a newer
    /// committed write rejects the fetched snapshot without changing the board.
    #[instrument(skip(self, listings), level = "trace")]
    pub async fn update_listings(
        &self,
        listings: Vec<ListingView>,
        item_id: ItemId,
        world_id: WorldId,
        version: BoardVersion,
    ) -> Result<ListingWrite> {
        self.update_listings_from(listings, item_id, world_id, version, ListingSource::Catchup)
            .await
    }

    pub async fn update_listings_from(
        &self,
        listings: Vec<ListingView>,
        item_id: ItemId,
        world_id: WorldId,
        version: BoardVersion,
        source: ListingSource,
    ) -> Result<ListingWrite> {
        anyhow::ensure!(
            matches!(source, ListingSource::Catchup | ListingSource::Manual),
            "invalid full-board source"
        );
        let _budget = self.ingest_budget.acquire().await?;
        use active_listing::*;
        let instant = Instant::now();
        // Assumes that we are being given a full list of all the listings for the item and world.
        // First, query the db to see what listings it has
        // Then diff against the listings that we have (diff_update_listings sorts both sides)
        let retainers = self.resolve_retainers(&listings, world_id).await?;
        let transaction = self
            .lock_listing_board(world_id, item_id, Some(version))
            .await?;
        let existing_items = Entity::find()
            .filter(
                Column::WorldId
                    .eq(world_id.0)
                    .and(Column::ItemId.eq(item_id.0)),
            )
            .find_also_related(retainer::Entity)
            .all(&transaction)
            .await?;
        let before = crate::native_market::BoardPrices::capture(&existing_items);
        let BoardDiff { added, mut removed } = diff_board_with_identity(listings, existing_items);
        let written = self
            .write_listing_batch(added, item_id, world_id, &retainers, &transaction)
            .await?;
        let candidates: Vec<_> = removed.iter().map(|(row, _)| row.clone()).collect();
        let deleted = if let Some(delete) = delete_unchanged_listings(&candidates) {
            delete.exec_with_returning(&transaction).await?
        } else {
            vec![]
        };
        let deleted_ids: HashSet<_> = deleted.into_iter().map(|row| row.id).collect();
        removed.retain(|(row, _)| deleted_ids.contains(&row.id));

        let observed_at = chrono::Utc::now();
        // Every deleted row is a change even when its retainer is unknown and
        // it therefore never reaches the bus payload below.
        let mut changes: Vec<ListingChange> = removed
            .iter()
            .map(|(m, _)| ListingChange::removed(m.clone(), observed_at))
            .collect();
        changes.extend(written.iter().map(|(row, previous)| {
            ListingChange::upserted(row.clone(), previous.as_ref(), observed_at)
        }));

        let retainers_by_id: HashMap<i32, &retainer::Model> =
            retainers.values().map(|r| (r.id, r)).collect();
        let added: Vec<_> = written
            .into_iter()
            .map(|(l, _)| {
                let retainer = (*retainers_by_id.get(&l.retainer_id).unwrap())
                    .clone()
                    .into();
                (l.into(), retainer)
            })
            .collect();
        let removed: Vec<_> = removed
            .into_iter()
            .flat_map(|(m, r)| r.map(|r| (m.into(), r.into())))
            .collect();
        // Only a successful full-board reconciliation reviews every competitor.
        // Sales and incremental add/remove events retain their existing catch-up
        // marker semantics but must not renew this evidence for untouched rows.
        transaction
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "INSERT INTO listing_board_review(world_id,item_id,date_time) VALUES($1,$2,$3)
             ON CONFLICT(world_id,item_id) DO UPDATE SET date_time=excluded.date_time",
                [
                    world_id.0.into(),
                    item_id.0.into(),
                    chrono::Utc::now().naive_utc().into(),
                ],
            ))
            .await?;
        crate::native_market::listings(&transaction, &changes, source, before).await?;
        // Publish board state, review evidence, and the catch-up marker together.
        self.commit_listing_board(transaction, world_id, item_id, true)
            .await?;
        counter!("ultros_db_inserted_items", "world_id" => world_id.0.to_string())
            .increment(added.len() as u64);
        counter!("ultros_db_removed_items", "world_id" => world_id.0.to_string())
            .increment(removed.len() as u64);
        histogram!("ultros_db_update_listings_duration_seconds").record(instant.elapsed());
        Ok(ListingWrite {
            added,
            removed,
            changes,
        })
    }

    /// Cheapest price per (item, hq, world) for a specific set of items — the
    /// query behind the analyzer's cheapest-listing refill.
    ///
    /// This replaces `get_multiple_listings_for_worlds_hq_sensitive`, which built
    /// its result with `worlds.flat_map(|w| items.map(|i| ...))` — **one query per
    /// (world × item) pair**. Refilling 18 items across Aether's 8 worlds meant
    /// 144 round-trips, and the analyzer issued them per removed listing while
    /// holding a write lock. One grouped query answers the same question.
    ///
    /// Both qualities come back in a single call: [`ListingSummary`] carries `hq`
    /// and the analyzer keys on it, so there is no reason to split into two
    /// round-trips the way the hq-sensitive variant did.
    pub async fn cheapest_listings_for_items(
        &self,
        worlds: &[i32],
        items: &[i32],
    ) -> Result<Vec<ListingSummary>> {
        use active_listing::*;
        if worlds.is_empty() || items.is_empty() {
            return Ok(vec![]);
        }
        let instant = Instant::now();
        let summaries = Entity::find()
            .select_only()
            .column(Column::ItemId)
            .column(Column::Hq)
            .column(Column::WorldId)
            .column_as(Column::PricePerUnit.min(), "price_per_unit")
            .filter(Column::ItemId.is_in(items.to_vec()))
            .filter(Column::WorldId.is_in(worlds.to_vec()))
            .group_by(Column::ItemId)
            .group_by(Column::Hq)
            .group_by(Column::WorldId)
            .into_model::<ListingSummary>()
            .all(&self.db)
            .await?;
        histogram!("ultros_db_cheapest_listings_for_items_duration_seconds")
            .record(instant.elapsed());
        Ok(summaries)
    }

    /// The cheapest price for every (item, hq, world) currently on the market.
    ///
    /// This runs on analyzer boot and on bus-lag recovery, so it wants to be as
    /// cheap as the shape of the question allows. It used to compute
    /// `RANK() OVER (PARTITION BY item_id, hq, world_id ORDER BY price_per_unit)`
    /// over the whole table and then keep only rank 1 — Postgres cannot push that
    /// filter into the window, so it sorted every row in `active_listing` just to
    /// discard nearly all of them. `RANK()` also emits ties, so price-matched
    /// listings came back as duplicate rows.
    ///
    /// [`ListingSummary`] is a pure aggregate, so a plain `GROUP BY` answers it
    /// exactly: one row per group, no global sort, no per-row window state. With
    /// `idx_active_listing_cheapest` on (item_id, hq, world_id, price_per_unit)
    /// it can be served by an index-only scan.
    /// Every row of `active_listing`, for the one-time ClickHouse
    /// `listing_events` seed. Streamed, not collected: the table is millions
    /// of rows.
    pub async fn stream_active_listings(
        &self,
    ) -> Result<impl Stream<Item = Result<active_listing::Model, DbErr>> + '_, anyhow::Error> {
        let rows = active_listing::Entity::find().stream(&self.db).await?;
        Ok(yielding(rows))
    }

    /// Only the numeric inputs to the native aggregate. In particular do not
    /// transfer listing identity, creator or materia JSON for every board row.
    pub async fn stream_listing_observations(
        &self,
    ) -> Result<impl Stream<Item = Result<ListingObservation, DbErr>> + '_, DbErr> {
        ListingObservation::find_by_statement(Statement::from_string(
            DbBackend::Postgres,
            r#"SELECT item_id, hq, world_id, retainer_id, price_per_unit, quantity, "timestamp"
               FROM active_listing"#,
        ))
        .stream(&self.db)
        .await
        .map(yielding)
    }

    pub async fn cheapest_listings(
        &self,
    ) -> Result<impl Stream<Item = Result<ListingSummary, DbErr>> + '_, DbErr> {
        ListingSummary::find_by_statement(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r#"SELECT item_id, hq, world_id, MIN(price_per_unit) AS price_per_unit
                FROM active_listing
                GROUP BY item_id, hq, world_id"#,
            vec![],
        ))
        .stream(&self.db)
        .await
        .map(yielding)
    }
}

#[derive(Debug, FromQueryResult)]
pub struct ListingObservation {
    pub item_id: i32,
    pub hq: bool,
    pub world_id: i32,
    pub retainer_id: i32,
    pub price_per_unit: i32,
    pub quantity: i32,
    pub timestamp: chrono::NaiveDateTime,
}

#[derive(Debug, FromQueryResult)]
pub struct ListingSummary {
    pub item_id: i32,
    pub hq: bool,
    pub price_per_unit: i32,
    pub world_id: i32,
}

#[cfg(test)]
#[tokio::test]
async fn bounded_book_distinguishes_exact_fit_overflow_and_no_supply() {
    let connection = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    connection
        .execute_unprepared(
            "CREATE TABLE active_listing (
                id INTEGER PRIMARY KEY, world_id INTEGER, item_id INTEGER, retainer_id INTEGER,
                price_per_unit INTEGER, quantity INTEGER, hq BOOLEAN, timestamp TIMESTAMP,
                listing_id TEXT, materia TEXT, stain_id INTEGER, creator_name TEXT,
                is_crafted BOOLEAN, on_mannequin BOOLEAN
            )",
        )
        .await
        .unwrap();
    connection
        .execute_unprepared(
            "INSERT INTO active_listing (world_id,item_id,retainer_id,price_per_unit,quantity,
                                         hq,timestamp,is_crafted,on_mannequin) VALUES
             (1,5056,1,10,1,0,'2026-12-15 10:00:00',0,0),
             (1,5056,1,20,1,1,'2026-12-15 10:00:00',0,0),
             (2,5056,1,30,1,0,'2026-12-15 10:00:00',0,0)",
        )
        .await
        .unwrap();
    let db = UltrosDb::from_connection(connection);
    let book = db.bounded_listing_book(&[1], &[5056], 2).await.unwrap();
    assert_eq!(book.unwrap().len(), 2);
    let overflow = db.bounded_listing_book(&[1, 2], &[5056], 2).await.unwrap();
    assert!(overflow.is_none());
    let empty = db.bounded_listing_book(&[1, 2], &[5057], 2).await.unwrap();
    assert!(empty.unwrap().is_empty());
}

#[cfg(test)]
mod remove_listings_query_tests {
    //! `remove_listings` used to issue one `DELETE … WHERE "id" = $1` per
    //! matched row. Those statements are visible in production as 1.38s
    //! slow-statement breadcrumbs, four at a time in the same millisecond,
    //! attached to the `accept error: Too many open files` the box reported on
    //! 2026-08-18 (GlitchTip #7188). One statement per batch is what
    //! `update_listings` has always done; these lock the remove path to it.

    use super::*;
    use sea_orm::QueryTrait;

    fn row(id: i64, price_per_unit: i32, quantity: i32, hq: bool) -> active_listing::Model {
        active_listing::Model {
            id,
            price_per_unit,
            quantity,
            hq,
            ..Default::default()
        }
    }

    fn built_sql(rows: &[active_listing::Model]) -> Option<String> {
        delete_unchanged_listings(rows).map(|d| d.build(DbBackend::Postgres).to_string())
    }

    #[test]
    fn removal_rechecks_each_candidates_state_in_the_delete_statement() {
        // The add task can change price or quantity AFTER the remove task
        // reads this snapshot. Keep each id paired with its own old state;
        // independent IN lists would also delete cross-matched new states.
        assert_eq!(
            built_sql(&[row(7, 100, 2, false), row(11, 200, 5, true)]).as_deref(),
            Some(concat!(
                r#"DELETE FROM "active_listing" WHERE ("active_listing"."id" = 7 AND "active_listing"."price_per_unit" = 100 AND "active_listing"."quantity" = 2 AND "active_listing"."hq" = FALSE)"#,
                r#" OR ("active_listing"."id" = 11 AND "active_listing"."price_per_unit" = 200 AND "active_listing"."quantity" = 5 AND "active_listing"."hq" = TRUE)"#,
            )),
        );
    }

    #[test]
    fn a_full_market_board_is_still_one_delete_statement() {
        // 100 listings is the widest a single item can get. Row-by-row, this
        // was 100 statements and 100 pool acquisitions for one board update.
        let rows: Vec<_> = (1..=100).map(|id| row(id, 100, 1, false)).collect();
        let sql = built_sql(&rows).expect("100 rows must produce a statement");
        assert_eq!(
            sql.matches("DELETE FROM").count(),
            1,
            "a full board must still be one statement, got: {sql}"
        );
        assert_eq!(
            sql.matches(r#""active_listing"."price_per_unit" = 100"#)
                .count(),
            100
        );
    }

    #[test]
    fn nothing_matched_costs_no_round_trip() {
        // The common case: the paired full-board update already deleted the
        // rows, so the diff matches nothing and we must not touch the pool.
        assert_eq!(built_sql(&[]), None);
    }
}

#[cfg(test)]
mod diff_tests {
    //! Unit tests for the pure diff logic in `listings_to_remove` and
    //! `diff_update_listings`, run against shuffled inputs to guard against the
    //! "assumes sorted input" bug (positionally-lucky matches only) and against
    //! merge-loop/sort-key mismatches (spurious add+remove churn).

    use super::*;
    use chrono::{DateTime, Local};

    /// Minimal deterministic PRNG (xorshift32) so "shuffled" test inputs are
    /// reproducible without pulling in a `rand` dependency.
    struct Xorshift(u32);
    impl Xorshift {
        fn next_u32(&mut self) -> u32 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            self.0 = x;
            x
        }
    }

    fn shuffled<T>(mut items: Vec<T>, seed: u32) -> Vec<T> {
        let mut rng = Xorshift(seed | 1);
        let len = items.len();
        for i in (1..len).rev() {
            let j = (rng.next_u32() as usize) % (i + 1);
            items.swap(i, j);
        }
        items
    }

    fn naive_ts() -> chrono::NaiveDateTime {
        chrono::DateTime::from_timestamp(0, 0).unwrap().naive_utc()
    }

    fn local_ts() -> DateTime<Local> {
        DateTime::<Local>::from(
            chrono::DateTime::parse_from_rfc3339("2024-01-01T00:00:00+00:00").unwrap(),
        )
    }

    fn listing_view(
        world_id: i32,
        retainer_name: &str,
        price: u32,
        quantity: u32,
        hq: bool,
    ) -> ListingView {
        ListingView {
            last_review_time: local_ts(),
            price_per_unit: Some(price),
            quantity: Some(quantity),
            stain_id: None,
            world_name: None,
            world_id: Some(world_id as u16),
            creator_name: None,
            creator_id: None,
            hq,
            is_crafted: false,
            listing_id: None,
            materia: vec![],
            on_mannequin: false,
            retainer_city: 1,
            retainer_id: None,
            retainer_name: retainer_name.to_string(),
            seller_id: None,
            total: price,
            tax: 0,
        }
    }

    fn db_listing(
        id: i32,
        world_id: i32,
        retainer_id: i32,
        price: i32,
        quantity: i32,
        hq: bool,
    ) -> active_listing::Model {
        active_listing::Model {
            id: id.into(),
            world_id,
            item_id: 1,
            retainer_id,
            price_per_unit: price,
            quantity,
            hq,
            timestamp: naive_ts(),
            ..Default::default()
        }
    }

    fn retainer_model(id: i32, world_id: i32, name: &str) -> retainer::Model {
        retainer::Model {
            id,
            world_id,
            name: name.to_string(),
            retainer_city_id: 1,
        }
    }

    /// Like `listing_view`, but lets the caller leave `price_per_unit`/`quantity`
    /// as `None` the way the real websocket feed sometimes does, to exercise the
    /// `unwrap_or` fallback semantics.
    fn listing_view_raw(
        world_id: i32,
        retainer_name: &str,
        price_per_unit: Option<u32>,
        quantity: Option<u32>,
        hq: bool,
        total: u32,
    ) -> ListingView {
        ListingView {
            last_review_time: local_ts(),
            price_per_unit,
            quantity,
            stain_id: None,
            world_name: None,
            world_id: Some(world_id as u16),
            creator_name: None,
            creator_id: None,
            hq,
            is_crafted: false,
            listing_id: None,
            materia: vec![],
            on_mannequin: false,
            retainer_city: 1,
            retainer_id: None,
            retainer_name: retainer_name.to_string(),
            seller_id: None,
            total,
            tax: 0,
        }
    }

    #[test]
    fn remove_listings_deletes_exact_shuffled_subset() {
        // Rows vary across retainer name, hq AND price (with prices repeating
        // across retainer/hq combos), so a diff that only got price ordering
        // right would still fail here.
        let world_id = 100;
        let retainers = [
            retainer_model(1, world_id, "Aaronmus"),
            retainer_model(2, world_id, "Zetamus"),
        ];
        let n = 24;
        let mut db_rows = Vec::new();
        let mut views = Vec::new();
        for i in 0..n {
            // 4 rows per price: (retainer, hq) in {A,Z} x {false,true}
            let price = 100 + (i as u32) / 4;
            let retainer = &retainers[(i as usize) % 2];
            let hq = (i / 2) % 2 == 1;
            db_rows.push((
                db_listing(i + 1, world_id, retainer.id, price as i32, 1, hq),
                retainer.clone(),
            ));
            views.push(listing_view(world_id, &retainer.name, price, 1, hq));
        }

        // pick a pseudo-random subset (every listing whose rng draw is divisible by 3) to remove
        let mut rng = Xorshift(777);
        let mut expected_removed_ids: Vec<i64> = Vec::new();
        let mut remove_views = Vec::new();
        for (i, view) in views.iter().enumerate() {
            if rng.next_u32().is_multiple_of(3) {
                expected_removed_ids.push(db_rows[i].0.id);
                remove_views.push(view.clone());
            }
        }
        expected_removed_ids.sort();
        assert!(
            !expected_removed_ids.is_empty(),
            "sanity check: subset must be non-empty"
        );

        let db_rows = shuffled(db_rows, 42);
        let remove_views = shuffled(remove_views, 99);

        let removed = listings_to_remove(db_rows, remove_views);
        let mut removed_ids: Vec<i64> = removed.iter().map(|l| l.id).collect();
        removed_ids.sort();

        assert_eq!(removed_ids, expected_removed_ids);
    }

    #[test]
    fn remove_listings_handles_duplicate_identical_listings_by_multiplicity() {
        let world_id = 200;
        let retainer = retainer_model(2, world_id, "Duplicatemus");
        // three identical listings (same price/qty/hq), distinct ids
        let db_rows = shuffled(
            vec![
                (
                    db_listing(10, world_id, retainer.id, 500, 3, true),
                    retainer.clone(),
                ),
                (
                    db_listing(11, world_id, retainer.id, 500, 3, true),
                    retainer.clone(),
                ),
                (
                    db_listing(12, world_id, retainer.id, 500, 3, true),
                    retainer.clone(),
                ),
                // an unrelated listing that should never be removed
                (
                    db_listing(13, world_id, retainer.id, 999, 1, false),
                    retainer.clone(),
                ),
            ],
            5,
        );

        // websocket says exactly two of the three identical listings are gone
        let remove_views = shuffled(
            vec![
                listing_view(world_id, &retainer.name, 500, 3, true),
                listing_view(world_id, &retainer.name, 500, 3, true),
            ],
            8,
        );

        let removed = listings_to_remove(db_rows, remove_views);
        assert_eq!(
            removed.len(),
            2,
            "exactly 2 of the 3 identical listings should be removed"
        );
        assert!(removed.iter().all(|l| [10, 11, 12].contains(&l.id)));
        assert!(!removed.iter().any(|l| l.id == 13));
    }

    #[test]
    fn update_listings_reports_no_churn_for_unchanged_listings() {
        let world_id = 300;
        let retainer_a = retainer_model(3, world_id, "Alphamus");
        let retainer_b = retainer_model(4, world_id, "Betamus");

        let existing_items = shuffled(
            vec![
                (
                    db_listing(20, world_id, retainer_a.id, 150, 2, false),
                    Some(retainer_a.clone()),
                ),
                (
                    db_listing(21, world_id, retainer_b.id, 300, 1, true),
                    Some(retainer_b.clone()),
                ),
                // duplicate row: same retainer/price/qty/hq as id 20, different id
                (
                    db_listing(22, world_id, retainer_a.id, 150, 2, false),
                    Some(retainer_a.clone()),
                ),
            ],
            11,
        );
        let listings = shuffled(
            vec![
                listing_view(world_id, &retainer_a.name, 150, 2, false),
                listing_view(world_id, &retainer_b.name, 300, 1, true),
                listing_view(world_id, &retainer_a.name, 150, 2, false),
            ],
            22,
        );

        let diff = diff_update_listings(listings, existing_items);
        assert!(
            diff.added.is_empty(),
            "no listings should be added, got {} added",
            diff.added.len()
        );
        assert!(
            diff.removed.is_empty(),
            "no listings should be removed, got ids {:?}",
            diff.removed.iter().map(|(m, _)| m.id).collect::<Vec<_>>()
        );
    }

    #[test]
    fn update_listings_unwraps_missing_quantity_consistently_between_sort_and_merge() {
        // Two unchanged listings whose *raw* `Option<u32>` quantity ordering
        // disagrees with their *resolved* (`unwrap_or(1)`) ordering: raw `None`
        // sorts before `Some(0)`, but the resolved quantity treats `None` as `1`,
        // which is greater than `0`. A sort key and merge comparator that don't
        // agree on this unwrap semantic put the two sides out of step and
        // misclassify both rows as a remove+add pair even though nothing changed.
        let world_id = 300;
        let retainer = retainer_model(3, world_id, "Alphamus");

        let low_qty = db_listing(20, world_id, retainer.id, 500, 0, false);
        let default_qty = db_listing(21, world_id, retainer.id, 500, 1, false);

        let existing_items = shuffled(
            vec![
                (low_qty.clone(), Some(retainer.clone())),
                (default_qty.clone(), Some(retainer.clone())),
            ],
            11,
        );
        let listings = shuffled(
            vec![
                listing_view_raw(world_id, &retainer.name, Some(500), Some(0), false, 500),
                listing_view_raw(world_id, &retainer.name, Some(500), None, false, 500),
            ],
            22,
        );

        let diff = diff_update_listings(listings, existing_items);
        assert!(
            diff.added.is_empty(),
            "no listings should be added, got {} added",
            diff.added.len()
        );
        assert!(
            diff.removed.is_empty(),
            "no listings should be removed, got ids {:?}",
            diff.removed.iter().map(|(m, _)| m.id).collect::<Vec<_>>()
        );
    }

    #[test]
    fn update_listings_adds_and_removes_only_the_changed_rows() {
        let world_id = 400;
        let retainer_a = retainer_model(5, world_id, "Gammamus");

        // db has 3 unchanged rows plus one that will disappear from the board
        let unchanged: Vec<_> = (0..3)
            .map(|i| db_listing(30 + i, world_id, retainer_a.id, 200 + i, 5, false))
            .collect();
        let stale = db_listing(99, world_id, retainer_a.id, 999, 9, true);

        let existing_items = shuffled(
            unchanged
                .iter()
                .cloned()
                .map(|m| (m, Some(retainer_a.clone())))
                .chain(std::iter::once((stale.clone(), Some(retainer_a.clone()))))
                .collect(),
            3,
        );

        // incoming view: same unchanged rows, plus one brand-new listing, minus the stale one
        let mut listings: Vec<_> = unchanged
            .iter()
            .map(|m| {
                listing_view(
                    world_id,
                    &retainer_a.name,
                    m.price_per_unit as u32,
                    m.quantity as u32,
                    m.hq,
                )
            })
            .collect();
        let new_listing = listing_view(world_id, &retainer_a.name, 12345, 1, true);
        listings.push(new_listing.clone());
        let listings = shuffled(listings, 4);

        let diff = diff_update_listings(listings, existing_items);

        assert_eq!(
            diff.added.len(),
            1,
            "exactly one new listing should be added"
        );
        assert_eq!(diff.added[0].price_per_unit, new_listing.price_per_unit);

        assert_eq!(
            diff.removed.len(),
            1,
            "exactly the stale listing should be removed"
        );
        assert_eq!(diff.removed[0].0.id, stale.id);
    }

    #[test]
    fn update_listings_keeps_hq_row_when_nq_row_disappears() {
        // Regression for the sort/merge key mismatch (Bug 2): the old code sorted
        // both sides by (hq, quantity, price, name) but merged by (price,
        // quantity, name, hq). With an NQ row at a higher price and an HQ row at
        // a lower price, the merge compared the HQ view (price 5) against the
        // first-sorted NQ model (price 10), saw Less, and pushed the HQ view as
        // "added"; the exhausted-incoming arm then swept BOTH db rows into
        // "removed" — pointless delete+reinsert churn for the unchanged HQ row.
        // The fixed code must remove only the NQ row and add nothing.
        let world_id = 500;
        let retainer = retainer_model(6, world_id, "Deltamus");
        let nq = db_listing(40, world_id, retainer.id, 10, 1, false);
        let hq = db_listing(41, world_id, retainer.id, 5, 1, true);
        let existing_items = vec![
            (nq.clone(), Some(retainer.clone())),
            (hq.clone(), Some(retainer.clone())),
        ];
        // incoming board only has the HQ listing
        let listings = vec![listing_view(world_id, &retainer.name, 5, 1, true)];

        let diff = diff_update_listings(listings, existing_items);
        assert!(
            diff.added.is_empty(),
            "HQ listing is unchanged; nothing should be added, got {} added",
            diff.added.len()
        );
        assert_eq!(
            diff.removed.len(),
            1,
            "only the NQ listing should be removed, got ids {:?}",
            diff.removed.iter().map(|(m, _)| m.id).collect::<Vec<_>>()
        );
        assert_eq!(diff.removed[0].0.id, nq.id);
    }

    /// The bug this module's `add_listings` path exists to fix: a `listings/add`
    /// delta carrying one listing, applied to a board of 19, used to go through
    /// `diff_update_listings` — which reports the other 18 as `removed` because it
    /// assumes its input is a whole board. `update_listings` then deleted them.
    ///
    /// This asserts both halves: the old full-board diff really does condemn the
    /// other 18, and `listings_to_add` returns only the single genuinely-new
    /// listing — it has no way to express a removal at all.
    #[test]
    fn add_delta_inserts_only_the_new_listing_and_never_removes_the_board() {
        let world_id = 54;
        let retainer = retainer_model(1, world_id, "Marywake");
        // 18 listings already on the board, priced above the newcomer
        let board: Vec<_> = (0..18)
            .map(|i| {
                (
                    db_listing(100 + i, world_id, retainer.id, 380_000 + i, 1, false),
                    Some(retainer.clone()),
                )
            })
            .collect();
        // the websocket delta: one brand-new undercut listing
        let delta = vec![listing_view(world_id, &retainer.name, 379_996, 1, false)];

        // The old path condemns the whole rest of the board.
        let old = diff_update_listings(delta.clone(), board.clone());
        assert_eq!(
            old.removed.len(),
            18,
            "regression guard: the full-board diff is exactly what truncated the board"
        );

        // The new path can only ever insert.
        let to_add = listings_to_add(delta, board);
        assert_eq!(to_add.len(), 1, "only the new listing should be inserted");
        assert_eq!(to_add[0].price_per_unit, Some(379_996));
    }

    #[test]
    fn add_delta_does_not_duplicate_a_listing_we_already_hold() {
        let world_id = 54;
        let retainer = retainer_model(1, world_id, "Marywake");
        let existing = shuffled(
            vec![
                (
                    db_listing(1, world_id, retainer.id, 379_996, 1, false),
                    Some(retainer.clone()),
                ),
                (
                    db_listing(2, world_id, retainer.id, 400_000, 2, true),
                    Some(retainer.clone()),
                ),
            ],
            13,
        );
        // Universalis re-sends a listing we already stored.
        let delta = vec![listing_view(world_id, &retainer.name, 379_996, 1, false)];

        assert!(
            listings_to_add(delta, existing).is_empty(),
            "a re-sent listing must not be inserted twice"
        );
    }

    #[test]
    fn add_delta_respects_multiplicity_of_identical_listings() {
        // A retainer may legitimately hold several identical listings. If we
        // already store two and the delta says there are three, exactly one is new
        // — matching by key alone (rather than multiset) would insert none.
        let world_id = 54;
        let retainer = retainer_model(1, world_id, "Duplicatemus");
        let existing = vec![
            (
                db_listing(1, world_id, retainer.id, 500, 3, true),
                Some(retainer.clone()),
            ),
            (
                db_listing(2, world_id, retainer.id, 500, 3, true),
                Some(retainer.clone()),
            ),
        ];
        let delta = vec![
            listing_view(world_id, &retainer.name, 500, 3, true),
            listing_view(world_id, &retainer.name, 500, 3, true),
            listing_view(world_id, &retainer.name, 500, 3, true),
        ];

        let to_add = listings_to_add(delta, existing);
        assert_eq!(to_add.len(), 1, "exactly one of the three is new");
    }

    #[test]
    fn add_delta_into_an_empty_board_inserts_everything() {
        let world_id = 54;
        let retainer = retainer_model(1, world_id, "Firstmus");
        let delta = shuffled(
            vec![
                listing_view(world_id, &retainer.name, 100, 1, false),
                listing_view(world_id, &retainer.name, 200, 1, true),
                listing_view(world_id, &retainer.name, 300, 2, false),
            ],
            7,
        );
        assert_eq!(listings_to_add(delta, vec![]).len(), 3);
    }

    /// Universalis' websocket sends `worldID: null` on every listing — the world
    /// is carried once on the event envelope, not per listing. Measured live:
    /// 570/570 `listings/remove` and 773/773 `listings/add` payload entries had a
    /// null `worldID`.
    ///
    /// The remove key used to lead with `world_id.unwrap_or_default()`, so the
    /// incoming side was always world `0` while the DB side held the real world.
    /// The tuples could never compare `Equal`, `PartialDiffIterator` never yielded
    /// `Same`, and `remove_listings` deleted nothing at all — retainers that
    /// repriced accumulated a row per price forever.
    ///
    /// Every other test in this module builds views with `world_id: Some(..)`,
    /// which production never does, so they all passed straight through the bug.
    /// This one uses `None` on purpose.
    /// `listing_view` plus a listing id, matching what production payloads carry
    /// since the `listingID` deserialization fix.
    fn listing_view_with_id(
        world_id: i32,
        retainer_name: &str,
        price: u32,
        quantity: u32,
        hq: bool,
        listing_id: &str,
    ) -> ListingView {
        let mut view = listing_view(world_id, retainer_name, price, quantity, hq);
        view.listing_id = Some(listing_id.to_string());
        view
    }

    fn db_listing_with_id(
        id: i32,
        world_id: i32,
        retainer_id: i32,
        price: i32,
        quantity: i32,
        hq: bool,
        listing_id: &str,
    ) -> active_listing::Model {
        let mut model = db_listing(id, world_id, retainer_id, price, quantity, hq);
        model.listing_id = Some(listing_id.to_string());
        model
    }

    // ---- identity-keyed add path ----

    #[test]
    fn upsert_skips_a_resent_listing_with_matching_id_and_state() {
        let world_id = 54;
        let retainer = retainer_model(1, world_id, "Idmus");
        let existing = vec![(
            db_listing_with_id(1, world_id, retainer.id, 500, 1, false, "abc"),
            Some(retainer.clone()),
        )];
        let delta = vec![listing_view_with_id(
            world_id,
            &retainer.name,
            500,
            1,
            false,
            "abc",
        )];
        assert!(listings_to_upsert(delta, existing).is_empty());
    }

    #[test]
    fn upsert_applies_a_reprice_on_the_same_listing_id() {
        let world_id = 54;
        let retainer = retainer_model(1, world_id, "Idmus");
        let existing = vec![(
            db_listing_with_id(1, world_id, retainer.id, 500, 1, false, "abc"),
            Some(retainer.clone()),
        )];
        // same id, new price: must be written (create_listing upserts in place)
        let delta = vec![listing_view_with_id(
            world_id,
            &retainer.name,
            450,
            1,
            false,
            "abc",
        )];
        let upserts = listings_to_upsert(delta, existing);
        assert_eq!(upserts.len(), 1);
        assert_eq!(upserts[0].0.price_per_unit, Some(450));
    }

    #[test]
    fn upsert_reports_the_replaced_row_for_a_reprice() {
        let world_id = 54;
        let retainer = retainer_model(1, world_id, "Idmus");
        let existing = vec![(
            db_listing_with_id(1, world_id, retainer.id, 500, 3, false, "abc"),
            Some(retainer.clone()),
        )];
        let delta = vec![listing_view_with_id(
            world_id,
            &retainer.name,
            450,
            3,
            false,
            "abc",
        )];

        let upserts = listings_to_upsert(delta, existing);

        assert_eq!(upserts.len(), 1);
        let (view, previous) = &upserts[0];
        assert_eq!(view.price_per_unit, Some(450));
        let previous = previous
            .as_ref()
            .expect("a reprice must carry the row it replaces");
        assert_eq!(previous.price_per_unit, 500);
        assert_eq!(previous.quantity, 3);
    }

    #[test]
    fn upsert_reports_no_previous_row_for_a_new_listing() {
        let world_id = 54;
        let retainer = retainer_model(1, world_id, "Idmus");
        let existing = vec![(
            db_listing_with_id(1, world_id, retainer.id, 500, 1, false, "abc"),
            Some(retainer.clone()),
        )];
        let delta = vec![listing_view_with_id(
            world_id,
            &retainer.name,
            700,
            1,
            false,
            "xyz",
        )];

        let upserts = listings_to_upsert(delta, existing);

        assert_eq!(upserts.len(), 1);
        assert!(upserts[0].1.is_none(), "a new id has nothing to replace");
    }

    #[test]
    fn board_diff_pairs_a_reprice_with_its_replaced_row_and_a_new_listing_with_none() {
        let world_id = 54;
        let retainer = retainer_model(1, world_id, "Idmus");
        let existing = vec![
            (
                db_listing_with_id(1, world_id, retainer.id, 500, 1, false, "abc"),
                Some(retainer.clone()),
            ),
            (
                db_listing_with_id(2, world_id, retainer.id, 900, 1, false, "gone"),
                Some(retainer.clone()),
            ),
        ];
        let board = vec![
            listing_view_with_id(world_id, &retainer.name, 450, 1, false, "abc"),
            listing_view_with_id(world_id, &retainer.name, 700, 1, false, "new"),
        ];

        let BoardDiff { added, removed } = diff_board_with_identity(board, existing);

        assert_eq!(added.len(), 2);
        let repriced = added
            .iter()
            .find(|(v, _)| v.listing_id.as_deref() == Some("abc"))
            .unwrap();
        assert_eq!(repriced.1.as_ref().map(|m| m.price_per_unit), Some(500));
        let fresh = added
            .iter()
            .find(|(v, _)| v.listing_id.as_deref() == Some("new"))
            .unwrap();
        assert!(fresh.1.is_none());
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].0.listing_id.as_deref(), Some("gone"));
    }

    #[test]
    fn listing_change_upserted_is_updated_only_with_a_previous_row() {
        let now = chrono::Utc::now();
        let previous = db_listing_with_id(1, 54, 1, 500, 3, false, "abc");
        let mut current = previous.clone();
        current.price_per_unit = 450;

        let updated = ListingChange::upserted(current.clone(), Some(&previous), now);
        assert_eq!(updated.kind, ListingChangeKind::Updated);
        assert_eq!(updated.prev_price_per_unit, Some(500));
        assert_eq!(updated.prev_quantity, Some(3));
        assert_eq!(updated.row.price_per_unit, 450);

        let added = ListingChange::upserted(current, None, now);
        assert_eq!(added.kind, ListingChangeKind::Added);
        assert_eq!(added.prev_price_per_unit, None);
        assert_eq!(added.prev_quantity, None);
    }

    /// The pre-migration bridge: a re-sent listing whose row predates the id
    /// column must not insert a second row just because the id lookup misses.
    #[test]
    fn upsert_does_not_duplicate_a_legacy_row_matching_by_content() {
        let world_id = 54;
        let retainer = retainer_model(1, world_id, "Legacymus");
        // stored before the migration: no listing_id
        let existing = vec![(
            db_listing(1, world_id, retainer.id, 500, 1, false),
            Some(retainer.clone()),
        )];
        let delta = vec![listing_view_with_id(
            world_id,
            &retainer.name,
            500,
            1,
            false,
            "abc",
        )];
        assert!(
            listings_to_upsert(delta, existing).is_empty(),
            "the id-less row already holds this listing"
        );
    }

    #[test]
    fn upsert_inserts_a_genuinely_new_listing_with_its_id() {
        let world_id = 54;
        let retainer = retainer_model(1, world_id, "Newmus");
        let existing = vec![(
            db_listing(1, world_id, retainer.id, 999, 1, false),
            Some(retainer.clone()),
        )];
        let delta = vec![listing_view_with_id(
            world_id,
            &retainer.name,
            500,
            1,
            false,
            "abc",
        )];
        let upserts = listings_to_upsert(delta, existing);
        assert_eq!(upserts.len(), 1);
        assert_eq!(upserts[0].0.listing_id.as_deref(), Some("abc"));
    }

    // ---- identity-keyed remove path ----

    #[test]
    fn remove_by_id_deletes_the_matching_row() {
        let world_id = 63;
        let retainer = retainer_model(1, world_id, "Idmus");
        let target = db_listing_with_id(1, world_id, retainer.id, 500, 1, false, "abc");
        let keeper = db_listing_with_id(2, world_id, retainer.id, 600, 1, false, "def");
        let db_rows = vec![
            (target.clone(), retainer.clone()),
            (keeper.clone(), retainer.clone()),
        ];
        let views = vec![listing_view_with_id(
            world_id,
            &retainer.name,
            500,
            1,
            false,
            "abc",
        )];
        let removed = listings_to_remove_with_identity(db_rows, views);
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].id, target.id);
    }

    /// The reorder hazard the state guard exists for: a reprice is published as
    /// remove(old state) + add(new state) with the SAME listingID, and neither
    /// Universalis' bus nor our task-per-message ingest guarantees order. When
    /// the add lands first (upserting the row to the new price), the late
    /// remove still describes the old price — deleting on id alone would kill
    /// the live listing.
    #[test]
    fn remove_by_id_keeps_a_row_the_add_already_repriced() {
        let world_id = 63;
        let retainer = retainer_model(1, world_id, "Racemus");
        // row already upserted to the NEW price by the reordered add
        let repriced = db_listing_with_id(1, world_id, retainer.id, 450, 1, false, "abc");
        let db_rows = vec![(repriced.clone(), retainer.clone())];
        // the late remove still carries the OLD price
        let views = vec![listing_view_with_id(
            world_id,
            &retainer.name,
            500,
            1,
            false,
            "abc",
        )];
        assert!(
            listings_to_remove_with_identity(db_rows, views).is_empty(),
            "a superseded removal must not delete the repriced row"
        );
    }

    /// Pre-migration bridge on the remove side: an id-carrying remove must
    /// still delete a row stored before the id column existed.
    #[test]
    fn remove_by_id_falls_back_to_content_for_legacy_rows() {
        let world_id = 63;
        let retainer = retainer_model(1, world_id, "Legacymus");
        let legacy = db_listing(1, world_id, retainer.id, 500, 1, false);
        let keeper = db_listing(2, world_id, retainer.id, 600, 1, false);
        let db_rows = vec![
            (legacy.clone(), retainer.clone()),
            (keeper.clone(), retainer.clone()),
        ];
        let views = vec![listing_view_with_id(
            world_id,
            &retainer.name,
            500,
            1,
            false,
            "abc",
        )];
        let removed = listings_to_remove_with_identity(db_rows, views);
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].id, legacy.id);
    }

    // ---- identity-keyed full-board diff ----

    #[test]
    fn board_diff_keeps_unchanged_upserts_changed_and_removes_missing_ids() {
        let world_id = 74;
        let retainer = retainer_model(1, world_id, "Boardmus");
        let unchanged = db_listing_with_id(1, world_id, retainer.id, 500, 1, false, "keep");
        let repriced = db_listing_with_id(2, world_id, retainer.id, 600, 1, false, "reprice");
        let gone = db_listing_with_id(3, world_id, retainer.id, 700, 1, false, "gone");
        let existing = vec![
            (unchanged.clone(), Some(retainer.clone())),
            (repriced.clone(), Some(retainer.clone())),
            (gone.clone(), Some(retainer.clone())),
        ];
        let board = vec![
            listing_view_with_id(world_id, &retainer.name, 500, 1, false, "keep"),
            listing_view_with_id(world_id, &retainer.name, 550, 1, false, "reprice"),
            listing_view_with_id(world_id, &retainer.name, 800, 1, false, "new"),
        ];
        let diff = diff_board_with_identity(board, existing);
        let mut added_ids: Vec<_> = diff
            .added
            .iter()
            .map(|v| v.0.listing_id.as_deref().unwrap())
            .collect();
        added_ids.sort();
        assert_eq!(added_ids, ["new", "reprice"]);
        assert_eq!(diff.removed.len(), 1);
        assert_eq!(diff.removed[0].0.id, gone.id);
    }

    /// A full board of id-carrying views deletes every legacy row while the id
    /// side re-inserts the same listings with their identity — any full-board
    /// pass is a one-shot id backfill for the item. The 306-rows-for-a-
    /// 30-listing-board duplicate pile on Coeurl/44119 is exactly what this
    /// pass cleans up.
    #[test]
    fn board_diff_replaces_legacy_rows_with_identity_rows() {
        let world_id = 74;
        let retainer = retainer_model(1, world_id, "Backfillmus");
        // three duplicate legacy rows for one real listing
        let existing: Vec<_> = (1..=3)
            .map(|i| {
                (
                    db_listing(i, world_id, retainer.id, 500, 1, false),
                    Some(retainer.clone()),
                )
            })
            .collect();
        let board = vec![listing_view_with_id(
            world_id,
            &retainer.name,
            500,
            1,
            false,
            "abc",
        )];
        let diff = diff_board_with_identity(board, existing);
        assert_eq!(
            diff.added.len(),
            1,
            "the listing re-inserts carrying its id"
        );
        assert_eq!(
            diff.removed.len(),
            3,
            "every legacy row is condemned, including the duplicate pile"
        );
    }

    #[test]
    fn remove_listings_matches_views_with_no_world_id_like_the_websocket_sends() {
        let world_id = 63;
        let retainer = retainer_model(1, world_id, "Luicy");
        // A retainer repriced this item: the old row should go, the new one stay.
        let old_price = db_listing(1, world_id, retainer.id, 24_999, 1, false);
        let new_price = db_listing(2, world_id, retainer.id, 96_998, 1, false);
        let db_rows = vec![
            (old_price.clone(), retainer.clone()),
            (new_price.clone(), retainer.clone()),
        ];

        // The websocket's remove payload, exactly as it arrives: no world id.
        let mut view = listing_view(world_id, &retainer.name, 24_999, 1, false);
        view.world_id = None;

        let removed = listings_to_remove(db_rows, vec![view]);
        assert_eq!(
            removed.len(),
            1,
            "a remove view with no world id must still match the stored row"
        );
        assert_eq!(removed[0].id, old_price.id);
    }

    /// The same reprice, but with several items in flight, to confirm the key
    /// still discriminates once world is no longer part of it.
    #[test]
    fn remove_listings_without_world_id_still_discriminates_between_listings() {
        let world_id = 63;
        let luicy = retainer_model(1, world_id, "Luicy");
        let other = retainer_model(2, world_id, "Someoneelse");
        let target = db_listing(1, world_id, luicy.id, 147_901, 1, false);
        let db_rows = vec![
            (target.clone(), luicy.clone()),
            // same price, different retainer
            (db_listing(2, world_id, other.id, 147_901, 1, false), other),
            // same retainer, different price
            (
                db_listing(3, world_id, luicy.id, 147_879, 1, false),
                luicy.clone(),
            ),
            // same retainer and price, but HQ
            (
                db_listing(4, world_id, luicy.id, 147_901, 1, true),
                luicy.clone(),
            ),
        ];

        let mut view = listing_view(world_id, &luicy.name, 147_901, 1, false);
        view.world_id = None;

        let removed = listings_to_remove(db_rows, vec![view]);
        assert_eq!(removed.len(), 1, "exactly one row matches");
        assert_eq!(removed[0].id, target.id);
    }

    #[test]
    fn remove_listings_matches_rows_stored_from_none_price_views() {
        // A listing that arrived with `price_per_unit: None` was stored by
        // `write_listing_batch` with price = total and quantity = 1. When the
        // websocket later removes it (again with None price/quantity), the
        // remove key must resolve those Nones the same way, or the row can never
        // match and lingers as a permanent phantom. The old key used
        // `unwrap_or_default()` (= 0), which never matched the stored
        // (price = total, quantity = 1) row.
        let world_id = 600;
        let retainer = retainer_model(7, world_id, "Phantomus");
        // stored with the insert-path fallbacks: price = total (750), qty = 1
        let stored = db_listing(50, world_id, retainer.id, 750, 1, false);
        let keeper = db_listing(51, world_id, retainer.id, 200, 2, false);
        let db_rows = vec![
            (stored.clone(), retainer.clone()),
            (keeper.clone(), retainer.clone()),
        ];
        let remove_views = vec![listing_view_raw(
            world_id,
            &retainer.name,
            None,
            None,
            false,
            750,
        )];

        let removed = listings_to_remove(db_rows, remove_views);
        assert_eq!(
            removed.len(),
            1,
            "the None-price listing must be matched for removal"
        );
        assert_eq!(removed[0].id, stored.id);
        // MAJOR-1 note: `set_last_updated` gating lives in the async
        // `remove_listings` DB method and can't be unit-tested here; the pure
        // contract this test relies on is that an empty return from
        // `listings_to_remove` means nothing was deleted (and thus no marker
        // stamp).
    }
}

#[cfg(test)]
mod bigint_id_tests {
    use super::*;
    use chrono::Local;
    use sea_orm::{
        ActiveModelTrait, ActiveValue::NotSet, ConnectionTrait, Database, Set, TransactionTrait,
    };

    /// `active_listing.id` is `bigint` and the sequence starts at `2^31`, so
    /// the entity must round-trip ids past `i32::MAX` — sqlx rejects decoding
    /// `INT8` into `i32`, which is how a stale entity type would surface.
    #[tokio::test]
    #[ignore = "requires PostgreSQL via MIGRATION_TEST_DATABASE_URL"]
    async fn listing_ids_beyond_i32_round_trip() {
        let db = Database::connect(std::env::var("MIGRATION_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        let tx = db.begin().await.unwrap();
        tx.execute_unprepared(
            "INSERT INTO region (id, name) VALUES (1, 'North-America') ON CONFLICT DO NOTHING;
             INSERT INTO datacenter (id, name, region_id) VALUES (5, 'Aether', 1) ON CONFLICT DO NOTHING;
             INSERT INTO world (id, name, datacenter_id) VALUES (79, 'Gilgamesh', 5) ON CONFLICT DO NOTHING;
             INSERT INTO retainer_city (id, name) VALUES (1, 'Limsa') ON CONFLICT DO NOTHING;
             INSERT INTO retainer (id, world_id, name, retainer_city_id)
                 VALUES (987654321, 79, 'Bigint Retainer', 1) ON CONFLICT DO NOTHING;",
        )
        .await
        .unwrap();
        let listing = |id: Option<i64>| active_listing::ActiveModel {
            id: id.map(Set).unwrap_or(NotSet),
            world_id: Set(79),
            item_id: Set(5057),
            retainer_id: Set(987654321),
            price_per_unit: Set(100),
            quantity: Set(1),
            hq: Set(false),
            timestamp: Set(Local::now().naive_utc()),
            is_crafted: Set(false),
            on_mannequin: Set(false),
            ..Default::default()
        };

        let explicit = listing(Some(9_000_000_000)).insert(&tx).await.unwrap();
        assert_eq!(explicit.id, 9_000_000_000);
        let from_sequence = listing(None).insert(&tx).await.unwrap();
        assert!(
            from_sequence.id > i64::from(i32::MAX),
            "{}",
            from_sequence.id
        );

        let found = active_listing::Entity::find_by_id(9_000_000_000_i64)
            .one(&tx)
            .await
            .unwrap()
            .expect("listing was inserted");
        assert_eq!(ActiveListing::from(found).id, 9_000_000_000);
        let removed = active_listing::Entity::delete_many()
            .filter(active_listing::Column::Id.is_in([explicit.id, from_sequence.id]))
            .exec(&tx)
            .await
            .unwrap();
        assert_eq!(removed.rows_affected, 2);
        tx.rollback().await.unwrap();
    }
}

#[cfg(test)]
mod batched_ingest_tests {
    use super::*;
    use crate::common::test_db::{connect, listing, seed_market};

    #[test]
    fn payload_identity_dedup_keeps_the_last_state_and_legacy_multiplicity() {
        let a = listing("same", 100);
        let b = listing("same", 200);
        let mut legacy = listing("legacy", 300);
        legacy.listing_id = None;
        let rows = deduplicate_listing_ids(vec![a, legacy.clone(), b, legacy]);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows.iter().filter(|r| r.listing_id.is_none()).count(), 2);
        assert_eq!(
            rows.iter()
                .find(|r| r.listing_id.is_some())
                .unwrap()
                .price_per_unit,
            Some(200)
        );
    }

    #[tokio::test]
    #[ignore = "requires an explicitly opted-in disposable PostgreSQL database"]
    async fn batched_ingest_preserves_identities_multiplicity_and_metadata() {
        let db = connect().await;
        seed_market(&db).await;
        let world = WorldId(30001);
        let item = ItemId(9010);
        let mut input: Vec<_> = (0..600)
            .map(|i| {
                let mut row = listing(&format!("batch{i}"), 100);
                row.hq = i % 2 == 0;
                row
            })
            .collect();
        input[0].materia = vec![universalis::MateriaView {
            slot_id: Some(0),
            materia_id: 10,
        }];
        input[0].stain_id = Some(5);
        input[0].creator_name = Some("Batch Crafter".into());
        input[0].is_crafted = true;
        let mut legacy = listing("legacy-batch", 100);
        legacy.listing_id = None;
        input.extend([legacy.clone(), legacy]);
        let first = db.add_listings(input.clone(), item, world).await.unwrap();
        assert_eq!(first.added.len(), 602);
        let stored = db.get_listings_for_world(world, item).await.unwrap();
        assert_eq!(stored.iter().filter(|r| r.listing_id.is_none()).count(), 2);
        let crafted = stored
            .iter()
            .find(|r| r.listing_id.as_deref() == Some("batch0"))
            .unwrap();
        assert_eq!(crafted.materia.as_ref().unwrap().0[0].materia_id, 10);
        assert_eq!(crafted.stain_id, Some(5));
        assert_eq!(crafted.creator_name.as_deref(), Some("Batch Crafter"));
        assert!(crafted.is_crafted);
        // The final occurrence matches the stored row: it must cancel the
        // earlier reprice before diffing, not after it was filtered out.
        let mut early = input[0].clone();
        early.price_per_unit = Some(200);
        let no_change = db
            .add_listings(vec![early.clone(), input[0].clone()], item, world)
            .await
            .unwrap();
        assert!(no_change.added.is_empty());
        let mut last = input[599].clone();
        last.price_per_unit = Some(300);
        let repriced = db
            .add_listings(vec![last, early], item, world)
            .await
            .unwrap();
        assert_eq!(repriced.changes.len(), 2);
        for change in &repriced.changes {
            assert_eq!(change.kind, ListingChangeKind::Updated);
            assert_eq!(change.prev_price_per_unit, Some(100));
            assert_eq!(
                change.row.price_per_unit,
                if change.row.listing_id.as_deref() == Some("batch0") {
                    200
                } else {
                    300
                }
            );
        }
        let version = db.capture_listing_board(world, item).await.unwrap();
        let reconciled = db
            .update_listings(input[..100].to_vec(), item, world, version)
            .await
            .unwrap();
        assert_eq!(reconciled.removed.len(), 502);
        assert_eq!(
            db.get_listings_for_world(world, item).await.unwrap().len(),
            100
        );
        assert_eq!(
            reconciled
                .changes
                .iter()
                .filter(|c| c.kind == ListingChangeKind::Updated)
                .count(),
            1
        );

        // Distinct boards share this budget. Block every writer permit, then
        // verify a queued writer has not claimed a pool connection and a
        // normal read remains available. Cancellation releases its queue slot.
        let one = db.ingest_budget.acquire().await.unwrap();
        let two = db.ingest_budget.acquire().await.unwrap();
        let queued: Vec<_> = (0..10)
            .map(|i| {
                let clone = db.clone();
                let row = input[0].clone();
                async move { clone.add_listings(vec![row], ItemId(9020 + i), world).await }
            })
            .collect();
        let mut waiting = Box::pin(futures::future::join_all(queued));
        assert!(futures::poll!(&mut waiting).is_pending());
        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            db.get_world("AuditWorld"),
        )
        .await
        .unwrap()
        .unwrap();
        drop(waiting);
        drop((one, two));
        db.add_listings(vec![input[0].clone()], ItemId(9011), world)
            .await
            .unwrap();
    }
}
