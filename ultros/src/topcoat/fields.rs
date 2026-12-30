//! Typed filter editor shared by the item catalog and analyzer reports.
//! Forms produce the same serializable rules as existing grid bookmarks.
use super::Query;
use ::topcoat::{
    context::Cx,
    runtime::{Event, expr, signal},
    view::{HoistView, View, component, view},
};
use ultros_app::i18n::{Locale, td_string};
use ultros_grid_core::{
    metrics::{FilterOp, MetricFilter, MetricFilters, ValueKind},
    units::{ChipBound, Unit, format_chip, format_input, parse_input},
};

#[derive(Clone, Copy)]
pub(super) struct Spec {
    pub key: &'static str,
    pub label: &'static str,
    pub kind: ValueKind,
    pub unit: Unit,
}

pub(super) struct Filters {
    pub query: Query,
    pub raw: MetricFilters,
    pub problem: Option<&'static str>,
}

// Enhanced forms convert a local calendar input to UTC. A plain GET can
// supply the same minute (or second) directly, with no client time zone.
fn absolute_time(locale: Locale, raw: &str) -> Result<Option<String>, &'static str> {
    let s = raw.trim();
    if s.is_empty() {
        return Ok(None);
    }
    let invalid = if locale == Locale::en {
        "Use a UTC date and time like 2026-01-31T12:30."
    } else {
        td_string!(locale, grid_query_invalid)
    };
    let format = match s.len() {
        16 => "%Y-%m-%dT%H:%M",
        19 => "%Y-%m-%dT%H:%M:%S",
        _ => return Err(invalid),
    };
    let date = chrono::NaiveDateTime::parse_from_str(s, format).map_err(|_| invalid)?;
    if date.format(format).to_string() != s {
        return Err(invalid);
    }
    Ok(Some(date.and_utc().timestamp().to_string()))
}

fn form_rule(locale: Locale, q: &Query, specs: &[Spec]) -> Result<MetricFilter, &'static str> {
    let is_en = locale == Locale::en;
    let err_invalid = || {
        if is_en {
            "Choose a valid comparison and value for this field."
        } else {
            td_string!(locale, grid_query_invalid)
        }
    };
    let field = q.get("field");
    let &Spec { kind, unit, .. } = specs.iter().find(|s| s.key == field).ok_or_else(|| {
        if is_en {
            "Choose a field to filter."
        } else {
            td_string!(locale, grid_query_filter)
        }
    })?;
    let text = q.get("bound").trim();
    if text.chars().count() > 96 || q.get("upper").chars().count() > 96 {
        return Err(if is_en {
            "Use at most 96 characters per value."
        } else {
            td_string!(locale, grid_query_invalid)
        });
    }
    let first = || {
        parse_input(unit, text).map_err(|_| {
            if is_en {
                "Check the amount or duration for this field."
            } else {
                td_string!(locale, grid_query_invalid)
            }
        })
    };
    let op = match q.get("op") {
        "present" => FilterOp::Present,
        "missing" => FilterOp::Missing,
        "eq" => FilterOp::Eq,
        "ne" => FilterOp::Ne,
        "contains" => FilterOp::Contains,
        "lt" if unit != Unit::Timestamp => FilterOp::Lt,
        "dates" if unit == Unit::Timestamp => FilterOp::Range,
        "needed" if kind == ValueKind::Mixed => FilterOp::Eq,
        "range" => FilterOp::Range,
        _ => {
            return Err(if is_en {
                "Choose a comparison."
            } else {
                td_string!(locale, grid_query_invalid)
            });
        }
    };
    let rule = match op {
        FilterOp::Missing | FilterOp::Present => MetricFilter {
            op,
            value: String::new(),
        },
        FilterOp::Range if q.get("op") == "dates" => MetricFilter::range(
            absolute_time(locale, text)?,
            absolute_time(locale, q.get("upper"))?,
        ),
        FilterOp::Range => {
            if kind == ValueKind::Text {
                return Err(if is_en {
                    "Use Contains or Equals to match text."
                } else {
                    td_string!(locale, grid_query_invalid)
                });
            }
            let upper = parse_input(unit, q.get("upper")).map_err(|_| {
                if is_en {
                    "Check the upper bound."
                } else {
                    td_string!(locale, grid_query_invalid)
                }
            })?;
            MetricFilter::range(first()?, upper)
        }
        _ => {
            let value = match kind {
                ValueKind::Text => text.to_owned(),
                ValueKind::Mixed if q.get("op") == "needed" => "needed".to_owned(),
                ValueKind::Mixed if op == FilterOp::Contains => text.to_owned(),
                ValueKind::Mixed
                    if matches!(op, FilterOp::Eq | FilterOp::Ne)
                        && text.eq_ignore_ascii_case("needed") =>
                {
                    "needed".to_owned()
                }
                _ => first()?.unwrap_or_default(),
            };
            MetricFilter { op, value }
        }
    };
    if !rule.valid(kind) {
        return Err(err_invalid());
    }
    if let Some((lo, hi)) = rule
        .resolved(chrono::Utc::now().timestamp() as f64)
        .bounds()
        && lo > hi
    {
        return Err(if is_en {
            "The lower bound cannot exceed the upper bound."
        } else {
            td_string!(locale, grid_filter_min_above_max)
        });
    }
    Ok(rule)
}

