//! Server-side currency planner. Classic links, typed filters and market
//! history use the same primitives as the explorer and other reports.
use super::*;
use fields::{Column, Filters, Spec};
use std::sync::OnceLock;
use ultros_app::i18n::{Locale, td_string};
use ultros_grid_core::{
    metrics::{MetricFilter, MetricFilters, ValueKind},
    units::Unit,
};
use xiv_gen::ItemId;

mod quotes;
mod results;
use quotes::{CURRENCIES, offers_for};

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
const CLASSIC_REQUIRED: [&str; 2] = ["number_received", "total_profit"];

fn classic_visible(key: &str) -> bool {
    DEFAULTS.contains(&key) || key == "shops"
}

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

fn native_columns(locale: Locale) -> [Column; 9] {
    if locale == Locale::en {
        NATIVE
    } else {
        [
            ("cost", td_string!(locale, currency_exchange_table_cost)),
            (
                "number_received",
                td_string!(locale, currency_exchange_table_qty_recv),
            ),
            (
                "price_per_item",
                td_string!(locale, currency_exchange_table_price_per_item),
            ),
            (
                "total_profit",
                td_string!(locale, currency_exchange_table_profit),
            ),
            (
                "hours_between_sales",
                td_string!(locale, currency_exchange_table_hours_per_sale),
            ),
            ("shops", td_string!(locale, currency_exchange_table_shops)),
            ("leftover", td_string!(locale, list_view_remaining)),
            ("trades", td_string!(locale, gil_cat_trade)),
            ("rate", td_string!(locale, calculation_price_per_item)),
        ]
    }
}

fn options_for(locale: Locale) -> &'static [Column] {
    static OPTIONS: [OnceLock<Vec<Column>>; 7] = [
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
    ];
    OPTIONS[i18n::locale_index(locale)].get_or_init(|| {
        native_columns(locale)
            .into_iter()
            .chain(report::columns_in(locale))
            .collect()
    })
}

