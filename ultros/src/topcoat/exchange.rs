//! Server-side currency planner. Classic links, typed filters and market
//! history use the same primitives as the explorer and other reports.
use super::*;
use fields::{Column, Filters, Spec};
use std::sync::LazyLock;
use ultros_grid_core::{
    metrics::{MetricFilter, MetricFilters, ValueKind},
    units::Unit,
};
use xiv_gen::ItemId;

mod quotes;
mod results;
use quotes::{CURRENCIES, OFFERS};

const NATIVE: [Column; 9] = [
    ("cost", "Per trade"),
    ("number_received", "Receive"),
    ("price_per_item", "Unit gil"),
    ("total_profit", "Gross gil"),
    ("hours_between_sales", "Hours per sale"),
    ("shops", "Shops"),
    ("leftover", "Unspent"),
    ("trades", "Trades"),
    ("rate", "Gil per token"),
];
const DEFAULTS: [&str; 5] = [
    "cost",
    "number_received",
    "price_per_item",
    "total_profit",
    "hours_between_sales",
];
const RANGES: [(&str, &str, &str); 4] = [
    ("price_per_item", "price_per_item_min", "price_per_item_max"),
    (
        "number_received",
        "number_received_min",
        "number_received_max",
    ),
    ("total_profit", "total_profit_min", "total_profit_max"),
    (
        "hours_between_sales",
        "hours_between_sales_min",
        "hours_between_sales_max",
    ),
];
static OPTIONS: LazyLock<Vec<Column>> =
    LazyLock::new(|| NATIVE.into_iter().chain(report::columns()).collect());
static SPECS: LazyLock<Vec<Spec>> = LazyLock::new(|| {
    std::iter::once(("item", "Reward"))
        .chain(OPTIONS.iter().copied())
        .filter(|(key, _)| !traces::is_chart(key))
        .map(|(key, label)| {
            let column = ultros_app::market_report::field(key);
            Spec {
                key,
                label,
                kind: if matches!(key, "item" | "shops") || column.is_some_and(|c| c.is_text()) {
                    ValueKind::Text
                } else {
                    ValueKind::Number
                },
                unit: match key {
                    "total_profit" | "price_per_item" | "rate" => Unit::Gil,
                    "hours_between_sales" => Unit::Hours,
                    _ => column.map_or(Unit::Plain, |c| c.unit()),
                },
            }
        })
        .collect()
});

pub(super) async fn landing(site: &Site<'_>) -> Option<Page> {
    let q = &site.query;
    let data = xiv_gen_db::data();
    let term = q.get("currency").trim().to_lowercase();
    let mut filtered = CURRENCIES
        .iter()
        .filter_map(|id| data.items.get(id))
        .filter(|i| {
            i.name.to_lowercase().contains(&term)
                || item_category_name(i).is_some_and(|v| v.to_lowercase().contains(&term))
        })
        .collect::<Vec<_>>();
    filtered.sort_by_key(|i| (&i.name, i.key_id.0));
    let content = markup! {cx;
        <section id="tc-currencies">
            <div class="tc-title">
                <div><small>"Resale tools"</small><h1>"Currency exchange"</h1></div>
                <div class="tc-links"></div>
            </div>
            <form class="tc-controls" method="get" data-tc-browse="true">
                <label>"Currency or type"<input type="search" name="currency" value=(q.get("currency")) placeholder="Wolf Mark, Scrip…"></label><button>"Filter"</button>
                if !term.is_empty(){<a (crate::topcoat::intent(cx, "/currency-exchange"))>"Clear"</a>}
                <span class="tc-dim">(filtered.len())(if filtered.len()==1{" currency"}else{" currencies"})</span>
            </form>
            if filtered.is_empty(){<p class="tc-note">"No matching currencies."</p>}
            else{
                <p class="tc-dim">"Choose a currency to compare marketable rewards, shop locations and resale value."</p>
                <div class="tc-currency-index">
                for item in filtered {
                    <a (crate::topcoat::intent(cx, format!("/currency-exchange/{}",item.key_id.0)))>
                        <img loading="lazy" alt="" width="32" height="32" src=(icon(item.key_id.0))>
                        <span>(&item.name)<small>(item_category_name(item).unwrap_or("Currency"))</small></span>
                    </a>
                }
                </div>
            }
        </section>
    };
    let mut page = site.page(
        "Currency exchange".into(),
        "Choose a currency and compare resale values for FFXIV rewards.".into(),
        content,
    );
    page.placement = Placement::Exchange;
    page.styles = &["exchange"];
    Some(page)
}

