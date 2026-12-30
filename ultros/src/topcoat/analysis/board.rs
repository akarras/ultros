//! A finished ranking, sent once as columns so the browser can sort, narrow
//! and scroll all of it without asking again. The table in the document is
//! the first page of the same view and stays usable without this.
//!
//! Every cell carries the text the server would have printed. A number is
//! sent as a number only when its column's format reproduces that text
//! exactly, so the two renderers can never disagree about a price.
use super::*;
use crate::web::encoded_body::EncodedBody;
use axum::{
    extract::{Path, State},
    http::{HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use leptos_i18n::Locale as _;
use serde::{Serialize, Serializer};
use std::{collections::HashSet, sync::Arc};
use tokio::sync::Semaphore;
use ultros_app::i18n::{Locale, td_string};

static BOARDS: LazyLock<Shelf<Arc<EncodedBody>>> = LazyLock::new(|| {
    Shelf::new(
        Duration::from_secs(45),
        Duration::from_secs(300),
        96 * 1024 * 1024,
    )
});
static SCANS: Semaphore = Semaphore::const_new(3);

// The browser gets one recipe per item, so only different payouts can
// change the winning offer.
static ALTERNATE_REWARDS: LazyLock<HashSet<i32>> =
    LazyLock::new(|| alternate_rewards(ultros_game_sources::scrip_turn_ins(xiv_gen_db::data())));

fn alternate_rewards(
    offers: impl IntoIterator<Item = ultros_game_sources::ScripTurnIn>,
) -> HashSet<i32> {
    let mut amounts = std::collections::HashMap::new();
    offers
        .into_iter()
        .filter(|offer| offer.scrip_type.filter_key().is_some())
        .filter_map(|offer| {
            amounts
                .insert(offer.item_id, offer.scrip_amount)
                .filter(|&previous| previous != offer.scrip_amount)
                .map(|_| offer.item_id)
        })
        .collect()
}

fn needs_rerank(q: &Query, items: impl IntoIterator<Item = i32>, alternate: &HashSet<i32>) -> bool {
    // Currency and grid filters can hide the current winner while the alternate
    // would pass. Only check the surviving rows on an unfiltered board.
    !alternate.is_empty()
        && (!q.get("scrip").is_empty()
            || !q.get("gf").is_empty()
            || items.into_iter().any(|item| alternate.contains(&item)))
}

/// Values needed before the row is reduced to its visible, formatted cells.
#[derive(Default)]
pub(super) struct Order {
    amounts: Vec<Option<f64>>,
    tier: u8,
    recipe_id: i32,
    tie: Option<(i32, i32, bool)>,
    pub(super) market_text: Vec<(&'static str, String)>,
    quest: Option<String>,
    english_quest: Option<String>,
    members: Option<Vec<String>>,
}

impl Order {
    pub(super) fn recipe(&mut self, recipe_id: i32, unpriced: bool) {
        self.recipe_id = recipe_id;
        self.tier = u8::from(unpriced);
    }
}

/// Resolve the fields needed for comparisons once, including hidden inputs.
pub(super) fn ordering<T: market::Reference>(
    fields: &'static [Field<T>],
    selected: &[Column],
    locale: Locale,
    data: &'static xiv_gen::Data,
) -> impl Fn(&T, Vec<Option<f64>>) -> Order + use<T> {
    let find = |id: &str| fields.iter().find(|f| f.column.key == id);
    let missing = find("missing");
    let quest = find("leve");
    let members = selected
        .iter()
        .find(|c| matches!(c.key, "currency" | "trip_stops"))
        .and_then(|c| find(c.key));
    move |row, amounts| Order {
        amounts,
        tie: row.board_key(),
        // ScripRank::coverage and the workshop grid both put partial costs last.
        // Gathered rewards have no comparable cost, but do have a payout.
        tier: missing.map_or(0, |field| {
            field
                .number(row, locale, data)
                .map_or(2, |n| u8::from(n > 0.))
        }),
        quest: quest.map(|f| f.format_in(locale, data, row)),
        english_quest: quest
            .filter(|_| locale != Locale::en)
            .map(|f| f.format_in(Locale::en, xiv_gen_db::data(), row)),
        members: members.and_then(|f| f.members(row, locale, data)),
        ..Order::default()
    }
}

/// Matches `FORMATS` in workspace-board.js.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Format {
    Whole,
    Percent,
    PercentTenth,
    Change,
    Tenth,
    Hundredth,
}

impl Format {
    const ALL: [Self; 6] = [
        Self::Whole,
        Self::Percent,
        Self::PercentTenth,
        Self::Change,
        Self::Tenth,
        Self::Hundredth,
    ];

    fn key(self) -> &'static str {
        match self {
            Self::Whole => "whole",
            Self::Percent => "pct",
            Self::PercentTenth => "pct1",
            Self::Change => "change",
            Self::Tenth => "dec1",
            Self::Hundredth => "dec2",
        }
    }

    fn print(self, n: f64) -> String {
        match self {
            Self::Whole => gil(n as i64),
            Self::Percent => format!("{}%", n as i64),
            Self::PercentTenth => format!("{n:.1}%"),
            Self::Change => format!("{n:+.1}%"),
            Self::Tenth => format!("{n:.1}"),
            Self::Hundredth => format!("{n:.2}"),
        }
    }

    fn read(self, text: &str) -> Option<f64> {
        let plain = text
            .trim_end_matches('%')
            .trim_start_matches('+')
            .replace(',', "")
            .replace('−', "-");
        let n = plain.parse::<f64>().ok()?;
        // Beyond this JavaScript can no longer hold every whole number.
        (n.abs() < 9e15 && self.print(n) == text).then_some(n)
    }
}

struct Num(Option<f64>);

impl Serialize for Num {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            None => s.serialize_none(),
            Some(n) if n.fract() == 0. && n.abs() < 9e15 && !(n == 0. && n.is_sign_negative()) => {
                s.serialize_i64(n as i64)
            }
            Some(n) => s.serialize_f64(n),
        }
    }
}

