//! Typed filter editor shared by the item catalog and analyzer reports.
//! Forms produce the same serializable rules as existing grid bookmarks.
use super::Query;
use ::topcoat::{
    context::Cx,
    view::{View, component, view},
};
use ultros_grid_core::{
    metrics::{FilterOp, MetricFilter, MetricFilters, ValueKind},
    units::{Unit, format_input, parse_input},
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
        "range" => FilterOp::Range,
        _ => return Err("Choose a comparison."),
    };
    let rule = match op {
        FilterOp::Missing | FilterOp::Present => MetricFilter {
            op,
            value: String::new(),
        },
        FilterOp::Range => {
            if kind == ValueKind::Text {
                return Err("Use Contains or Equals to match text.");
            }
            let upper = parse_input(unit, q.get("upper")).map_err(|_| "Check the upper bound.")?;
            MetricFilter::range(first()?, upper)
        }
        _ => {
            let value = if kind == ValueKind::Text {
                text.into()
            } else {
                first()?.unwrap_or_default()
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

    pub(super) fn chips(&self, specs: &[Spec]) -> Vec<(String, String)> {
        self.raw
            .iter()
            .filter_map(|(key, filter)| {
                let &Spec {
                    label: title, unit, ..
                } = specs.iter().find(|s| s.key == key)?;
                let format = |s: &str| format_input(unit, s);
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
                let mut raw = self.raw.clone();
                raw.remove(key);
                let mut q = self.query.clone();
                store(&mut q, &raw)?;
                Some((format!("{title} {value}"), q.url(&[("page", "")])))
            })
            .collect()
    }
}

#[component]
pub(super) async fn rule_form(
    cx: &Cx,
    q: &Query,
    original: &Query,
    specs: &[Spec],
    days: Option<u16>,
    invalid: bool,
) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <form method="get" id="tc-add-rule" class="tc-controls">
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
                    <option value=(spec.key) data-kind=(if spec.kind==ValueKind::Text{"text"}else{"number"}) selected=(spec.key==original.get("field") && invalid)>(spec.label)</option>
                }
            </select></label>
            <label>"Comparison"<select name="op">
                for (key,label) in [("range","Range"),("contains","Contains"),("eq","Equals"),("ne","Doesn’t equal"),("present","Has data"),("missing","No data")]{
                    <option value=(key) selected=(key==original.get("op") && invalid)>(label)</option>
                }
            </select></label>
            <label>"Value or min"<input name="bound" maxlength="96" placeholder="Any" value=(if invalid{original.get("bound")}else{""})></label>
            <label>"Max"<input name="upper" maxlength="96" placeholder="Any" value=(if invalid{original.get("upper")}else{""})></label>
            <button type="submit">"Apply"</button>
        </form>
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
