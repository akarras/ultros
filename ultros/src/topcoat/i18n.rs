//! Zero-Leptos internationalization core for server-rendered Topcoat views.
//!
//! Resolves the request locale without a reactive graph, looks up localized
//! game data with English fallback for lagging regional packs, and formats
//! dates, gil integers, and compact JS UI dictionaries across all 7 locales.

use axum::http::{HeaderMap, header};
use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, Timelike, Utc};
use std::collections::BTreeMap;
use ultros_app::{
    i18n::{Locale, td_string},
    social_card::{game_language, parse_locale},
};
use xiv_gen::{ClassJobId, Item, ItemId, ItemUiCategoryId};

/// All shipped Ultros locales in canonical index order.
#[allow(dead_code)]
pub(crate) const ALL_LOCALES: [Locale; 7] = [
    Locale::en,
    Locale::ja,
    Locale::de,
    Locale::fr,
    Locale::ko,
    Locale::cn,
    Locale::tc,
];

/// Compact `0..7` index matching [`ALL_LOCALES`] for fixed-size per-locale caches.
#[allow(dead_code)]
pub(crate) const fn locale_index(locale: Locale) -> usize {
    match locale {
        Locale::en => 0,
        Locale::ja => 1,
        Locale::de => 2,
        Locale::fr => 3,
        Locale::ko => 4,
        Locale::cn => 5,
        Locale::tc => 6,
    }
}

/// BCP 47 language tag emitted in `<html lang>` and `hreflang` attributes.
#[allow(dead_code)]
pub(crate) const fn bcp47(locale: Locale) -> &'static str {
    match locale {
        Locale::en => "en",
        Locale::ja => "ja",
        Locale::de => "de",
        Locale::fr => "fr",
        Locale::ko => "ko",
        Locale::cn => "zh-Hans",
        Locale::tc => "zh-Hant",
    }
}

/// Resolve the active locale for a Topcoat request in strict priority order:
/// 1. Explicit `?lang=` query parameter (`en|ja|de|fr|cn|ko|tc`).
/// 2. Saved `i18n_pref_locale` cookie.
/// 3. Weighted `Accept-Language` header (honoring `q=` weights and skipping `q=0`).
/// 4. IP region fallback (`Japan`, `中国`, `한국`) only if 1–3 yielded no supported locale.
/// 5. Default [`Locale::en`].
pub(super) fn resolve_locale(query: &super::Query, headers: &HeaderMap, region: &str) -> Locale {
    if let Some(locale) = parse_locale(query.get("lang")) {
        return locale;
    }
    if let Some(locale) = super::cookie(headers, "i18n_pref_locale")
        .as_deref()
        .and_then(parse_locale)
    {
        return locale;
    }
    if let Some(locale) = parse_accept_language(headers) {
        return locale;
    }
    region_locale(region).unwrap_or(Locale::en)
}

fn region_locale(region: &str) -> Option<Locale> {
    match region {
        "Japan" => Some(Locale::ja),
        "中国" => Some(Locale::cn),
        "한국" => Some(Locale::ko),
        _ => None,
    }
}

fn parse_accept_language(headers: &HeaderMap) -> Option<Locale> {
    let mut best: Option<(f32, Locale)> = None;
    for value in headers.get_all(header::ACCEPT_LANGUAGE) {
        let Ok(raw) = value.to_str() else {
            continue;
        };
        for entry in raw.split(',') {
            let entry = entry.trim();
            if entry.is_empty() {
                continue;
            }
            let mut parts = entry.split(';');
            let tag = parts.next().map(str::trim).unwrap_or_default();
            if tag.is_empty() {
                continue;
            }
            let Some(weight) = parse_q_weight(parts) else {
                continue;
            };
            if weight <= 0.0 {
                continue;
            }
            let Some(locale) = parse_accept_tag(tag) else {
                continue;
            };
            if best.is_none_or(|(best_q, _)| weight > best_q) {
                best = Some((weight, locale));
            }
        }
    }
    best.map(|(_, locale)| locale)
}

