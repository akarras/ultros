use std::sync::Arc;

use tokio::sync::broadcast::{channel, error::RecvError};
use tracing::warn;
use ultros_api_types::{
    alert::AlertEvent,
    user::OwnedRetainer,
    websocket::{ListEventData, ListingEventData, SaleEventData},
};
use ultros_db::entity::*;

pub type EventBus<T> = tokio::sync::broadcast::Receiver<EventType<Arc<T>>>;
pub type EventProducer<T> = tokio::sync::broadcast::Sender<EventType<Arc<T>>>;

/// One merged list-document update, relayed to every other subscriber of
/// that list. `origin_socket` is the socket that sent it, so the relay skips
/// the sender; server-side writers carry `None`.
///
/// When `remote_wake` is true, the event came from another replica over
/// Postgres `LISTEN/NOTIFY` with no CRDT bytes attached; document relays emit
/// `ServerClient::Stale` so clients re-handshake and pull the authoritative
/// delta from Postgres.
#[derive(Debug)]
pub struct ListDocEvent {
    pub list_id: i32,
    pub update: Vec<u8>,
    pub origin_socket: Option<u64>,
    pub remote_wake: bool,
}

impl ListDocEvent {
    pub fn local_update(list_id: i32, update: Vec<u8>, origin_socket: Option<u64>) -> Self {
        Self {
            list_id,
            update,
            origin_socket,
            remote_wake: false,
        }
    }

    pub fn remote_wake(list_id: i32) -> Self {
        Self {
            list_id,
            update: Vec::new(),
            origin_socket: None,
            remote_wake: true,
        }
    }
}

/// Ring size for the list buses. A MakePlace import or a bulk HQ change
/// emits one event per row; 40 slots turned those into `Stale` refetch storms.
const LISTS_BUS_SIZE: usize = 1024;

/// A recorded alert fire, addressed to its owner's inbox. Broadcast on the
/// `notifications` bus by `crate::alerts::inbox::record_fire` so every open
/// websocket for that user can push it without a poll; also the payload the
/// REST inbox endpoints serve on a fetch/paginate.
#[derive(Debug, Clone)]
pub struct NotificationEvent {
    pub owner: i64,
    pub event: AlertEvent,
}

/// Ring size for the notifications bus. Sized like `retainer_undercut`
/// (another per-user, low-volume alert fan-out) with headroom: a user with
/// several alerts on tight cooldowns firing in a burst (e.g. a market crash)
/// shouldn't lose events before their socket drains them.
const NOTIFICATIONS_BUS_SIZE: usize = 256;

#[derive(Clone, Debug)]
pub enum EventType<T> {
    Remove(T),
    Add(T),
    Update(T),
}

impl<T> From<EventType<T>> for ultros_api_types::websocket::EventType<T> {
    fn from(value: EventType<T>) -> Self {
        use ultros_api_types::websocket::EventType as WEvent;
        match value {
            EventType::Remove(t) => WEvent::Removed(t),
            EventType::Add(t) => WEvent::Added(t),
            EventType::Update(t) => WEvent::Updated(t),
        }
    }
}

impl<T> AsRef<T> for EventType<T> {
    fn as_ref(&self) -> &T {
        match self {
            EventType::Remove(t) => t,
            EventType::Add(t) => t,
            EventType::Update(t) => t,
        }
    }
}

impl<T> EventType<Arc<T>> {
    pub fn removed(data: T) -> Self {
        EventType::Remove(Arc::new(data))
    }

    pub fn added(data: T) -> Self {
        EventType::Add(Arc::new(data))
    }

    #[allow(unused)]
    pub fn updated(data: T) -> Self {
        EventType::Update(Arc::new(data))
    }
}