fn store(q: &mut Query, filters: &MetricFilters) -> Option<()> {
    if filters.is_empty() {
        q.0.remove("gf");
    } else {
        let data = serde_json::to_string(filters).ok()?;
        if data.len() > 16_384 {
            return None;
        }
        q.0.insert("gf".into(), data);
    }
    Some(())
}

impl Filters {
    pub(super) fn read(original: &Query, specs: &[Spec], aliases: &[(&str, &str)]) -> Option<Self> {
        Self::read_in(Locale::en, original, specs, aliases)
    }

    pub(super) fn read_in(
        locale: Locale,
        original: &Query,
        specs: &[Spec],
        aliases: &[(&str, &str)],
    ) -> Option<Self> {
        let mut q = original.clone();
        let mut raw: MetricFilters = match original.get("gf") {
            "" => MetricFilters::new(),
            value if value.len() <= 16_384 => serde_json::from_str(value).ok()?,
            _ => return None,
        };
        if raw.len() > 128 {
            return None;
        }
        for (key, filter) in &raw {
            let spec = specs.iter().find(|s| s.key == key)?;
            if !filter.valid(spec.kind) || (spec.unit != Unit::Timestamp && filter.has_relative()) {
                return None;
            }
        }
        let mut problem = None;
        if !original.get("field").is_empty() {
            let id = original.get("field");
            match form_rule(locale, original, specs) {
                Ok(rule) => {
                    raw.insert(id.to_owned(), rule);
                }
                Err(message) => problem = Some(message),
            }
        }
        for key in ["field", "op", "bound", "upper"] {
            q.0.remove(key);
        }
        // Structured filters supersede equivalent shortcut fields in old URLs.
        for &(column, key) in aliases {
            if raw.contains_key(column) {
                q.0.remove(key);
            }
        }
        store(&mut q, &raw)?;
        Some(Self {
            query: q,
            raw,
            problem,
        })
    }
    pub(super) fn resolved(&self) -> MetricFilters {
        let now = chrono::Utc::now().timestamp() as f64;
        self.raw
            .iter()
            .map(|(k, v)| (k.to_owned(), v.resolved(now)))
            .collect()
    }

    pub(super) fn without(&self, key: &str) -> Option<Query> {
        let mut raw = self.raw.clone();
        raw.remove(key);
        let mut q = self.query.clone();
        store(&mut q, &raw)?;
        Some(q)
    }

