//! A finished ranking, sent once as columns so the browser can sort, narrow
//! and scroll all of it without asking again. The table in the document is
//! the first page of the same view and stays usable without this.
//!
//! Every cell carries the text the server would have printed. A number is
//! sent as a number only when its column's format reproduces that text
//! exactly, so the two renderers can never disagree about a price.
//!
//! A browser that holds a ranking can ask for a column it came without. While
//! that ranking is still in memory the answer is the column alone.
use super::*;
use crate::web::encoded_body::EncodedBody;
use axum::{
    extract::{Path, State},
    http::{HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use leptos_i18n::Locale as _;
use serde::{Serialize, Serializer};
use std::sync::Arc;
use tokio::sync::Semaphore;
use ultros_app::i18n::{Locale, td_string};

static BOARDS: LazyLock<Shelf<Arc<EncodedBody>>> =
    LazyLock::new(|| ranked::prints(48 * 1024 * 1024));
/// Printing every cell of a market keeps a core busy for a moment.
static PRINTS: Semaphore = Semaphore::const_new(3);

pub(super) type Order = Vec<Option<f64>>;

/// Matches `FORMATS` in workspace-board.js.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Format {
    Whole,
    Percent,
    PercentTenth,
    Change,
    Tenth,
    Hundredth,
    Duration,
}

impl Format {
    /// Formats that a number can be read back from.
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
            Self::Duration => "time",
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
            Self::Duration => ultros_grid_core::units::format_input(
                ultros_grid_core::units::Unit::Seconds,
                &n.to_string(),
            ),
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
}

#[derive(Serialize)]
struct Traces {
    path: Vec<String>,
    label: Vec<String>,
    prices: Vec<String>,
}

#[derive(Serialize)]
struct Pack {
    /// The ranking these rows belong to. See `Ranked::id`.
    snapshot: String,
    /// Left out when the browser already has these rows.
    #[serde(flatten)]
    rows: Option<Rows>,
    /// Depends on the columns in view.
    warning: Coded,
    cols: Vec<Cells>,
    #[serde(skip_serializing_if = "Option::is_none")]
    trace: Option<Traces>,
}

#[derive(Serialize)]
struct Rows {
    rank: String,
    asc: bool,
    /// Top-level URL param that mirrors a single clicked world/DC filter (e.g. Flip Finder's `source`).
    #[serde(skip_serializing_if = "Option::is_none")]
    source_param: Option<&'static str>,
    item: Vec<i32>,
    name: Coded,
    /// English names, which a search finds in every language.
    #[serde(skip_serializing_if = "Option::is_none")]
    alt: Option<Coded>,
    quality: Coded,
    meta: Coded,
    href: Coded,
    action: Coded,
    verb: Coded,
    note: Vec<String>,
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

/// Durations as whole seconds, which is as much as their text says.
fn seconds<'a>(cells: impl Iterator<Item = (&'a str, Option<f64>)>) -> Option<(Format, Vec<Num>)> {
    let mut known = false;
    let n = cells
        .map(|(text, n)| {
            let n = n.map(|n| n.max(0.).round());
            known |= n.is_some();
            let same = match n {
                Some(n) => Format::Duration.print(n) == text,
                None => text == "—",
            };
            same.then_some(Num(n))
        })
        .collect::<Option<Vec<_>>>()?;
    known.then_some((Format::Duration, n))
}

fn cells(index: usize, column: Column, table: &Table, locale: Locale) -> Cells {
    let texts = table.rows.iter().map(|row| row.values[index].as_str());
    let numeric = match unit(column) {
        "text" => None,
        "time" => seconds(texts.clone().zip(table.order.iter().map(|row| row[index]))),
        _ => numbers(texts.clone()),
    };
    let (format, n, text) = match numeric {
        Some((format, n)) => (Some(format.key()), Some(n), None),
        None => {
            // Dates and mixed columns print words. Keep the amount beside
            // them so that 10 January still sorts above 9 January.
            let order = table.order.iter().map(|row| row[index]);
            let n = order
                .clone()
                .any(|v| v.is_some())
                .then(|| order.map(Num).collect());
            (None, n, Some(Coded::new(texts.clone())))
        }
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
    }
}

