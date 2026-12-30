//! URL-compatible, paged item explorer. The catalog is static for the life
//! of one server process. Price maps, account data and queries are never put
//! in that index.
use super::*;
use crate::web::agent::{prices_for_items, vendor_price_map};
use std::borrow::Cow;
use std::sync::{LazyLock, OnceLock};
use ultros_app::{
    ColumnAvailability, ExplorerRow, column_availability, has_equip_level,
    i18n::{Locale, td_string},
    order_explorer_rows,
};
use xiv_gen::Item;

mod filters;
mod metrics;
mod results;

const PER_PAGE: usize = 40;
const COMMON: &[&str] = &[
    "market-quality",
    "market-listing",
    "market-sale-median",
    "market-sales-per-day",
    "market-units",
    "market-alive",
    "market-sellers",
    "market-last-sold",
    "market-trend-7",
    "market-drift-7",
    "market-floor-30",
];

use fields::Column;
const COLUMNS: [Column; 6] = [
    ("ilvl", "iLvl"),
    ("lv", "Level"),
    ("price", "NQ"),
    ("hq", "HQ"),
    ("vendor", "Vendor"),
    ("world", "Best world"),
];

fn default_columns(locale: Locale) -> [Column; 6] {
    if locale == Locale::en {
        COLUMNS
    } else {
        [
            ("ilvl", td_string!(locale, item_explorer_ilvl)),
            ("lv", td_string!(locale, level)),
            ("price", td_string!(locale, nq)),
            ("hq", td_string!(locale, hq)),
            ("vendor", td_string!(locale, item_explorer_vendor)),
            ("world", td_string!(locale, item_explorer_col_world)),
        ]
    }
}

fn selected_columns_in(locale: Locale, q: &Query) -> Option<Vec<Column>> {
    let default_cols = default_columns(locale);
    if !["cols", "show-cols", "hide-cols", "metrics"]
        .iter()
        .any(|key| q.0.contains_key(*key))
    {
        return Some(default_cols.to_vec());
    }
    let available = default_cols
        .into_iter()
        .chain(metrics::columns_in(locale))
        .collect::<Vec<_>>();
    let defaults = default_cols.map(|c| c.0);
    fields::columns(q, &available, &defaults, &["price"], |id| {
        defaults.contains(&id)
    })
}

#[cfg(test)]
fn selected_columns(q: &Query) -> Option<Vec<Column>> {
    selected_columns_in(Locale::en, q)
}

#[derive(Clone)]
struct Entry {
    item: &'static Item,
    category: &'static str,
    lower_name: String,
    vendor: Option<u32>,
}

#[derive(Clone, Default)]
struct Group {
    by_id: Vec<usize>,
    by_level: Vec<usize>,
    availability: ColumnAvailability,
    categories: BTreeMap<&'static str, usize>,
    category_options_html: String,
}