    pub(super) fn chips_in(&self, locale: Locale, specs: &[Spec]) -> Vec<(String, String)> {
        let is_en = locale == Locale::en;
        self.raw
            .iter()
            .filter_map(|(key, filter)| {
                let &Spec {
                    label: title,
                    kind,
                    unit,
                    ..
                } = specs.iter().find(|s| s.key == key)?;
                let format = |s: &str| {
                    if unit == Unit::Timestamp {
                        return match format_chip(unit, s) {
                            ChipBound::Within(time) if is_en => format!("{time} ago"),
                            ChipBound::Within(time) => {
                                td_string!(locale, grid_chip_within, span = time.as_str())
                            }
                            ChipBound::At(time) | ChipBound::Text(time) => time,
                        };
                    }
                    format_input(unit, s)
                };
                let value = match filter.op {
                    FilterOp::Missing => if is_en {
                        "missing"
                    } else {
                        td_string!(locale, grid_query_missing)
                    }
                    .into(),
                    FilterOp::Present => if is_en {
                        "present"
                    } else {
                        td_string!(locale, grid_query_present)
                    }
                    .into(),
                    FilterOp::Contains => {
                        let word = if is_en {
                            "contains"
                        } else {
                            td_string!(locale, grid_query_contains)
                        };
                        format!("{word} “{}”", filter.value)
                    }
                    FilterOp::Eq => {
                        let display = if !is_en
                            && kind == ValueKind::Mixed
                            && filter.value.eq_ignore_ascii_case("needed")
                        {
                            td_string!(locale, analyzer_hop_needed)
                        } else {
                            filter.value.as_str()
                        };
                        format!("= {display}")
                    }
                    FilterOp::Ne => format!("≠ {}", filter.value),
                    FilterOp::Lt => format!("< {}", format(&filter.value)),
                    _ => match filter.range_sides()? {
                        (Some(a), Some(b)) => format!("{} – {}", format(a), format(b)),
                        (Some(a), None) => format!("≥ {}", format(a)),
                        (None, Some(b)) => format!("≤ {}", format(b)),
                        _ => return None,
                    },
                };
                let q = self.without(key)?;
                // An explicit first page: a bare address may open a default view.
                Some((
                    format!("{title} {value}"),
                    q.grid_url(&[(q.grid_page_key(), "1")]),
                ))
            })
            .collect()
    }
}

/// Only active filters carry editor values. Use the same unit conversion
/// as Classic, including durations stored in seconds and read as hours
/// when entered without a suffix. Never prefill a lossy approximation.
fn editor_values(spec: &Spec, rule: &MetricFilter) -> Option<(&'static str, String, String)> {
    let unit = spec.unit;
    let empty = String::new;
    let amount = |token: &str| {
        if unit == Unit::Timestamp && !ultros_grid_core::units::is_relative(token) {
            // A mixed absolute and rolling range cannot be expressed on one tab.
            return None;
        }
        let display = format_input(unit, token);
        let rendered = parse_input(unit, &display).ok()??;
        // Relative durations can have equivalent spellings, e.g. -24h and -1d.
        let resolve = |s: &str| ultros_grid_core::units::resolve_token(s, 0.0);
        (resolve(token)? == resolve(&rendered)?).then_some(display)
    };
    match rule.op {
        FilterOp::Missing => Some(("missing", empty(), empty())),
        FilterOp::Present => Some(("present", empty(), empty())),
        FilterOp::Eq
            if spec.kind == ValueKind::Mixed && rule.value.eq_ignore_ascii_case("needed") =>
        {
            Some(("needed", empty(), empty()))
        }
        FilterOp::Eq | FilterOp::Ne | FilterOp::Contains | FilterOp::Lt => {
            if unit == Unit::Timestamp {
                return None;
            }
            let op = match rule.op {
                FilterOp::Eq => "eq",
                FilterOp::Ne => "ne",
                FilterOp::Contains => "contains",
                _ => "lt",
            };
            let value = if spec.kind == ValueKind::Number || rule.op == FilterOp::Lt {
                amount(&rule.value)?
            } else {
                rule.value.clone()
            };
            Some((op, value, empty()))
        }
        FilterOp::Range | FilterOp::Between | FilterOp::Gte | FilterOp::Lte => {
            let (low, high) = rule.range_sides()?;
            let dates = unit == Unit::Timestamp && !rule.has_relative();
            let side = |s: Option<&str>| {
                let Some(s) = s else { return Some(empty()) };
                if dates {
                    let date = chrono::DateTime::from_timestamp(s.parse().ok()?, 0)?;
                    let text = date.format("%Y-%m-%dT%H:%M:%S").to_string();
                    return (text.len() == 19).then_some(text);
                }
                amount(s)
            };
            Some((
                if dates { "dates" } else { "range" },
                side(low)?,
                side(high)?,
            ))
        }
    }
}

/// The foot of a filter or pricing panel.
#[component]
pub(super) async fn panel_actions(
    cx: &Cx,
    locale: Locale,
    clear: Option<&str>,
    columns: bool,
) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <div class="tc-panel-actions">
            <button type="submit">(td_string!(locale, topcoat_show_results))</button>
            if let Some(clear)=clear {
                <a class="tc-clear-all" (crate::topcoat::intent(cx, clear))>(td_string!(locale, topcoat_clear_all))</a>
            }
            if columns {
                <a class="tc-other-column" href="#tc-column-filters">(td_string!(locale, topcoat_other_column))</a>
            }
        </div>
    })
}