/// Ring size for the listings bus.
///
/// A tokio broadcast channel drops the *oldest* value once the ring is full, so
/// anything a slow consumer hasn't drained yet is lost — see
/// `ultros_analyzer_bus_lagged_total` for when that happens.
///
/// Sizing comes from the catch-up service, which bursts far harder than the
/// websocket does: `UpdateService::check_items` walks item ids in chunks of 100
/// and drives each chunk through `buffer_unordered(50)`, and every item emits
/// *two* listing events (Add + Remove). So a single chunk can put ~200 events on
/// the bus as fast as Postgres finishes writing, while the analyzer's listings
/// loop drains them one at a time. The original value of 100 was smaller than one
/// chunk's burst, i.e. guaranteed to lag during any full sweep.
///
/// 1024 still wasn't enough: `ultros_analyzer_bus_lagged_total` recorded ~99k
/// dropped listing events in a week, in bursts. Dropped events are not merely
/// delayed — a lost `listings/remove` strands a cheapest price that no later
/// event can correct — so headroom is worth real memory here.
///
/// 8192 is ~40 chunks. Slots hold `Arc<ListingEventData>`, so the ring costs one
/// pointer per slot plus the events still referenced by it; a typical event
/// carries a handful of listings (~1-2 KiB), keeping a full ring in the tens of
/// MiB. Buffer size is a mitigation, not a fix — a consumer that is persistently
/// slower than the producer lags at any size, which is why the refill path no
/// longer holds a lock across its database round-trips.
const LISTINGS_BUS_SIZE: usize = 8192;

/// Ring size for the sale-history bus.
///
/// Same burst source as [`LISTINGS_BUS_SIZE`] — one sale event per item, so ~100
/// per catch-up chunk against 40 slots previously. Lag here is worse than on the
/// listings bus because the analyzer's history loop is the *only* thing feeding
/// the ClickHouse dual-write: dropped events vanish from both the in-RAM sale
/// history and ClickHouse while Postgres stays correct, so the two silently
/// drift apart.
///
/// 512 is ~5 chunks of headroom. `SaleEventData` is a plain vec of sales with no
/// retainer payload, so slots are cheaper than the listings bus'.
const HISTORY_BUS_SIZE: usize = 512;

/// Signal broadcast to open authenticated browser WebSockets so revoked
/// sessions close immediately (or re-verify against Postgres after a listener
/// reconnect) rather than outliving logout or account deletion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthRevocationSignal {
    TokenHash([u8; 32]),
    User(u64),
    ClearAll,
}

pub fn create_event_busses() -> (EventSenders, EventReceivers) {
    let (retainer_sender, retainer_receiver) = channel(10);
    let (snapshot_sender, snapshot_receiver) = channel(256);
    let (listing_sender, listing_receiver) = channel(LISTINGS_BUS_SIZE);
    let (alert_sender, alert_receiver) = channel(10);
    let (retainer_undercut_sender, retainer_undercut_receiver) = channel(40);
    let (history_sender, history_receiver) = channel(HISTORY_BUS_SIZE);
    let (list_sender, list_receiver) = channel(LISTS_BUS_SIZE);
    let (list_doc_sender, list_doc_receiver) = channel(LISTS_BUS_SIZE);
    let (notifications_sender, notifications_receiver) = channel(NOTIFICATIONS_BUS_SIZE);
    let (wakeup_resync_sender, wakeup_resync_receiver) = channel(16);
    let (market_resync_sender, market_resync_receiver) = channel(16);
    let (auth_revocations_sender, auth_revocations_receiver) = channel(256);
    (
        EventSenders {
            retainers: retainer_sender,
            retainer_snapshots: snapshot_sender,
            listings: listing_sender,
            alerts: alert_sender,
            retainer_undercut: retainer_undercut_sender,
            history: history_sender,
            lists: list_sender,
            list_docs: list_doc_sender,
            notifications: notifications_sender,
            wakeup_resync: wakeup_resync_sender,
            market_resync: market_resync_sender,
            auth_revocations: auth_revocations_sender,
        },
        EventReceivers {
            retainers: retainer_receiver,
            retainer_snapshots: snapshot_receiver,
            listings: listing_receiver,
            alerts: alert_receiver,
            retainer_undercut: retainer_undercut_receiver,
            history: history_receiver,
            lists: list_receiver,
            list_docs: list_doc_receiver,
            notifications: notifications_receiver,
            wakeup_resync: wakeup_resync_receiver,
            market_resync: market_resync_receiver,
            auth_revocations: auth_revocations_receiver,
        },
    )
}

