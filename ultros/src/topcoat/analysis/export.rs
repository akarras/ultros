//! A fresh, single ranking for a browser download. Keep the visible-page
//! export entirely local for users who want the exact earlier snapshot.
use super::{ResultWindow, Row, Table, rank, supports};
use crate::{
    topcoat::{Query, Rollout, i18n},
    web::{WebState, agent::item_url, country_code_decoder::Region},
};
use axum::{
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use std::borrow::Cow;
use tokio::sync::Semaphore;
use ultros_app::i18n::{Locale, td_string};

// The result rows remain in memory until the download finishes. Put a bound
// on simultaneous exports per replica without making page loads queue for one.
static EXPORTS: Semaphore = Semaphore::const_new(2);
const CHUNK: usize = 128;

pub(crate) async fn download(
    State(state): State<WebState>,
    Path(tool): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    send(&state, &tool, &uri, &headers, None).await
}

pub(in crate::topcoat) async fn send(
    state: &WebState,
    tool: &str,
    uri: &Uri,
    headers: &HeaderMap,
    stock: Option<super::Stock>,
) -> Response {
    let response = export(state, tool, uri, headers, stock).await;
    (
        [
            (header::CACHE_CONTROL, "private, no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::VARY, "Cookie, Accept-Language"),
        ],
        response,
    )
        .into_response()
}

/// A view addressed directly by the browser. Check it exactly as the page
/// does, because nothing else has.
pub(super) struct Request {
    pub q: Query,
    pub levels: super::CrafterLevels,
    pub world: String,
    pub locale: Locale,
}

pub(super) fn request(
    state: &WebState,
    tool: &str,
    mut q: Query,
    headers: &HeaderMap,
    stocked: bool,
) -> Result<Request, Response> {
    let reject = |why: &'static str| Err((StatusCode::BAD_REQUEST, why).into_response());
    if !Rollout::configured().selected(headers) {
        return Err(StatusCode::NOT_FOUND.into_response());
    }
    let region = Region::from_headers(headers).unwrap_or(Region::NorthAmerica);
    let locale = i18n::resolve_locale(&q, headers, region.as_ref());
    let is_en = locale == Locale::en;
    let levels = super::recipes::preferences(tool, &mut q, headers);
    let valid_lang =
        q.get("lang").is_empty() || ultros_app::social_card::parse_locale(q.get("lang")).is_some();
    if (q.get("on-hand") == "1") != stocked
        || !supports(tool, &q)
        || q.get("full") == "1"
        || !valid_lang
    {
        return reject(if is_en {
            "Open an analyzer and reapply its filters."
        } else {
            td_string!(locale, error)
        });
    }
    let Some(world) = state
        .world_helper
        .lookup_world_by_name(q.get("world"))
        .and_then(|s| s.as_world())
        .map(|world| world.name.clone())
    else {
        return reject(if is_en {
            "Choose a world in the analyzer."
        } else {
            td_string!(locale, a11y_choose_world)
        });
    };
    if super::signals::travel_options(state, &world, tool, &q).is_none() {
        return reject(if is_en {
            "This world has no connected regions."
        } else {
            td_string!(locale, error)
        });
    }
    Ok(Request {
        q,
        levels,
        world,
        locale,
    })
}

async fn export(
    state: &WebState,
    tool: &str,
    uri: &Uri,
    headers: &HeaderMap,
    stock: Option<super::Stock>,
) -> Response {
    let Request {
        q,
        levels,
        world,
        locale,
    } = match request(state, tool, Query::parse(uri), headers, stock.is_some()) {
        Ok(request) => request,
        Err(response) => return response,
    };
    let is_en = locale == Locale::en;
    let Ok(permit) = EXPORTS.try_acquire() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::RETRY_AFTER, "5")],
            if is_en {
                "Exports are busy. Try again shortly."
            } else {
                td_string!(locale, analyzer_failed_to_load)
            },
        )
            .into_response();
    };
    let Some(table) = rank(
        state,
        &q,
        tool,
        &world,
        ResultWindow::Export,
        super::Pricing { levels, stock },
        locale,
    )
    .await
    .and_then(|ranked| ranked.all())
    .filter(|table| table.rows.len() == table.total) else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            if is_en {
                "A complete ranking is unavailable. Try again shortly."
            } else {
                td_string!(locale, analyzer_failed_to_load)
            },
        )
            .into_response();
    };

    let Table { columns, rows, .. } = table;
    let mut columns = Some(columns.into_iter().map(|column| column.label).collect());
    let mut rows = rows.into_iter();
    let chunks = std::iter::from_fn(move || {
        let _keep_permit = &permit;
        if rows.len() == 0 && columns.is_none() {
            return None;
        }
        Some(chunk_in(
            locale,
            columns.take(),
            rows.by_ref().take(CHUNK),
            &world,
        ))
    });
    // Only a registered analyzer key can pass supports(). The file name never
    // contains a market name or a user-entered filter.
    let filename = format!("attachment; filename=\"ultros-{tool}.csv\"");
    (
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
            (header::CONTENT_DISPOSITION, &filename),
        ],
        Body::from_stream(futures::stream::iter(chunks)),
    )
        .into_response()
}