/// Each distinct text once, and an index per row unless all rows agree.
#[derive(Serialize)]
struct Coded {
    d: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    i: Vec<u32>,
}

impl Coded {
    fn new<S: AsRef<str>>(texts: impl Iterator<Item = S>) -> Self {
        let mut seen = std::collections::HashMap::<String, u32>::new();
        let mut d = Vec::new();
        let mut i = Vec::new();
        for text in texts {
            let text = text.as_ref();
            let index = seen.get(text).copied().unwrap_or_else(|| {
                let next = d.len() as u32;
                seen.insert(text.to_owned(), next);
                d.push(text.to_owned());
                next
            });
            i.push(index);
        }
        if d.len() == 1 {
            i.clear();
        }
        Self { d, i }
    }
}

#[derive(Serialize)]
struct Cells {
    key: &'static str,
    label: &'static str,
    /// The unit an amount typed into this column's filter is read in.
    unit: &'static str,
    /// The direction of the first click on this heading.
    asc: bool,
    /// Paired DC/world column key when clicking a cell toggles an exact filter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pair: Option<&'static str>,
    class: Coded,
    #[serde(skip_serializing_if = "Option::is_none")]
    format: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    n: Option<Vec<Num>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<Coded>,
    /// Market predicates read canonical labels even on a translated page.
    #[serde(skip_serializing_if = "Option::is_none")]
    tokens: Option<Coded>,
    /// Multi-valued filters, indexed by their numeric sort rank.
    #[serde(skip_serializing_if = "Option::is_none")]
    members: Option<Vec<Vec<String>>>,
}

#[derive(Serialize)]
struct Traces {
    path: Vec<String>,
    label: Vec<String>,
    prices: Vec<String>,
}

#[derive(Serialize)]
struct Batches {
    label: &'static str,
    title: &'static str,
    // None permits the usual item picker. A craft with no usable ingredients
    // has an empty string, so it cannot accidentally add the collectable.
    items: Vec<Option<String>>,
}

#[derive(Serialize)]
struct Pack {
    rank: String,
    asc: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    rerank: Option<bool>,
    /// Top-level URL param that mirrors a single clicked world/DC filter (e.g. Flip Finder's `source`).
    #[serde(skip_serializing_if = "Option::is_none")]
    source_param: Option<&'static str>,
    item: Vec<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    qty: Option<Vec<u32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    batch: Option<Batches>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ingredient: Option<Vec<Option<IngredientAction>>>,
    name: Coded,
    #[serde(skip_serializing_if = "Option::is_none")]
    item_key: Option<Coded>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tier: Option<Vec<u8>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recipe: Option<Vec<i32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tie: Option<Vec<usize>>,
    /// English names, which a search finds in every language.
    #[serde(skip_serializing_if = "Option::is_none")]
    alt: Option<Coded>,
    quality: Coded,
    meta: Coded,
    warning: Coded,
    href: Coded,
    action: Coded,
    verb: Coded,
    note: Vec<String>,
    cols: Vec<Cells>,
    #[serde(skip_serializing_if = "Option::is_none")]
    trace: Option<Traces>,
}

