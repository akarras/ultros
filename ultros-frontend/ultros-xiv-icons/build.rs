//! Unpacks the icon and map archives into flat, indexed files that the server
//! reads straight out of its own binary.
//!
//! The WebP images inside do not compress any further, so the binary stays the
//! same size as when it embedded the archives. Unpacking here means the server
//! no longer holds a second, permanent copy on the heap, and the first icon
//! request no longer waits for the whole archive.
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
};

mod lfs_guard {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../data/lfs_guard.rs"
    ));
}

/// Every entry of a pack, in archive order.
fn entries(pack: &str) -> Vec<(String, Vec<u8>)> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../data")
        .join(pack);
    println!("cargo:rerun-if-changed={}", path.display());
    // This crate is not feature-gated the way xiv-gen-db is — every consumer
    // that links ultros-xiv-icons needs real icon bytes, so the guard always
    // hard-fails on a pointer stub.
    lfs_guard::assert_not_lfs_pointer(&path);
    let file = std::fs::File::open(&path).unwrap();
    let mut archive = tar::Archive::new(zstd::Decoder::new(file).unwrap());
    archive
        .entries()
        .unwrap()
        .map(|entry| {
            let mut entry = entry.unwrap();
            let name = entry.path().unwrap().display().to_string();
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            (name, bytes)
        })
        .collect()
}

/// `<icon id>_<size>.webp`, as game-data-pack's icons module writes it. The
/// key must match `icon_key` in lib.rs.
fn icon_key(name: &str) -> u32 {
    let parsed = name
        .strip_suffix(".webp")
        .and_then(|stem| stem.split_once('_'))
        .and_then(|(id, size)| {
            let large = match size {
                "Large" => 1,
                "Medium" => 0,
                _ => return None,
            };
            Some(id.parse::<u32>().ok()? * 2 + large)
        });
    parsed.unwrap_or_else(|| panic!("unexpected icon pack entry {name}"))
}

/// `<map id>.webp`, as game-data-pack's `maps::entry_name` writes it.
fn map_key(name: &str) -> u32 {
    name.strip_suffix(".webp")
        .and_then(|stem| stem.parse().ok())
        .unwrap_or_else(|| panic!("unexpected map pack entry {name}"))
}

fn write_index<const N: usize>(path: &Path, rows: impl Iterator<Item = [u32; N]>) {
    let bytes = rows
        .flatten()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
    std::fs::write(path, bytes).unwrap();
}

/// `<name>.bin` holds the images back to back, and `<name>.idx` the sorted
/// `key, offset, length` of each.
fn write_images(out: &Path, name: &str, images: BTreeMap<u32, Vec<u8>>) {
    let mut blob = Vec::with_capacity(images.values().map(Vec::len).sum());
    let mut index = Vec::with_capacity(images.len());
    for (key, bytes) in images {
        let offset = u32::try_from(blob.len()).expect("image pack is under 4 GiB");
        index.push([key, offset, bytes.len() as u32]);
        blob.extend(bytes);
    }
    std::fs::write(out.join(format!("{name}.bin")), blob).unwrap();
    write_index(&out.join(format!("{name}.idx")), index.into_iter());
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());

    let mut items = BTreeMap::new();
    let mut icons = BTreeMap::new();
    for (name, bytes) in entries("icons/images.tar.zst") {
        if name == "items.map" {
            // Ascii `<item id> <icon id>` lines. Thousands of items share an
            // icon, so the images are stored once per icon id.
            for line in std::str::from_utf8(&bytes).unwrap().lines() {
                let (item, icon) = line.split_once(' ').expect("items.map line");
                items.insert(
                    item.parse::<u32>().expect("items.map item id"),
                    icon.parse::<u32>().expect("items.map icon id"),
                );
            }
        } else {
            icons.insert(icon_key(&name), bytes);
        }
    }
    assert!(
        !items.is_empty(),
        "icon pack has no items.map entry — data/icons/images.tar.zst predates the \
         icon-id-keyed format; regenerate it with game-data-pack"
    );
    write_index(
        &out.join("items.idx"),
        items.into_iter().map(|(item, icon)| [item, icon]),
    );
    write_images(&out, "icons", icons);

    let maps = entries("maps/maps.tar.zst")
        .into_iter()
        .map(|(name, bytes)| (map_key(&name), bytes))
        .collect();
    write_images(&out, "maps", maps);
}