#[cfg(test)]
fn chunk(
    columns: Option<Vec<&str>>,
    rows: impl Iterator<Item = Row>,
    world: &str,
) -> Result<Vec<u8>, csv::Error> {
    chunk_in(Locale::en, columns, rows, world)
}

fn chunk_in(
    locale: Locale,
    columns: Option<Vec<&str>>,
    rows: impl Iterator<Item = Row>,
    world: &str,
) -> Result<Vec<u8>, csv::Error> {
    let is_en = locale == Locale::en;
    let data = i18n::data_for_locale(locale);
    let mut buf = Vec::new();
    if columns.is_some() {
        buf.extend_from_slice(b"\xef\xbb\xbf");
    }
    let mut writer = csv::WriterBuilder::new()
        .terminator(csv::Terminator::CRLF)
        .from_writer(&mut buf);
    if let Some(columns) = columns {
        let (h_item, h_ctx, h_details, h_url) = if is_en {
            ("Item", "Context", "Details", "Market URL")
        } else {
            (
                td_string!(locale, item),
                td_string!(locale, item_view_item_details),
                td_string!(locale, gil_col_details),
                td_string!(locale, analyzer_picker_group_market),
            )
        };
        writer.write_record(
            [h_item, h_ctx]
                .into_iter()
                .chain(columns)
                .chain([h_details, h_url]),
        )?;
    }
    for mut row in rows {
        if let Some(source) = &row.listing_world {
            row.meta.push_str(" · ");
            row.meta.push_str(source);
        }
        row.meta.push_str(&row.warning);
        let name = row.item_label_in(data);
        let (source, quality) = row.market_target(world);
        let mut url = item_url(source, row.item);
        url.push_str(quality);
        let record = [text(&name), text(&row.meta)]
            .into_iter()
            .chain(row.values.iter().map(|cell| value_in(locale, cell)))
            .chain([text(&row.detail), Cow::Owned(url)]);
        writer.write_record(record.map(|field| match field {
            Cow::Borrowed(s) => Cow::Borrowed(s.as_bytes()),
            Cow::Owned(s) => Cow::Owned(s.into_bytes()),
        }))?;
    }
    writer.flush()?;
    drop(writer);
    Ok(buf)
}

// Quoting a field containing a formula does not stop a spreadsheet executing
// it. Treat names and notes as text. Only ungroup genuine numeric values.
fn text(input: &str) -> Cow<'_, str> {
    let input = input.trim();
    if input.starts_with(['=', '+', '-', '@']) {
        Cow::Owned(format!("'{input}"))
    } else {
        Cow::Borrowed(input)
    }
}

#[cfg(test)]
fn value(input: &str) -> Cow<'_, str> {
    value_in(Locale::en, input)
}