fn unit(column: Column) -> &'static str {
    use ultros_grid_core::{metrics::ValueKind, units::Unit};
    if column.is_chart() {
        return "none";
    }
    match (column.value_kind(), column.unit()) {
        (ValueKind::Text, _) => "text",
        (_, Unit::Seconds) => "time",
        // Absolute dates keep their calendar in the filter editor.
        (_, Unit::Timestamp) => "none",
        _ => "number",
    }
}

fn numbers<'a>(texts: impl Iterator<Item = &'a str> + Clone) -> Option<(Format, Vec<Num>)> {
    // An empty column has no format to agree on. Send its dashes as text.
    texts.clone().find(|t| *t != "—")?;
    Format::ALL.into_iter().find_map(|format| {
        texts
            .clone()
            .map(|text| {
                if text == "—" {
                    Some(Num(None))
                } else {
                    format.read(text).map(|n| Num(Some(n)))
                }
            })
            .collect::<Option<Vec<_>>>()
            .map(|n| (format, n))
    })
}

fn cells(index: usize, column: Column, table: &Table, locale: Locale) -> Cells {
    let texts = table.rows.iter().map(|row| row.values[index].as_str());
    let amounts = table.order.iter().map(|row| row.amounts[index]);
    // Only collapse display and comparison into one number when no precision
    // is lost. A cost of 10.04 gil/scrip displays as 10.0 but fails a <=10 rule.
    let numeric = (unit(column) != "text")
        .then(|| numbers(texts.clone()))
        .flatten()
        .filter(|(_, values)| values.iter().map(|n| n.0).eq(amounts.clone()));
    let (format, mut n, text) = match numeric {
        Some((format, n)) => (Some(format.key()), Some(n), None),
        None => {
            let n = (column.key == "travel" || amounts.clone().any(|v| v.is_some()))
                .then(|| amounts.map(Num).collect());
            (None, n, Some(Coded::new(texts.clone())))
        }
    };
    let members = if matches!(column.key, "currency" | "trip_stops") {
        // compare_values orders sets lexicographically, including the valid
        // empty set (no travel). Keep missing values separate.
        let mut sorted: Vec<_> = table
            .order
            .iter()
            .filter_map(|r| r.members.as_ref())
            .collect();
        sorted.sort_unstable();
        sorted.dedup();
        let rank = |set: &[String]| sorted.partition_point(|other| other.as_slice() < set) as f64;
        n = Some(
            table
                .order
                .iter()
                .map(|r| Num(r.members.as_deref().map(rank)))
                .collect(),
        );
        Some(sorted.into_iter().cloned().collect())
    } else {
        None
    };
    let tokens =
        if locale != Locale::en && column.key.starts_with("market-") && unit(column) == "text" {
            let raw = table.order.iter().zip(texts.clone()).map(|(row, label)| {
                row.market_text
                    .iter()
                    .find(|(key, _)| *key == column.key)
                    .map_or(label, |(_, token)| token.as_str())
            });
            raw.clone().ne(texts.clone()).then(|| Coded::new(raw))
        } else {
            None
        };
    Cells {
        key: column.key,
        label: column.label,
        unit: unit(column),
        asc: ascending(column.key, &Query::default()),
        pair: column.toggle_pair(),
        class: Coded::new(texts.map(|text| column.class_in(locale, text))),
        format,
        n,
        text,
        tokens,
        members,
    }
}

/// Send one number per row, including when the actual key is a tuple of
/// item, world and quality. Sorting a different column must not inherit the
/// order of the original metric for equal values.
fn tie_positions(order: &[Order]) -> Option<Vec<usize>> {
    order.first()?.tie?;
    let mut indices = (0..order.len()).collect::<Vec<_>>();
    indices.sort_unstable_by_key(|&i| (order[i].tie, i));
    let mut positions = vec![0; order.len()];
    for (rank, index) in indices.into_iter().enumerate() {
        positions[index] = rank;
    }
    Some(positions)
}

impl Pack {
    #[cfg(test)]
    fn new(table: &Table, tool: &str, world: &str, q: &Query) -> Self {
        Self::new_in(table, tool, world, q, Locale::en)
    }

