//! URL-compatible, paged item explorer. The catalog is static for the life
//! of one server process. Price maps, account data and queries are never put
//! in that index.
use super::discovery::market_select;
use super::*;
use crate::web::agent::{prices_for_items, vendor_price_map};
use std::sync::LazyLock;
use ultros_app::{ExplorerRow, has_equip_level, order_explorer_rows};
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

fn selected_columns(q: &Query) -> Option<Vec<Column>> {
    if !["cols", "show-cols", "hide-cols", "metrics"]
        .iter()
        .any(|key| q.0.contains_key(*key))
    {
        return Some(COLUMNS.to_vec());
    }
    let available = COLUMNS
        .into_iter()
        .chain(metrics::columns())
        .collect::<Vec<_>>();
    let defaults = COLUMNS.map(|c| c.0);
    fields::columns(q, &available, &defaults, &["price"], |id| {
        defaults.contains(&id)
    })
}

struct Entry {
    item: &'static Item,
    category: &'static str,
    lower_name: String,
    vendor: Option<u32>,
}

#[derive(Default)]
struct Group {
    by_id: Vec<usize>,
    by_level: Vec<usize>,
    categories: BTreeMap<&'static str, usize>,
    category_options_html: String,
}

struct Catalog {
    items: Vec<Entry>,
    groups: BTreeMap<Option<i32>, Group>,
    category_nav_html: String,
}

static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    let vendors = vendor_price_map();
    let mut items = Vec::new();
    let mut groups = BTreeMap::new();
    for item in xiv_gen_db::data()
        .items
        .values()
        .filter(|i| !i.name.is_empty() && i.item_search_category > 0)
    {
        let category = item_category_name(item).unwrap_or("Other");
        for key in [None, Some(item.item_search_category)] {
            let group = groups.entry(key).or_insert_with(Group::default);
            group.by_id.push(items.len());
            *group.categories.entry(category).or_default() += 1;
        }
        items.push(Entry {
            item,
            category,
            lower_name: item.name.to_lowercase(),
            vendor: vendors
                .get(&item.key_id.0)
                .and_then(|&v| u32::try_from(v).ok()),
        });
    }
    for group in groups.values_mut() {
        group
            .by_id
            .sort_unstable_by_key(|&i| items[i].item.key_id.0);
        group.by_level.clone_from(&group.by_id);
        group
            .by_level
            .sort_by_key(|&i| std::cmp::Reverse(items[i].item.level_item));
        let mut opts = String::with_capacity(group.categories.len() * 48);
        for (&name, &n) in &group.categories {
            opts.push_str(r#"<option value=""#);
            discovery::write_escaped_html(&mut opts, name);
            opts.push_str(r#"">"#);
            discovery::write_escaped_html(&mut opts, name);
            use std::fmt::Write as _;
            let _ = write!(opts, " · {n}</option>");
        }
        group.category_options_html = opts;
    }
    let mut links = BTreeMap::new();
    for cat in xiv_gen_db::data().item_search_categorys.values() {
        if let Some(group) =
            ultros_api_types::market_heat::market_heat_category(cat.category, cat.key_id.0)
            && !cat.name.is_empty()
            && groups.contains_key(&Some(cat.key_id.0))
        {
            links.insert((group, cat.order, cat.key_id.0), cat.name.as_str());
        }
    }
    let category_links: Vec<(u8, i32, &'static str)> = links
        .into_iter()
        .map(|((group, _, key), name)| (group, key, name))
        .collect();
    let mut category_nav_html = String::with_capacity(category_links.len() * 110 + 512);
    for (id, label) in [
        (1u8, "Weapons"),
        (2, "Tools"),
        (3, "Armor"),
        (4, "Items"),
        (5, "Housing"),
    ] {
        use std::fmt::Write as _;
        let _ = write!(
            category_nav_html,
            r#"<details class="tc-jobs" name="tc-catalog"><summary>{label}</summary><div class="tc-links">"#
        );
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
    Catalog {
        items,
        groups,
        category_nav_html,
    }
});

const FILTERS: &[(&str, &str)] = &[
    ("hq-only", "Can be HQ"),
    ("vendor-only", "Sold by vendor"),
    ("listed", "Listed now"),
];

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
        matches!(key, "name" | "world" | "price" | "hq" | "vendor")
            || metrics::kind(key) == Some(ultros_grid_core::metrics::ValueKind::Text)
    };
    q.url(&[
        ("sort", key),
        ("dir", if ascending { "asc" } else { "desc" }),
        ("page", ""),
    ])
}