#[component]
pub(super) async fn rule_form(
    cx: &Cx,
    q: &Query,
    rules: &MetricFilters,
    original: &Query,
    specs: &[Spec],
    days: Option<u16>,
    invalid: bool,
) -> ::topcoat::Result<impl View> {
    Ok(view! {
        rule_form_in(
            locale: Locale::en,
            q: q,
            rules: rules,
            original: original,
            specs: specs,
            days: days,
            invalid: invalid
        )
    })
}

#[component]
pub(super) async fn rule_form_in(
    cx: &Cx,
    locale: Locale,
    q: &Query,
    rules: &MetricFilters,
    original: &Query,
    specs: &[Spec],
    days: Option<u16>,
    invalid: bool,
) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let history_label = if is_en {
        "History"
    } else {
        td_string!(locale, search_history)
    };
    let filter_by_label = if is_en {
        "Filter by"
    } else {
        td_string!(locale, grid_query_filter)
    };
    let just_history_label = if is_en {
        "Just set history"
    } else {
        td_string!(locale, search_history)
    };
    let applied_suffix = if is_en {
        " · Applied".to_owned()
    } else {
        format!(" · {}", td_string!(locale, language_picker_selected_sr))
    };
    // A closed editor has not loaded its script yet. Its initial comparison
    // must already work for the first field, including native GET requests.
    let comparison = if invalid {
        original.get("op")
    } else if days.is_none() && specs.first().is_some_and(|s| s.kind == ValueKind::Text) {
        "contains"
    } else {
        "range"
    };
    // Keep the hoisted declarations inside the form. This fragment is also
    // rendered independently during in-place filter, sort and history changes.
    Ok(HoistView::new(view! {
        <form method="get" action=(q.grid_action()) data-tc-browse="true" id="tc-add-rule" class="tc-controls">
            for (key,value) in &q.0{
                if key!=q.grid_page_key() && key!="full" && (key!="window"||days.is_none()){
                    <input type="hidden" name=(key) value=(value)>
                }
            }
            if let Some(days) = days {
            <label>(history_label)<select name="window">
                for n in [1u16,7,30,90]{
                    let day_label = if is_en {
                        format!("{n}{}", if n == 1 { " day" } else { " days" })
                    } else {
                        td_string!(locale, market_history_interval_days, value = n)
                    };
                    <option value=(n) selected=(days==n)>(day_label)</option>
                }
            </select></label>
            }
            <label>(filter_by_label)<select name="field">
                if days.is_some(){ <option value="">(just_history_label)</option> }
                for spec in specs {
                    let kind = match (spec.kind, spec.unit) {
                        (ValueKind::Text, _) => "text",
                        (ValueKind::Mixed, _) => "mixed",
                        (_, Unit::Timestamp) => "time",
                        _ => "number",
                    };
                    let unit = match spec.unit {
                        Unit::Plain => "plain",
                        Unit::Gil => "gil",
                        Unit::Percent => "percent",
                        Unit::Rate => "rate",
                        Unit::Seconds => "seconds",
                        Unit::Hours => "hours",
                        Unit::Timestamp => "timestamp",
                    };
                    let selected=spec.key==original.get("field") && invalid;
                    if let Some((op,lower,upper))=rules.get(spec.key).and_then(|rule|editor_values(spec,rule)){
                        <option value=(spec.key) data-kind=(kind) data-unit=(unit) selected=(selected)
                            data-op=(op) data-lower=(lower) data-upper=(upper)>(spec.label)(applied_suffix.clone())</option>
                    } else {
                        <option value=(spec.key) data-kind=(kind) data-unit=(unit) selected=(selected)>(spec.label)</option>
                    }
                }
            </select></label>
            comparison_controls(
                locale: locale,
                comparison: comparison,
                lower: if invalid { original.get("bound") } else { "" },
                upper: if invalid { original.get("upper") } else { "" },
                times: specs.iter().any(|s| s.unit == Unit::Timestamp),
                mixed: specs.iter().any(|s| s.kind == ValueKind::Mixed)
            )
        </form>
    }))
}