fn parse_q_weight<'a>(params: impl Iterator<Item = &'a str>) -> Option<f32> {
    let mut q = 1.0_f32;
    for param in params {
        let Some((key, val)) = param.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("q") {
            let parsed = val.trim().parse::<f32>().ok()?;
            if !parsed.is_finite() || !(0.0..=1.0).contains(&parsed) {
                return None;
            }
            q = parsed;
        }
    }
    Some(q)
}

fn parse_accept_tag(tag: &str) -> Option<Locale> {
    let mut subtags = tag.split(['-', '_']).filter(|s| !s.is_empty());
    let primary = subtags.next()?;
    if primary.eq_ignore_ascii_case("en") {
        Some(Locale::en)
    } else if primary.eq_ignore_ascii_case("ja") {
        Some(Locale::ja)
    } else if primary.eq_ignore_ascii_case("de") {
        Some(Locale::de)
    } else if primary.eq_ignore_ascii_case("fr") {
        Some(Locale::fr)
    } else if primary.eq_ignore_ascii_case("ko") {
        Some(Locale::ko)
    } else if primary.eq_ignore_ascii_case("zh") {
        let mut traditional_region = false;
        for subtag in subtags {
            if subtag.eq_ignore_ascii_case("hant") {
                return Some(Locale::tc);
            }
            if subtag.eq_ignore_ascii_case("hans") {
                return Some(Locale::cn);
            }
            if subtag.eq_ignore_ascii_case("tw")
                || subtag.eq_ignore_ascii_case("hk")
                || subtag.eq_ignore_ascii_case("mo")
            {
                traditional_region = true;
            }
        }
        if traditional_region {
            Some(Locale::tc)
        } else {
            Some(Locale::cn)
        }
    } else {
        None
    }
}

/// Embedded game-data pack for `locale`.
#[allow(dead_code)]
pub(crate) fn data_for_locale(locale: Locale) -> &'static xiv_gen::Data {
    xiv_gen_db::data_for(game_language(locale))
}

/// Localized item name from `data`, falling back to the English pack when a
/// regional pack (`cn`/`ko`/`tc`) lags the global release, then `"Unknown Item"`.
#[allow(dead_code)]
pub(crate) fn item_name_in(data: &'static xiv_gen::Data, id: i32) -> &'static str {
    let key = ItemId(id);
    data.items
        .get(&key)
        .map(|item| item.name.as_str())
        .filter(|name| !name.trim().is_empty())
        .or_else(|| {
            xiv_gen_db::data()
                .items
                .get(&key)
                .map(|item| item.name.as_str())
                .filter(|name| !name.trim().is_empty())
        })
        .unwrap_or("Unknown Item")
}

/// Localized item UI category name from `data`, with English fallback.
#[allow(dead_code)]
pub(crate) fn item_category_name_in(
    data: &'static xiv_gen::Data,
    item: &Item,
) -> Option<&'static str> {
    let key = ItemUiCategoryId(item.item_ui_category);
    data.item_ui_categorys
        .get(&key)
        .map(|category| category.name.as_str())
        .filter(|name| !name.trim().is_empty())
        .or_else(|| {
            xiv_gen_db::data()
                .item_ui_categorys
                .get(&key)
                .map(|category| category.name.as_str())
                .filter(|name| !name.trim().is_empty())
        })
}

/// Localized `(abbreviation, full_name)` for a `Recipe::craft_type` index (`0..=7`),
/// matching `web::agent::craft_type_info` IDs (`ClassJobId(8..=15)`).
#[allow(dead_code)]
pub(crate) fn craft_type_info_in(
    data: &'static xiv_gen::Data,
    craft_type: i32,
) -> (&'static str, &'static str) {
    let Some((en_abbr, en_name)) = crate::web::agent::craft_type_info(craft_type) else {
        return ("", "");
    };
    let id = ClassJobId(8 + craft_type);
    let localized = data.class_jobs.get(&id);
    let english = xiv_gen_db::data().class_jobs.get(&id);
    let abbr = localized
        .map(|job| job.abbreviation.as_str())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            english
                .map(|job| job.abbreviation.as_str())
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or(en_abbr);
    let name = localized
        .map(|job| job.name.as_str())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            english
                .map(|job| job.name.as_str())
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or(en_name);
    (abbr, name)
}