fn filters(original: &Query) -> Option<Filters> {
    let mut q = original.clone();
    if RANGES
        .iter()
        .any(|&(_, min, max)| !q.get(min).is_empty() || !q.get(max).is_empty())
    {
        let mut rules: MetricFilters = match q.get("gf") {
            "" => MetricFilters::new(),
            v if v.len() <= 16_384 => serde_json::from_str(v).ok()?,
            _ => return None,
        };
        for (key, min, max) in RANGES {
            let read = |field| -> Option<Option<String>> {
                match q.get(field) {
                    "" => Some(None),
                    value => Some(Some(value.parse::<i32>().ok()?.to_string())),
                }
            };
            let (lower, upper) = (read(min)?, read(max)?);
            if lower.is_some() || upper.is_some() {
                rules
                    .entry(key.to_string())
                    .or_insert_with(|| MetricFilter::range(lower, upper));
            }
            q.0.remove(min);
            q.0.remove(max);
        }
        q.0.insert("gf".to_string(), serde_json::to_string(&rules).ok()?);
    }
    Filters::read(&q, &SPECS, &[])
}

fn sorting(q: &Query) -> Option<(&'static str, bool)> {
    let id = match q.get("sort") {
        "profit" | "" => "total_profit",
        "price" => "price_per_item",
        "hours" => "hours_between_sales",
        "qty" => "number_received",
        other => other.strip_prefix("grid:").unwrap_or(other),
    };
    let key = SPECS.iter().find(|s| s.key == id)?.key;
    Some((
        key,
        match q.get("dir") {
            "" => matches!(key, "hours_between_sales" | "item" | "shops"),
            "asc" => true,
            "desc" => false,
            _ => return None,
        },
    ))
}

fn sort_link(q: &Query, current: &str, asc: bool, key: &str) -> String {
    let sort = match key {
        "total_profit" => "profit".to_owned(),
        "price_per_item" => "price".to_owned(),
        "hours_between_sales" => "hours".to_owned(),
        "number_received" => "qty".to_owned(),
        other => format!("grid:{other}"),
    };
    let up = if current == key {
        !asc
    } else {
        matches!(key, "item" | "shops" | "hours_between_sales" | "cost")
    };
    q.url(&[
        ("page", ""),
        ("sort", &sort),
        ("dir", if up { "asc" } else { "desc" }),
    ])
}

pub(super) fn is_currency(id: i32) -> bool {
    CURRENCIES.binary_search_by_key(&id, |c| c.0).is_ok()
}

fn grid_settings(original: &Query) -> Option<fields::GridSettings> {
    if !original.supports(&[
        "world",
        "currency_amount",
        "page",
        "show",
        "sort",
        "dir",
        "metrics",
        "cols",
        "show-cols",
        "hide-cols",
        "col-order",
        "col-widths",
        "layout",
        "l",
        "v",
        "window",
        "field",
        "gf",
        "op",
        "bound",
        "upper",
        "price_per_item_min",
        "price_per_item_max",
        "hours_between_sales_min",
        "hours_between_sales_max",
        "total_profit_min",
        "total_profit_max",
        "number_received_min",
        "number_received_max",
    ]) || !matches!(original.get("v"), "" | "1")
        || !matches!(original.get("show"), "" | "all" | "affordable")
    {
        return None;
    }
    let days = match original.get("window") {
        "" | "7" => 7,
        "1" => 1,
        "30" => 30,
        "90" => 90,
        _ => return None,
    };
    let filters = filters(original)?;
    let q = &filters.query;
    let columns = fields::columns(
        q,
        &OPTIONS,
        &DEFAULTS,
        &["number_received", "total_profit"],
        |_| false,
    )?;
    Some(fields::GridSettings {
        filters,
        days,
        columns,
    })
}

pub(super) fn accepts_default(q: &Query) -> bool {
    grid_settings(q)
        .is_some_and(|v| v.filters.problem.is_none() && sorting(&v.filters.query).is_some())
}