// These signals always start in native mode. A slow, failed or disabled
// script must leave the full GET form available, even with a validation error.
#[component]
async fn comparison_controls(
    cx: &Cx,
    locale: Locale,
    comparison: &str,
    lower: &str,
    upper: &str,
    times: bool,
    mixed: bool,
) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let lbl_comparison: &'static str = if is_en {
        "Comparison"
    } else {
        td_string!(locale, grid_query_filter)
    };
    let lbl_time_ago: &'static str = if is_en {
        "Time ago"
    } else {
        td_string!(locale, grid_filter_within_tab)
    };
    let lbl_range: &'static str = if is_en {
        "Range"
    } else {
        td_string!(locale, grid_filter_range_tab)
    };
    let lbl_lt: &'static str = if is_en {
        "Less than"
    } else {
        td_string!(locale, grid_query_lt)
    };
    let lbl_contains: &'static str = if is_en {
        "Contains"
    } else {
        td_string!(locale, grid_query_contains)
    };
    let lbl_eq: &'static str = if is_en {
        "Equals"
    } else {
        td_string!(locale, grid_query_eq)
    };
    let lbl_ne: &'static str = if is_en {
        "Doesn’t equal"
    } else {
        td_string!(locale, grid_query_ne)
    };
    let lbl_present: &'static str = if is_en {
        "Has data"
    } else {
        td_string!(locale, grid_query_present)
    };
    let lbl_missing: &'static str = if is_en {
        "No data"
    } else {
        td_string!(locale, grid_query_missing)
    };
    let lbl_dates: &'static str = if is_en {
        "Date range (UTC)"
    } else {
        td_string!(locale, grid_filter_range_tab)
    };
    let lbl_needed: &'static str = if is_en {
        "Travel needed"
    } else {
        td_string!(locale, analyzer_hop_needed)
    };
    let lbl_value_or_min: &'static str = if is_en {
        "Value or min"
    } else {
        td_string!(locale, grid_query_value)
    };
    let lbl_from: &'static str = if is_en {
        "From"
    } else {
        td_string!(locale, grid_filter_after)
    };
    let lbl_min: &'static str = if is_en {
        "Min"
    } else {
        td_string!(locale, grid_filter_min)
    };
    let lbl_value: &'static str = if is_en {
        "Value"
    } else {
        td_string!(locale, grid_query_value)
    };
    let lbl_through: &'static str = if is_en {
        "Through"
    } else {
        td_string!(locale, grid_filter_before)
    };
    let lbl_max: &'static str = if is_en {
        "Max"
    } else {
        td_string!(locale, grid_filter_max)
    };
    let lbl_any: &'static str = if is_en {
        "Any"
    } else {
        td_string!(locale, grid_filter_any)
    };
    let lbl_utc: &'static str = if is_en {
        "UTC date and time"
    } else {
        td_string!(locale, col_time)
    };
    let lbl_time_lo: &'static str = if is_en { "e.g. 7d" } else { "7d" };
    let lbl_time_hi: &'static str = if is_en { "e.g. 1d" } else { "1d" };
    let lbl_text: &'static str = if is_en {
        "Text"
    } else {
        td_string!(locale, grid_query_value)
    };
    let lbl_amount: &'static str = if is_en {
        "Amount"
    } else {
        td_string!(locale, grid_query_value)
    };
    let lbl_travel_hint: &'static str = if is_en {
        "Gil or needed"
    } else {
        td_string!(locale, grid_query_value)
    };
    let lbl_apply: &'static str = if is_en {
        "Apply"
    } else {
        td_string!(locale, grid_filter_apply)
    };
    let lbl_set_history: &'static str = if is_en {
        "Set history"
    } else {
        td_string!(locale, grid_filter_apply)
    };
    let lbl_apply_filter: &'static str = if is_en {
        "Apply filter"
    } else {
        td_string!(locale, grid_filter_apply)
    };
    let lbl_within_aria: &'static str = if is_en {
        "Set time range"
    } else {
        td_string!(locale, grid_filter_within_label)
    };
    let lbl_last: &'static str = if is_en {
        "Last"
    } else {
        td_string!(locale, grid_filter_within_label)
    };
    let lbl_noscript: &'static str = if is_en {
        "For a date range use UTC times like 2026-01-31T12:30. Leave one end blank for an open range."
    } else {
        td_string!(locale, grid_filter_invalid_duration)
    };
    let kind = signal(cx, || "native".to_owned());
    // Read the effective native selection on mount. A malformed comparison
    // from a shared URL must never become a signal declaration.
    let op = signal(cx, String::new);
    // Topcoat 0.12 expresses short-circuit logic with if/else. Keep the
    // availability of each option and its disabled state on the same binding.
    let native = expr!(kind.get() == "native");
    let history = expr!(kind.get().is_empty());
    let time = expr!(kind.get() == "time");
    let text = expr!(kind.get() == "text");
    let travel = expr!(kind.get() == "mixed");
    let range = expr!(if op.get() == "range" {
        true
    } else {
        op.get() == "dates"
    });
    let no_value = expr!(if history {
        true
    } else if op.get() == "missing" {
        true
    } else if op.get() == "present" {
        true
    } else {
        op.get() == "needed"
    });
    let hide_lower = expr!(if native { false } else { no_value });
    let hide_upper = expr!(if native {
        false
    } else if history {
        true
    } else {
        !range
    });
    let no_text = expr!(if native {
        false
    } else if text {
        false
    } else {
        !travel
    });
    let no_dates = expr!(if native { false } else { !time });
    let no_limit = expr!(if time { true } else { text });
    let no_status = expr!(if native { false } else { !travel });
    let required = expr!(if native {
        false
    } else if no_value {
        false
    } else {
        !range
    });
    let hint = expr!(if native {
        lbl_any
    } else if op.get() == "dates" {
        lbl_utc
    } else if time {
        lbl_time_lo
    } else if range {
        lbl_any
    } else if text {
        lbl_text
    } else if op.get() == "lt" {
        lbl_amount
    } else if travel {
        lbl_travel_hint
    } else {
        lbl_amount
    });
    Ok(view! {
        <label :hidden=$(history)>(lbl_comparison)
            <select name="op" :disabled=$(history)
                @fieldkind=$(|e: Event| {
                    kind.set(e.data);
                    op.set(e.target.value);
                })
                @change=$(|e: Event| op.set(e.target.value))>
                <option value="range" selected=(comparison=="range") :disabled=$(text) :hidden=$(text)>$(if time { lbl_time_ago } else { lbl_range })</option>
                <option value="lt" selected=(comparison=="lt") :disabled=$(no_limit) :hidden=$(no_limit)>(lbl_lt)</option>
                <option value="contains" selected=(comparison=="contains") :disabled=$(no_text) :hidden=$(no_text)>(lbl_contains)</option>
                <option value="eq" selected=(comparison=="eq") :disabled=$(time) :hidden=$(time)>(lbl_eq)</option>
                <option value="ne" selected=(comparison=="ne") :disabled=$(time) :hidden=$(time)>(lbl_ne)</option>
                <option value="present" selected=(comparison=="present")>(lbl_present)</option>
                <option value="missing" selected=(comparison=="missing")>(lbl_missing)</option>
                if times {
                    <option value="dates" selected=(comparison=="dates") :disabled=$(no_dates) :hidden=$(no_dates)>(lbl_dates)</option>
                }
                if mixed {
                    <option value="needed" selected=(comparison=="needed") :disabled=$(no_status) :hidden=$(no_status)>(lbl_needed)</option>
                }
            </select>
        </label>
        <label :hidden=$(hide_lower)>
            $(if native { lbl_value_or_min } else if time { lbl_from } else if range { lbl_min } else { lbl_value })
            <input name="bound" maxlength="96" value=(lower)
                :disabled=$(hide_lower) :required=$(required) :placeholder=$(hint)>
        </label>
        <label :hidden=$(hide_upper)>
            $(if time { lbl_through } else { lbl_max })
            <input name="upper" maxlength="96" value=(upper) :disabled=$(hide_upper)
                :placeholder=$(if op.get() == "dates" { lbl_utc } else if time { lbl_time_hi } else { lbl_any })>
        </label>
        <button type="submit">$(if native { lbl_apply } else if history { lbl_set_history } else { lbl_apply_filter })</button>
        if times {
            <div class="tc-within" role="group" aria-label=(lbl_within_aria) :hidden=$(if time { op.get() != "range" } else { true })>
                (lbl_last)
                for span in ["24h","3d","7d","30d"]{
                    let span_aria = if is_en {
                        format!("Last {span}")
                    } else {
                        td_string!(locale, grid_chip_within, span = span)
                    };
                    <button type="button" value=(span) aria-label=(span_aria)>(span)</button>
                }
            </div>
            <noscript>(lbl_noscript)</noscript>
        }
    })
}