impl Pack {
    /// The columns of `table`, without the rows they belong to.
    fn columns(snapshot: &str, table: &Table, locale: Locale) -> Self {
        let rows = &table.rows;
        Self {
            snapshot: snapshot.to_owned(),
            rows: None,
            warning: Coded::new(rows.iter().map(|r| r.warning.as_str())),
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

impl Rows {
    fn new(table: &Table, tool: &str, world: &str, q: &Query, locale: Locale) -> Self {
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
            source_param: (tool == "flip-finder" && flips::full(q)).then_some("source"),
            item: rows.iter().map(|r| r.item).collect(),
            name: Coded::new(rows.iter().map(|r| r.item_label_in(data))),
            alt: (locale != Locale::en).then(|| Coded::new(rows.iter().map(|r| item_name(r.item)))),
            quality: Coded::new(rows.iter().map(|r| list_quality(r.item, r.hq))),
            meta: Coded::new(rows.iter().map(|r| match &r.listing_world {
                Some(source) => format!("{} · {source}", r.meta),
                None => r.meta.clone(),
            })),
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
        }
    }
}

/// Where the browser can read the whole of this view. Private stock and
/// charts that load one page at a time stay with the paged table.
pub(super) fn address(table: &Table, tool: &str, world: &str, q: &Query) -> Option<String> {
    let narrowed = !q.get("gf").is_empty()
        || !q.get("q").is_empty()
        || (tool == "flip-finder" && flips::full(q) && !q.get("source").is_empty());
    ((table.total > 1 || (table.total == 1 && narrowed))
        && (table.subjects.is_empty() || tool == "flip-finder")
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

/// The named columns that this view shows. Anything else is ignored, so an
/// address cannot fill the shelf with copies of one board.
fn lacking(q: &Query, named: &str) -> Vec<String> {
    let named = named.split(',').collect::<Vec<_>>();
    q.get("metrics")
        .split(',')
        .filter(|key| !key.is_empty() && named.contains(key))
        .map(str::to_owned)
        .collect()
}

pub(crate) async fn download(
    State(state): State<WebState>,
    Path(tool): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let mut q = Query::parse(&uri);
    // The ranking this browser holds, and the columns it came without.
    let held = q.0.remove("snapshot").unwrap_or_default();
    let missing = q.0.remove("only").unwrap_or_default();
    let request = match export::request(&state, &tool, q, &headers, false) {
        Ok(request) => request,
        Err(response) => return response,
    };
    let export::Request {
        q,
        levels,
        world,
        locale,
    } = request;
    let board = async {
        let ranked = ranked::shared(&state, &q, &tool, &world, levels, locale).await?;
        let only = if held == ranked.id {
            lacking(&q, &missing)
        } else {
            Vec::new()
        };
        let key = format!("{}|{}|{}", ranked.id, q.url(&[]), only.join(","));
        BOARDS
            .get(key, move || async move {
                let _permit = PRINTS.acquire().await.ok()?;
                let body = tokio::task::spawn_blocking(move || {
                    let table = ranked.board(&q, &only)?;
                    let mut pack = Pack::columns(&ranked.id, &table, locale);
                    if only.is_empty() {
                        pack.rows = Some(Rows::new(&table, &tool, &world, &q, locale));
                    }
                    serde_json::to_vec(&pack).ok()
                })
                .await
                .ok()??;
                let cost = body.len() + body.len() / 4;
                Some((EncodedBody::new(body), cost))
            })
            .await
    };
    let Some(board) = board.await else {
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
    use serde_json::{Value, json};

    fn pack(table: &Table, tool: &str, world: &str, q: &Query) -> Value {
        let mut pack = Pack::columns("a1", table, Locale::en);
        pack.rows = Some(Rows::new(table, tool, world, q, Locale::en));
        serde_json::to_value(pack).unwrap()
    }

    #[test]
    fn durations_are_whole_seconds_when_their_text_agrees() {
        let read = |cells: &[(&'static str, Option<f64>)]| {
            seconds(cells.iter().copied())
                .map(|(format, n)| (format.key(), n.into_iter().map(|n| n.0).collect::<Vec<_>>()))
        };
        assert_eq!(
            read(&[
                ("2d 4h 5m 6s", Some(187_505.8)),
                ("0m", Some(0.2)),
                ("—", None)
            ]),
            Some(("time", vec![Some(187_506.), Some(0.), None]))
        );
        // Another column's own wording stays text.
        assert_eq!(read(&[("2d 4h", Some(187_505.8))]), None);
        assert_eq!(read(&[("—", None)]), None);
    }

    /// The same amounts as in integration/topcoat-board.test.cjs.
    #[test]
    fn durations_read_the_same_in_the_browser() {
        for (seconds, text) in [
            (0., "0m"),
            (59., "59s"),
            (3600., "1h"),
            (90_061., "1d 1h 1m 1s"),
            (187_506., "2d 4h 5m 6s"),
            (8_640_000., "100d"),
        ] {
            assert_eq!(Format::Duration.print(seconds), text);
        }
    }

    #[test]
    fn a_browser_can_only_ask_for_columns_in_view() {
        let q = Query([("metrics".into(), "cost,profit,roi".into())].into());
        assert_eq!(lacking(&q, "roi,cost,tax"), ["cost", "roi"]);
        assert!(lacking(&q, "").is_empty());
        assert!(lacking(&Query::default(), "cost").is_empty());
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
        let row = |item: i32, world: &str, sold: &str| Row {
            item,
            hq: Some(false),
            meta: format!("NQ · {world}"),
            warning: String::new(),
            values: vec!["1,000".into(), sold.into()],
            detail: format!("Buy on {world}"),
            listing_world: None,
            action: Some((
                format!("/item/Cactuar/{item}?compare-buy-from={world}#tc-trade"),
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
            order: vec![vec![Some(1000.), Some(7200.)], vec![Some(1000.), None]],
            rows: vec![row(5057, "Siren", "2h"), row(5058, "Siren", "—")],
            total: 2,
        };
        let q = Query([("scan".into(), "all".into())].into());
        let pack = pack(&table, "flip-finder", "Cactuar", &q);
        assert_eq!(pack["rank"], "profit_per_day");
        assert_eq!(pack["asc"], false);
        assert_eq!(pack["item"], json!([5057, 5058]));
        assert_eq!(
            pack["action"]["d"],
            json!(["/item/Cactuar/{}?compare-buy-from=Siren#tc-trade"])
        );
        assert_eq!(pack["href"]["d"], json!(["/item/Cactuar/{}?quality=nq"]));
        assert_eq!(pack["cols"][0]["n"], json!([1000, 1000]));
        assert_eq!(pack["cols"][0]["format"], "whole");
        assert_eq!(pack["cols"][1]["unit"], "time");
        assert_eq!(pack["cols"][1]["n"], json!([7200, null]));
        assert_eq!(pack["cols"][1]["format"], "time");
        assert!(pack["cols"][1].get("text").is_none());

        // The same columns without the rows, for a browser that has them.
        let part = serde_json::to_value(Pack::columns("a1", &table, Locale::en)).unwrap();
        assert_eq!(part["snapshot"], pack["snapshot"]);
        assert_eq!(part["cols"], pack["cols"]);
        assert_eq!(part["warning"], pack["warning"]);
        assert!(part.get("item").is_none() && part.get("rank").is_none());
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
            order: vec![vec![Some(1000.), None, None]],
            rows: vec![Row {
                item: 5057,
                hq: Some(false),
                meta: "NQ · Sargatanas".into(),
                warning: String::new(),
                values: vec!["1,000".into(), "Sargatanas".into(), "Aether".into()],
                detail: "Buy on Sargatanas".into(),
                listing_world: None,
                action: None,
                trace: None,
            }],
            total: 1,
        };
        let all_pack = pack(&table, "flip-finder", "Gilgamesh", &q_all);
        assert_eq!(all_pack["source_param"], "source");
        assert!(all_pack["cols"][0].get("pair").is_none());
        assert_eq!(all_pack["cols"][1]["pair"], "dc");
        assert_eq!(all_pack["cols"][2]["pair"], "source");

        let quick_pack = pack(&table, "flip-finder", "Gilgamesh", &Query::default());
        assert!(quick_pack.get("source_param").is_none());
    }
}