const EN_MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const DE_MONTHS: [&str; 12] = [
    "Jan.", "Feb.", "März", "Apr.", "Mai", "Juni", "Juli", "Aug.", "Sep.", "Okt.", "Nov.", "Dez.",
];
const FR_MONTHS: [&str; 12] = [
    "janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.",
    "déc.",
];

/// Compact localized timestamp without Chrono's English-only `%b`:
/// - `en`: `Dec 18 · 14:30`
/// - `de`: `18. Dez. · 14:30`
/// - `fr`: `18 déc. · 14:30`
/// - `ja`/`cn`/`tc`: `12/18 14:30`
/// - `ko`: `12월 18일 14:30`
#[allow(dead_code)]
pub(crate) fn format_date_short(locale: Locale, dt: DateTime<Utc>) -> String {
    format_date_short_naive(locale, dt.naive_utc())
}

/// [`NaiveDateTime`] variant of [`format_date_short`].
#[allow(dead_code)]
pub(crate) fn format_date_short_naive(locale: Locale, dt: NaiveDateTime) -> String {
    let month = dt.month() as usize;
    let day = dt.day();
    let hour = dt.hour();
    let minute = dt.minute();
    match locale {
        Locale::en => format!("{} {day} · {hour:02}:{minute:02}", EN_MONTHS[month - 1]),
        Locale::de => format!("{day}. {} · {hour:02}:{minute:02}", DE_MONTHS[month - 1]),
        Locale::fr => format!("{day} {} · {hour:02}:{minute:02}", FR_MONTHS[month - 1]),
        Locale::ja | Locale::cn | Locale::tc => format!("{month}/{day} {hour:02}:{minute:02}"),
        Locale::ko => format!("{month}월 {day}일 {hour:02}:{minute:02}"),
    }
}

/// Compact localized calendar date without Chrono's English-only `%b`:
/// - `en`: `Dec 18, 2026`
/// - `de`: `18. Dez. 2026`
/// - `fr`: `18 déc. 2026`
/// - `ja`/`cn`/`tc`: `2026/12/18`
/// - `ko`: `2026년 12월 18일`
#[allow(dead_code)]
pub(crate) fn format_date_day(locale: Locale, dt: NaiveDate) -> String {
    let year = dt.year();
    let month = dt.month() as usize;
    let day = dt.day();
    match locale {
        Locale::en => format!("{} {day}, {year}", EN_MONTHS[month - 1]),
        Locale::de => format!("{day}. {} {year}", DE_MONTHS[month - 1]),
        Locale::fr => format!("{day} {} {year}", FR_MONTHS[month - 1]),
        Locale::ja | Locale::cn | Locale::tc => format!("{year}/{month}/{day}"),
        Locale::ko => format!("{year}년 {month}월 {day}일"),
    }
}

/// Stack-buffered locale-aware integer formatter for gil amounts and counts.
/// Uses typographic minus (`−`) for negative values and locale thousands grouping
/// (`,` for `en`/`ja`/`ko`/`cn`/`tc`, `.` for `de`, `\u{202f}` for `fr`).
#[allow(dead_code)]
pub(crate) fn gil_in(locale: Locale, n: impl Into<i128>) -> String {
    let n = n.into();
    let sep: &[u8] = match locale {
        Locale::de => b".",
        Locale::fr => "\u{202f}".as_bytes(),
        Locale::en | Locale::ja | Locale::ko | Locale::cn | Locale::tc => b",",
    };
    let mut abs = n.unsigned_abs();
    // Max i128 has 39 digits + 12 separators (<= 3 bytes each) + 3-byte '−' = 78 bytes.
    let mut buf = [0u8; 80];
    let mut pos = buf.len();
    let mut digits = 0usize;
    loop {
        if digits > 0 && digits.is_multiple_of(3) {
            pos -= sep.len();
            buf[pos..pos + sep.len()].copy_from_slice(sep);
        }
        pos -= 1;
        buf[pos] = b'0' + (abs % 10) as u8;
        abs /= 10;
        digits += 1;
        if abs == 0 {
            break;
        }
    }
    if n < 0 {
        let minus = "−".as_bytes();
        pos -= minus.len();
        buf[pos..pos + minus.len()].copy_from_slice(minus);
    }
    std::str::from_utf8(&buf[pos..])
        .expect("formatted integer is valid UTF-8")
        .to_owned()
}