/// Parsed before a landing redirect as well as a render. Both paths use
/// identical validation and neither needs market data to check a view.
pub(super) struct GridSettings {
    pub filters: Filters,
    pub days: u16,
    pub columns: Vec<Column>,
}

pub(super) type Column = (&'static str, &'static str);

/// The packed layout and the split form are both used by classic bookmarks.
pub(super) fn layout(q: &Query, columns: &mut [Column]) -> std::collections::BTreeMap<String, f64> {
    layout_with_hidden(q, columns, std::iter::empty())
}

/// Keep widths for recognized hidden columns without changing the order in
/// which the selected columns fill any gaps in a saved layout.
pub(super) fn layout_with_hidden(
    q: &Query,
    columns: &mut [Column],
    known: impl Iterator<Item = Column>,
) -> std::collections::BTreeMap<String, f64> {
    use std::collections::BTreeMap;
    use ultros_grid_core::layout::{GridColumn, GridLayout};
    let packed = if q.0.contains_key("col-order") || q.0.contains_key("col-widths") {
        format!("3~{}~{}", q.get("col-order"), q.get("col-widths"))
    } else if !q.get("l").is_empty() {
        q.get("l").into()
    } else if !q.get("layout").is_empty() {
        q.get("layout").into()
    } else {
        return BTreeMap::new();
    };
    let columns_def = std::iter::once(("item", "Item"))
        .chain(columns.iter().copied())
        .chain(known.filter(|c| !columns.iter().any(|selected| selected.0 == c.0)))
        .map(|(id, label)| GridColumn::new(id, label.into(), 120., true, true))
        .collect::<Vec<_>>();
    let layout = GridLayout::parse(Some(&packed), &columns_def);
    columns.sort_by_key(|(key, _)| layout.order.iter().position(|id| id == key));
    layout.widths
}