impl Group {
    fn index(&mut self, items: &[Entry], vendor_price: impl Fn(i32) -> Option<u32>) {
        // A filter or a page change must never change the available sorts.
        self.availability =
            column_availability(self.by_id.iter().map(|&i| items[i].item), vendor_price);
        self.by_id.sort_unstable_by_key(|&i| items[i].item.key_id.0);
        self.by_level.clone_from(&self.by_id);
        self.by_level
            .sort_by_key(|&i| std::cmp::Reverse(items[i].item.level_item));
        let mut opts = String::with_capacity(self.categories.len() * 48);
        for (&name, &n) in &self.categories {
            opts.push_str(r#"<option value=""#);
            discovery::write_escaped_html(&mut opts, name);
            opts.push_str(r#"">"#);
            discovery::write_escaped_html(&mut opts, name);
            use std::fmt::Write as _;
            let _ = write!(opts, " · {n}</option>");
        }
        self.category_options_html = opts;
    }

    fn ordered(&self, by_level: bool) -> &[usize] {
        if by_level {
            &self.by_level
        } else {
            &self.by_id
        }
    }
}

/// Only the ungrouped pieces belong in this grid. Build a request-local
/// index so untradeable pieces never enter the shared marketable catalog.
fn job_entries(locale: Locale, pieces: Vec<&'static Item>) -> (Vec<Entry>, Group) {
    let data = i18n::data_for_locale(locale);
    let other = if locale == Locale::en {
        "Other"
    } else {
        td_string!(locale, market_heat_cat_other)
    };
    let vendors = vendor_price_map();
    let vendor_price = |id| vendors.get(&id).and_then(|&v| u32::try_from(v).ok());
    let mut group = Group::default();
    let mut entries = Vec::with_capacity(pieces.len());
    for item in pieces {
        // Native name sorts and grid filters read the sheet row directly.
        // Keep them aligned with the fallback name displayed in the cell.
        let item = if item.name.trim().is_empty() {
            xiv_gen_db::data().items.get(&item.key_id).unwrap_or(item)
        } else {
            item
        };
        let id = item.key_id.0;
        let category = i18n::item_category_name_in(data, item).unwrap_or(other);
        group.by_id.push(entries.len());
        *group.categories.entry(category).or_default() += 1;
        entries.push(Entry {
            item,
            category,
            lower_name: i18n::item_name_in(data, id).to_lowercase(),
            vendor: vendor_price(id),
        });
    }
    group.index(&entries, vendor_price);
    (entries, group)
}

struct Catalog {
    items: Vec<Entry>,
    groups: BTreeMap<Option<i32>, Group>,
    category_nav_html: String,
    job_roles: Vec<ultros_app::ExplorerJobGroup>,
}

static CATALOGS: [OnceLock<Catalog>; 7] = [
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
];

fn catalog_for(locale: Locale) -> &'static Catalog {
    CATALOGS[i18n::locale_index(locale)].get_or_init(|| build_catalog(locale))
}

fn build_catalog(locale: Locale) -> Catalog {
    let is_en = locale == Locale::en;
    let data = i18n::data_for_locale(locale);
    let english = xiv_gen_db::data();
    let other_cat = if is_en {
        "Other"
    } else {
        td_string!(locale, market_heat_cat_other)
    };
    let vendors = vendor_price_map();
    let vendor_price = |id| vendors.get(&id).and_then(|&v| u32::try_from(v).ok());
    let mut items = Vec::new();
    let mut groups = BTreeMap::new();
    for en_item in english
        .items
        .values()
        .filter(|i| !i.name.is_empty() && i.item_search_category > 0)
    {
        let item = data
            .items
            .get(&en_item.key_id)
            .filter(|i| !i.name.trim().is_empty() && i.item_search_category > 0)
            .unwrap_or(en_item);
        let name = i18n::item_name_in(data, item.key_id.0);
        let category = i18n::item_category_name_in(data, item).unwrap_or(other_cat);
        for key in [None, Some(item.item_search_category)] {
            let group = groups.entry(key).or_insert_with(Group::default);
            group.by_id.push(items.len());
            *group.categories.entry(category).or_default() += 1;
        }
        items.push(Entry {
            item,
            category,
            lower_name: name.to_lowercase(),
            vendor: vendor_price(item.key_id.0),
        });
    }
    for group in groups.values_mut() {
        group.index(&items, vendor_price);
    }
    let mut links = BTreeMap::new();
    for en_cat in english.item_search_categorys.values() {
        let title = data
            .item_search_categorys
            .get(&en_cat.key_id)
            .map(|c| c.name.as_str())
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(en_cat.name.as_str());
        if let Some(group) =
            ultros_api_types::market_heat::market_heat_category(en_cat.category, en_cat.key_id.0)
            && !title.is_empty()
            && groups.contains_key(&Some(en_cat.key_id.0))
        {
            links.insert((group, en_cat.order, en_cat.key_id.0), title);
        }
    }
    let category_links: Vec<(u8, i32, &'static str)> = links
        .into_iter()
        .map(|((group, _, key), name)| (group, key, name))
        .collect();
    let mut category_nav_html = String::with_capacity(category_links.len() * 110 + 512);
    for (id, label) in [
        (1u8, td_string!(locale, market_heat_cat_weapons)),
        (2, td_string!(locale, market_heat_cat_tools)),
        (3, td_string!(locale, market_heat_cat_armor)),
        (4, td_string!(locale, market_heat_cat_items)),
        (5, td_string!(locale, market_heat_cat_housing)),
    ] {
        use std::fmt::Write as _;
        category_nav_html.push_str(r#"<details class="tc-jobs" name="tc-catalog"><summary>"#);
        discovery::write_escaped_html(&mut category_nav_html, label);
        category_nav_html.push_str(r#"</summary><div class="tc-links">"#);
        for &(group, key, title) in &category_links {
            if id == group {
                let _ = write!(
                    category_nav_html,
                    r#"<button type="submit" form="tc-category-form" formaction="/items/category/{key}" aria-current="false">"#
                );
                discovery::write_escaped_html(&mut category_nav_html, title);
                category_nav_html.push_str("</button>");
            }
        }
        category_nav_html.push_str("</div></details>");
    }
    let job_roles = ultros_app::explorer_job_groups(data, locale);
    Catalog {
        items,
        groups,
        category_nav_html,
        job_roles,
    }
}

fn resolve_category(data: &'static xiv_gen::Data, raw: &str) -> Option<(i32, &'static str)> {
    let resolved = ultros_app::resolve_category_param(data, raw)
        .or_else(|| ultros_app::resolve_category_param(xiv_gen_db::data(), raw))?;
    let key = resolved.key_id;
    let name = data
        .item_search_categorys
        .get(&key)
        .map(|c| c.name.as_str())
        .filter(|n| !n.trim().is_empty())
        .or_else(|| {
            xiv_gen_db::data()
                .item_search_categorys
                .get(&key)
                .map(|c| c.name.as_str())
                .filter(|n| !n.trim().is_empty())
        })
        .unwrap_or(resolved.name.as_str());
    Some((key.0, name))
}

const FILTERS: &[(&str, &str)] = &[
    ("hq-only", "Can be HQ"),
    ("vendor-only", "Sold by vendor"),
    ("listed", "Listed now"),
];

fn filters_for(locale: Locale) -> [(&'static str, &'static str); 3] {
    if locale == Locale::en {
        [
            ("hq-only", "Can be HQ"),
            ("vendor-only", "Sold by vendor"),
            ("listed", "Listed now"),
        ]
    } else {
        [
            ("hq-only", td_string!(locale, item_explorer_filter_hq_only)),
            (
                "vendor-only",
                td_string!(locale, item_explorer_filter_vendor_only),
            ),
            (
                "listed",
                td_string!(locale, item_explorer_filter_listed_only),
            ),
        ]
    }
}

fn number(q: &Query, key: &str) -> Option<Option<i32>> {
    let value = q.get(key).trim();
    if value.is_empty() {
        Some(None)
    } else {
        Some(Some(value.parse::<i32>().ok()?.max(0)))
    }
}

fn sort_url(q: &Query, key: &str, sort: &str, dir: &str) -> String {
    let ascending = if key == sort {
        dir != "asc"
    } else {
        // JobItems uses the same numeric default on a header and in the
        // sort picker. The main catalog keeps its cheapest-first shortcuts.
        matches!(key, "name" | "world")
            || (q.grid_page_key() == "page" && matches!(key, "price" | "hq" | "vendor"))
            || metrics::kind(key) == Some(ultros_grid_core::metrics::ValueKind::Text)
    };
    q.grid_url(&[
        ("sort", key),
        ("dir", if ascending { "asc" } else { "desc" }),
        (q.grid_page_key(), ""),
    ])
}

#[derive(Clone, Copy)]
struct SortAvailability {
    columns: ColumnAvailability,
    single_world: bool,
}

impl SortAvailability {
    fn has(self, key: &str) -> bool {
        self.columns.has(key) && !(key == "world" && self.single_world)
    }

    fn resolve(self, q: &Query) -> Option<(&str, &'static str)> {
        let grid = q.get("sort").strip_prefix("grid:");
        let requested = match grid.unwrap_or(q.get("sort")) {
            "item" => "name",
            key => key,
        };
        let sort = if !requested.is_empty() && self.has(requested) {
            requested
        } else if self.columns.item_level {
            "ilvl"
        } else {
            "name"
        };
        let dir = match q.get("dir") {
            // Classic grid links default to descending only when their target applies.
            "" if grid.is_some() && sort == requested => "desc",
            "" if matches!(sort, "name" | "world") => "asc",
            "" | "desc" => "desc",
            "asc" => "asc",
            _ => return None,
        };
        Some((sort, dir))
    }
}

// Use the applied query so a submitted rule crosses over as normalized gf,
// with any superseded shortcut filters already removed.
fn classic_href(
    q: &Query,
    market: &str,
    metrics: &str,
    widths: &str,
    sort: &str,
    dir: &str,
) -> String {
    let grid_sort = sort.starts_with("market-").then(|| format!("grid:{sort}"));
    let mut changes = vec![
        ("full", "1"),
        ("world", market),
        ("sort", grid_sort.as_deref().unwrap_or(sort)),
        ("dir", dir),
        ("metrics", ""),
    ];
    // Leave Classic bookmarks (including hidden column widths) intact.
    let order;
    if !q.get("metrics").is_empty() {
        order = format!("item.{}", metrics.replace(',', "."));
        changes.extend([
            ("cols", metrics),
            ("col-order", &order),
            ("col-widths", widths),
            ("l", ""),
            ("layout", ""),
            ("show-cols", ""),
            ("hide-cols", ""),
        ]);
    }
    q.url(&changes)
}

fn preset_url(q: &Query, metrics: &str, widths: &str) -> String {
    q.grid_url(&[
        ("metrics", metrics),
        ("cols", ""),
        ("show-cols", ""),
        ("hide-cols", ""),
        ("col-order", ""),
        ("col-widths", widths),
        ("l", ""),
        ("layout", ""),
        (q.grid_page_key(), ""),
    ])
}

fn column_layout(q: &Query, columns: &mut [Column]) -> BTreeMap<String, f64> {
    fields::layout_with_hidden(q, columns, COLUMNS.into_iter().chain(metrics::columns()))
}

fn grid_settings_in(
    locale: Locale,
    q: &Query,
    specs: &[fields::Spec],
) -> Option<fields::GridSettings> {
    if !q.supports(&[
        "search",
        "page",
        "category",
        "world",
        "q",
        "min-ilvl",
        "max-ilvl",
        "min-lv",
        "max-price",
        "hq-only",
        "vendor-only",
        "listed",
        "sort",
        "dir",
        "metrics",
        "cols",
        "show-cols",
        "hide-cols",
        "gf",
        "col-order",
        "col-widths",
        "l",
        "layout",
        "v",
        "window",
        "research",
        "field",
        "op",
        "bound",
        "upper",
    ]) || q.get("q").len() > 320
        || !matches!(q.get("research"), "" | "1")
        || !matches!(q.get("v"), "" | "1")
        || !q.get("search").trim().is_empty()
    {
        return None;
    }
    let days = match q.get("window") {
        "" | "7" => 7,
        "1" => 1,
        "30" => 30,
        "90" => 90,
        _ => return None,
    };
    let filters = filters::read_in(locale, q, specs)?;
    let q = &filters.query;
    let columns = selected_columns_in(locale, q)?;
    Some(fields::GridSettings {
        filters,
        days,
        columns,
    })
}

fn sort_choices_in(locale: Locale, columns: &[Column], sort: &str) -> Vec<Column> {
    let mut choices: Vec<Column> = if locale == Locale::en {
        vec![
            ("ilvl", "Item level"),
            ("lv", "Equip level"),
            ("name", "Item name"),
            ("price", "NQ price"),
            ("hq", "HQ price"),
            ("vendor", "Vendor price"),
            ("world", "Best world"),
            ("key", "Added"),
        ]
    } else {
        vec![
            ("ilvl", td_string!(locale, item_level)),
            ("lv", td_string!(locale, level)),
            ("name", td_string!(locale, item_explorer_name)),
            ("price", td_string!(locale, item_explorer_price)),
            ("hq", td_string!(locale, item_explorer_col_hq_price)),
            ("vendor", td_string!(locale, vendor_resale_vendor_price)),
            ("world", td_string!(locale, item_explorer_col_world)),
            ("key", td_string!(locale, item_explorer_added)),
        ]
    };
    choices.extend(metrics::columns_in(locale).filter(|c| {
        c.0.starts_with("market-")
            && !traces::is_chart(c.0)
            && (columns.iter().any(|(k, _)| *k == c.0) || sort == c.0)
    }));
    choices
}

pub(super) fn accepts_default(q: &Query) -> bool {
    grid_settings_in(Locale::en, q, filters::schema()).is_some_and(|settings| {
        let q = &settings.filters.query;
        let sort = q.get("sort").strip_prefix("grid:").unwrap_or(q.get("sort"));
        settings.filters.problem.is_none()
            && matches!(q.get("dir"), "" | "asc" | "desc")
            && ["min-ilvl", "max-ilvl", "min-lv", "max-price"]
                .iter()
                .all(|key| number(q, key).is_some())
            && (matches!(sort, "" | "item")
                || sort_choices_in(Locale::en, &settings.columns, sort)
                    .iter()
                    .any(|(key, _)| *key == sort))
    })
}

pub(super) async fn browse(
    site: &Site<'_>,
    category_param: Option<&str>,
    zone: &str,
) -> Option<Page> {
    let settings = grid_settings_in(site.locale, &site.query, filters::schema_in(site.locale))?;
    let category = match category_param {
        Some(raw) => Some(resolve_category(site.data, raw)?),
        None => None,
    };
    grid(site, zone, settings, category, None).await
}

/// Keep gear-only keys out of normal catalog routes and saved defaults.
/// Every action following a legacy ?market= link now targets the same world.
pub(super) fn job_settings(
    locale: Locale,
    original: &Query,
    market: &str,
    show_non_market: bool,
) -> Option<fields::GridSettings> {
    let mut q = original.clone();
    for key in ["market", "items-page", "show-non-market"] {
        q.0.remove(key);
    }
    q.0.insert("world".into(), market.to_owned());
    let mut settings = grid_settings_in(locale, &q, filters::schema_in(locale))?;
    // Classic's ItemList always shows NQ, even with an absolute column list.
    if !settings.columns.iter().any(|c| c.0 == "price") {
        let price = default_columns(locale)
            .into_iter()
            .find(|c| c.0 == "price")?;
        settings.columns.push(price);
    }
    let applied = &mut settings.filters.query;
    let page = original
        .get("items-page")
        .parse::<usize>()
        .unwrap_or(1)
        .max(1);
    applied.0.insert("items-page".into(), page.to_string());
    if show_non_market {
        applied.0.insert("show-non-market".into(), "true".into());
    }
    Some(settings)
}

pub(super) async fn job_grid(
    site: &Site<'_>,
    market: &str,
    settings: fields::GridSettings,
    heading: &'static str,
    pieces: Vec<&'static Item>,
) -> Option<Page> {
    grid(site, market, settings, None, Some((heading, pieces))).await
}

async fn grid(
    site: &Site<'_>,
    zone: &str,
    settings: fields::GridSettings,
    category: Option<(i32, &'static str)>,
    job: Option<(&'static str, Vec<&'static Item>)>,
) -> Option<Page> {
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let specs = filters::schema_in(locale);
    let fields::GridSettings {
        filters,
        days,
        mut columns,
    } = settings;
    let rules = filters.resolved();
    let chips = filters.chips_in(locale, specs);
    let q = &filters.query;
    let scope = site
        .state
        .world_helper
        .lookup_world_by_name(if q.get("world").is_empty() {
            zone
        } else {
            q.get("world")
        })?;
    let market = scope.get_name();
    let job_heading = job.as_ref().map(|(heading, _)| *heading);
    let catalog = job.is_none().then(|| catalog_for(locale));
    // Named parent categories may have no items of their own.
    static EMPTY: LazyLock<Group> = LazyLock::new(Group::default);
    let cached = catalog.map(|c| c.groups.get(&category.map(|(id, _)| id)).unwrap_or(&EMPTY));
    // The toolbar keeps the categories until it renders. Own a job's index
    // for that long, while borrowing the ordinary static catalog.
    let (entries, group) = if let Some((_, pieces)) = job {
        let (entries, index) = job_entries(locale, pieces);
        (Cow::Owned(entries), Cow::Owned(index))
    } else {
        (
            Cow::Borrowed(catalog?.items.as_slice()),
            Cow::Borrowed(cached?),
        )
    };
    let sorts = SortAvailability {
        columns: group.availability,
        single_world: scope.as_world().is_some(),
    };
    let available = |key: &str| job_heading.is_none() || sorts.has(key);
    let default_cols = default_columns(locale);
    // Keep requested columns and widths in the URL even when today's
    // scope cannot display them (e.g. Best world on one world).
    let research = q.get("research") == "1";
    let widths = column_layout(q, &mut columns);
    let form_widths = column_controls::packed_widths(&widths);
    let metrics = columns
        .iter()
        .map(|&(key, _)| key)
        .collect::<Vec<_>>()
        .join(",");
    let unavailable = default_cols
        .iter()
        .filter_map(|&(key, _)| (!available(key)).then_some(key))
        .collect::<Vec<_>>();
    let options = columns
        .iter()
        .map(|&(key, label)| (key, label, true))
        .chain(
            default_cols
                .into_iter()
                .chain(metrics::columns_in(locale).filter(|c| research || COMMON.contains(&c.0)))
                .filter(|c| !columns.iter().any(|(k, _)| *k == c.0))
                .map(|(key, label)| (key, label, false)),
        )
        .collect::<Vec<_>>();
    columns.retain(|(key, _)| available(key));
    let kind = q.get("category");
    let heading = category.map(|(_, name)| name).unwrap_or(if is_en {
        "Marketable items"
    } else {
        td_string!(locale, item_explorer_title_main)
    });
    let term = q.get("q").trim().to_lowercase();
    let min_ilvl = number(q, "min-ilvl")?.unwrap_or(0);
    let max_ilvl = number(q, "max-ilvl")?.unwrap_or(i32::MAX);
    let min_lv = number(q, "min-lv")?.unwrap_or(0);
    let max_price = number(q, "max-price")?;
    let listed = q.get("listed").trim() == "true" || max_price.is_some();
    let hq = q.get("hq-only").trim() == "true";
    let vendor = q.get("vendor-only").trim() == "true";
    let (sort, dir) = sorts.resolve(q)?;
    let mut sort_options = sort_choices_in(locale, &columns, sort);
    sort_options.retain(|(key, _)| sorts.has(key));
    let &(sort, sort_label) = sort_options.iter().find(|(key, _)| *key == sort)?;
    // The form submits native tokens. Keep the implicit descending direction
    // of grid:item and grid:world when their native defaults would reverse it.
    let keep_dir = !q.get("dir").is_empty() || (dir == "desc" && matches!(sort, "name" | "world"));
    let classic = classic_href(q, market, &metrics, &form_widths, sort, dir);
    // A known sort on an ordinary catalog page does no sorting, and only
    // performs price lookups on the forty rows that will be rendered.
    let by_level = (sort, dir) == ("ilvl", "desc");

    let no_filters = kind.is_empty()
        && term.is_empty()
        && !hq
        && !vendor
        && !listed
        && min_ilvl == 0
        && max_ilvl == i32::MAX
        && min_lv == 0;
    let ids = if let Some(cached) = cached.filter(|_| no_filters) {
        Cow::Borrowed(cached.ordered(by_level))
    } else {
        Cow::Owned(
            group
                .ordered(by_level)
                .iter()
                .copied()
                .filter(|&i| {
                    let entry = &entries[i];
                    let item = entry.item;
                    (kind.is_empty() || entry.category == kind)
                        && (term.is_empty() || entry.lower_name.contains(&term))
                        && (min_ilvl..=max_ilvl).contains(&item.level_item)
                        && item.level_equip >= min_lv
                        && (!hq || item.can_be_hq)
                        && (!vendor || entry.vendor.is_some())
                })
                .collect(),
        )
    };
    // Apply catalog predicates before requesting any quotes. A price
    // sort or price predicate needs every candidate. All other orderings
    // need only the prices on the visible page, even on a large region.
    let market_sort = ultros_app::market_report::field(sort).is_some();
    let count = ids.len();
    let count_known = !listed && rules.is_empty();
    let catalog_chips = filters::catalog_chips_in(locale, q, market);
    let chip_count = catalog_chips.len() + chips.len();
    let filter_count = chip_count + filters::in_bar(q);
    let clear = filters::clear(q, market);
    let all_items = format!(
        "/items{}",
        q.url(&[("page", "1"), ("world", market), ("category", "")])
    );
    let market_fields = research
        || !chips.is_empty()
        || market_sort
        || columns.iter().any(|(key, _)| key.starts_with("market-"));
    let research_link = q.grid_url(&[("research", if research { "" } else { "1" })]);
    use ::topcoat::{
        context::Cx,
        view::{ViewExt, view},
    };
    use column_controls::{column_picker_in, table_tools_in};
    use fields::{panel_actions, rule_form_in};
    let deck = if is_en {
        if category.is_some() {
            "Filter this category by name, level, quality, or vendor price on the selected market."
        } else {
            "Search marketable items by name, type, level, quality, and current market prices."
        }
    } else if category.is_some() {
        td_string!(locale, item_explorer_default_sort_info)
    } else {
        td_string!(locale, item_explorer_default_desc)
    };
    let all_categories_back = if is_en {
        "← All categories".to_owned()
    } else {
        format!("← {}", td_string!(locale, all_categories))
    };
    let explorer_eyebrow = if is_en {
        "Item explorer"
    } else {
        td_string!(locale, item_explorer_title_main)
    };
    let count_label = if is_en {
        format!(
            "{}{}",
            site.gil(count as u64),
            if count == 1 { " result" } else { " results" }
        )
    } else {
        td_string!(
            locale,
            vendor_resale_results_count,
            n = site.gil(count as u64)
        )
    };
    let data_tools_label = if is_en {
        if research {
            "Data tools ×".to_owned()
        } else {
            "Market data".to_owned()
        }
    } else if research {
        format!("{} ×", td_string!(locale, analyzer_picker_group_market))
    } else {
        td_string!(locale, analyzer_picker_group_market).to_owned()
    };
    let data_tools_aria = if is_en {
        if research {
            "Hide market tools"
        } else {
            "Show market data tools"
        }
    } else if research {
        td_string!(locale, tool_help_hide_info)
    } else {
        td_string!(locale, analyzer_picker_group_market)
    };
    let saved_views_label = if is_en {
        "Saved views"
    } else {
        td_string!(locale, analyzer_saved_views)
    };
    let item_name_label = if is_en {
        "Item name"
    } else {
        td_string!(locale, analyzer_filter_name_label)
    };
    let item_type_label = if is_en {
        "Item type"
    } else {
        td_string!(locale, item_category)
    };
    let all_types_label = if is_en {
        "All types"
    } else {
        td_string!(locale, all_categories)
    };
    let any_placeholder = td_string!(locale, grid_filter_any);
    let reverse_label = format!(
        "{} · {}",
        td_string!(locale, topcoat_sort_order),
        if dir == "asc" {
            td_string!(locale, topcoat_low_first)
        } else {
            td_string!(locale, topcoat_high_first)
        }
    );
    let market_options = discovery::market_options_html(&site.state.world_helper, market, false);
    let apply_label = if is_en {
        "Apply"
    } else {
        td_string!(locale, grid_filter_apply)
    };
    let reset_label = if is_en {
        "Reset"
    } else {
        td_string!(locale, api_docs_reset_filters)
    };
    let applied_filters_aria = if is_en {
        "Applied filters"
    } else {
        td_string!(locale, vendor_resale_filters)
    };
    let clear_filters_label = if is_en {
        "Clear filters"
    } else {
        td_string!(locale, cart_clear_filters)
    };
    let market_categories_aria = if is_en {
        "Market categories"
    } else {
        td_string!(locale, item_explorer_categories)
    };
    let job_gear_label = if is_en {
        "Job gear"
    } else {
        td_string!(locale, item_explorer_job_sets)
    };
    let days_window = if is_en {
        format!("{days}d")
    } else {
        td_string!(locale, market_window_days, days = days)
    };
    let bound_inputs = filters::bound_fields(locale);
    let page_key = q.grid_page_key();
    // Only the shared catalog can supply a static HTML fragment. Job categories
    // belong to this request and render through the ordinary option loop.
    let cached_options = cached
        .filter(|_| kind.is_empty())
        .map(|group| group.category_options_html.as_str());
    let toggle_filters = filters_for(locale);
    let limit_count = bound_inputs
        .iter()
        .filter(|(key, _)| !q.get(key).is_empty())
        .count()
        + toggle_filters
            .iter()
            .filter(|(key, _)| q.get(key).trim() == "true")
            .count();
    let cx = &Cx::new();
    let content = view! {
            <div class="tc-title">
                if let Some(title) = job_heading {
                    <div><h2>(title)</h2></div>
                } else {
                <div><small>
                    if category.is_some() {<a (crate::topcoat::intent(cx, &all_items))>(all_categories_back)</a>}
                    else {(explorer_eyebrow)}
                    " · "(market)
                </small><h1>(heading)</h1><p class="tc-deck">(deck)</p></div>
                }
                <div class="tc-links">if count_known {<strong>(count_label)</strong>}
                    <a class="tc-view-button" (crate::topcoat::intent(cx, research_link)) aria-label=(data_tools_aria)>(data_tools_label)</a>
                    table_tools_in(locale: locale)
                    <button type="button" class="tc-view-button tc-saved-views" aria-haspopup="dialog" hidden="hidden">(saved_views_label)</button>
                </div>
            </div>
            column_picker_in(locale: locale, query: q, world: market, options: options, widths: &form_widths, unavailable: unavailable)
            <form id="tc-filters" method="get" action=(q.grid_action()) data-tc-browse="true" class="tc-bar">
                (q.lang_field())
                if job_heading.is_some() {
                    for key in ["page", "show-non-market"] {
                        if !q.get(key).is_empty() { <input type="hidden" name=(key) value=(q.get(key))> }
                    }
                }
                // A GET replaces the whole query. Preserve even an empty
                // Classic cols=, which explicitly hides all optional columns.
                for key in ["metrics","cols","show-cols","hide-cols","col-order","col-widths","l","layout"] {
                    if let Some(value) = q.0.get(key) { <input type="hidden" name=(key) value=(value)> }
                }
                for key in ["window","research","gf","v"]{
                    if !q.get(key).is_empty(){<input type="hidden" name=(key) value=(q.get(key))>}
                }
                <label class="tc-item-filter"><span class="tc-sr">(item_name_label)</span>
                    <input name="q" type="search" placeholder=(td_string!(locale, topcoat_find_item)) maxlength="160" value=(q.get("q")) autocomplete="off" enterkeyhint="search">
                </label>
                <div class="tc-bar-fields">
                <label class="tc-pill"><span>(td_string!(locale, topcoat_price_scope))</span><select name="world" data-place="true" autocomplete="off" required="required">
                    (::topcoat::view::Unescaped::new_unchecked(market_options))
                </select></label>
                <label class="tc-pill"><span>(item_type_label)</span><select name="category">
                    if !kind.is_empty(){<option value=(kind)>(kind)</option>}
                    <option value="">(all_types_label)</option>
                    if let Some(options) = cached_options {
                        (::topcoat::view::Unescaped::new_unchecked(options))
                    } else {
                        for (&name,&n) in &group.categories {
                            if name!=kind {<option value=(name)>(name)" · "(n)</option>}
                        }
                    }
                </select></label>
                <span class="tc-pill tc-sort-pill">
                    <label><span>(td_string!(locale, topcoat_sort_by))</span><select name="sort">
                        <option value=(sort)>(sort_label)</option>
                        for (id,label) in sort_options {
                            if id!=sort { <option value=(id)>(label)</option> }
                        }
                    </select></label>
                    <a (crate::topcoat::intent(cx, q.grid_url(&[("sort",sort),("dir",if dir=="asc"{"desc"}else{"asc"}),(page_key,"1")]))) aria-label=(&reverse_label) title=(&reverse_label)>(if dir=="asc"{"↑"}else{"↓"})</a>
                </span>
                if keep_dir {<input type="hidden" name="dir" value=(dir)>}
                <details id="tc-limits" class="tc-panel" name="tc-panel">
                    <summary>(td_string!(locale, topcoat_filters)) if limit_count>0{<b class="tc-count">(limit_count)<span class="tc-sr">" "(td_string!(locale, topcoat_filters_applied))</span></b>}</summary>
                    <div class="tc-panel-body">
                        <div class="tc-controls">
                            for (key,label) in bound_inputs {
                                <label>(label)<input type="number" min="0" max="2147483647" name=(key) value=(q.get(key)) placeholder=(any_placeholder)></label>
                            }
                            for (key,label) in toggle_filters {
                                <label class="tc-toggle"><input type="checkbox" name=(key) value="true" checked=(q.get(key).trim()=="true")>(label)</label>
                            }
                        </div>
                        panel_actions(locale:locale,clear:(filter_count>0).then_some(clear.as_str()),columns:false)
                    </div>
                </details>
                <button type="submit" class="tc-bar-go">(apply_label)</button>
                </div>
            </form>
            if chip_count>0 {
                <nav class="tc-links tc-rule-chips" aria-label=(applied_filters_aria)>
                    for (caption,target) in chips.iter().chain(&catalog_chips) {
                        let remove_aria = if is_en {
                            format!("Remove {caption}")
                        } else {
                            format!("{}: {caption}", td_string!(locale, aria_remove_filter))
                        };
                        <a (crate::topcoat::intent(cx, if filter_count==1{&clear}else{target})) class="tc-view-button" aria-label=(remove_aria)>(caption)" ×"</a>
                    }
                    if filter_count>1 {<a (crate::topcoat::intent(cx, &clear))>(clear_filters_label)</a>}
                </nav>
            }
            if min_ilvl>max_ilvl {
                <p class="tc-note" role="alert">
                    (if is_en { "Minimum item level is higher than maximum. " } else { td_string!(locale, grid_filter_min_above_max) })
                    if !is_en { " " }
                    <a (crate::topcoat::intent(cx, q.grid_url(&[("min-ilvl",q.get("max-ilvl")),("max-ilvl",q.get("min-ilvl")),(page_key,"1")])))>(if is_en { "Swap levels" } else { reset_label })</a>
                </p>
            }
            if research {
                <details id="tc-research" open="open">
                    <summary>(if is_en { "Market tools" } else { td_string!(locale, analyzer_picker_group_market) })<span class="tc-dim">(&days_window)" · "(market)</span></summary>
                    <div class="tc-title">
                        <h2 id="tc-research-title">(if is_en { "Market data" } else { td_string!(locale, analyzer_picker_group_market) })</h2>
                        <div class="tc-links">
                            <a (crate::topcoat::intent(cx, preset_url(q, "price,hq,market-quality,market-sale-median,market-sales-per-day,market-alive,market-last-sold", &form_widths)))>(if is_en { "Sales & stock" } else { td_string!(locale, sale_history) })</a>
                            <a (crate::topcoat::intent(cx, preset_url(q, "market-listing,market-quality,market-sale-median-1,market-sale-median-7,market-sale-median-30,market-sale-median-90", &form_widths)))>(if is_en { "Compare windows" } else { td_string!(locale, trends_window_label) })</a>
                            <a (crate::topcoat::intent(cx, preset_url(q, "market-listing,market-quality,market-trend-world,market-trend-7,market-drift-7,market-floor-30", &form_widths)))>(if is_en { "Price trends" } else { td_string!(locale, market_trends) })</a>
                            <button class="tc-view-button tc-pick" type="button" popovertarget="tc-columns">(if is_en { "All columns" } else { td_string!(locale, analyzer_columns_button) })</button>
                        </div>
                    </div>
                    rule_form_in(locale: locale, q:q,rules:&filters.raw,original:&site.query,specs:specs,days:Some(days),invalid:filters.problem.is_some())
                    if let Some(message)=filters.problem {<p role="alert" class="tc-note">(message)</p>}
                    if is_en {
                        <p class="tc-dim">"Leave either range bound blank. Try 50k gil, 2h, or -7d for Last sale. Applying a filter replaces the previous filter for that field."</p>
                        <p class="tc-dim">"Uses the cheapest listed quality, NQ on a tie or when unlisted. Columns marked with a period stay fixed."</p>
                    } else {
                        <p class="tc-dim">(td_string!(locale, market_cheapest_quality))</p>
                    }
                </details>
            }
            if market_fields && !research {
                if is_en {
                    <p class="tc-dim tc-market-scope">"History · "(days)(if days==1{" day"}else{" days"})" on "(market)" · Cheapest quality, NQ on ties or without a listing. Columns with a period keep their own window."</p>
                } else {
                    <p class="tc-dim tc-market-scope">(td_string!(locale, sale_history))" · "(&days_window)" · "(market)" · "(td_string!(locale, market_cheapest_quality))</p>
                }
            }
            if let Some(catalog) = catalog {
            <form id="tc-category-form" method="get" data-tc-browse="true" action="/items">
                <input type="hidden" name="world" value=(market)>
                <input type="hidden" name="page" value="1">
                for (key,value) in &q.0 {
                    if !matches!(key.as_str(),"category"|"world"|"page"|"full") {
                        <input type="hidden" name=(key) value=(value)>
                    }
                }
            </form>
            <nav class="tc-catalog-links" aria-label=(market_categories_aria)>
                if let Some((active_id, _)) = category {
                    (::topcoat::view::Unescaped::new_unchecked(
                        catalog.category_nav_html.replace(
                            &format!(r#"formaction="/items/category/{active_id}" aria-current="false""#),
                            &format!(r#"formaction="/items/category/{active_id}" aria-current="page""#),
                        )
                    ))
                } else {
                    (::topcoat::view::Unescaped::new_unchecked(catalog.category_nav_html.as_str()))
                }
                <details class="tc-jobs" name="tc-catalog"><summary>(job_gear_label)</summary>
                    <div class="tc-job-roles">
                        for (role, jobs) in &catalog.job_roles {
                            <div class="tc-job-group">
                                <span class="tc-job-role">(*role)</span>
                                <div class="tc-links">
                                    for (slug, label) in jobs {
                                        <a (crate::topcoat::intent(cx, q.nav(format!("/items/jobset/{slug}?world={market}"))))>(*label)</a>
                                    }
                                </div>
                            </div>
                        }
                    </div>
                </details>
            </nav>
            }
    }.single().await.ok()?.render(cx);
    let page_title = if is_en {
        format!("{heading} · Items Explorer")
    } else if category.is_some() {
        td_string!(locale, item_explorer_title).replace("%name%", heading)
    } else {
        td_string!(locale, item_explorer_default_title).to_owned()
    };
    let page_desc = if is_en {
        "Search marketable FFXIV items by name, level, quality, price and vendor availability."
            .to_owned()
    } else if category.is_some() {
        td_string!(locale, category_list_desc).replace("%category%", heading)
    } else {
        td_string!(locale, item_explorer_default_desc).to_owned()
    };
    let mut page = site.page(page_title, page_desc, content);
    page.classic_href = classic;
    page.styles = if market_fields {
        &["grid", "fields", "explorer"]
    } else {
        &["grid", "explorer"]
    };
    let live = grid::Live::new(site);
    let shown = columns.clone();
    let report = results::Report {
        live: live.clone(),
        locale,
        data: site.data,
        entries,
        query: filters.query,
        market: market.to_owned(),
        filtered: filter_count > 0,
        ids,
        columns,
        widths,
        rules,
        days,
        listed,
        max_price,
        sorts,
        sort,
        dir,
    };
    let state = site.state.clone();
    let api = site.api.clone();
    let fallback_error = if is_en {
        "<p class=\"tc-note\" role=\"status\">Could not load market results. Retry or open Classic view.</p>".to_owned()
    } else {
        let mut html = String::from("<p class=\"tc-note\" role=\"status\">");
        discovery::write_escaped_html(&mut html, td_string!(locale, guest_workspace_prices_failed));
        html.push_str("</p>");
        html
    };
    page.section_id = Some("tc-explorer");
    page.deferred = Some(grid::stream(live, shown, async move {
        report.render(&state, &api).await.unwrap_or(fallback_error)
    }));
    Some(page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_catalog_is_ordered_once_and_category_counts_agree() {
        let catalog = catalog_for(Locale::en);
        let all = &catalog.groups[&None];
        assert!(!all.by_level.is_empty());
        for (key, group) in &catalog.groups {
            assert_eq!(group.by_id.len(), group.categories.values().sum::<usize>());
            assert!(
                group
                    .by_id
                    .windows(2)
                    .all(|p| catalog.items[p[0]].item.key_id.0 < catalog.items[p[1]].item.key_id.0)
            );
            assert!(group.by_level.windows(2).all(
                |p| catalog.items[p[0]].item.level_item >= catalog.items[p[1]].item.level_item
            ));
            if let Some(category) = key {
                assert!(
                    group
                        .by_id
                        .iter()
                        .all(|&i| catalog.items[i].item.item_search_category == *category)
                );
            }
        }
    }

    #[test]
    fn japanese_catalog_localizes_items_categories_and_jobs_with_english_slug_fallback() {
        let en = catalog_for(Locale::en);
        let ja = catalog_for(Locale::ja);
        assert_eq!(en.items.len(), ja.items.len());
        // Item 2 (Fire Shard) is marketable and has distinct EN/JA names and categories.
        let en_shard = en
            .items
            .iter()
            .find(|e| e.item.key_id.0 == 2)
            .expect("Fire Shard in EN catalog");
        let ja_shard = ja
            .items
            .iter()
            .find(|e| e.item.key_id.0 == 2)
            .expect("Fire Shard in JA catalog");
        assert_eq!(en_shard.item.name, "Fire Shard");
        assert_ne!(ja_shard.item.name, en_shard.item.name);
        assert_ne!(ja_shard.category, en_shard.category);
        assert_ne!(ja.category_nav_html, en.category_nav_html);
        assert!(
            ja.category_nav_html
                .contains(td_string!(Locale::ja, market_heat_cat_weapons))
        );
        assert_ne!(ja.job_roles[0].0, en.job_roles[0].0);

        // English category slug resolves under Japanese data and returns the localized JA name.
        let ja_data = i18n::data_for_locale(Locale::ja);
        let en_data = i18n::data_for_locale(Locale::en);
        let (en_id, en_name) = resolve_category(en_data, "Tables").expect("EN Tables");
        let (ja_id, ja_name) = resolve_category(ja_data, "Tables").expect("JA fallback Tables");
        assert_eq!(en_id, 69);
        assert_eq!(ja_id, en_id);
        assert_ne!(ja_name, en_name);
        assert_eq!(resolve_category(ja_data, ja_name), Some((ja_id, ja_name)));
        assert_eq!(
            resolve_category(ja_data, &ja_id.to_string()),
            Some((ja_id, ja_name))
        );
    }

    #[test]
    fn job_picker_links_use_canonical_slugs_and_include_beastmaster() {
        for locale in i18n::ALL_LOCALES {
            let data = i18n::data_for_locale(locale);
            let groups = ultros_app::explorer_job_groups(data, locale);
            let mut slugs = std::collections::HashSet::new();
            for (slug, label) in groups.iter().flat_map(|(_, jobs)| jobs) {
                assert!(slugs.insert(slug.as_str()));
                assert!(!label.is_empty());
                assert_eq!(
                    catalog::resolve_job(data, slug).as_deref(),
                    Some(slug.as_str())
                );
            }
            if locale == Locale::en {
                assert!(slugs.contains("BST"));
            }
        }
    }

    #[test]
    fn job_grid_preserves_gear_context_across_filters_sorts_and_classic_links() {
        let parse = |s: &str| {
            let query = s.split('#').next().unwrap();
            Query::parse(&format!("/items/jobset/SAM{query}").parse().unwrap())
        };
        let original = parse(
            "?market=Aether&world=Cactuar&lang=ja&page=2&items-page=3&show-non-market=1&hq-only=true&min-ilvl=1&field=ilvl&op=range&bound=400&upper=700&sort=grid:market-sale-median&metrics=price,market-sale-median",
        );
        assert!(grid_settings_in(Locale::ja, &original, filters::schema_in(Locale::ja)).is_none());
        let settings = job_settings(Locale::ja, &original, "Aether", true).unwrap();
        let q = &settings.filters.query;
        assert_eq!(q.page(500, 25), 2);
        assert_eq!(q.page_for(q.grid_page_key(), 500, PER_PAGE), 3);
        assert_eq!(settings.filters.raw["ilvl"].value, "400,700");
        assert_eq!(q.get("min-ilvl"), "");
        let sort = sort_url(q, "name", "market-sale-median", "desc");
        assert_eq!(parse(&sort).get("dir"), "asc");
        assert_eq!(
            parse(&sort_url(q, "price", "name", "asc")).get("dir"),
            "desc"
        );
        let clear = filters::clear(q, "Aether");
        let chips = settings
            .filters
            .chips_in(Locale::ja, filters::schema_in(Locale::ja));
        for href in [&sort, &clear, &chips[0].1] {
            assert!(href.ends_with("#tc-jobset-other"));
            let next = parse(href);
            assert_eq!(next.get("world"), "Aether");
            assert_eq!(next.get("market"), "");
            assert_eq!(next.get("lang"), "ja");
            assert_eq!(next.get("show-non-market"), "true");
            assert_eq!(next.get("page"), "2");
            assert!(matches!(next.get("items-page"), "" | "1"));
        }
        assert_eq!(parse(&sort).get("gf"), q.get("gf"));
        assert_eq!(parse(&clear).get("gf"), "");
        assert_eq!(parse(&clear).get("hq-only"), "");
        let classic = parse(&classic_href(
            q,
            "Aether",
            q.get("metrics"),
            "",
            "market-sale-median",
            "desc",
        ));
        assert_eq!(classic.get("world"), "Aether");
        assert_eq!(classic.get("page"), "2");
        assert_eq!(classic.get("items-page"), "3");
        let back = job_settings(Locale::ja, &classic, "Aether", true).unwrap();
        assert_eq!(back.filters.query.page(500, 25), 2);
        assert_eq!(back.filters.query.page_for("items-page", 500, PER_PAGE), 3);
        assert_eq!(classic.get("sort"), "grid:market-sale-median");
        assert_eq!(classic.get("cols"), "price,market-sale-median");
        assert_eq!(classic.get("show-non-market"), "true");
        for bad in [
            "?save=1",
            "?field_extra=unknown",
            "?cols=unknown",
            "?gf=invalid",
            "?window=9",
        ] {
            assert!(job_settings(Locale::en, &parse(bad), "Aether", false).is_none());
        }
    }

    #[test]
    fn job_presets_replace_packed_order_and_keep_set_context_and_widths() {
        let parse = |s: &str| {
            let query = s.split('#').next().unwrap();
            Query::parse(&format!("/items/jobset/SAM{query}").parse().unwrap())
        };
        for key in ["l", "layout"] {
            let original = parse(&format!(
                "?page=2&items-page=3&show-non-market=true&cols=world.hq&{key}=3~item.price.hq.world~world.170.hq.140.vendor.120"
            ));
            let mut settings = job_settings(Locale::en, &original, "Gilgamesh", true).unwrap();
            let q = &settings.filters.query;
            let widths = column_layout(q, &mut settings.columns);
            let href = preset_url(q, "world,hq", &column_controls::packed_widths(&widths));
            assert!(href.ends_with("#tc-jobset-other"));
            let next = parse(&href);
            assert_eq!(next.get("page"), "2");
            assert_eq!(next.get("show-non-market"), "true");
            for removed in ["items-page", "l", "layout", "cols", "col-order"] {
                assert!(!next.0.contains_key(removed));
            }
            let mut preset = job_settings(Locale::en, &next, "Gilgamesh", true).unwrap();
            let widths = column_layout(&next, &mut preset.columns);
            assert_eq!(widths["world"], 170.);
            assert_eq!(widths["hq"], 140.);
            assert_eq!(widths["vendor"], 120.);
            let order = preset.columns.iter().map(|c| c.0).collect::<Vec<_>>();
            assert_eq!(order, ["world", "hq", "price"]);
            let classic = parse(&classic_href(
                &preset.filters.query,
                "Gilgamesh",
                &order.join(","),
                &column_controls::packed_widths(&widths),
                "ilvl",
                "desc",
            ));
            let mut back = job_settings(Locale::en, &classic, "Aether", true).unwrap();
            assert_eq!(column_layout(&classic, &mut back.columns), widths);
            assert_eq!(back.columns, preset.columns);
        }
    }

    #[test]
    fn job_index_retains_untradeable_pieces_and_breaks_level_ties_by_id() {
        let data = i18n::data_for_locale(Locale::en);
        let pieces: Vec<_> = ultros_app::collect_job_items_sorted(data, "SAM", false)
            .into_iter()
            .rev()
            .map(|(_, item)| item)
            .collect();
        let count = pieces.len();
        let (items, group) = job_entries(Locale::en, pieces);
        assert_eq!(items.len(), count);
        assert_eq!(group.categories.values().sum::<usize>(), count);
        assert!(items.iter().any(|e| e.item.item_search_category == 0));
        assert!(group.availability.item_level && group.availability.equip_level);
        assert_eq!(
            group.availability.vendor,
            items.iter().any(|e| e.vendor.is_some())
        );
        assert_eq!(
            group.availability.hq,
            items.iter().any(|e| e.item.can_be_hq)
        );
        let level_key = |i: usize| {
            let item = items[i].item;
            (std::cmp::Reverse(item.level_item), item.key_id.0)
        };
        assert!(
            group
                .by_level
                .windows(2)
                .all(|w| level_key(w[0]) < level_key(w[1]))
        );
        assert!(
            group
                .by_id
                .windows(2)
                .all(|w| items[w[0]].item.key_id.0 < items[w[1]].item.key_id.0)
        );
    }

    #[test]
    fn columns_follow_bookmarks_and_ordered_native_forms() {
        let read = |params: &str| {
            selected_columns(&Query::parse(&format!("/items?{params}").parse().unwrap()))
                .map(|choices| choices.into_iter().map(|(key, _)| key).collect::<Vec<_>>())
        };
        assert_eq!(read("cols=hq,ilvl").unwrap(), ["ilvl", "price", "hq"]);
        assert_eq!(read("cols=").unwrap(), ["price"]);
        assert_eq!(
            read("show-cols=hq&hide-cols=hq.vendor.lv").unwrap(),
            ["ilvl", "price", "world"]
        );
        assert_eq!(
            read("metrics=hq&metrics=world&metrics=lv").unwrap(),
            ["hq", "world", "lv"]
        );
        for advanced in [
            "metrics=hq,hq",
            "metrics=missing",
            "cols=unknown",
            "hide-cols=median",
            "metrics=lv&cols=hq",
        ] {
            assert_eq!(read(advanced), None);
        }
    }

    #[test]
    fn classic_link_round_trips_applied_rules_market_sort_and_column_order() {
        let q = Query::parse(
            &"/items/category/48?metrics=market-sale-median&metrics=price&col-widths=price.165&sort=market-sale-median&dir=asc&window=30&max-price=7&field=market-listing&op=range&bound=1k&upper=2k&lang=ja"
                .parse()
                .unwrap(),
        );
        let settings = grid_settings_in(Locale::en, &q, filters::schema()).unwrap();
        let applied = &settings.filters.query;
        let sorts = SortAvailability {
            columns: ColumnAvailability::default(),
            single_world: false,
        };
        let (sort, dir) = sorts.resolve(applied).unwrap();
        let url = classic_href(
            applied,
            "Aether",
            applied.get("metrics"),
            applied.get("col-widths"),
            sort,
            dir,
        );
        let classic = Query::parse(&format!("/items/category/48{url}").parse().unwrap());
        assert_eq!(classic.get("full"), "1");
        assert_eq!(classic.get("world"), "Aether");
        assert_eq!(classic.get("lang"), "ja");
        assert_eq!(classic.get("cols"), "market-sale-median,price");
        assert_eq!(classic.get("col-order"), "item.market-sale-median.price");
        assert_eq!(classic.get("sort"), "grid:market-sale-median");
        assert_eq!(sorts.resolve(&classic), Some(("market-sale-median", "asc")));
        for key in ["metrics", "field", "op", "bound", "upper", "max-price"] {
            assert!(!classic.0.contains_key(key), "{key}");
        }
        let mut back = grid_settings_in(Locale::en, &classic, filters::schema()).unwrap();
        assert_eq!(back.days, 30);
        assert_eq!(back.filters.raw["market-listing"].value, "1000,2000");
        assert_eq!(fields::layout(&classic, &mut back.columns)["price"], 165.);
        assert_eq!(back.columns, settings.columns);
        let again = classic_href(&classic, "Aether", "", "", sort, dir);
        let again = Query::parse(&format!("/items/category/48{again}").parse().unwrap());
        assert_eq!(again.0, classic.0);
    }

    #[test]
    fn unavailable_category_sorts_fall_back_with_the_effective_direction() {
        let catalog = catalog_for(Locale::en);
        let minions = SortAvailability {
            columns: catalog.groups[&Some(75)].availability,
            single_world: true,
        };
        let weapons = SortAvailability {
            columns: catalog.groups[&Some(10)].availability,
            single_world: false,
        };
        for key in ["ilvl", "lv", "hq", "world"] {
            assert!(!minions.has(key));
            assert!(weapons.has(key));
            for prefix in ["", "grid:"] {
                let q = Query::parse(&format!("/items?sort={prefix}{key}").parse().unwrap());
                assert_eq!(minions.resolve(&q), Some(("name", "asc")));
                assert_eq!(weapons.resolve(&q).unwrap().0, key);
            }
        }
        let q = Query::parse(&"/items?sort=grid:item".parse().unwrap());
        assert_eq!(minions.resolve(&q), Some(("name", "desc")));
        let q = Query::parse(&"/items?sort=grid:world&dir=desc".parse().unwrap());
        assert_eq!(minions.resolve(&q), Some(("name", "desc")));
        let q = Query::parse(&"/items?sort=world".parse().unwrap());
        let one_world = SortAvailability {
            single_world: true,
            ..weapons
        };
        assert_eq!(one_world.resolve(&q), Some(("ilvl", "desc")));
        assert_eq!(weapons.resolve(&q), Some(("world", "asc")));
    }

    #[test]
    fn sorting_preserves_market_and_filters_but_resets_page() {
        let q = Query::parse(
            &"/items?world=Jenova&q=silver+ore&page=4&sort=price&dir=asc"
                .parse()
                .unwrap(),
        );
        let url = sort_url(&q, "price", "price", "asc");
        assert_eq!(url, "?q=silver+ore&world=Jenova&sort=price&dir=desc");
    }

    #[test]
    fn accepts_default_filters_valid_views_and_rejects_poisoned_cookies() {
        let ok = |params: &str| {
            accepts_default(&Query::parse(&format!("/items?{params}").parse().unwrap()))
        };
        for valid in [
            "v=1",
            "q=iron&v=1",
            "metrics=price,hq&sort=grid:price&dir=asc&v=1",
            "window=30&metrics=market-listing&v=1",
            "gf=%7B%22item%22%3A%7B%22op%22%3A%22contains%22%2C%22value%22%3A%22iron%22%7D%7D&v=1",
        ] {
            assert!(ok(valid), "expected valid: {valid}");
        }
        for invalid in [
            "search=iron&v=1",
            "show-non-market=true&v=1",
            "market=Gilgamesh&v=1",
            "sort=bogus&v=1",
            "sort=market-trend-7&v=1",
            "cols=unknown&v=1",
            "min-ilvl=abc&v=1",
        ] {
            assert!(!ok(invalid), "expected rejected: {invalid}");
        }
    }
}
