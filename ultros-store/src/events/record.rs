use super::*;
use crate::records::{FixedRecord, PackedItemKey};
use ultros_api_types::market_event::{ListingAction, ListingSource};

/// The field order is the sort order. One item's worlds stay together, because
/// pages and batches ask for a few items across many worlds. The projection
/// includes both identities and previous values. No lossy hashes.
/// New, unrepresentable IDs remain in the quarantine with their full payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct EventRecord {
    pub(super) stream: u8,
    pub(super) key: PackedItemKey,
    pub(super) world: u16,
    pub(super) at: u32,
    kind: u8,
    source: u8,
    price: i32,
    quantity: u16,
    pg_id: i64,
    retainer: i32,
    previous_price: i32,
    previous_quantity: u16,
    auxiliary_time: u32,
    delivery: i64,
    length: u8,
    identity: [u8; ID_BYTES],
}

/// A stored listing event. Prices were checked to be nonnegative on the way in.
pub struct ListingRow<'a> {
    pub at: u32,
    pub world: u16,
    pub item: i32,
    pub hq: bool,
    pub price: u32,
    pub quantity: u16,
    pub action: ListingAction,
    pub source: ListingSource,
    pub listing_id: &'a str,
    pub pg_id: i64,
    pub retainer: i32,
    pub previous_price: u32,
    pub previous_quantity: u16,
    pub reviewed_at: u32,
}

// Historical external IDs include 70-byte values. Preserve the exact UTF-8
// bytes. Oversized future inputs stay in the source outbox for quarantine.
const ID_BYTES: usize = 128;
/// Everything except the listing identity, which only listings have. Sealed
/// files store the used identity bytes separately instead of 128 per row.
pub(super) const HEAD: usize = 50;

/// The reason of a floor that was not recorded with a board change, but found
/// by comparing the whole board with the recorded floors.
const RESYNC: u8 = 3;

/// The fields needed to skip a row without decoding the rest of it.
pub(super) struct Peek {
    pub stream: u8,
    pub key: PackedItemKey,
    pub world: u16,
    pub at: u32,
    pub identity: usize,
}

pub(super) fn peek(head: &[u8; HEAD]) -> Peek {
    Peek {
        stream: head[0],
        key: PackedItemKey(u32::from_le_bytes(head[3..7].try_into().unwrap())),
        world: u16::from_le_bytes([head[1], head[2]]),
        at: u32::from_le_bytes(head[7..11].try_into().unwrap()),
        identity: usize::from(head[49]),
    }
}

fn epoch(t: i64) -> Result<u32, StoreError> {
    u32::try_from(t).map_err(|_| invalid("market timestamp outside UTC second range"))
}

fn location(world: i32, item: i32, hq: bool) -> Result<(u16, PackedItemKey), StoreError> {
    if world <= 0 || item <= 0 {
        return Err(invalid("invalid market world or item"));
    }
    Ok((
        u16::try_from(world).map_err(|_| invalid("invalid world"))?,
        PackedItemKey::new(item, hq),
    ))
}

impl EventRecord {
    pub fn delivery_id(&self) -> i64 {
        self.delivery
    }

    /// Of two floors of one item and world, the greater one counts. That is the
    /// later one, and within a second the one recorded last: PostgreSQL gave out
    /// the ID while the board was locked.
    ///
    /// That is not true of a resync. It holds the board as it was read at the
    /// start of that second and gets its ID much later, so any change recorded
    /// in that second counts instead. Imported rows have no ID. Among those the
    /// cheaper price counts, as in the ClickHouse queries.
    pub fn floor_order(&self) -> (u32, i64, std::cmp::Reverse<i32>) {
        let id = if self.kind == RESYNC {
            0
        } else {
            self.delivery
        };
        (self.at, id, std::cmp::Reverse(self.price))
    }

    pub fn new(delivery: i64, payload: &MarketEvent) -> Result<Self, StoreError> {
        if delivery <= 0 {
            return Err(invalid("invalid market delivery ID"));
        }
        let mut row = Self::historical(payload)?;
        row.delivery = delivery;
        Ok(row)
    }

    pub(super) fn identity(&self) -> &[u8] {
        &self.identity[..usize::from(self.length)]
    }