fn value_in(locale: Locale, input: &str) -> Cow<'_, str> {
    let input = input.trim();
    if input == "—" {
        return Cow::Borrowed("");
    }
    let n = input.strip_suffix('%').unwrap_or(input);
    let n = n.strip_prefix(['+', '−', '-']).unwrap_or(n);
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if locale == Locale::de && !n.contains(',') && n.contains('.') && !input.ends_with('%') {
        let mut groups = n.split('.');
        let first = groups.next().unwrap_or_default();
        if digits(first) && first.len() <= 3 && groups.all(|s| s.len() == 3 && digits(s)) {
            return Cow::Owned(
                input
                    .trim_start_matches('+')
                    .replace('.', "")
                    .replace('−', "-"),
            );
        }
    }
    let sep = if locale == Locale::fr {
        '\u{202f}'
    } else {
        ','
    };
    let (whole, fraction) = n.split_once('.').map_or((n, None), |(i, f)| (i, Some(f)));
    let mut groups = whole.split(sep);
    let first = groups.next().unwrap_or_default();
    if digits(first)
        && (!whole.contains(sep) || first.len() <= 3)
        && groups.all(|s| s.len() == 3 && digits(s))
        && fraction.is_none_or(digits)
    {
        Cow::Owned(
            input
                .trim_start_matches('+')
                .replace(sep, "")
                .replace('−', "-"),
        )
    } else {
        text(input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spreadsheet_cells_distinguish_numbers_from_formulas() {
        for (raw, expected) in [
            ("−1,234.5", "-1234.5"),
            ("+2.0%", "2.0%"),
            ("—", ""),
            ("@import", "'@import"),
            (" -3+4", "'-3+4"),
            ("\t=1+1", "'=1+1"),
            ("+1,2", "'+1,2"),
            ("+1,000,001", "1000001"),
            ("42 × 2", "42 × 2"),
        ] {
            assert_eq!(value(raw), expected);
        }
        assert_eq!(text("-42"), "'-42");
    }

    #[test]
    fn chunks_round_trip_quotes_newlines_and_one_header() {
        let rows = || {
            std::iter::once(Row {
                item: 5057,
                hq: Some(false),
                list_quantity: None,
                warning: super::super::partial_warning(2),
                meta: "NQ, Gilgamesh".into(),
                values: ["1,200", "—", "+1.5%", "−300"].map(String::from).to_vec(),
                detail: "a \"quote\"\nand a new line".into(),
                batch: None,
                listing_world: None,
                action: None,
                trace: None,
            })
        };
        let mut data = chunk(Some(vec!["A", "B", "C", "D"]), rows(), "Gilgamesh").unwrap();
        data.extend(chunk(None, rows(), "Gilgamesh").unwrap());
        assert!(data.starts_with(b"\xef\xbb\xbfItem,Context,"));
        let mut missing = rows().next().unwrap();
        missing.item = 9_999_999;
        assert_eq!(missing.item_label(), "#9999999");
        let missing = chunk(None, std::iter::once(missing), "Gilgamesh").unwrap();
        assert!(missing.starts_with(b"#9999999,"));
        let mut reader = csv::Reader::from_reader(data.as_slice());
        let records = reader.records().collect::<Result<Vec<_>, _>>().unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0], records[1]);
        assert_eq!(
            &records[0][1],
            "NQ, Gilgamesh · Partial · 2 unpriced inputs"
        );
        assert_eq!(&records[0][2], "1200");
        assert_eq!(&records[0][6], "a \"quote\"\nand a new line");
        assert!(records[0][7].ends_with("/item/Gilgamesh/5057?quality=nq"));

        let mut offer = rows().next().unwrap();
        offer.hq = None;
        assert_eq!(offer.market_path("Gilgamesh"), "/item/Gilgamesh/5057");
        offer.hq = Some(true);
        assert_eq!(
            offer.market_path("Gilgamesh"),
            "/item/Gilgamesh/5057?quality=hq"
        );
        offer.listing_world = Some("Faerie".into());
        offer.meta = "HQ".into();
        assert_eq!(
            offer.market_path("Gilgamesh"),
            "/item/Faerie/5057?quality=hq"
        );
        let csv = chunk(None, std::iter::once(offer), "Gilgamesh").unwrap();
        let text = std::str::from_utf8(&csv).unwrap();
        assert!(text.contains(",HQ · Faerie · Partial · 2 unpriced inputs,1200,"));
        assert!(text.trim_end().ends_with("/item/Faerie/5057?quality=hq"));
    }
}
