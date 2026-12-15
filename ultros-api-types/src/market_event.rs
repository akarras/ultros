//! Private durable interchange between the market writers and analytics store.
//! Listing identifiers and receipt times must not be exposed by public routes.
//! All times are UTC Unix seconds, matching the original analytics projection.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum ListingSource {
    Websocket,
    Catchup,
    Manual,
    Snapshot,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum ListingAction {
    Added,
    Updated,
    Removed,
}

/// Version 1 of the transactional market outbox payload. Keep the original
/// signed numbers until the store validates them. Unrepresentable input can
/// be quarantined without rolling back or silently altering the source.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "event")]
pub enum MarketEvent {
    Listing {
        at: i64,
        world: i32,
        item: i32,
        hq: bool,
        price: i32,
        quantity: i32,
        action: ListingAction,
        source: ListingSource,
        listing_id: String,
        pg_id: i64,
        retainer: i32,
        previous_price: i32,
        previous_quantity: i32,
        reviewed_at: i64,
    },
    Receipt {
        at: i64,
        world: i32,
        item: i32,
        hq: bool,
        price: i32,
        quantity: i32,
        pg_id: i32,
        sold_at: i64,
    },
    /// Captures *all* sales after the legacy projection stops. Separate from
    /// real-time receipts to preserve the original receipt semantics.
    SaleReplay {
        at: i64,
        world: i32,
        item: i32,
        hq: bool,
        price: i32,
        quantity: i32,
        pg_id: i32,
        buyer_id: i32,
        sold_at: i64,
    },
    Floor {
        at: i64,
        world: i32,
        item: i32,
        hq: bool,
        price: i32,
        reason: u8,
    },
    Anchor {
        at: i64,
        world: i32,
    },
}