#[derive(Clone)]
pub struct EventSenders {
    pub retainers: EventProducer<OwnedRetainer>,
    /// Owner IDs only. A private capture changes neither ownership nor public prices.
    pub retainer_snapshots: tokio::sync::broadcast::Sender<i64>,
    pub listings: EventProducer<ListingEventData>,
    pub alerts: EventProducer<alert::Model>,
    pub retainer_undercut: EventProducer<alert_retainer_undercut::Model>,
    pub history: EventProducer<SaleEventData>,
    pub lists: EventProducer<ListEventData>,
    /// Sent by `crate::lists::ListSync::publish`.
    pub list_docs: EventProducer<ListDocEvent>,
    /// Sent by `crate::alerts::inbox::record_fire` on every alert fire.
    pub notifications: EventProducer<NotificationEvent>,
    /// Broadcast whenever the Postgres `LISTEN/NOTIFY` bridge reconnects after
    /// a disconnect or runs its periodic fallback reconciliation.
    pub wakeup_resync: tokio::sync::broadcast::Sender<()>,
    /// Broadcast whenever the split-mode HTTP/2 market event relay reconnects
    /// after a disconnect or receives a lag notice from `ultros-market`.
    pub market_resync: tokio::sync::broadcast::Sender<()>,
    /// Broadcast on logout, account deletion, remote `ultros_auth_revoke`, and
    /// `PgListener` reconnect so open authenticated WebSockets terminate promptly.
    pub auth_revocations: tokio::sync::broadcast::Sender<AuthRevocationSignal>,
}

/// Base event type for communicating across different parts of the app
#[derive(Debug)]
pub struct EventReceivers {
    pub retainers: EventBus<OwnedRetainer>,
    pub retainer_snapshots: tokio::sync::broadcast::Receiver<i64>,
    pub listings: EventBus<ListingEventData>,
    pub alerts: EventBus<alert::Model>,
    pub retainer_undercut: EventBus<alert_retainer_undercut::Model>,
    pub history: EventBus<SaleEventData>,
    pub lists: EventBus<ListEventData>,
    pub list_docs: EventBus<ListDocEvent>,
    pub notifications: EventBus<NotificationEvent>,
    /// Fires whenever the cross-replica `PgListener` reconnects or reconciles.
    pub wakeup_resync: tokio::sync::broadcast::Receiver<()>,
    /// Fires whenever the split-mode market event relay reconnects or lags.
    pub market_resync: tokio::sync::broadcast::Receiver<()>,
    /// Fires on session revocation so active authenticated sockets close.
    pub auth_revocations: tokio::sync::broadcast::Receiver<AuthRevocationSignal>,
}

/// Outcome of a broadcast `recv()`, distinguished so callers can react
/// correctly to each case — see [`handle_bus_recv`].
#[derive(Debug, PartialEq, Eq)]
pub enum BusRecv<T> {
    /// A value arrived; process it.
    Msg(T),
    /// The channel discarded events this receiver was too slow to read. The
    /// receiver is still live and positioned at the oldest surviving value, so
    /// the caller should keep looping.
    Lagged,
    /// Every sender is gone; `recv()` will return `Closed` *immediately,
    /// forever*. The caller must break out of its loop — looping on a closed
    /// bus is a hot spin that emits a warning per iteration.
    Closed,
}

/// Classifies a broadcast `recv()` result, reporting lag instead of swallowing it.
///
/// `if let Ok(..) = rx.recv().await` looks harmless but hides the one error that
/// actually costs data: [`RecvError::Lagged`] means the channel already threw
/// away `n` values because this receiver couldn't keep up. Postgres still has
/// them (every producer writes there first), so nothing 500s — the in-RAM caches
/// and the ClickHouse mirror just quietly drift away from the truth.
///
/// Callers should keep looping on [`BusRecv::Lagged`] but **must break on
/// [`BusRecv::Closed`]**: a closed channel fails every subsequent `recv()`
/// immediately, so treating it like lag turns the consumer loop into a hot
/// spin that floods tracing (and therefore Glitchtip) with one warning per
/// iteration.
pub fn handle_bus_recv<T>(bus: &'static str, result: Result<T, RecvError>) -> BusRecv<T> {
    match result {
        Ok(value) => BusRecv::Msg(value),
        Err(RecvError::Lagged(skipped)) => {
            metrics::counter!("ultros_analyzer_bus_lagged_total", "bus" => bus).increment(skipped);
            warn!(
                bus,
                skipped,
                "consumer fell behind the event bus; dropped events never reach the \
                 in-RAM caches or ClickHouse (Postgres is unaffected)"
            );
            BusRecv::Lagged
        }
        Err(RecvError::Closed) => {
            warn!(bus, "event bus closed, no further events will arrive");
            BusRecv::Closed
        }
    }
}

