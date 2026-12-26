//! Item icons and in-game maps, read in place from the server binary.
//!
//! `build.rs` unpacks the archives under `data/` into flat files. Nothing is
//! copied to the heap: the operating system pages images in as they are asked
//! for, and can drop them again when memory is short.
use ultros_api_types::icon_size::IconSize;

macro_rules! packed {
    ($name:literal) => {
        include_bytes!(concat!(env!("OUT_DIR"), "/", $name))
    };
}

/// Sorted `item id, icon id` rows. Images are stored once per icon id because
/// thousands of items share an icon.
static ITEMS: &[u8] = packed!("items.idx");
static ICONS: Images = Images {
    index: packed!("icons.idx"),
    blob: packed!("icons.bin"),
};
static MAPS: Images = Images {
    index: packed!("maps.idx"),
    blob: packed!("maps.bin"),
};

/// Images back to back in `blob`, found through sorted `key, offset, length`
/// rows.
struct Images {
    index: &'static [u8],
    blob: &'static [u8],
}

impl Images {
    fn get(&self, key: u32) -> Option<&'static [u8]> {
        let [_, offset, length] = find::<3>(self.index, key)?;
        self.blob.get(offset as usize..)?.get(..length as usize)
    }
}

/// The row starting with `key` in a table of sorted little-endian `u32` rows.
fn find<const N: usize>(table: &[u8], key: u32) -> Option<[u32; N]> {
    let cell = |row: usize, column: usize| {
        let (bytes, _) = table[(row * N + column) * 4..].split_first_chunk().unwrap();
        u32::from_le_bytes(*bytes)
    };
    let (mut low, mut high) = (0, table.len() / (N * 4));
    while low < high {
        let middle = low + (high - low) / 2;
        match cell(middle, 0).cmp(&key) {
            std::cmp::Ordering::Less => low = middle + 1,
            std::cmp::Ordering::Greater => high = middle,
            std::cmp::Ordering::Equal => {
                return Some(std::array::from_fn(|column| cell(middle, column)));
            }
        }
    }
    None
}

/// Must match `icon_key` in build.rs.
fn icon_key(icon: u32, large: bool) -> Option<u32> {
    icon.checked_mul(2)?.checked_add(large.into())
}

/// Bytes of the packed WebP of the in-game map `map_id` (`Map` sheet id), or
/// `None` for a map no packed NPC placement refers to.
pub fn get_map_image(map_id: i32) -> Option<&'static [u8]> {
    MAPS.get(map_id.try_into().ok()?)
}

/// Bytes of the packed WebP for `item_id` at `image_size`.
///
/// The pack only stores Large (80px — the native 2x resolution) and Medium
/// (40px) — a dedicated Small encode saved almost nothing over the 40px WebP
/// while adding 50% more entries, so Small requests are served the Medium
/// bytes and the browser scales them down to the 25px display box.
pub fn get_item_image(item_id: i32, image_size: IconSize) -> Option<&'static [u8]> {
    let [_, icon] = find::<2>(ITEMS, item_id.try_into().ok()?)?;
    ICONS.get(icon_key(icon, matches!(image_size, IconSize::Large))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn currencies_have_icons() {
        // The old universalis-assets source only covered marketable items, so
        // every currency rendered blank. Gil and Allagan Tomestone of Poetics
        // must exist now that the pack is extracted from the game files.
        for item_id in [1, 28] {
            assert!(
                get_item_image(item_id, IconSize::Large).is_some(),
                "item {item_id} has no Large icon"
            );
        }
    }

    #[test]
    fn city_maps_are_packed_and_decode() {
        // New Gridania (2) and Old Gridania (3) carry vendor placements.
        for map in [2, 3] {
            let bytes = get_map_image(map).unwrap_or_else(|| panic!("map {map} missing"));
            assert!(bytes.starts_with(b"RIFF"), "map {map} is not a WebP");
        }
        assert!(get_map_image(0).is_none());
    }

    #[test]
    fn small_requests_serve_the_medium_bytes() {
        // The pack stores Large and Medium only; Small must alias Medium
        // rather than returning None.
        let small = get_item_image(5057, IconSize::Small).expect("small icon");
        let medium = get_item_image(5057, IconSize::Medium).expect("medium icon");
        assert!(std::ptr::eq(small, medium));
    }

    #[test]
    fn items_sharing_an_icon_share_the_bytes() {
        // Iron Ingot (5057) and its HQ-less siblings aside, the cheapest
        // guarantee: two different item ids mapped to the same icon id return
        // the same slice, proving the pack stores one copy per icon.
        let mut by_icon = std::collections::HashMap::new();
        let (a, b) = (1..60_000)
            .filter_map(|item| Some((item, find::<2>(ITEMS, item as u32)?[1])))
            .find_map(|(item, icon)| by_icon.insert(icon, item).map(|earlier| (earlier, item)))
            .expect("some two items share an icon");
        let bytes_a = get_item_image(a, IconSize::Large).expect("icon a");
        let bytes_b = get_item_image(b, IconSize::Large).expect("icon b");
        assert!(std::ptr::eq(bytes_a, bytes_b));
    }

    #[test]
    fn every_index_row_is_sorted_and_names_a_whole_image() {
        for images in [&ICONS, &MAPS] {
            let mut last = None;
            for row in images.index.as_chunks::<12>().0 {
                let key = u32::from_le_bytes(row[..4].try_into().unwrap());
                assert!(last < Some(key), "index is out of order at {key}");
                last = Some(key);
                let bytes = images.get(key).expect("a packed image");
                assert!(bytes.starts_with(b"RIFF"), "{key} is not a WebP");
                let size = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
                assert_eq!(size as usize + 8, bytes.len(), "{key} is cut short");
            }
            assert!(last.is_some());
        }
    }

    #[test]
    fn unknown_ids_have_no_image() {
        for id in [i32::MIN, -1, 0, i32::MAX] {
            assert!(get_item_image(id, IconSize::Large).is_none());
            assert!(get_map_image(id).is_none());
        }
    }
}