    pub(super) fn encode_head(&self, b: &mut [u8; HEAD]) {
        b[0] = self.stream;
        b[1..3].copy_from_slice(&self.world.to_le_bytes());
        b[3..7].copy_from_slice(&self.key.0.to_le_bytes());
        b[7..11].copy_from_slice(&self.at.to_le_bytes());
        b[11] = self.kind;
        b[12] = self.source;
        b[13..17].copy_from_slice(&self.price.to_le_bytes());
        b[17..19].copy_from_slice(&self.quantity.to_le_bytes());
        b[19..27].copy_from_slice(&self.pg_id.to_le_bytes());
        b[27..31].copy_from_slice(&self.retainer.to_le_bytes());
        b[31..35].copy_from_slice(&self.previous_price.to_le_bytes());
        b[35..37].copy_from_slice(&self.previous_quantity.to_le_bytes());
        b[37..41].copy_from_slice(&self.auxiliary_time.to_le_bytes());
        b[41..49].copy_from_slice(&self.delivery.to_le_bytes());
        b[49] = self.length;
    }

    /// `None` if the identity is longer than any valid record's.
    pub(super) fn from_parts(b: &[u8; HEAD], identity: &[u8]) -> Option<Self> {
        let mut id = [0; ID_BYTES];
        id.get_mut(..identity.len())?.copy_from_slice(identity);
        Some(Self {
            stream: b[0],
            world: u16::from_le_bytes(b[1..3].try_into().unwrap()),
            key: PackedItemKey(u32::from_le_bytes(b[3..7].try_into().unwrap())),
            at: u32::from_le_bytes(b[7..11].try_into().unwrap()),
            kind: b[11],
            source: b[12],
            price: i32::from_le_bytes(b[13..17].try_into().unwrap()),
            quantity: u16::from_le_bytes(b[17..19].try_into().unwrap()),
            pg_id: i64::from_le_bytes(b[19..27].try_into().unwrap()),
            retainer: i32::from_le_bytes(b[27..31].try_into().unwrap()),
            previous_price: i32::from_le_bytes(b[31..35].try_into().unwrap()),
            previous_quantity: u16::from_le_bytes(b[35..37].try_into().unwrap()),
            auxiliary_time: u32::from_le_bytes(b[37..41].try_into().unwrap()),
            delivery: i64::from_le_bytes(b[41..49].try_into().unwrap()),
            length: b[49],
            identity: id,
        })
    }

    pub(super) fn historical(payload: &MarketEvent) -> Result<Self, StoreError> {
        let mut row = Self {
            stream: 0,
            world: 0,
            key: PackedItemKey(0),
            at: 0,
            kind: 0,
            source: 0,
            price: 0,
            quantity: 0,
            pg_id: 0,
            retainer: 0,
            previous_price: 0,
            previous_quantity: 0,
            auxiliary_time: 0,
            delivery: 0,
            length: 0,
            identity: [0; ID_BYTES],
        };
        let qty = |n| u16::try_from(n).map_err(|_| invalid("invalid market quantity"));
        match *payload {
            MarketEvent::Listing {
                at,
                world,
                item,
                hq,
                price,
                quantity,
                action,
                source,
                ref listing_id,
                pg_id,
                retainer,
                previous_price,
                previous_quantity,
                reviewed_at,
            } => {
                row.stream = LISTINGS;
                (row.world, row.key) = location(world, item, hq)?;
                row.at = epoch(at)?;
                row.kind = match action {
                    ListingAction::Added => 1,
                    ListingAction::Updated => 2,
                    ListingAction::Removed => 3,
                };
                row.source = match source {
                    ListingSource::Websocket => 1,
                    ListingSource::Catchup => 2,
                    ListingSource::Manual => 3,
                    ListingSource::Snapshot => 4,
                };
                row.price = price;
                row.quantity = qty(quantity)?;
                row.pg_id = pg_id;
                row.retainer = retainer;
                row.previous_price = previous_price;
                row.previous_quantity = qty(previous_quantity)?;
                row.auxiliary_time = epoch(reviewed_at)?;
                if listing_id.len() > row.identity.len() {
                    return Err(invalid("listing ID exceeds market format v1"));
                }
                row.length = listing_id.len() as u8;
                row.identity[..listing_id.len()].copy_from_slice(listing_id.as_bytes());
            }
            MarketEvent::Receipt {
                at,
                world,
                item,
                hq,
                price,
                quantity,
                pg_id,
                sold_at,
            }
            | MarketEvent::SaleReplay {
                at,
                world,
                item,
                hq,
                price,
                quantity,
                pg_id,
                sold_at,
                ..
            } => {
                if let MarketEvent::SaleReplay { buyer_id, .. } = *payload {
                    row.stream = SALE_REPLAY;
                    row.retainer = buyer_id;
                } else {
                    row.stream = RECEIPTS;
                }
                (row.world, row.key) = location(world, item, hq)?;
                row.at = epoch(at)?;
                row.price = price;
                row.quantity = qty(quantity)?;
                row.pg_id = i64::from(pg_id);
                row.auxiliary_time = epoch(sold_at)?;
            }
            MarketEvent::Floor {
                at,
                world,
                item,
                hq,
                price,
                reason,
            } => {
                if !(1..=RESYNC).contains(&reason) {
                    return Err(invalid("unknown floor reason"));
                }
                row.stream = FLOORS;
                (row.world, row.key) = location(world, item, hq)?;
                row.at = epoch(at)?;
                row.price = price;
                row.kind = reason;
            }
            MarketEvent::Anchor { at, world } => {
                row.stream = ANCHORS;
                row.world = location(world, 1, false)?.0;
                row.at = epoch(at)?;
            }
        }
        if row.price < 0 || row.previous_price < 0 {
            return Err(invalid("negative market price"));
        }
        Ok(row)
    }