    fn new_in(table: &Table, tool: &str, world: &str, q: &Query, locale: Locale) -> Self {
        let data = i18n::data_for_locale(locale);
        let default_verb = if locale == Locale::en {
            "Market"
        } else {
            td_string!(locale, analyzer_picker_group_market)
        };
        let rows = &table.rows;
        let rank = active_rank(tool, q);
        // An item ID is the only part of most links that differs by row.
        let shared = |href: &str, item: i32| {
            for end in ["?", "#"] {
                let id = format!("/{item}{end}");
                if href.contains(&id) {
                    return href.replacen(&id, &format!("/{{}}{end}"), 1);
                }
            }
            match href.strip_suffix(&format!("/{item}")) {
                Some(path) => format!("{path}/{{}}"),
                None => href.to_owned(),
            }
        };
        Self {
            rank: rank.to_owned(),
            asc: ascending(rank, q),
            rerank: (tool == "scrip-sources"
                && needs_rerank(q, rows.iter().map(|r| r.item), &ALTERNATE_REWARDS))
            .then_some(true),
            source_param: (tool == "flip-finder" && flips::full(q)).then_some("source"),
            item: rows.iter().map(|r| r.item).collect(),
            qty: (tool == "leve-analyzer" || tool == "flip-finder" && flips::full(q))
                .then(|| rows.iter().map(|r| r.list_quantity.unwrap_or(1)).collect()),
            ingredient: (tool == "scrip-sources"
                && table.columns.iter().any(|c| c.key == "market-subject"))
            .then(|| {
                table
                    .subjects
                    .iter()
                    .map(|s| s.map(|subject| ingredient_action(subject, world)))
                    .collect()
            }),
            batch: matches!(tool, "scrip-sources" | "fc-crafting-analyzer").then(|| Batches {
                label: td_string!(locale, analyzer_add_ingredients),
                title: batch_title_in(locale, tool),
                items: rows
                    .iter()
                    .map(|r| {
                        r.batch.clone().or_else(|| {
                            (tool == "scrip-sources" && r.action.is_some()).then(String::new)
                        })
                    })
                    .collect(),
            }),
            name: Coded::new(rows.iter().map(|r| r.item_label_in(data))),
            item_key: (tool == "leve-analyzer").then(|| {
                Coded::new(rows.iter().zip(&table.order).map(|(r, order)| {
                    let quest = order.quest.as_deref().unwrap_or_default();
                    format!("{quest} {}", i18n::item_name_in(data, r.item))
                }))
            }),
            tier: (tool == "scrip-sources" || table.order.iter().any(|row| row.tier != 0))
                .then(|| table.order.iter().map(|row| row.tier).collect()),
            recipe: (tool == "recipe-analyzer")
                .then(|| table.order.iter().map(|row| row.recipe_id).collect()),
            tie: tie_positions(&table.order),
            alt: (locale != Locale::en).then(|| {
                if tool == "leve-analyzer" {
                    Coded::new(rows.iter().zip(&table.order).map(|(r, order)| {
                        let quest = order.english_quest.as_deref().unwrap_or_default();
                        format!("{quest} {}", item_name(r.item))
                    }))
                } else {
                    Coded::new(rows.iter().map(|r| item_name(r.item)))
                }
            }),
            quality: Coded::new(rows.iter().map(|r| r.picker_quality(tool))),
            meta: Coded::new(rows.iter().map(|r| match &r.listing_world {
                Some(source) => format!("{} · {source}", r.meta),
                None => r.meta.clone(),
            })),
            warning: Coded::new(rows.iter().map(|r| r.warning.as_str())),
            href: Coded::new(rows.iter().map(|r| shared(&r.market_path(world), r.item))),
            action: Coded::new(rows.iter().map(|r| match &r.action {
                Some((href, _)) => shared(href, r.item),
                None => shared(&r.market_path(world), r.item),
            })),
            verb: Coded::new(
                rows.iter()
                    .map(|r| r.action.as_ref().map_or(default_verb, |a| a.1)),
            ),
            note: rows.iter().map(|r| r.detail.clone()).collect(),
            cols: table
                .columns
                .iter()
                .enumerate()
                .map(|(i, column)| cells(i, *column, table, locale))
                .collect(),
            trace: rows.iter().any(|r| r.trace.is_some()).then(|| {
                let (path, label, prices) = rows
                    .iter()
                    .map(|r| {
                        r.trace
                            .as_ref()
                            .map(|t| (t.path.clone(), t.label.clone(), t.prices.clone()))
                            .unwrap_or_default()
                    })
                    .collect::<(_, _, _)>();
                Traces {
                    path,
                    label,
                    prices,
                }
            }),
        }
    }
}

