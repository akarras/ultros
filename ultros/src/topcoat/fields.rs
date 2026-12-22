//! Typed filter editor shared by the item catalog and analyzer reports.
//! Forms produce the same serializable rules as existing grid bookmarks.
use super::Query;
use ::topcoat::{
    context::Cx,
    runtime::{Event, expr, signal},
    view::{HoistView, View, component, view},
};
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
fn absolute_time(raw: &str) -> Result<Option<String>, &'static str> {
    let s = raw.trim();
    if s.is_empty() {
        return Ok(None);
    }
    let invalid = "Use a UTC date and time like 2026-01-31T12:30.";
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

fn form_rule(q: &Query, specs: &[Spec]) -> Result<MetricFilter, &'static str> {
    let field = q.get("field");
    let &Spec { kind, unit, .. } = specs
        .iter()
        .find(|s| s.key == field)
        .ok_or("Choose a field to filter.")?;
    let text = q.get("bound").trim();
    if text.chars().count() > 96 || q.get("upper").chars().count() > 96 {
        return Err("Use at most 96 characters per value.");
    }
    let first =
        || parse_input(unit, text).map_err(|_| "Check the amount or duration for this field.");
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
        _ => return Err("Choose a comparison."),
    };
    let rule = match op {
        FilterOp::Missing | FilterOp::Present => MetricFilter {
            op,
            value: String::new(),
        },
        FilterOp::Range if q.get("op") == "dates" => {
            MetricFilter::range(absolute_time(text)?, absolute_time(q.get("upper"))?)
        }
        FilterOp::Range => {
            if kind == ValueKind::Text {
                return Err("Use Contains or Equals to match text.");
            }
            let upper = parse_input(unit, q.get("upper")).map_err(|_| "Check the upper bound.")?;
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
        return Err("Choose a valid comparison and value for this field.");
    }
    if let Some((lo, hi)) = rule
        .resolved(chrono::Utc::now().timestamp() as f64)
        .bounds()
        && lo > hi
    {
        return Err("The lower bound cannot exceed the upper bound.");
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
            match form_rule(original, specs) {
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

    pub(super) fn chips(&self, specs: &[Spec]) -> Vec<(String, String)> {
        self.raw
            .iter()
            .filter_map(|(key, filter)| {
                let &Spec {
                    label: title, unit, ..
                } = specs.iter().find(|s| s.key == key)?;
                let format = |s: &str| {
                    if unit == Unit::Timestamp {
                        return match format_chip(unit, s) {
                            ChipBound::Within(time) => format!("{time} ago"),
                            ChipBound::At(time) | ChipBound::Text(time) => time,
                        };
                    }
                    format_input(unit, s)
                };
                let value = match filter.op {
                    FilterOp::Missing => "missing".into(),
                    FilterOp::Present => "present".into(),
                    FilterOp::Contains => format!("contains “{}”", filter.value),
                    FilterOp::Eq => format!("= {}", filter.value),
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
                Some((format!("{title} {value}"), q.url(&[("page", "1")])))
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
        <form method="get" data-tc-browse="true" id="tc-add-rule" class="tc-controls">
            for (key,value) in &q.0{
                if !matches!(key.as_str(),"page"|"full") && (key!="window"||days.is_none()){
                    <input type="hidden" name=(key) value=(value)>
                }
            }
            if let Some(days) = days {
            <label>"History"<select name="window">
                for n in [1u16,7,30,90]{ <option value=(n) selected=(days==n)>(n)(if n==1{" day"}else{" days"})</option> }
            </select></label>
            }
            <label>"Filter by"<select name="field">
                if days.is_some(){ <option value="">"Just set history"</option> }
                for spec in specs {
                    let kind = match (spec.kind, spec.unit) {
                        (ValueKind::Text, _) => "text",
                        (ValueKind::Mixed, _) => "mixed",
                        (_, Unit::Timestamp) => "time",
                        _ => "number",
                    };
                    let selected=spec.key==original.get("field") && invalid;
                    if let Some((op,lower,upper))=rules.get(spec.key).and_then(|rule|editor_values(spec,rule)){
                        <option value=(spec.key) data-kind=(kind) selected=(selected)
                            data-op=(op) data-lower=(lower) data-upper=(upper)>(spec.label)" · Applied"</option>
                    } else {
                        <option value=(spec.key) data-kind=(kind) selected=(selected)>(spec.label)</option>
                    }
                }
            </select></label>
            comparison_controls(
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
    comparison: &str,
    lower: &str,
    upper: &str,
    times: bool,
    mixed: bool,
) -> ::topcoat::Result<impl View> {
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
        "Any"
    } else if op.get() == "dates" {
        "UTC date and time"
    } else if time {
        "e.g. 7d"
    } else if range {
        "Any"
    } else if text {
        "Text"
    } else if op.get() == "lt" {
        "Amount"
    } else if travel {
        "Gil or needed"
    } else {
        "Amount"
    });
    Ok(view! {
        <label :hidden=$(history)>"Comparison"
            <select name="op" :disabled=$(history)
                @fieldkind=$(|e: Event| {
                    kind.set(e.data);
                    op.set(e.target.value);
                })
                @change=$(|e: Event| op.set(e.target.value))>
                <option value="range" selected=(comparison=="range") :disabled=$(text) :hidden=$(text)>$(if time { "Time ago" } else { "Range" })</option>
                <option value="lt" selected=(comparison=="lt") :disabled=$(no_limit) :hidden=$(no_limit)>"Less than"</option>
                <option value="contains" selected=(comparison=="contains") :disabled=$(no_text) :hidden=$(no_text)>"Contains"</option>
                <option value="eq" selected=(comparison=="eq") :disabled=$(time) :hidden=$(time)>"Equals"</option>
                <option value="ne" selected=(comparison=="ne") :disabled=$(time) :hidden=$(time)>"Doesn’t equal"</option>
                <option value="present" selected=(comparison=="present")>"Has data"</option>
                <option value="missing" selected=(comparison=="missing")>"No data"</option>
                if times {
                    <option value="dates" selected=(comparison=="dates") :disabled=$(no_dates) :hidden=$(no_dates)>"Date range (UTC)"</option>
                }
                if mixed {
                    <option value="needed" selected=(comparison=="needed") :disabled=$(no_status) :hidden=$(no_status)>"Travel needed"</option>
                }
            </select>
        </label>
        <label :hidden=$(hide_lower)>
            $(if native { "Value or min" } else if time { "From" } else if range { "Min" } else { "Value" })
            <input name="bound" maxlength="96" value=(lower)
                :disabled=$(hide_lower) :required=$(required) :placeholder=$(hint)>
        </label>
        <label :hidden=$(hide_upper)>
            $(if time { "Through" } else { "Max" })
            <input name="upper" maxlength="96" value=(upper) :disabled=$(hide_upper)
                :placeholder=$(if op.get() == "dates" { "UTC date and time" } else if time { "e.g. 1d" } else { "Any" })>
        </label>
        <button type="submit">$(if native { "Apply" } else if history { "Set history" } else { "Apply filter" })</button>
        if times {
            <div class="tc-within" role="group" aria-label="Set time range" :hidden=$(if time { op.get() != "range" } else { true })>
                "Last"
                for span in ["24h","3d","7d","30d"]{
                    <button type="button" value=(span) aria-label=(format!("Last {span}"))>(span)</button>
                }
            </div>
            <noscript>"For a date range use UTC times like 2026-01-31T12:30. Leave one end blank for an open range."</noscript>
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