    /// The listing without copying its ID. A window reads millions of these.
    pub fn listing(&self) -> Result<Option<ListingRow<'_>>, StoreError> {
        let corrupt = || StoreError::CorruptTable("invalid market record".into());
        if self.stream != LISTINGS {
            return Ok(None);
        }
        Ok(Some(ListingRow {
            at: self.at,
            world: self.world,
            item: self.key.item_id(),
            hq: self.key.hq_u8() != 0,
            price: self.price as u32,
            quantity: self.quantity,
            action: match self.kind {
                1 => ListingAction::Added,
                2 => ListingAction::Updated,
                3 => ListingAction::Removed,
                _ => return Err(corrupt()),
            },
            source: match self.source {
                1 => ListingSource::Websocket,
                2 => ListingSource::Catchup,
                3 => ListingSource::Manual,
                4 => ListingSource::Snapshot,
                _ => return Err(corrupt()),
            },
            listing_id: self
                .identity
                .get(..usize::from(self.length))
                .and_then(|id| std::str::from_utf8(id).ok())
                .ok_or_else(corrupt)?,
            pg_id: self.pg_id,
            retainer: self.retainer,
            previous_price: self.previous_price as u32,
            previous_quantity: self.previous_quantity,
            reviewed_at: self.auxiliary_time,
        }))
    }

    pub fn event(&self) -> Result<MarketEvent, StoreError> {
        let at = i64::from(self.at);
        let world = i32::from(self.world);
        let item = self.key.item_id();
        let hq = self.key.hq_u8() != 0;
        let price = self.price;
        let quantity = i32::from(self.quantity);
        let corrupt = || StoreError::CorruptTable("invalid market record".into());
        Ok(match self.stream {
            LISTINGS => {
                let row = self.listing()?.ok_or_else(corrupt)?;
                MarketEvent::Listing {
                    at,
                    world,
                    item,
                    hq,
                    price,
                    quantity,
                    action: row.action,
                    source: row.source,
                    listing_id: row.listing_id.to_owned(),
                    pg_id: self.pg_id,
                    retainer: self.retainer,
                    previous_price: self.previous_price,
                    previous_quantity: i32::from(self.previous_quantity),
                    reviewed_at: i64::from(self.auxiliary_time),
                }
            }
            RECEIPTS => MarketEvent::Receipt {
                at,
                world,
                item,
                hq,
                price,
                quantity,
                pg_id: i32::try_from(self.pg_id).map_err(|_| corrupt())?,
                sold_at: i64::from(self.auxiliary_time),
            },
            SALE_REPLAY => MarketEvent::SaleReplay {
                at,
                world,
                item,
                hq,
                price,
                quantity,
                pg_id: i32::try_from(self.pg_id).map_err(|_| corrupt())?,
                buyer_id: self.retainer,
                sold_at: i64::from(self.auxiliary_time),
            },
            FLOORS => MarketEvent::Floor {
                at,
                world,
                item,
                hq,
                price,
                reason: self.kind,
            },
            ANCHORS => MarketEvent::Anchor { at, world },
            _ => return Err(corrupt()),
        })
    }
}

/// The WAL frame keeps a fixed size. It holds at most one unsealed batch.
impl FixedRecord for EventRecord {
    const SCHEMA_TAG: [u8; 4] = *b"MKT1";
    const SIZE: usize = HEAD + ID_BYTES;

    fn encode(&self, b: &mut [u8]) {
        let (head, identity) = b.split_first_chunk_mut().unwrap();
        self.encode_head(head);
        identity[..ID_BYTES].copy_from_slice(&self.identity);
    }

    fn decode(b: &[u8]) -> Self {
        let (head, identity) = b.split_first_chunk().unwrap();
        Self::from_parts(head, &identity[..ID_BYTES]).unwrap()
    }
}