/// Compact JSON map of shared UI/JS labels for `/static/workspace-i18n/{lang}.json`.
#[allow(dead_code)]
pub(crate) fn js_dictionary_json(locale: Locale) -> String {
    let entries: BTreeMap<&'static str, &'static str> = BTreeMap::from([
        ("add", td_string!(locale, lists_workspace_add)),
        ("any", td_string!(locale, lists_workspace_any)),
        ("cancel", td_string!(locale, cancel)),
        ("clear_all", td_string!(locale, clear_all)),
        ("close", td_string!(locale, grid_close)),
        ("confirm", td_string!(locale, lists_shop_confirm_route)),
        ("copied", td_string!(locale, api_docs_copied)),
        ("copied_toast", td_string!(locale, api_docs_copied_toast)),
        ("copy", td_string!(locale, api_docs_copy)),
        ("delete", td_string!(locale, delete)),
        ("error", td_string!(locale, error)),
        ("gil", td_string!(locale, grid_unit_gil)),
        ("hq", td_string!(locale, lists_workspace_hq)),
        ("loading", td_string!(locale, loading)),
        ("menu", td_string!(locale, menu)),
        ("nq", td_string!(locale, lists_workspace_nq)),
        ("recommended", td_string!(locale, grid_view_recommended)),
        ("redo", td_string!(locale, lists_workspace_redo)),
        ("refresh", td_string!(locale, refresh)),
        ("refreshing", td_string!(locale, guest_workspace_refreshing)),
        ("remove", td_string!(locale, lists_workspace_remove)),
        ("retry", td_string!(locale, connected_regions_retry)),
        ("save", td_string!(locale, save)),
        ("search", td_string!(locale, search)),
        ("undo", td_string!(locale, list_shop_undo)),
        ("unknown_item", td_string!(locale, unknown_item)),
    ]);
    serde_json::to_string(&entries).expect("static label map serializes to JSON")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::topcoat::Query;
    use axum::http::Uri;

    fn query(uri: &str) -> Query {
        Query::parse(&uri.parse::<Uri>().expect("valid test URI"))
    }

    fn headers_with(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for &(name, value) in pairs {
            map.append(
                header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                value.parse().unwrap(),
            );
        }
        map
    }

    #[test]
    fn all_locales_indices_and_bcp47_tags_align_with_hreflang() {
        for (idx, &locale) in ALL_LOCALES.iter().enumerate() {
            assert_eq!(locale_index(locale), idx);
            let tag = bcp47(locale);
            assert!(
                ultros_app::workspace::HREFLANG_LOCALES
                    .iter()
                    .any(|&(hreflang, _)| hreflang == tag),
                "missing hreflang for {locale:?} ({tag})"
            );
        }
        assert_eq!(bcp47(Locale::en), "en");
        assert_eq!(bcp47(Locale::ja), "ja");
        assert_eq!(bcp47(Locale::de), "de");
        assert_eq!(bcp47(Locale::fr), "fr");
        assert_eq!(bcp47(Locale::ko), "ko");
        assert_eq!(bcp47(Locale::cn), "zh-Hans");
        assert_eq!(bcp47(Locale::tc), "zh-Hant");
    }

    #[test]
    fn resolve_locale_honors_precedence_and_region_fallback() {
        // 1. Explicit ?lang= beats cookie, Accept-Language, and region.
        let h = headers_with(&[
            ("cookie", "i18n_pref_locale=de"),
            ("accept-language", "fr-FR,fr;q=0.9"),
        ]);
        assert_eq!(resolve_locale(&query("/?lang=tc"), &h, "Japan"), Locale::tc);

        // Invalid ?lang= falls through to cookie.
        assert_eq!(resolve_locale(&query("/?lang=xx"), &h, "Japan"), Locale::de);

        // 2. Cookie beats Accept-Language and region.
        assert_eq!(resolve_locale(&query("/"), &h, "Japan"), Locale::de);

        // Invalid cookie falls through to Accept-Language.
        let bad_cookie = headers_with(&[
            ("cookie", "i18n_pref_locale=nope"),
            ("accept-language", "fr-CA,en;q=0.5"),
        ]);
        assert_eq!(
            resolve_locale(&query("/"), &bad_cookie, "Japan"),
            Locale::fr
        );

        // 3. Supported Accept-Language (even English) prevents region fallback.
        let en_header = headers_with(&[("accept-language", "en-US,en;q=0.9")]);
        assert_eq!(resolve_locale(&query("/"), &en_header, "Japan"), Locale::en);
        assert_eq!(resolve_locale(&query("/"), &en_header, "中国"), Locale::en);
        assert_eq!(resolve_locale(&query("/"), &en_header, "한국"), Locale::en);

        // 4. Region fallback applies when query, cookie, and Accept-Language yield nothing.
        let unsupported = headers_with(&[("accept-language", "es-ES,pt-BR;q=0.8")]);
        assert_eq!(
            resolve_locale(&query("/"), &unsupported, "Japan"),
            Locale::ja
        );
        assert_eq!(
            resolve_locale(&query("/"), &unsupported, "中国"),
            Locale::cn
        );
        assert_eq!(
            resolve_locale(&query("/"), &unsupported, "한국"),
            Locale::ko
        );
        assert_eq!(
            resolve_locale(&query("/"), &HeaderMap::new(), "Japan"),
            Locale::ja
        );
        assert_eq!(
            resolve_locale(&query("/"), &HeaderMap::new(), "North-America"),
            Locale::en
        );
    }

    #[test]
    fn accept_language_respects_q_weights_zero_skip_and_chinese_variants() {
        let cases = [
            ("de;q=0.5, ja;q=0.9, en;q=0.8", Locale::ja),
            ("ja;q=0, de;q=0.4, fr;q=0.7", Locale::fr),
            ("ja;q=0.000, en;q=0.1", Locale::en),
            // Ties preserve header order.
            ("fr-FR;q=0.8, de-DE;q=0.8", Locale::fr),
            ("ko-KR, en-US;q=0.9", Locale::ko),
            // Traditional Chinese variants.
            ("zh-TW, en;q=0.8", Locale::tc),
            ("zh-HK;q=0.9, zh-CN;q=0.5", Locale::tc),
            ("zh-MO", Locale::tc),
            ("zh-Hant-TW", Locale::tc),
            ("zh-Hant", Locale::tc),
            ("zh-Hant-CN", Locale::tc),
            // Simplified Chinese variants.
            ("zh-CN, en;q=0.8", Locale::cn),
            ("zh-SG", Locale::cn),
            ("zh-Hans", Locale::cn),
            ("zh-Hans-CN", Locale::cn),
            ("zh-Hans-HK", Locale::cn),
            ("zh", Locale::cn),
            // Higher-weighted Simplified beats lower-weighted Traditional.
            ("zh-TW;q=0.6, zh-CN;q=0.9", Locale::cn),
            // Underscore separator & case insensitivity.
            ("ZH_tw;Q=0.9", Locale::tc),
            // Wildcard / invalid q ignored.
            ("*;q=1.0, de;q=0.5", Locale::de),
            ("ja;q=1.5, fr;q=0.5", Locale::fr),
            ("ja;q=nan, de;q=0.3", Locale::de),
        ];
        for (header_value, expected) in cases {
            let h = headers_with(&[("accept-language", header_value)]);
            assert_eq!(
                resolve_locale(&query("/"), &h, "North-America"),
                expected,
                "Accept-Language: {header_value}"
            );
        }

        // Multiple Accept-Language headers are merged by q-weight.
        let multi = headers_with(&[
            ("accept-language", "de;q=0.6"),
            ("accept-language", "ja;q=0.9"),
        ]);
        assert_eq!(
            resolve_locale(&query("/"), &multi, "North-America"),
            Locale::ja
        );
    }

    #[test]
    fn localized_game_data_helpers_and_regional_pack_fallback() {
        // Item 2 = Fire Shard (present in every pack).
        let en_data = data_for_locale(Locale::en);
        let ja_data = data_for_locale(Locale::ja);
        let en_shard = item_name_in(en_data, 2);
        let ja_shard = item_name_in(ja_data, 2);
        assert_eq!(en_shard, "Fire Shard");
        assert_ne!(ja_shard, en_shard);
        assert!(!ja_shard.trim().is_empty());

        // Missing or zero IDs return "Unknown Item".
        assert_eq!(item_name_in(ja_data, 0), "Unknown Item");
        assert_eq!(item_name_in(ja_data, i32::MAX), "Unknown Item");

        // Regional pack lag: any item present in English but missing/empty in cn/ko/tc
        // must fall back to the English name rather than empty or "Unknown Item".
        for locale in [Locale::cn, Locale::ko, Locale::tc] {
            let regional = data_for_locale(locale);
            if let Some((id, en_item)) = en_data.items.iter().find(|(id, item)| {
                id.0 > 0
                    && !item.name.trim().is_empty()
                    && regional
                        .items
                        .get(*id)
                        .is_none_or(|entry| entry.name.trim().is_empty())
            }) {
                assert_eq!(
                    item_name_in(regional, id.0),
                    en_item.name.as_str(),
                    "regional pack fallback failed for {locale:?} item {}",
                    id.0
                );
            }
        }

        // Category name resolves in all 7 locales.
        let shard_item = en_data.items.get(&ItemId(2)).expect("Fire Shard exists");
        let en_cat = item_category_name_in(en_data, shard_item).expect("English category");
        for locale in ALL_LOCALES {
            let cat = item_category_name_in(data_for_locale(locale), shard_item)
                .unwrap_or_else(|| panic!("missing category for {locale:?}"));
            assert!(!cat.trim().is_empty());
        }
        assert_ne!(item_category_name_in(ja_data, shard_item).unwrap(), en_cat);

        // Craft type info resolves all 8 crafters in all 7 locales and returns empty outside 0..=7.
        for locale in ALL_LOCALES {
            let data = data_for_locale(locale);
            for craft_type in 0..8 {
                let (abbr, name) = craft_type_info_in(data, craft_type);
                assert!(!abbr.is_empty(), "{locale:?} craft_type {craft_type}");
                assert!(!name.is_empty(), "{locale:?} craft_type {craft_type}");
            }
            assert_eq!(craft_type_info_in(data, -1), ("", ""));
            assert_eq!(craft_type_info_in(data, 8), ("", ""));
        }
        assert_eq!(craft_type_info_in(en_data, 0).0, "CRP");
        assert_ne!(
            craft_type_info_in(ja_data, 0).1,
            craft_type_info_in(en_data, 0).1
        );
    }

    #[test]
    fn date_formatters_localize_all_seven_locales_without_english_leak() {
        let dt = DateTime::parse_from_rfc3339("2026-12-18T14:30:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let naive = dt.naive_utc();
        let day = NaiveDate::from_ymd_opt(2026, 12, 18).unwrap();

        assert_eq!(format_date_short(Locale::en, dt), "Dec 18 · 14:30");
        assert_eq!(format_date_short_naive(Locale::en, naive), "Dec 18 · 14:30");
        assert_eq!(format_date_short(Locale::de, dt), "18. Dez. · 14:30");
        assert_eq!(format_date_short(Locale::fr, dt), "18 déc. · 14:30");
        assert_eq!(format_date_short(Locale::ja, dt), "12/18 14:30");
        assert_eq!(format_date_short(Locale::cn, dt), "12/18 14:30");
        assert_eq!(format_date_short(Locale::tc, dt), "12/18 14:30");
        assert_eq!(format_date_short(Locale::ko, dt), "12월 18일 14:30");

        assert_eq!(format_date_day(Locale::en, day), "Dec 18, 2026");
        assert_eq!(format_date_day(Locale::de, day), "18. Dez. 2026");
        assert_eq!(format_date_day(Locale::fr, day), "18 déc. 2026");
        assert_eq!(format_date_day(Locale::ja, day), "2026/12/18");
        assert_eq!(format_date_day(Locale::cn, day), "2026/12/18");
        assert_eq!(format_date_day(Locale::tc, day), "2026/12/18");
        assert_eq!(format_date_day(Locale::ko, day), "2026년 12월 18일");

        // Verify all 12 months format cleanly with no English-only months in non-English locales.
        for month in 1..=12 {
            let d = NaiveDate::from_ymd_opt(2026, month, 5).unwrap();
            let t = d.and_hms_opt(9, 7, 0).unwrap();
            for locale in ALL_LOCALES {
                let short = format_date_short_naive(locale, t);
                let full = format_date_day(locale, d);
                assert!(
                    short.ends_with("09:07"),
                    "{locale:?} month {month}: {short}"
                );
                assert!(full.contains("2026"), "{locale:?} month {month}: {full}");
                if locale != Locale::en {
                    for en_only in ["Dec", "Oct", "May", "Mar"] {
                        assert!(
                            !short.contains(en_only) && !full.contains(en_only),
                            "English month {en_only} leaked into {locale:?}: {short} / {full}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn gil_in_formats_thousands_and_typographic_minus_across_locales() {
        assert_eq!(gil_in(Locale::en, 0), "0");
        assert_eq!(gil_in(Locale::en, 999), "999");
        assert_eq!(gil_in(Locale::en, 1_234_567), "1,234,567");
        assert_eq!(gil_in(Locale::en, -1_234_567), "−1,234,567");
        assert_eq!(gil_in(Locale::ja, -1_234_567), "−1,234,567");
        assert_eq!(gil_in(Locale::ko, -1_234_567), "−1,234,567");
        assert_eq!(gil_in(Locale::cn, -1_234_567), "−1,234,567");
        assert_eq!(gil_in(Locale::tc, -1_234_567), "−1,234,567");
        assert_eq!(gil_in(Locale::de, 1_234_567), "1.234.567");
        assert_eq!(gil_in(Locale::de, -1_234_567), "−1.234.567");
        assert_eq!(gil_in(Locale::fr, 1_234_567), "1\u{202f}234\u{202f}567");
        assert_eq!(gil_in(Locale::fr, -1_234_567), "−1\u{202f}234\u{202f}567");
        // Boundary i128 values must not overflow the stack buffer.
        assert_eq!(
            gil_in(Locale::en, i128::MIN),
            "−170,141,183,460,469,231,731,687,303,715,884,105,728"
        );
        assert_eq!(
            gil_in(Locale::fr, i128::MAX),
            "170\u{202f}141\u{202f}183\u{202f}460\u{202f}469\u{202f}231\u{202f}731\u{202f}687\u{202f}303\u{202f}715\u{202f}884\u{202f}105\u{202f}727"
        );
    }

    #[test]
    fn js_dictionary_json_renders_valid_localized_maps_for_all_locales() {
        let en: BTreeMap<String, String> =
            serde_json::from_str(&js_dictionary_json(Locale::en)).unwrap();
        assert_eq!(en.get("copy").map(String::as_str), Some("Copy"));
        assert_eq!(
            en.get("recommended").map(String::as_str),
            Some("Recommended")
        );

        for locale in ALL_LOCALES {
            let map: BTreeMap<String, String> =
                serde_json::from_str(&js_dictionary_json(locale)).unwrap();
            assert_eq!(map.len(), en.len());
            for (k, v) in &map {
                assert!(!v.trim().is_empty(), "empty value for {locale:?}.{k}");
            }
        }

        let ja: BTreeMap<String, String> =
            serde_json::from_str(&js_dictionary_json(Locale::ja)).unwrap();
        assert_eq!(ja.get("recommended").map(String::as_str), Some("おすすめ"));
        assert_ne!(ja.get("search"), en.get("search"));
    }

    #[test]
    fn social_head_supports_japanese_and_all_locales() {
        let ja = ultros_app::workspace::social_head(Locale::ja, "/flip-finder");
        assert_eq!(ja.locale, "ja_JP");
        assert_eq!(ja.page_url, "https://ultros.app/flip-finder?lang=ja");
        assert_eq!(
            ja.image_url,
            "https://ultros.app/social/v2/ja/tool/flip-finder"
        );
        assert!(!ja.alternates.contains(&"ja_JP"));
        assert_eq!(ja.alternates.len(), 6);

        let en = ultros_app::workspace::social_head_en("/flip-finder");
        assert_ne!(ja.image_alt, en.image_alt);
        assert_eq!(
            ultros_app::workspace::localized_alternate_url("https://ultros.app/items", "ja"),
            "https://ultros.app/items?lang=ja"
        );
    }
}
