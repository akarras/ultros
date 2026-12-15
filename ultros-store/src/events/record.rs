use super::*;
use crate::records::{FixedRecord, PackedItemKey};
use ultros_api_types::market_event::{ListingAction, ListingSource};

/// Sorting the compact form keeps a world's item range contiguous. The
/// projection includes both identities and previous values. No lossy hashes.
/// New, unrepresentable IDs remain in the quarantine with their full payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct EventRecord {
    pub(super) stream: u8,
    pub(super) world: u16,
    pub(super) key: PackedItemKey,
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

// Historical external IDs include 70-byte values. Preserve the exact UTF-8
// bytes. Oversized future inputs stay in the source outbox for quarantine.
const ID_BYTES: usize = 128;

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

    pub fn new(delivery: i64, payload: &MarketEvent) -> Result<Self, StoreError> {
        if delivery <= 0 {
            return Err(invalid("invalid market delivery ID"));
        }
        let mut row = Self::historical(payload)?;
        row.delivery = delivery;
        Ok(row)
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
                if !(1..=3).contains(&reason) {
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

    pub fn event(&self) -> Result<MarketEvent, StoreError> {
        let at = i64::from(self.at);
        let world = i32::from(self.world);
        let item = self.key.item_id();
        let hq = self.key.hq_u8() != 0;
        let price = self.price;
        let quantity = i32::from(self.quantity);
        let corrupt = || StoreError::CorruptTable("invalid market record".into());
        Ok(match self.stream {
            LISTINGS => MarketEvent::Listing {
                at,
                world,
                item,
                hq,
                price,
                quantity,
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
                listing_id: std::str::from_utf8(
                    self.identity
                        .get(..usize::from(self.length))
                        .ok_or_else(corrupt)?,
                )
                .map_err(|_| corrupt())?
                .to_owned(),
                pg_id: self.pg_id,
                retainer: self.retainer,
                previous_price: self.previous_price,
                previous_quantity: i32::from(self.previous_quantity),
                reviewed_at: i64::from(self.auxiliary_time),
            },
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

impl FixedRecord for EventRecord {
    const SCHEMA_TAG: [u8; 4] = *b"MKT1";
    const SIZE: usize = 50 + ID_BYTES;

    fn encode(&self, b: &mut [u8]) {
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
        b[50..Self::SIZE].copy_from_slice(&self.identity);
    }

    fn decode(b: &[u8]) -> Self {
        Self {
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
            identity: b[50..Self::SIZE].try_into().unwrap(),
        }
    }
}