fn grid_settings(q: &Query, specs: &[fields::Spec]) -> Option<fields::GridSettings> {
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
    let filters = filters::read(q, specs)?;
    let q = &filters.query;
    let columns = selected_columns(q)?;
    Some(fields::GridSettings {
        filters,
        days,
        columns,
    })
}

fn sort_choices(columns: &[Column], sort: &str) -> Vec<Column> {
    let mut choices: Vec<Column> = vec![
        ("ilvl", "Item level"),
        ("lv", "Equip level"),
        ("name", "Item name"),
        ("price", "NQ price"),
        ("hq", "HQ price"),
        ("vendor", "Vendor price"),
        ("world", "Best world"),
        ("key", "Added"),
    ];
    choices.extend(metrics::columns().filter(|c| {
        c.0.starts_with("market-") && !traces::is_chart(c.0) && (columns.contains(c) || sort == c.0)
    }));
    choices
}

pub(super) fn accepts_default(q: &Query) -> bool {
    grid_settings(q, filters::schema()).is_some_and(|settings| {
        let q = &settings.filters.query;
        let sort = q.get("sort").strip_prefix("grid:").unwrap_or(q.get("sort"));
        settings.filters.problem.is_none()
            && matches!(q.get("dir"), "" | "asc" | "desc")
            && ["min-ilvl", "max-ilvl", "min-lv", "max-price"]
                .iter()
                .all(|key| number(q, key).is_some())
            && (matches!(sort, "" | "item")
                || sort_choices(&settings.columns, sort)
                    .iter()
                    .any(|(key, _)| *key == sort))
    })
}