pub(super) async fn render(site: &Site<'_>, id: &str) -> Option<Page> {
    let item_id = ItemId(id.parse().ok()?);
    let item = xiv_gen_db::data().items.get(&item_id)?;
    if !is_currency(item_id.0) {
        return None;
    }
    let original = &site.query;
    let fields::GridSettings {
        filters,
        days,
        mut columns,
    } = grid_settings(original)?;
    let chips = filters.chips(&SPECS);
    let q = &filters.query;
    let applied = &filters.raw;
    let name = if q.get("world").is_empty() {
        site.home.unwrap_or_default()
    } else {
        q.get("world")
    };
    let world = site
        .worlds()
        .find(|w| w.eq_ignore_ascii_case(name))
        .or_else(|| {
            site.home
                .and_then(|home| site.worlds().find(|w| *w == home))
        })
        .unwrap_or_default();
    let amount = match q.get("currency_amount") {
        "" => (item.stack_size as i32).max(1),
        value => value.parse::<i32>().ok()?.max(1),
    };
    let widths = fields::layout(q, &mut columns);
    let form_widths = column_controls::packed_widths(&widths);
    let options = columns
        .iter()
        .map(|&(key, label)| (key, label, true))
        .chain(
            OPTIONS
                .iter()
                .filter(|c| !columns.contains(c))
                .map(|&(key, label)| (key, label, false)),
        )
        .collect::<Vec<_>>();
    let (sort, asc) = sorting(q)?;
    let title = format!("Exchange {}", item.name);
    let heading = &title;
    let total = OFFERS.get(&item_id.0).map_or(0, Vec::len);
    let modes = [
        ("", "Recent sales"),
        ("affordable", "Within budget"),
        ("all", "All offers"),
    ];
    let clear = q.url(&[("gf", ""), ("page", "1")]);
    use ::topcoat::{
        context::Cx,
        view::{ViewExt, view},
    };
    let cx = &Cx::new();
    let content=view!{
        <div class="tc-title">
            <div class="tc-exchange-heading">
                <img alt="" width="44" height="44" src=(icon(item_id.0))>
                <div><a (crate::topcoat::intent(cx, "/currency-exchange"))>"← All currencies"</a><h1>(heading)</h1></div>
            </div>
            <div class="tc-links">
                table_tools()
                <button type="button" class="tc-view-button tc-saved-views" aria-haspopup="dialog" hidden="hidden">"Saved views"</button>
            </div>
        </div>
        column_picker(query:q,world:world,options:options,widths:&form_widths)
        <form class="tc-controls" id="tc-exchange-calculate" method="get" data-tc-browse="true">
            for (key,value) in &q.0 {
                if !matches!(key.as_str(),"page"|"world"|"show"|"currency_amount"|"full"){
                    <input type="hidden" name=(key) value=(value)>
                }
            }
            <label>"World"<select name="world" data-place="true" required="required">
                if world.is_empty(){ <option value="">"Choose a world"</option> }
                world_options(site:site,selected:world)
            </select></label>
            <label>"Amount"<input type="number" inputmode="numeric" name="currency_amount" value=(amount) min="1" max="2147483647" required="required"></label>
            <label>"Show"<select name="show">
                for (key,label) in modes {<option value=(key) selected=(key==q.get("show"))>(label)</option>}
            </select></label>
            <button type="submit">"Calculate"</button>
        </form>
        if !chips.is_empty(){
            <nav class="tc-links tc-rule-chips" aria-label="Exchange filters">
                for (caption,target) in &chips{
                    <a (crate::topcoat::intent(cx, target)) class="tc-view-button" aria-label=(format!("Remove {caption}"))>(caption)" ×"</a>
                }
                if chips.len()>1 { <a (crate::topcoat::intent(cx, clear))>"Clear all"</a> }
            </nav>
        }
        <details id="tc-column-filters" open=(filters.problem.is_some())>
            <summary>"Filter by column · "(days)"d history"</summary>
            rule_form(q:q,rules:applied,original:original,specs:&SPECS,days:Some(days),invalid:filters.problem.is_some())
            if let Some(message)=filters.problem{<p role="alert" class="tc-note">(message)</p>}
            <p>"Try 5k gil or 2h. History affects market columns. The resale estimate always uses recent sales."</p>
        </details>
        <details class="tc-exchange-notes">
            <summary>"How gross gil is calculated"</summary>
            <p>"We count whole trades and multiply the reward quantity by the lower of the last NQ sale or one gil below the cheapest NQ listing. Without a listing, we use the last NQ sale. The latest sale must be within 60 days."</p>
            <p>"Gross gil is before tax and extra costs. Additional rewards are shown separately and add nothing to gross gil. Within budget checks only the selected currency. Hours per sale uses the recent NQ sale sample."</p>
        </details>
        if world.is_empty(){<p class="tc-note">"Choose a world to compare "(total)" exchange offers."</p>}
    }.single().await.ok()?.render(cx);
    let mut page = site.page(
        title,
        "Compare tradable rewards, shop costs, sales cadence and resale estimates.".into(),
        content,
    );
    page.styles = &["grid", "fields", "explorer", "exchange"];
    page.section_id = Some("tc-exchange");
    page.placement = Placement::Exchange;
    if !world.is_empty() {
        let state = site.state.clone();
        let api = site.api.clone();
        let report = results::Report {
            currency: item_id.0,
            amount,
            world: world.to_string(),
            rules: filters.resolved(),
            q: filters.query,
            days,
            columns,
            widths,
            sort,
            asc,
        };
        page.deferred=Some(async move {
            report.render(&state,&api).await.unwrap_or_else(||"<p role=\"status\" class=\"tc-note\">Current exchange prices are unavailable. Retry or change worlds.</p>".to_owned())
        }.boxed().shared());
    }
    Some(page)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_ranges_are_inclusive_and_keep_the_correct_sort_default() {
        let q = Query::parse(
            &"/currency-exchange/25?price_per_item_min=22&price_per_item_max=100&sort=hours"
                .parse()
                .unwrap(),
        );
        let parsed = filters(&q).unwrap();
        assert_eq!(parsed.raw["price_per_item"].value, "22,100");
        assert!(parsed.query.get("price_per_item_min").is_empty());
        assert_eq!(sorting(&parsed.query), Some(("hours_between_sales", true)));
        let link = sort_link(
            &parsed.query,
            "hours_between_sales",
            true,
            "hours_between_sales",
        );
        assert!(link.contains("sort=hours") && link.contains("dir=desc") && link.contains("gf="));
    }
}