/// Where the browser can read the whole of this view. Private stock and
/// charts that load one page at a time stay with the paged table.
pub(super) fn address(table: &Table, tool: &str, world: &str, q: &Query) -> Option<String> {
    // These tools only publish a notice for an unavailable feed. Keep
    // the partial page usable without requesting a complete ranking that
    // must fail, or enabling local predicates against unavailable values.
    if matches!(tool, "leve-analyzer" | "venture-analyzer") && table.notice.is_some() {
        return None;
    }
    let narrowed = !q.get("gf").is_empty()
        || !q.get("q").is_empty()
        || (tool == "flip-finder" && flips::full(q) && !q.get("source").is_empty());
    ((table.total > 1 || (table.total == 1 && narrowed))
        && !table.capped_costs
        && (table.subjects.is_empty()
            || tool == "flip-finder"
            || (tool == "scrip-sources" && !table.columns.iter().any(|c| traces::is_chart(c.key))))
        && q.get("on-hand") != "1")
        .then(|| {
            format!(
                "/market-beta/{tool}/board{}",
                q.url(&[
                    ("page", ""),
                    ("full", ""),
                    ("col-widths", ""),
                    ("world", world)
                ])
            )
        })
}

pub(crate) async fn download(
    State(state): State<WebState>,
    Path(tool): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let request = match export::request(&state, &tool, &uri, &headers, false) {
        Ok(request) => request,
        Err(response) => return response,
    };
    let export::Request {
        q,
        levels,
        world,
        locale,
    } = request;
    let key = format!(
        "{tool}|{world}|{}|{}|{levels:?}",
        locale.as_str(),
        q.url(&[])
    );
    let board = BOARDS
        .get(key, move || async move {
            let _permit = SCANS.acquire().await.ok()?;
            let table = calculate(
                &state,
                &q,
                &tool,
                &world,
                ResultWindow::Board,
                super::Pricing {
                    levels,
                    stock: None,
                },
                locale,
            )
            .await?;
            let body = tokio::task::spawn_blocking(move || {
                serde_json::to_vec(&Pack::new_in(&table, &tool, &world, &q, locale)).ok()
            })
            .await
            .ok()??;
            let cost = body.len() + body.len() / 4;
            Some((EncodedBody::new(body), cost))
        })
        .await;
    let Some(board) = board else {
        let unavailable_msg = if locale == Locale::en {
            "This ranking is unavailable. Try again shortly."
        } else {
            td_string!(locale, analyzer_failed_to_load)
        };
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            [
                (header::RETRY_AFTER, "5"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            unavailable_msg,
        )
            .into_response();
    };
    // Crafter levels and pricing preferences come from cookies.
    board
        .into_json_response(
            &headers,
            HeaderValue::from_static("private, max-age=30"),
            &[(
                header::VARY,
                HeaderValue::from_static("Cookie, Accept-Language, Accept-Encoding"),
            )],
        )
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(amounts: Vec<Option<f64>>) -> Order {
        Order {
            amounts,
            ..Order::default()
        }
    }

    #[test]
    fn numbers_only_replace_text_they_can_reproduce() {
        for (format, texts) in [
            (Format::Whole, vec!["1,234,567", "−40", "0", "—"]),
            (Format::Percent, vec!["12%", "-3%", "100000%"]),
            (Format::PercentTenth, vec!["12.5%", "0.0%", "-0.1%"]),
            (Format::Change, vec!["+4.0%", "-12.5%", "-0.0%"]),
            (Format::Tenth, vec!["10.5", "0.1"]),
            (Format::Hundredth, vec!["0.14", "1234.50", "0.00"]),
        ] {
            let (found, values) = numbers(texts.iter().copied()).unwrap();
            assert_eq!(found, format, "{texts:?}");
            for (value, text) in values.iter().zip(&texts) {
                let printed = value.0.map_or("—".to_owned(), |n| format.print(n));
                assert_eq!(&printed, text);
            }
        }
        for texts in [
            vec!["Needed", "40"],
            vec!["—", "—"],
            vec!["2d 4h"],
            vec!["1,2"],
            vec!["12%", "12.5"],
        ] {
            assert!(numbers(texts.iter().copied()).is_none(), "{texts:?}");
        }
    }

    #[test]
    fn repeated_text_is_sent_once() {
        let same = Coded::new(["a", "a"].iter());
        assert_eq!((same.d.len(), same.i.len()), (1, 0));
        let mixed = Coded::new(["a", "b", "a"].iter());
        assert_eq!(mixed.d, ["a", "b"]);
        assert_eq!(mixed.i, [0, 1, 0]);
        assert!(Coded::new(std::iter::empty::<&str>()).d.is_empty());
    }

    #[test]
    fn only_distinct_scrip_amounts_for_the_same_item_require_server_ranking() {
        use ultros_game_sources::{ScripTurnIn, ScripType};
        let first = ScripTurnIn {
            item_id: 5057,
            scrip_type: ScripType::OrangeCrafters,
            scrip_amount: 100,
        };
        let other = ScripTurnIn {
            scrip_type: ScripType::PurpleCrafters,
            ..first
        };
        let larger = ScripTurnIn {
            scrip_amount: 200,
            ..other
        };
        let unrelated = ScripTurnIn {
            item_id: 5058,
            ..larger
        };
        assert!(alternate_rewards([first, other, unrelated]).is_empty());
        let alternate = alternate_rewards([first, larger, unrelated]);
        assert_eq!(alternate, alternate_rewards([larger, other]));
        let all = Query::default();
        assert!(needs_rerank(&all, [5057], &alternate));
        assert!(!needs_rerank(&all, [5058], &alternate));
        for url in ["/?scrip=PurpleCrafters", "/?gf=hidden"] {
            let filtered = Query::parse(&url.parse().unwrap());
            assert!(needs_rerank(&filtered, [5058], &alternate));
        }
    }

    #[test]
    fn scrip_board_keeps_exact_cost_currency_tokens_and_hidden_coverage() {
        let q = Query::parse(
            &"/?metrics=efficiency,currency,market-subject"
                .parse()
                .unwrap(),
        );
        let columns = columns::select(columns::SCRIPS, &q).unwrap();
        let project = ordering(columns::SCRIPS, &columns, Locale::en, xiv_gen_db::data());
        let mut offer = PublicScripRow {
            ingredient: None,
            missing: 0,
            fallback: false,
            item_id: 5057,
            item_name: String::new(),
            scrip_type: "OrangeCrafters".into(),
            scrip_amount: 100,
            reward_tier: "max_collectability",
            acquisition: "crafted",
            job: Some("BSM"),
            recipe_id: Some(1),
            craft_cost: Some(1004),
            gil_per_scrip: Some(10.04),
            item_url: String::new(),
            recipe_url: None,
        };
        let priced = project(&offer, vec![offer.gil_per_scrip, None, None]);
        offer.missing = 1;
        assert_eq!(project(&offer, vec![]).tier, 1);
        offer.recipe_id = None;
        offer.craft_cost = None;
        offer.missing = 0;
        assert_eq!(project(&offer, vec![]).tier, 2);
        let table = Table {
            revealed: None,
            columns,
            available: vec![],
            subjects: vec![Some(report::Subject {
                item_id: 5057,
                hq: true,
                world: None,
                price: Some(1004),
                prices_loaded: true,
            })],
            notice: None,
            hidden_estimates: 0,
            hidden_flagged: 0,
            capped_costs: false,
            order: vec![priced],
            rows: vec![Row {
                item: 12525,
                hq: None,
                list_quantity: None,
                meta: "Orange crafters".into(),
                warning: String::new(),
                values: vec![
                    "10.0".into(),
                    "Orange crafters".into(),
                    item_name(5057).into(),
                ],
                detail: String::new(),
                batch: Some(r#"[[5057,3,"nq","Iron Ingot"]]"#.into()),
                listing_world: None,
                action: None,
                trace: None,
            }],
            total: 1,
        };
        let pack = serde_json::to_value(Pack::new(&table, "scrip-sources", "Siren", &q)).unwrap();
        assert_eq!(pack["batch"]["items"][0], r#"[[5057,3,"nq","Iron Ingot"]]"#);
        assert_eq!(pack["ingredient"][0]["id"], 5057);
        assert_eq!(pack["ingredient"][0]["quality"], "hq");
        assert_eq!(pack["ingredient"][0]["href"], "/item/Siren/5057?quality=hq");
        assert_eq!(pack["tier"], serde_json::json!([0]));
        assert_eq!(pack["cols"][0]["text"]["d"][0], "10.0");
        assert_eq!(pack["cols"][0]["n"][0], 10.04);
        assert_eq!(pack["cols"][1]["n"][0], 0);
        assert_eq!(
            pack["cols"][1]["members"][0],
            serde_json::json!([
                "Orange Crafters' Scrip",
                "Orange crafters",
                "OrangeCrafters"
            ])
        );
    }

    #[test]
    fn venture_picker_defaults_to_nq_without_changing_the_quote_or_leve_picker() {
        let row = Row {
            item: 5057,
            hq: Some(true),
            list_quantity: None,
            meta: String::new(),
            warning: String::new(),
            values: vec![],
            detail: String::new(),
            batch: None,
            listing_world: None,
            action: None,
            trace: None,
        };
        assert_eq!(row.market_path("Siren"), "/item/Siren/5057?quality=hq");
        assert_eq!(row.picker_quality("venture-analyzer"), "nq");
        assert_eq!(row.picker_quality("leve-analyzer"), "hq");
    }

    #[test]
    fn a_board_keeps_order_links_and_the_amount_behind_words() {
        let column = |key| {
            columns::menu(
                "flip-finder",
                &Query([("scan".into(), "all".into())].into()),
            )
            .into_iter()
            .find(|c| c.key == key)
            .unwrap()
        };
        let row = |item: i32, world: &str, sold: &str, quantity| Row {
            item,
            hq: Some(false),
            list_quantity: quantity,
            meta: format!("NQ · {world}"),
            warning: String::new(),
            values: vec!["1,000".into(), sold.into()],
            detail: format!("Buy on {world}"),
            batch: None,
            listing_world: None,
            action: Some((
                format!("/item/Cactuar/{item}?compare-buy-from={world}&quality=nq#tc-trade"),
                "Verify trade",
            )),
            trace: None,
        };
        let table = Table {
            revealed: None,
            columns: vec![column("cost"), column("sold")],
            available: vec![],
            subjects: vec![],
            notice: None,
            hidden_estimates: 0,
            hidden_flagged: 0,
            capped_costs: false,
            order: vec![
                order(vec![Some(1000.), Some(7200.)]),
                order(vec![Some(1000.), None]),
            ],
            rows: vec![
                row(5057, "Siren", "2h", Some(12)),
                row(5058, "Siren", "—", None),
            ],
            total: 2,
        };
        let q = Query([("scan".into(), "all".into())].into());
        let pack = serde_json::to_value(Pack::new(&table, "flip-finder", "Cactuar", &q)).unwrap();
        assert_eq!(pack["rank"], "profit_per_day");
        assert_eq!(pack["asc"], false);
        assert_eq!(pack["item"], serde_json::json!([5057, 5058]));
        assert_eq!(pack["qty"], serde_json::json!([12, 1]));
        assert_eq!(
            pack["action"]["d"],
            serde_json::json!(["/item/Cactuar/{}?compare-buy-from=Siren&quality=nq#tc-trade"])
        );
        assert_eq!(
            pack["href"]["d"],
            serde_json::json!(["/item/Cactuar/{}?quality=nq"])
        );
        assert_eq!(pack["cols"][0]["n"], serde_json::json!([1000, 1000]));
        assert_eq!(pack["cols"][0]["format"], "whole");
        assert_eq!(pack["cols"][1]["unit"], "time");
        assert_eq!(pack["cols"][1]["n"], serde_json::json!([7200, null]));
        assert_eq!(pack["cols"][1]["text"]["d"], serde_json::json!(["2h", "—"]));
    }

    #[test]
    fn local_ties_include_hidden_task_ids_and_quality() {
        let rows = [
            (90, 6, false),
            (10, 7, false),
            (10, 5, true),
            (10, 5, false),
        ]
        .map(|key| Order {
            tie: Some(key),
            ..Order::default()
        });
        assert_eq!(tie_positions(&rows), Some(vec![3, 2, 1, 0]));
        assert_eq!(tie_positions(&[Order::default()]), None);
        assert_eq!(tie_positions(&[]), None);
    }

    #[test]
    fn recipe_keys_survive_hidden_output_prices_and_translated_market_cells() {
        let q = Query::parse(&"/?metrics=market-confidence,travel".parse().unwrap());
        let mut key = order(vec![None, None]);
        key.tier = 1;
        key.recipe(7, false);
        assert_eq!(key.tier, 0);
        key.recipe(7, true);
        key.market_text.push(("market-confidence", "High".into()));
        let table = Table {
            revealed: None,
            columns: columns::select(columns::RECIPES, &q).unwrap(),
            available: vec![],
            subjects: vec![],
            notice: None,
            hidden_estimates: 0,
            hidden_flagged: 0,
            capped_costs: false,
            order: vec![key],
            rows: vec![Row {
                item: 5057,
                hq: Some(false),
                list_quantity: None,
                meta: String::new(),
                warning: String::new(),
                values: vec!["Hoch".into(), "Erforderlich".into()],
                detail: String::new(),
                listing_world: None,
                action: None,
                batch: None,
                trace: None,
            }],
            total: 1,
        };
        let pack = Pack::new_in(&table, "recipe-analyzer", "Siren", &q, Locale::de);
        let json = serde_json::to_value(pack).unwrap();
        assert_eq!(json["recipe"], serde_json::json!([7]));
        assert_eq!(json["tier"], serde_json::json!([1]));
        assert_eq!(json["cols"][0]["tokens"]["d"][0], "High");
        assert_eq!(json["cols"][0]["text"]["d"][0], "Hoch");
        assert_eq!(json["cols"][1]["n"], serde_json::json!([null]));
    }

    #[test]
    fn the_address_repeats_the_applied_view_without_its_page() {
        let q = Query(
            [("page", "3"), ("scan", "all"), ("roi", "30")]
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .into(),
        );
        let mut table = Table {
            revealed: None,
            columns: vec![],
            available: vec![],
            subjects: vec![],
            notice: None,
            hidden_estimates: 0,
            hidden_flagged: 0,
            capped_costs: false,
            order: vec![],
            rows: vec![],
            total: 200,
        };
        assert_eq!(
            address(&table, "flip-finder", "Siren", &q).as_deref(),
            Some("/market-beta/flip-finder/board?roi=30&scan=all&world=Siren")
        );
        table.subjects.push(None);
        assert!(address(&table, "flip-finder", "Siren", &q).is_some());
        assert!(address(&table, "recipe-analyzer", "Siren", &q).is_none());
        table.subjects.clear();
        table.capped_costs = true;
        assert!(address(&table, "recipe-analyzer", "Siren", &q).is_none());
        table.capped_costs = false;
        assert!(address(&table, "recipe-analyzer", "Siren", &q).is_some());
        for tool in ["leve-analyzer", "venture-analyzer"] {
            assert!(address(&table, tool, "Siren", &q).is_some());
            table.notice = Some("Recent sales unavailable".into());
            assert!(address(&table, tool, "Siren", &q).is_none());
            table.notice = None;
        }
        table.total = 1;
        assert!(address(&table, "flip-finder", "Siren", &q).is_none());
        // A single remaining row still loads the full board when narrowed by
        // source or a column filter so toggling off needs no server round-trip.
        let narrowed_source = Query(
            [("scan", "all"), ("source", "Cactuar")]
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .into(),
        );
        assert_eq!(
            address(&table, "flip-finder", "Siren", &narrowed_source).as_deref(),
            Some("/market-beta/flip-finder/board?scan=all&source=Cactuar&world=Siren")
        );
        let narrowed_gf = Query(
            [(
                "gf".to_owned(),
                r#"{"source":{"op":"eq","value":"Cactuar"}}"#.to_owned(),
            )]
            .into(),
        );
        assert!(address(&table, "flip-finder", "Siren", &narrowed_gf).is_some());
    }

    #[test]
    fn place_columns_carry_their_pair_and_all_trades_advertises_source_param() {
        let q_all = Query([("scan".into(), "all".into())].into());
        let cols = columns::menu("flip-finder", &q_all);
        let find = |key| *cols.iter().find(|c| c.key == key).unwrap();
        let table = Table {
            revealed: None,
            columns: vec![find("cost"), find("source"), find("dc")],
            available: vec![],
            subjects: vec![],
            notice: None,
            hidden_estimates: 0,
            hidden_flagged: 0,
            capped_costs: false,
            order: vec![order(vec![Some(1000.), None, None])],
            rows: vec![Row {
                item: 5057,
                hq: Some(false),
                list_quantity: None,
                meta: "NQ · Sargatanas".into(),
                warning: String::new(),
                values: vec!["1,000".into(), "Sargatanas".into(), "Aether".into()],
                detail: "Buy on Sargatanas".into(),
                batch: None,
                listing_world: None,
                action: None,
                trace: None,
            }],
            total: 1,
        };
        let all_pack =
            serde_json::to_value(Pack::new(&table, "flip-finder", "Gilgamesh", &q_all)).unwrap();
        assert_eq!(all_pack["source_param"], "source");
        assert!(all_pack["cols"][0].get("pair").is_none());
        assert_eq!(all_pack["cols"][1]["pair"], "dc");
        assert_eq!(all_pack["cols"][2]["pair"], "source");

        let quick_pack = serde_json::to_value(Pack::new(
            &table,
            "flip-finder",
            "Gilgamesh",
            &Query::default(),
        ))
        .unwrap();
        assert!(quick_pack.get("source_param").is_none());
    }
}