impl Clone for EventReceivers {
    fn clone(&self) -> Self {
        Self {
            retainers: self.retainers.resubscribe(),
            retainer_snapshots: self.retainer_snapshots.resubscribe(),
            listings: self.listings.resubscribe(),
            alerts: self.alerts.resubscribe(),
            retainer_undercut: self.retainer_undercut.resubscribe(),
            history: self.history.resubscribe(),
            lists: self.lists.resubscribe(),
            list_docs: self.list_docs.resubscribe(),
            notifications: self.notifications.resubscribe(),
            wakeup_resync: self.wakeup_resync.resubscribe(),
            market_resync: self.market_resync.resubscribe(),
            auth_revocations: self.auth_revocations.resubscribe(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delivered_value_passes_through() {
        assert_eq!(handle_bus_recv::<i32>("test", Ok(7)), BusRecv::Msg(7));
    }

    /// Lag and close are *different* outcomes and must stay distinguishable:
    /// lag means "keep looping", close means "break". Collapsing them (the
    /// bug this replaces) made a closed bus spin hot — `recv()` on a closed
    /// channel returns immediately, forever, so a keep-looping caller burned a
    /// core and emitted one warning per iteration into tracing/Glitchtip.
    #[test]
    fn lag_and_close_are_distinguished() {
        assert_eq!(
            handle_bus_recv::<i32>("test", Err(RecvError::Lagged(12))),
            BusRecv::Lagged
        );
        assert_eq!(
            handle_bus_recv::<i32>("test", Err(RecvError::Closed)),
            BusRecv::Closed
        );
    }

    /// The bug this replaces: `if let Ok(..) = recv()` treats a lag exactly like
    /// a delivered value it happened not to match, so a burst larger than the
    /// ring vanishes with no log, no metric, and no way to tell from the
    /// outside. Here the lag is surfaced once and the loop keeps consuming
    /// every value that survived in the ring.
    #[tokio::test]
    async fn a_burst_larger_than_the_ring_reports_lag_then_resumes() {
        let (tx, mut rx) = channel(2);
        for i in 0..5 {
            tx.send(i).unwrap();
        }

        // The oldest three were dropped by the channel; the next recv says so.
        assert_eq!(handle_bus_recv("test", rx.recv().await), BusRecv::Lagged);

        // Everything still in the ring is delivered normally afterwards.
        assert_eq!(handle_bus_recv("test", rx.recv().await), BusRecv::Msg(3));
        assert_eq!(handle_bus_recv("test", rx.recv().await), BusRecv::Msg(4));

        // And the receiver keeps working for values sent after the lag.
        tx.send(5).unwrap();
        assert_eq!(handle_bus_recv("test", rx.recv().await), BusRecv::Msg(5));
    }

    /// Once every sender is dropped the receiver drains what's left in the
    /// ring and then reports `Closed` on every subsequent recv — which is why
    /// callers must break rather than loop.
    #[tokio::test]
    async fn a_closed_bus_drains_then_reports_closed_forever() {
        let (tx, mut rx) = channel::<i32>(4);
        tx.send(1).unwrap();
        drop(tx);

        // The value that was already in the ring still arrives.
        assert_eq!(handle_bus_recv("test", rx.recv().await), BusRecv::Msg(1));

        // After that, Closed — immediately, on every call.
        assert_eq!(handle_bus_recv("test", rx.recv().await), BusRecv::Closed);
        assert_eq!(handle_bus_recv("test", rx.recv().await), BusRecv::Closed);
    }
}