/// Native checkbox ordering takes priority only when the URL is unambiguous.
/// Unknown legacy columns must fall back to classic, never disappear silently.
pub(super) fn columns(
    q: &Query,
    available: &[Column],
    defaults: &[&str],
    fixed: &[&str],
    visible_in_classic: impl Fn(&str) -> bool,
) -> Option<Vec<Column>> {
    use ultros_grid_core::columns::{ColumnQuery, column_ids};
    let query = ColumnQuery {
        cols: q.0.get("cols").map(String::as_str),
        show: q.0.get("show-cols").map(String::as_str),
        hide: q.0.get("hide-cols").map(String::as_str),
    };
    let lookup = |id: &str| available.iter().find(|c| c.0 == id).copied();
    if !query.is_empty() {
        if !q.get("metrics").is_empty()
            || [query.cols, query.show, query.hide]
                .into_iter()
                .flatten()
                .flat_map(column_ids)
                .any(|id| !matches!(id, "item" | "actions") && lookup(id).is_none())
        {
            return None;
        }
        return Some(
            available
                .iter()
                .copied()
                .filter(|(key, _)| {
                    fixed.contains(key) || query.visible(key, visible_in_classic(key))
                })
                .collect(),
        );
    }
    if q.get("metrics").is_empty() {
        return defaults.iter().map(|key| lookup(key)).collect();
    }
    let mut selected = Vec::new();
    for key in q.get("metrics").split(',') {
        let col = lookup(key)?;
        if selected.contains(&col) {
            return None;
        }
        selected.push(col);
    }
    Some(selected)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(kind: ValueKind, unit: Unit, op: &str, lower: &str, upper: &str) -> Filters {
        let mut q = Query::parse(&"/?field=test".parse().unwrap());
        for (key, value) in [("op", op), ("bound", lower), ("upper", upper)] {
            q.0.insert(key.into(), value.into());
        }
        Filters::read(
            &q,
            &[Spec {
                key: "test",
                label: "Test",
                kind,
                unit,
            }],
            &[],
        )
        .unwrap()
    }

    #[tokio::test]
    async fn preview_units_follow_the_parser_for_applied_and_unused_fields() {
        use ::topcoat::view::ViewExt;

        let cx = &Cx::new();
        let specs = &[
            Spec {
                key: "price",
                label: "Price",
                kind: ValueKind::Number,
                unit: Unit::Gil,
            },
            Spec {
                key: "age",
                label: "Age",
                kind: ValueKind::Number,
                unit: Unit::Seconds,
            },
        ];
        let q = &Query::parse(&"/?field=price&op=range&bound=1.2m".parse().unwrap());
        let filters = Filters::read(q, specs, &[]).unwrap();
        assert_eq!(filters.raw["price"].value, "1200000,");
        let html = view! {
            rule_form(q: &filters.query, rules: &filters.raw, original: q, specs: specs, days: None, invalid: false)
        }
        .single()
        .await
        .unwrap()
        .render(cx);
        assert!(html.contains(r#"value="price" data-kind="number" data-unit="gil""#));
        assert!(html.contains(r#"value="age" data-kind="number" data-unit="seconds""#));
    }

    #[test]
    fn applied_values_can_be_edited_without_changing_their_units() {
        let edit = |unit, op, value: &str| {
            let spec = Spec {
                key: "metric",
                label: "Metric",
                kind: ValueKind::Number,
                unit,
            };
            editor_values(
                &spec,
                &MetricFilter {
                    op,
                    value: value.into(),
                },
            )
        };
        for (unit, op, value, expected) in [
            (
                Unit::Seconds,
                FilterOp::Range,
                "7200,90120",
                ("range", "2h", "1d 1h 2m"),
            ),
            (Unit::Hours, FilterOp::Lt, "1.5", ("lt", "1h 30m", "")),
            (Unit::Gil, FilterOp::Gte, "2500", ("range", "2,500", "")),
            (
                Unit::Timestamp,
                FilterOp::Range,
                "-24h,",
                ("range", "1d", ""),
            ),
            (
                Unit::Timestamp,
                FilterOp::Lte,
                "1756684800",
                ("dates", "", "2025-09-01T00:00:00"),
            ),
        ] {
            let (op, lo, hi) = edit(unit, op, value).unwrap();
            assert_eq!((op, lo.as_str(), hi.as_str()), expected);
            assert!(
                read(ValueKind::Number, unit, op, &lo, &hi)
                    .problem
                    .is_none()
            );
        }
        assert!(edit(Unit::Timestamp, FilterOp::Range, "-24h,1756684800").is_none());
        assert!(edit(Unit::Seconds, FilterOp::Lt, "0.025").is_none());
    }

    #[test]
    fn timestamp_ranges_accept_unambiguous_utc_and_keep_relative_tokens() {
        let time = |op, a, b| read(ValueKind::Number, Unit::Timestamp, op, a, b);
        let fixed = time("dates", "2025-09-01T00:00", "2025-09-01T00:02:30");
        assert_eq!(fixed.raw["test"].value, "1756684800,1756684950");
        assert_eq!(
            time("dates", "", "2025-09-01T00:00").raw["test"].value,
            ",1756684800"
        );
        assert_eq!(time("range", "7d", "1d").raw["test"].value, "-7d,-1d");
        for (lo, hi) in [
            ("2025-02-29T10:00", ""),
            ("", ""),
            ("2025-09-01T00:01", "2025-09-01T00:00"),
        ] {
            let filter = time("dates", lo, hi);
            assert!(filter.problem.is_some());
            assert!(filter.raw.is_empty());
        }
        assert!(
            read(
                ValueKind::Number,
                Unit::Gil,
                "dates",
                "2025-09-01T00:00",
                ""
            )
            .problem
            .is_some()
        );
    }

    #[test]
    fn status_filters_are_distinct_from_numbers_and_strict_cutoffs() {
        let mixed = |op, val| read(ValueKind::Mixed, Unit::Gil, op, val, "");
        let status = mixed("needed", "");
        assert_eq!(status.raw["test"].op, FilterOp::Eq);
        assert_eq!(status.raw["test"].value, "needed");
        assert_eq!(mixed("contains", "nee").raw["test"].value, "nee");
        assert_eq!(mixed("eq", "1.5k").raw["test"].value, "1500");
        let less = mixed("lt", "1.5k");
        assert_eq!(less.raw["test"].op, FilterOp::Lt);
        assert_eq!(less.raw["test"].value, "1500");
        assert!(mixed("lt", "needed").problem.is_some());
        assert!(
            read(ValueKind::Number, Unit::Gil, "needed", "", "")
                .problem
                .is_some()
        );
        assert!(
            read(ValueKind::Text, Unit::Plain, "lt", "50", "")
                .problem
                .is_some()
        );
    }
}