fn specs_for(locale: Locale) -> &'static [Spec] {
    static SPECS: [OnceLock<Vec<Spec>>; 7] = [
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
    ];
    SPECS[i18n::locale_index(locale)].get_or_init(|| {
        let reward_label = if locale == Locale::en {
            "Reward"
        } else {
            td_string!(locale, currency_exchange_table_item)
        };
        std::iter::once(("item", reward_label))
            .chain(options_for(locale).iter().copied())
            .filter(|(key, _)| !traces::is_chart(key))
            .map(|(key, label)| {
                let column = ultros_app::market_report::field(key);
                Spec {
                    key,
                    label,
                    kind: if matches!(key, "item" | "shops") || column.is_some_and(|c| c.is_text())
                    {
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
    })
}

pub(super) async fn landing(site: &Site<'_>) -> Option<Page> {
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let q = &site.query;
    if !matches!(q.get("v"), "" | "1") {
        return None;
    }
    let data = site.data;
    let english = xiv_gen_db::data();
    let default_cat = if is_en {
        "Currency"
    } else {
        td_string!(locale, search_type_currency)
    };
    let term = q.get("currency").trim().to_lowercase();
    let mut filtered = CURRENCIES
        .iter()
        .filter_map(|id| {
            let item = data.items.get(id).or_else(|| english.items.get(id))?;
            let name = site.item_name(id.0);
            let category = site.item_category_name(item).unwrap_or(default_cat);
            let en_item = english.items.get(id);
            let en_name = en_item.map(|i| i.name.as_str()).unwrap_or("");
            let en_cat = en_item
                .and_then(|i| i18n::item_category_name_in(english, i))
                .unwrap_or("");
            let matches = term.is_empty()
                || name.to_lowercase().contains(&term)
                || category.to_lowercase().contains(&term)
                || en_name.to_lowercase().contains(&term)
                || en_cat.to_lowercase().contains(&term);
            matches.then_some((id.0, name, category))
        })
        .collect::<Vec<_>>();
    filtered.sort_by_key(|&(id, name, _)| (name, id));
    let heading = if is_en {
        "Currency exchange"
    } else {
        td_string!(locale, currency_exchange_title)
    };
    let deck = if is_en {
        "Choose a currency to compare marketable rewards, shop locations and resale value."
    } else {
        td_string!(locale, currency_exchange_tool_summary)
    };
    let search_label = if is_en {
        "Currency or type"
    } else {
        td_string!(locale, search_type_currency)
    };
    let search_placeholder = if is_en {
        "Wolf Mark, Scrip…"
    } else {
        td_string!(locale, currency_exchange_search_placeholder)
    };
    let filter_btn = if is_en {
        "Filter"
    } else {
        td_string!(locale, analyzer_add_filter)
    };
    let clear_label = if is_en {
        "Clear"
    } else {
        td_string!(locale, list_view_clear_world_exclusions)
    };
    let count_text = if is_en {
        format!(
            "{}{}",
            filtered.len(),
            if filtered.len() == 1 {
                " currency"
            } else {
                " currencies"
            }
        )
    } else {
        format!(
            "{} · {}",
            td_string!(locale, search_category_currencies),
            site.gil(filtered.len() as u64)
        )
    };
    let empty_text = if is_en {
        "No matching currencies."
    } else {
        td_string!(locale, currency_exchange_no_currencies_found)
    };
    let content = markup! {cx;
        <section id="tc-currencies">
            <div class="tc-title">
                <div><h1>(heading)</h1><p class="tc-deck">(deck)</p></div>
                <div class="tc-links"></div>
            </div>
            <form class="tc-controls" method="get" data-tc-browse="true">
                (q.lang_field())
                <label>(search_label)<input type="search" name="currency" value=(q.get("currency")) placeholder=(search_placeholder)></label><button>(filter_btn)</button>
                if !term.is_empty(){<a (crate::topcoat::intent(cx, q.nav("/currency-exchange")))>(clear_label)</a>}
                <span class="tc-dim">(count_text)</span>
            </form>
            if filtered.is_empty(){<p class="tc-note">(empty_text)</p>}
            else{
                <div class="tc-currency-index">
                for (id, name, category) in filtered {
                    <a (crate::topcoat::intent(cx, q.nav(format!("/currency-exchange/{id}"))))>
                        <img loading="lazy" alt="" width="32" height="32" src=(icon(id))>
                        <span>(name)<small>(category)</small></span>
                    </a>
                }
                </div>
            }
        </section>
    };
    let page_title = if is_en {
        "Currency exchange".to_owned()
    } else {
        td_string!(locale, currency_exchange_title).to_owned()
    };
    let page_desc = if is_en {
        "Choose a currency and compare resale values for FFXIV rewards.".to_owned()
    } else {
        td_string!(locale, currency_exchange_meta_desc_default).to_owned()
    };
    let mut page = site.page(page_title, page_desc, content);
    page.placement = Placement::Exchange;
    page.styles = &["exchange"];
    Some(page)
}

fn filters_in(locale: Locale, original: &Query) -> Option<Filters> {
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
            // Classic reads each integer alias independently. An explicit
            // grid rule wins even if an obsolete bound is malformed.
            if !rules.contains_key(key) {
                let read = |field| q.get(field).parse::<i32>().ok().map(|v| v.to_string());
                let (lower, upper) = (read(min), read(max));
                if lower.is_some() || upper.is_some() {
                    rules.insert(key.to_owned(), MetricFilter::range(lower, upper));
                }
            }
            q.0.remove(min);
            q.0.remove(max);
        }
        q.0.insert("gf".to_string(), serde_json::to_string(&rules).ok()?);
    }
    Filters::read_in(locale, &q, specs_for(locale), &[])
}

#[cfg(test)]
fn filters(original: &Query) -> Option<Filters> {
    filters_in(Locale::en, original)
}

fn sorting(q: &Query) -> Option<(&'static str, bool)> {
    let id = match q.get("sort") {
        "profit" | "" => "total_profit",
        "price" => "price_per_item",
        "hours" => "hours_between_sales",
        "qty" => "number_received",
        other => other.strip_prefix("grid:").unwrap_or(other),
    };
    let key = specs_for(Locale::en).iter().find(|s| s.key == id)?.key;
    Some((
        key,
        match q.get("dir") {
            // Classic's grid sorts default to descending, including grid:hours_between_sales.
            "" => matches!(
                q.get("sort"),
                "hours" | "hours_between_sales" | "item" | "shops" | "cost"
            ),
            "asc" => true,
            "desc" => false,
            _ => return None,
        },
    ))
}

fn sort_token(key: &str) -> String {
    match key {
        "total_profit" => "profit".to_owned(),
        "price_per_item" => "price".to_owned(),
        "hours_between_sales" => "hours".to_owned(),
        "number_received" => "qty".to_owned(),
        other => format!("grid:{other}"),
    }
}

fn sort_link(q: &Query, current: &str, asc: bool, key: &str) -> String {
    let sort = sort_token(key);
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

fn classic_href(
    q: &Query,
    columns: &[Column],
    widths: &BTreeMap<String, f64>,
    sort: &str,
    asc: bool,
) -> String {
    let mut classic = q.clone();
    if !q.get("metrics").is_empty() {
        // Use the resolved order, including the optional balance columns.
        let keys = columns.iter().map(|c| c.0).collect::<Vec<_>>();
        classic.0.remove("metrics");
        if CLASSIC_REQUIRED.iter().all(|key| keys.contains(key)) {
            classic.0.insert("cols".into(), keys.join(","));
        } else {
            // Legacy cols always includes quantity and profit. Express an
            // intentional omission with the grid's explicit hide list.
            let (show, hide) = ultros_grid_core::columns::column_departures(
                options_for(Locale::en)
                    .iter()
                    .map(|&(key, _)| (key, classic_visible(key), keys.contains(&key))),
            );
            if let Some(show) = show {
                classic.0.insert("show-cols".into(), show);
            }
            if let Some(hide) = hide {
                classic.0.insert("hide-cols".into(), hide);
            }
        }
        let order = std::iter::once("item").chain(keys).collect::<Vec<_>>();
        classic.0.insert("col-order".into(), order.join("."));
        classic.0.remove("layout");
        classic.0.remove("l");
        classic.0.remove("col-widths");
        if !widths.is_empty() {
            classic
                .0
                .insert("col-widths".into(), column_controls::packed_widths(widths));
        }
    }
    if !q.get("sort").is_empty() {
        if !q.get("sort").starts_with("grid:") {
            classic.0.insert("sort".into(), sort_token(sort));
        }
        classic
            .0
            .insert("dir".into(), if asc { "asc" } else { "desc" }.into());
    }
    classic.url(&[("full", "1")])
}

pub(super) fn is_currency(id: i32) -> bool {
    CURRENCIES.binary_search_by_key(&id, |c| c.0).is_ok()
}

fn grid_settings_in(locale: Locale, original: &Query) -> Option<fields::GridSettings> {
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
        || (!original.get("currency_amount").is_empty()
            && original.get("currency_amount").parse::<i32>().is_err())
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
    let filters = filters_in(locale, original)?;
    let q = &filters.query;
    let fixed: &[&str] = if q.0.contains_key("cols") {
        &CLASSIC_REQUIRED
    } else {
        &[]
    };
    let columns = fields::columns(q, options_for(locale), &DEFAULTS, fixed, classic_visible)?;
    Some(fields::GridSettings {
        filters,
        days,
        columns,
    })
}

pub(super) fn accepts_default(q: &Query) -> bool {
    // A malformed shortcut can be ignored on an explicit URL, but never
    // restore a saved default with a broader result set than intended.
    if RANGES
        .iter()
        .flat_map(|&(_, min, max)| [min, max])
        .any(|key| !q.get(key).is_empty() && q.get(key).parse::<i32>().is_err())
    {
        return false;
    }
    grid_settings_in(Locale::en, q)
        .is_some_and(|v| v.filters.problem.is_none() && sorting(&v.filters.query).is_some())
}

pub(super) async fn render(site: &Site<'_>, id: &str) -> Option<Page> {
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let item_id = ItemId(id.parse().ok()?);
    let item = site
        .data
        .items
        .get(&item_id)
        .or_else(|| xiv_gen_db::data().items.get(&item_id))?;
    if !is_currency(item_id.0) {
        return None;
    }
    let currency_name = site.item_name(item_id.0);
    let original = &site.query;
    let fields::GridSettings {
        filters,
        days,
        mut columns,
    } = grid_settings_in(locale, original)?;
    let specs = specs_for(locale);
    let chips = filters.chips_in(locale, specs);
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
        "" => i32::try_from(item.stack_size).ok()?,
        value => value.parse::<i32>().ok()?.max(0),
    };
    let widths = fields::layout(q, &mut columns);
    let form_widths = column_controls::packed_widths(&widths);
    let options = columns
        .iter()
        .map(|&(key, label)| (key, label, true))
        .chain(
            options_for(locale)
                .iter()
                .filter(|c| !columns.iter().any(|(k, _)| *k == c.0))
                .map(|&(key, label)| (key, label, false)),
        )
        .collect::<Vec<_>>();
    let (sort, asc) = sorting(q)?;
    let title = if is_en {
        format!("Exchange {currency_name}")
    } else {
        td_string!(locale, currency_exchange_meta_title).replace("%item%", currency_name)
    };
    let heading = &title;
    let total = offers_for(locale).get(&item_id.0).map_or(0, Vec::len);
    let modes = if is_en {
        [
            ("", "Recent sales"),
            ("affordable", "Within budget"),
            ("all", "All offers"),
        ]
    } else {
        [
            ("", td_string!(locale, sale_history)),
            ("affordable", td_string!(locale, analyzer_maximum_budget)),
            ("all", td_string!(locale, currency_exchange_full_results)),
        ]
    };
    let clear = q.url(&[("gf", ""), ("page", "1")]);
    let all_currencies_back = if is_en {
        "← All currencies".to_owned()
    } else {
        format!("← {}", td_string!(locale, search_category_currencies))
    };
    let saved_views_label = if is_en {
        "Saved views"
    } else {
        td_string!(locale, analyzer_saved_views)
    };
    let world_label = td_string!(locale, world);
    let choose_world_label = td_string!(locale, a11y_choose_world);
    let amount_label = if is_en {
        "Amount"
    } else {
        td_string!(locale, list_view_quantity)
    };
    let show_label = if is_en {
        "Show"
    } else {
        td_string!(locale, options)
    };
    let calculate_label = if is_en {
        "Calculate"
    } else {
        td_string!(locale, grid_filter_apply)
    };
    let filters_aria = if is_en {
        "Exchange filters"
    } else {
        td_string!(locale, vendor_resale_filters)
    };
    let clear_all_label = td_string!(locale, currency_exchange_clear_all);
    let column_filters_summary = if is_en {
        format!("Filter by column · {days}d history")
    } else {
        format!(
            "{} · {}",
            td_string!(locale, vendor_resale_filters),
            td_string!(locale, market_window_days, days = days)
        )
    };
    let notes_summary = if is_en {
        "How gross gil is calculated"
    } else {
        td_string!(locale, tool_help_about_tool)
    };
    use ::topcoat::{
        context::Cx,
        view::{ViewExt, view},
    };
    use column_controls::{column_picker_in, table_tools_in};
    use fields::rule_form_in;
    let cx = &Cx::new();
    let content=view!{
        <div class="tc-title">
            <div class="tc-exchange-heading">
                <img alt="" width="44" height="44" src=(icon(item_id.0))>
                <div><a (crate::topcoat::intent(cx, q.nav("/currency-exchange")))>(all_currencies_back)</a><h1>(heading)</h1></div>
            </div>
            <div class="tc-links">
                table_tools_in(locale: locale)
                <button type="button" class="tc-view-button tc-saved-views" aria-haspopup="dialog" hidden="hidden">(saved_views_label)</button>
            </div>
        </div>
        column_picker_in(locale: locale, query:q,world:world,options:options,widths:&form_widths)
        <form class="tc-controls" id="tc-exchange-calculate" method="get" data-tc-browse="true">
            for (key,value) in &q.0 {
                if !matches!(key.as_str(),"page"|"world"|"show"|"currency_amount"|"full"){
                    <input type="hidden" name=(key) value=(value)>
                }
            }
            <label>(world_label)<select name="world" data-place="true" required="required">
                if world.is_empty(){ <option value="">(choose_world_label)</option> }
                world_options(site:site,selected:world)
            </select></label>
            <label>(amount_label)<input type="number" inputmode="numeric" name="currency_amount" value=(amount) min="0" max="2147483647" required="required"></label>
            <label>(show_label)<select name="show">
                for (key,label) in modes {<option value=(key) selected=(key==q.get("show"))>(label)</option>}
            </select></label>
            <button type="submit">(calculate_label)</button>
        </form>
        if !chips.is_empty(){
            <nav class="tc-links tc-rule-chips" aria-label=(filters_aria)>
                for (caption,target) in &chips{
                    let remove_aria = if is_en {
                        format!("Remove {caption}")
                    } else {
                        format!("{}: {caption}", td_string!(locale, aria_remove_filter))
                    };
                    <a (crate::topcoat::intent(cx, target)) class="tc-view-button" aria-label=(remove_aria)>(caption)" ×"</a>
                }
                if chips.len()>1 { <a (crate::topcoat::intent(cx, clear))>(clear_all_label)</a> }
            </nav>
        }
        <details id="tc-column-filters" open=(filters.problem.is_some())>
            <summary>(column_filters_summary)</summary>
            rule_form_in(locale: locale, q:q,rules:applied,original:original,specs:specs,days:Some(days),invalid:filters.problem.is_some())
            if let Some(message)=filters.problem{<p role="alert" class="tc-note">(message)</p>}
            if is_en {
                <p>"Try 5k gil or 2h. History affects market columns. The resale estimate always uses recent sales."</p>
            } else {
                <p>(td_string!(locale, currency_exchange_tool_help))</p>
            }
        </details>
        <details class="tc-exchange-notes">
            <summary>(notes_summary)</summary>
            if is_en {
                <p>"We count whole trades and multiply the reward quantity by the lower of the last NQ sale or one gil below the cheapest NQ listing. Without a listing, we use the last NQ sale. The latest sale must be within 60 days."</p>
                <p>"Gross gil is before tax and extra costs. Additional rewards are shown separately and add nothing to gross gil. Within budget checks only the selected currency. Hours per sale uses the recent NQ sale sample."</p>
            } else {
                <p>(td_string!(locale, currency_exchange_tool_context))</p>
                <p>(td_string!(locale, currency_exchange_tool_help))</p>
            }
        </details>
        if world.is_empty(){
            if is_en {
                <p class="tc-note">"Choose a world to compare "(total)" exchange offers."</p>
            } else {
                <p class="tc-note">(td_string!(locale, analyzer_columns_exchange_choose_world))</p>
            }
        }
    }.single().await.ok()?.render(cx);
    let page_desc = if is_en {
        "Compare tradable rewards, shop costs, sales cadence and resale estimates.".to_owned()
    } else {
        td_string!(locale, currency_exchange_meta_desc).replace("%item%", currency_name)
    };
    let mut page = site.page(title, page_desc, content);
    page.classic_href = classic_href(q, &columns, &widths, sort, asc);
    page.styles = &["grid", "fields", "explorer", "exchange"];
    page.section_id = Some("tc-exchange");
    page.placement = Placement::Exchange;
    if !world.is_empty() {
        let state = site.state.clone();
        let api = site.api.clone();
        let live = grid::Live::new(site);
        let shown = columns.clone();
        let report = results::Report {
            live: live.clone(),
            locale,
            data: site.data,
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
        let fallback_error = if is_en {
            "<p role=\"status\" class=\"tc-note\">Current exchange prices are unavailable. Retry or change worlds.</p>".to_owned()
        } else {
            let mut html = String::from("<p role=\"status\" class=\"tc-note\">");
            discovery::write_escaped_html(
                &mut html,
                td_string!(locale, currency_exchange_error_loading),
            );
            html.push_str("</p>");
            html
        };
        page.deferred = Some(grid::stream(live, shown, async move {
            report.render(&state, &api).await.unwrap_or(fallback_error)
        }));
    }
    Some(page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classic_column_changes_start_from_all_visible_native_columns() {
        let columns = |params: &str| {
            let q = Query::parse(&format!("/currency-exchange/25?{params}").parse().unwrap());
            grid_settings_in(Locale::en, &q)
                .unwrap()
                .columns
                .into_iter()
                .map(|c| c.0)
                .collect::<Vec<_>>()
        };
        assert_eq!(columns("hide-cols=shops"), DEFAULTS);
        assert_eq!(
            columns("show-cols=market-listing&hide-cols=cost"),
            [
                "number_received",
                "price_per_item",
                "total_profit",
                "hours_between_sales",
                "shops",
                "market-listing"
            ]
        );
        assert_eq!(
            columns("cols=shops"),
            ["number_received", "total_profit", "shops"]
        );
    }

    #[test]
    fn classic_switch_uses_resolved_filters_columns_and_sort() {
        let link = |params: &str| {
            let q = Query::parse(&format!("/currency-exchange/25?{params}").parse().unwrap());
            let mut grid = grid_settings_in(Locale::en, &q).unwrap();
            let q = &grid.filters.query;
            let widths = fields::layout(q, &mut grid.columns);
            let (sort, asc) = sorting(q).unwrap();
            let href = classic_href(q, &grid.columns, &widths, sort, asc);
            Query::parse(&format!("/currency-exchange/25{href}").parse().unwrap())
        };
        let classic = link(concat!(
            "world=Jenova&currency_amount=0&metrics=market-listing,trades,cost",
            "&col-widths=cost.180.trades.90&sort=cost&dir=asc&field=cost&op=range&bound=5"
        ));
        assert_eq!(classic.get("full"), "1");
        assert_eq!(classic.get("world"), "Jenova");
        assert_eq!(classic.get("currency_amount"), "0");
        assert_eq!(classic.get("show-cols"), "trades.market-listing");
        assert_eq!(classic.get("col-order"), "item.market-listing.trades.cost");
        assert_eq!(classic.get("col-widths"), "cost.180.trades.90");
        assert_eq!(classic.get("sort"), "grid:cost");
        assert_eq!(classic.get("dir"), "asc");
        assert_eq!(filters(&classic).unwrap().raw["cost"].value, "5,");
        assert!(!classic.0.contains_key("metrics"));
        assert!(!classic.0.contains_key("field"));
        assert_eq!(link("sort=number_received").get("sort"), "qty");
        assert_eq!(link("sort=grid:hours_between_sales").get("dir"), "desc");
        assert_eq!(
            link("sort=market-listing").get("sort"),
            "grid:market-listing"
        );
        let all = link("metrics=rate,total_profit,trades,number_received,leftover&sort=rate");
        assert_eq!(
            all.get("cols"),
            "rate,total_profit,trades,number_received,leftover"
        );
        assert_eq!(all.get("sort"), "grid:rate");
        assert_eq!(all.get("dir"), "desc");
        for key in ["trades", "leftover", "rate"] {
            let mut back = link(&format!(
                "metrics=rate,leftover,trades&show=all&currency_amount=12&sort={key}&dir=asc&field={key}&op=range&bound=1&col-widths={key}.146"
            ));
            back.0.remove("full");
            let mut grid = grid_settings_in(Locale::en, &back).unwrap();
            let widths = fields::layout(&grid.filters.query, &mut grid.columns);
            assert_eq!(sorting(&back), Some((key, true)));
            assert_eq!(back.get("show"), "all");
            assert_eq!(back.get("currency_amount"), "12");
            assert_eq!(grid.filters.raw[key].value, "1,");
            assert_eq!(widths[key], 146.0);
            assert_eq!(
                grid.columns.iter().map(|c| c.0).collect::<Vec<_>>(),
                ["rate", "leftover", "trades"]
            );
        }
    }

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

    #[test]
    fn explicit_grid_filters_override_aliases_and_invalid_bounds_are_independent() {
        let mut q = Query::parse(
            &"/currency-exchange/25?total_profit_min=bad&total_profit_max=8&price_per_item_min=9"
                .parse()
                .unwrap(),
        );
        q.0.insert(
            "gf".into(),
            r#"{"price_per_item":{"op":"eq","value":"4"}}"#.into(),
        );
        let parsed = filters(&q).unwrap();
        assert_eq!(parsed.raw["total_profit"].value, ",8");
        assert_eq!(parsed.raw["price_per_item"].value, "4");
        assert!(!accepts_default(&q));
        for (token, asc) in [
            ("hours", true),
            ("item", true),
            ("shops", true),
            ("cost", true),
            ("grid:hours_between_sales", false),
            ("grid:item", false),
            ("grid:shops", false),
            ("grid:cost", false),
        ] {
            q.0.insert("sort".into(), token.into());
            assert_eq!(sorting(&q).unwrap().1, asc, "{token}");
        }
    }

    #[test]
    fn accepts_default_rejects_directory_params_and_invalid_amounts() {
        let ok = |params: &str| {
            accepts_default(&Query::parse(
                &format!("/currency-exchange/25?{params}").parse().unwrap(),
            ))
        };
        for valid in [
            "v=1",
            "show=all&v=1",
            "show=affordable&currency_amount=5000",
            "price_per_item_min=100&sort=hours&v=1",
            "metrics=trades,leftover&window=30&v=1",
            "cols=cost,hours_between_sales&sort=price&v=1",
            "gf=%7B%22market-listing-assessment%22%3A%7B%22op%22%3A%22ne%22%2C%22value%22%3A%22suspicious%22%7D%7D&v=1",
        ] {
            assert!(ok(valid), "expected valid: {valid}");
        }
        for invalid in [
            "currency=scrip&v=1",
            "currency_amount=abc&v=1",
            "show=bogus&v=1",
            "window=3&v=1",
            "sort=bogus&v=1",
            "sort=market-trend-7&v=1",
            "dir=sideways&v=1",
            "cols=unknown&v=1",
        ] {
            assert!(!ok(invalid), "expected rejected: {invalid}");
        }
    }
}