pub(super) async fn browse(
    site: &Site<'_>,
    category_param: Option<&str>,
    zone: &str,
) -> Option<Page> {
    let q = &site.query;
    let specs = filters::schema();
    let fields::GridSettings {
        filters,
        days,
        mut columns,
    } = grid_settings(q, specs)?;
    let rules = filters.resolved();
    let chips = filters.chips(specs);
    let q = &filters.query;
    let research = q.get("research") == "1";
    let widths = fields::layout(q, &mut columns);
    let form_widths = column_controls::packed_widths(&widths);
    let customized = columns != COLUMNS;
    let metrics = columns
        .iter()
        .map(|&(key, _)| key)
        .collect::<Vec<_>>()
        .join(",");
    let options = columns
        .iter()
        .map(|&(key, label)| (key, label, true))
        .chain(
            COLUMNS
                .into_iter()
                .chain(metrics::columns().filter(|c| research || COMMON.contains(&c.0)))
                .filter(|c| !columns.contains(c))
                .map(|(key, label)| (key, label, false)),
        )
        .collect::<Vec<_>>();
    let category = match category_param {
        Some(raw) => Some(ultros_app::resolve_category_param(xiv_gen_db::data(), raw)?),
        None => None,
    };
    let scope = site
        .state
        .world_helper
        .lookup_world_by_name(if q.get("world").is_empty() {
            zone
        } else {
            q.get("world")
        })?;
    let market = scope.get_name();
    // The sheet contains named parent categories with no items of their own.
    // Keep the category picker available even for these empty links.
    static EMPTY: LazyLock<Group> = LazyLock::new(Group::default);
    let group = CATALOG
        .groups
        .get(&category.map(|c| c.key_id.0))
        .unwrap_or(&EMPTY);
    let kind = q.get("category");
    let heading = category
        .map(|c| c.name.as_str())
        .unwrap_or("Marketable items");
    let term = q.get("q").trim().to_lowercase();
    let min_ilvl = number(q, "min-ilvl")?.unwrap_or(0);
    let max_ilvl = number(q, "max-ilvl")?.unwrap_or(i32::MAX);
    let min_lv = number(q, "min-lv")?.unwrap_or(0);
    let max_price = number(q, "max-price")?;
    let listed = q.get("listed").trim() == "true" || max_price.is_some();
    let hq = q.get("hq-only").trim() == "true";
    let vendor = q.get("vendor-only").trim() == "true";
    let sort = match q.get("sort").strip_prefix("grid:").unwrap_or(q.get("sort")) {
        "" if group
            .by_level
            .first()
            .is_some_and(|&i| CATALOG.items[i].item.level_item <= 1) =>
        {
            "name"
        }
        "" => "ilvl",
        "item" => "name",
        value => value,
    };
    let dir = match q.get("dir") {
        "" if matches!(sort, "name" | "world") => "asc",
        "" => "desc",
        "asc" => "asc",
        "desc" => "desc",
        _ => return None,
    };
    // A known sort on an ordinary catalog page does no sorting, and only
    // performs price lookups on the forty rows that will be rendered.
    let in_order = matches!((sort, dir), ("ilvl", "desc") | ("key", "asc"));
    let ids = if in_order && sort == "ilvl" {
        &group.by_level
    } else {
        &group.by_id
    };

    let no_filters = kind.is_empty()
        && term.is_empty()
        && !hq
        && !vendor
        && !listed
        && min_ilvl == 0
        && max_ilvl == i32::MAX
        && min_lv == 0;
    let ids = if no_filters {
        std::borrow::Cow::Borrowed(ids.as_slice())
    } else {
        std::borrow::Cow::Owned(
            ids.iter()
                .copied()
                .filter(|&i| {
                    let entry = &CATALOG.items[i];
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
    let sort_options = sort_choices(&columns, sort);
    let &(sort, sort_label) = sort_options.iter().find(|(key, _)| *key == sort)?;
    let catalog_chips = filters::catalog_chips(q, market);
    let filter_count = catalog_chips.len() + chips.len();
    let clear = filters::clear(q, market);
    let reset = Query::default().url(&[("world", market), ("lang", q.get("lang")), ("page", "1")]);
    let all_items = format!(
        "/items{}",
        q.url(&[("page", "1"), ("world", market), ("category", "")])
    );
    let market_fields = research
        || !chips.is_empty()
        || market_sort
        || columns.iter().any(|(key, _)| key.starts_with("market-"));
    let research_link = q.url(&[("research", if research { "" } else { "1" })]);
    use ::topcoat::{
        context::Cx,
        view::{ViewExt, view},
    };
    let cx = &Cx::new();
    let content = view! {
            <div class="tc-title">
                <div><small>
                    if category.is_some() {<a (crate::topcoat::intent(cx, &all_items))>"← All categories"</a>}
                    else {"Item explorer"}
                    " · "(market)
                </small><h1>(heading)</h1></div>
                <div class="tc-links">if count_known {<strong>(gil(count as u64))(if count==1{" result"}else{" results"})</strong>}
                    <a class="tc-view-button" (crate::topcoat::intent(cx, research_link)) aria-label=(if research{"Hide market tools"}else{"Show market data tools"})>(if research{"Data tools ×"}else{"Market data"})</a>
                    table_tools()
                    <button type="button" class="tc-view-button tc-saved-views" aria-haspopup="dialog" hidden="hidden">"Saved views"</button>
                </div>
            </div>
            column_picker(query: q, world: market, options: options, widths: &form_widths)
            <details id="tc-filter-fold">
                <summary>"Filters & sort"<span class="tc-dim">(sort_label)(if dir=="asc"{" ↑"}else{" ↓"})</span></summary>
            <form method="get" data-tc-browse="true" class="tc-controls tc-filters">
                if !q.get("lang").is_empty(){<input type="hidden" name="lang" value=(q.get("lang"))>}
                if customized { <input type="hidden" name="metrics" value=(&metrics)> }
                if !form_widths.is_empty(){<input type="hidden" name="col-widths" value=(&form_widths)>}
                for key in ["window","research","gf","v"]{
                    if !q.get(key).is_empty(){<input type="hidden" name=(key) value=(q.get(key))>}
                }
                <label class="tc-filter-text">"Item name"
                    <input name="q" type="search" placeholder="Filter by name…" maxlength="160" value=(q.get("q"))>
                </label>
                <label>"Item type"<select name="category">
                    if !kind.is_empty(){<option value=(kind)>(kind)</option>}
                    <option value="">"All types"</option>
                    if kind.is_empty() {
                        (::topcoat::view::Unescaped::new_unchecked(group.category_options_html.as_str()))
                    } else {
                        for (name,n) in &group.categories {
                            if *name!=kind {<option value=(*name)>(*name)" · "(n)</option>}
                        }
                    }
                </select></label>
                market_select(site:site,market:market)
                <label>"Sort by"<select name="sort">
                    <option value=(sort)>(sort_label)</option>
                    for (id,label) in sort_options {
                        if id!=sort { <option value=(id)>(label)</option> }
                    }
                </select></label>
                <label>"Order"<select name="dir">
                    if dir=="asc" {
                        <option value="asc">"Ascending"</option><option value="desc">"Descending"</option>
                    } else {
                        <option value="desc">"Descending"</option><option value="asc">"Ascending"</option>
                    }
                </select></label>
                <div class="tc-controls tc-filter-range">
                    for &(key,label,_) in filters::BOUNDS {
                        <label>(label)<input type="number" min="0" max="2147483647" name=(key) value=(q.get(key)) placeholder="Any"></label>
                    }
                    for (key,label) in FILTERS {
                        <label class="tc-toggle">
                            if q.get(key).trim()=="true" {
                                <input type="checkbox" name=(*key) value="true" checked="checked">
                            } else {
                                <input type="checkbox" name=(*key) value="true">
                            }
                            (*label)
                        </label>
                    }
                    <button type="submit">"Apply"</button>
                    <a (crate::topcoat::intent(cx, reset))>"Reset"</a>
                    <a href=(q.url(&[("full","1"),("metrics","")]))>"Classic grid →"</a>
                </div>
            </form>
            </details>
            if filter_count>0 {
                <nav class="tc-links tc-rule-chips" aria-label="Applied filters">
                    for (caption,target) in chips.iter().chain(&catalog_chips) {
                        <a (crate::topcoat::intent(cx, if filter_count==1{&clear}else{target})) class="tc-view-button" aria-label=(format!("Remove {caption}"))>(caption)" ×"</a>
                    }
                    if filter_count>1 {<a (crate::topcoat::intent(cx, &clear))>"Clear filters"</a>}
                </nav>
            }
            if min_ilvl>max_ilvl {
                <p class="tc-note" role="alert">"Minimum item level is higher than maximum. "
                    <a (crate::topcoat::intent(cx, q.url(&[("min-ilvl",q.get("max-ilvl")),("max-ilvl",q.get("min-ilvl")),("page","1")])))>"Swap levels"</a>
                </p>
            }
            if research {
                <details id="tc-research" open="open">
                    <summary>"Market tools"<span class="tc-dim">(days)"d · "(market)</span></summary>
                    <div class="tc-title">
                        <h2 id="tc-research-title">"Market data"</h2>
                        <div class="tc-links">
                            <a (crate::topcoat::intent(cx, q.url(&[("metrics","price,hq,market-quality,market-sale-median,market-sales-per-day,market-alive,market-last-sold"),("cols",""),("show-cols",""),("hide-cols",""),("col-order",""),("page","")])))>"Sales & stock"</a>
                            <a (crate::topcoat::intent(cx, q.url(&[("metrics","market-listing,market-quality,market-sale-median-1,market-sale-median-7,market-sale-median-30,market-sale-median-90"),("cols",""),("show-cols",""),("hide-cols",""),("col-order",""),("page","")])))>"Compare windows"</a>
                            <a (crate::topcoat::intent(cx, q.url(&[("metrics","market-listing,market-quality,market-trend-world,market-trend-7,market-drift-7,market-floor-30"),("cols",""),("show-cols",""),("hide-cols",""),("col-order",""),("page","")])))>"Price trends"</a>
                            <button class="tc-view-button tc-pick" type="button" popovertarget="tc-columns">"All columns"</button>
                        </div>
                    </div>
                    rule_form(q:q,rules:&filters.raw,original:&site.query,specs:&specs,days:Some(days),invalid:filters.problem.is_some())
                    if let Some(message)=filters.problem {<p role="alert" class="tc-note">(message)</p>}
                    <p class="tc-dim">"Leave either range bound blank. Try 50k gil, 2h, or -7d for Last sale. Applying a filter replaces the previous filter for that field."</p>
                    <p class="tc-dim">"Uses the cheapest listed quality, NQ on a tie or when unlisted. Columns marked with a period stay fixed."</p>
                </details>
            }
            if market_fields && !research {
                <p class="tc-dim tc-market-scope">"History · "(days)(if days==1{" day"}else{" days"})" on "(market)" · Cheapest quality, NQ on ties or without a listing. Columns with a period keep their own window."</p>
            }
            <form id="tc-category-form" method="get" data-tc-browse="true" action="/items">
                <input type="hidden" name="world" value=(market)>
                <input type="hidden" name="page" value="1">
                for (key,value) in &q.0 {
                    if !matches!(key.as_str(),"category"|"world"|"page"|"full") {
                        <input type="hidden" name=(key) value=(value)>
                    }
                }
            </form>
            <nav class="tc-catalog-links" aria-label="Market categories">
                if let Some(active_cat) = category {
                    (::topcoat::view::Unescaped::new_unchecked(
                        CATALOG.category_nav_html.replace(
                            &format!(r#"formaction="/items/category/{}" aria-current="false""#, active_cat.key_id.0),
                            &format!(r#"formaction="/items/category/{}" aria-current="page""#, active_cat.key_id.0),
                        )
                    ))
                } else {
                    (::topcoat::view::Unescaped::new_unchecked(CATALOG.category_nav_html.as_str()))
                }
                <details class="tc-jobs" name="tc-catalog"><summary>"Job gear"</summary>
                    <div class="tc-job-roles">
                        for (role, jobs) in [
                            ("Tank", &["PLD","WAR","DRK","GNB"][..]),
                            ("Healer", &["WHM","SCH","AST","SGE"][..]),
                            ("Melee", &["MNK","DRG","NIN","SAM","RPR","VPR"][..]),
                            ("Ranged", &["BRD","MCH","DNC"][..]),
                            ("Caster", &["BLM","SMN","RDM","PCT","BLU"][..]),
                            ("Crafter", &["CRP","BSM","ARM","GSM","LTW","WVR","ALC","CUL"][..]),
                            ("Gatherer", &["MIN","BTN","FSH"][..]),
                        ] {
                            <div class="tc-job-group">
                                <span class="tc-job-role">(role)</span>
                                <div class="tc-links">
                                    for &job in jobs {
                                        <a (crate::topcoat::intent(cx, format!("/items/jobset/{job}?world={market}")))>(job)</a>
                                    }
                                </div>
                            </div>
                        }
                    </div>
                </details>
            </nav>
    }.single().await.ok()?.render(cx);
    let mut page = site.page(
        format!("{heading} · Items Explorer"),
        "Search marketable FFXIV items by name, level, quality, price and vendor availability."
            .into(),
        content,
    );
    page.styles = if market_fields {
        &["grid", "fields", "explorer"]
    } else {
        &["grid", "explorer"]
    };
    let report = results::Report {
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
        sort,
        dir,
    };
    let state = site.state.clone();
    let api = site.api.clone();
    page.section_id = Some("tc-explorer");
    page.deferred=Some(async move {
        report.render(&state,&api).await.unwrap_or_else(|| "<p class=\"tc-note\" role=\"status\">Could not load market results. Retry or open Classic view.</p>".to_string())
    }.boxed().shared());
    Some(page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_catalog_is_ordered_once_and_category_counts_agree() {
        let all = &CATALOG.groups[&None];
        assert!(!all.by_level.is_empty());
        for (key, group) in &CATALOG.groups {
            assert_eq!(group.by_id.len(), group.categories.values().sum::<usize>());
            assert!(
                group
                    .by_id
                    .windows(2)
                    .all(|p| CATALOG.items[p[0]].item.key_id.0 < CATALOG.items[p[1]].item.key_id.0)
            );
            assert!(group.by_level.windows(2).all(
                |p| CATALOG.items[p[0]].item.level_item >= CATALOG.items[p[1]].item.level_item
            ));
            if let Some(category) = key {
                assert!(
                    group
                        .by_id
                        .iter()
                        .all(|&i| CATALOG.items[i].item.item_search_category == *category)
                );
            }
        }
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
    fn sorting_preserves_market_and_filters_but_resets_page() {
        let q = Query::parse(
            &"/items?world=Jenova&q=silver+ore&page=4&sort=price&dir=asc"
                .parse()
                .unwrap(),
        );
        let url = sort_url(&q, "price", "price", "asc");
        assert_eq!(url, "?q=silver+ore&world=Jenova&sort=price&dir=desc");
    }
}
