//! Visible-row trends share a single sales query across worlds. The listing
//! floor uses the same scoped, cached daily batches as the interactive grid.
use super::report::Subject;
use super::*;
use crate::web::agent::shared_heavy_semaphore;
use ::topcoat::{
    context::Cx,
    view::{View, component, view},
};
use std::collections::HashMap;
use ultros_api_types::floor_history::{FloorHistoryBatch, FloorHistoryRequest};
use ultros_app::{
    i18n::{Locale, td_string},
    market_report::{floor_batches, floor_points},
};

const FLOOR: &str = "market-floor-30";
const TREND: &str = "market-trend-7";
const DRIFT: &str = "market-drift-7";

pub(super) fn is_chart(key: &str) -> bool {
    matches!(key, FLOOR | TREND | DRIFT)
}

#[derive(serde::Serialize)]
pub(super) struct Trace {
    pub points: String,
    pub prices: String,
    pub class: &'static str,
    pub delta: String,
    pub summary: String,
    pub url: String,
}

/// One slot per hour (or per day for the floor), oldest first. Keep gaps,
/// including those trimmed off the plotted line, so hover ages stay accurate.
pub(super) fn spark_prices(values: &[u32]) -> String {
    itertools::join(values, ",")
}

#[cfg(test)]
fn trace(item: i32, hq: bool, place: &str, values: &[u32], floor: bool) -> Option<Trace> {
    trace_in(Locale::en, item, hq, place, values, floor)
}

fn trace_in(
    locale: Locale,
    item: i32,
    hq: bool,
    place: &str,
    values: &[u32],
    floor: bool,
) -> Option<Trace> {
    let mut prices = values.iter().copied().filter(|p| *p > 0);
    let first = prices.next()?;
    let last = prices.next_back();
    let days = if floor { 30 } else { 7 };
    let change = last.and_then(|p| ultros_calc::analysis::first_to_last_pct(first, p));
    let class = match change {
        Some(pct) if pct > 0. => "tc-gain",
        Some(pct) if pct < 0. => "tc-loss",
        _ => "tc-dim",
    };
    let delta = change.map_or_else(|| "—".to_string(), |pct| format!("{pct:+.1}%"));
    // Keep the spacing between observations but trim the empty edges. A
    // handful of observations in a seven-day window can otherwise occupy
    // just a few pixels. Name the sample explicitly for nonvisual readers.
    let start = values.iter().position(|v| *v > 0)?;
    let end = values.iter().rposition(|v| *v > 0)?;
    let observed = &values[start..=end];
    let summary = if locale == Locale::en {
        let source = if floor {
            "listing floor"
        } else {
            "hourly sales"
        };
        let quality = if hq { "HQ" } else { "NQ" };
        let range = last.map_or_else(
            || format!("One observation of {} gil", gil(first)),
            |price| format!("{} to {} gil ({delta})", gil(first), gil(price)),
        );
        let count = observed.iter().filter(|v| **v > 0).count();
        let unit = if floor { "days" } else { "hours" };
        format!(
            "{place}, {quality} {source} over {days} days. {range}. Chart spans {count} observations across {} {unit}. Open item history.",
            observed.len()
        )
    } else {
        let quality = if hq {
            td_string!(locale, lists_workspace_hq)
        } else {
            td_string!(locale, lists_workspace_nq)
        };
        let source = if floor {
            td_string!(locale, market_floor_trend)
        } else {
            td_string!(locale, market_trend_7)
        };
        let gil_unit = td_string!(locale, grid_unit_gil);
        let range = last.map_or_else(
            || format!("{} {gil_unit}", i18n::gil_in(locale, first)),
            |price| {
                format!(
                    "{}–{} {gil_unit} ({delta})",
                    i18n::gil_in(locale, first),
                    i18n::gil_in(locale, price)
                )
            },
        );
        let period = td_string!(locale, market_window_days, days = days);
        format!("{place} · {quality} · {source} ({period}) · {range}")
    };
    let url = format!(
        "/item/{place}/{item}?quality={}&period={days}#market-history",
        if hq { "hq" } else { "nq" }
    );
    Some(Trace {
        points: home::sparkline(observed),
        prices: spark_prices(values),
        class,
        delta,
        summary,
        url,
    })
}

#[derive(Default)]
pub(super) struct History {
    sales: HashMap<(i32, bool, i32), Trace>,
    selected: Option<i32>,
    floors: HashMap<(i32, bool), Trace>,
    pub unavailable: bool,
}

impl History {
    pub(super) fn at(&self, row: Subject, key: &str) -> Option<&Trace> {
        if key == FLOOR {
            self.floors.get(&(row.item_id, row.hq))
        } else {
            self.sales
                .get(&(row.item_id, row.hq, self.selected.or(row.world)?))
        }
    }

    pub(super) async fn load_in(
        locale: Locale,
        state: &WebState,
        api: &SsrApi,
        market: &str,
        columns: &[(&str, &str)],
        rows: &[Subject],
    ) -> Self {
        let sales = columns.iter().any(|c| matches!(c.0, TREND | DRIFT));
        let floors = columns.iter().any(|c| c.0 == FLOOR);
        if (!sales && !floors) || rows.is_empty() {
            return Self::default();
        }
        let selected = state
            .world_helper
            .lookup_world_by_name(market)
            .and_then(|choice| choice.as_world().map(|world| world.id));
        let sell = async {
            let mut out = HashMap::new();
            if !sales {
                return Some(out);
            }
            let mut keys = rows
                .iter()
                .filter(|r| r.prices_loaded)
                .filter_map(|row| {
                    let world = selected.or(row.world)?;
                    Some((row.item_id, u8::from(row.hq), world))
                })
                .collect::<Vec<_>>();
            keys.sort_unstable();
            keys.dedup();
            if keys.is_empty() {
                return Some(out);
            }
            let _permit = shared_heavy_semaphore().acquire().await.ok()?;
            for chunk in keys.chunks(crate::market_client::MAX_PRICE_IDS) {
                for series in state.market_client.weekly_sparklines(chunk).await.ok()? {
                    let name = world_name_by_id(&state.world_helper, series.world_id);
                    if let Some(line) = trace_in(
                        locale,
                        series.item_id,
                        series.hq != 0,
                        &name,
                        &series.points,
                        false,
                    ) {
                        out.insert((series.item_id, series.hq != 0, series.world_id), line);
                    }
                }
            }
            Some(out)
        };
        let book = async {
            let mut out = HashMap::new();
            if !floors {
                return (out, false);
            }
            let keys = rows
                .iter()
                .filter(|r| r.prices_loaded)
                .map(|row| (row.item_id, row.hq))
                .collect::<Vec<_>>();
            let mut failed = false;
            // Respect the endpoint's per-request limit and concurrent scans.
            for request in floor_batches(&keys, chrono::Utc::now().timestamp()) {
                let Some(batch) = floor_batch(api, market, request).await else {
                    failed = true;
                    continue;
                };
                for series in batch.series {
                    if let Some(line) = trace_in(
                        locale,
                        series.item_id,
                        series.hq,
                        market,
                        &floor_points(&series),
                        true,
                    ) {
                        out.insert((series.item_id, series.hq), line);
                    }
                }
            }
            (out, failed)
        };
        let (data, (floors, failed)) = tokio::join!(sell, book);
        Self {
            selected,
            unavailable: failed || data.is_none(),
            sales: data.unwrap_or_default(),
            floors,
        }
    }
}

async fn floor_batch(
    api: &SsrApi,
    market: &str,
    body: FloorHistoryRequest,
) -> Option<FloorHistoryBatch> {
    let path = format!("/api/v1/floor_history/{market}");
    let (status, bytes) = api
        .request(
            Method::POST,
            &path,
            HeaderMap::new(),
            Some(serde_json::to_string(&body).ok()?),
        )
        .await
        .ok()?;
    if !status.is_success() {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

#[component]
pub(super) async fn chart_cell(
    cx: &Cx,
    key: &str,
    label: &str,
    trace: Option<&Trace>,
) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <td data-column=(label) data-field=(key)>
            if let Some(line)=trace {
                let plot = key != DRIFT && !line.points.is_empty();
                <a class=(line.class) href=(&line.url) aria-label=(&line.summary) title=((!plot).then_some(line.summary.as_str()))>
                    if plot {
                        <svg class="tc-spark" viewBox="-2 -1 124 30" aria-hidden="true" data-spark=(&line.prices) data-daily=((key == FLOOR).then_some("true"))><polyline points=(&line.points) fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round" stroke-linecap="round"></polyline></svg>
                    } else { (&line.delta) }
                </a>
            } else {
                <span class="tc-dim">"—"</span>
            }
        </td>
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trend_gaps_are_not_free_sales_and_a_single_observation_has_no_change() {
        let line = trace(5057, false, "Aether", &[0, 150, 0, 120, 0], true).unwrap();
        assert_eq!(line.delta, "-20.0%");
        assert_eq!(line.points, "0,2 120,26");
        assert_eq!(line.prices, "0,150,0,120,0");
        assert!(line.summary.contains("2 observations across 3 days"));
        assert!(line.url.contains("5057?quality=nq&period=30"));
        assert!(trace(5057, false, "Aether", &[0, 0], true).is_none());
        let single = trace(5057, true, "Gilgamesh", &[0, 115, 0], false).unwrap();
        assert!(single.points.is_empty());
        assert_eq!(single.delta, "—");
        assert!(single.summary.contains("115 gil"));
        assert!(single.url.contains("quality=hq&period=7"));
        assert_eq!(home::sparkline(&[7, 0, 7]), "0,14 120,14");
    }
    #[test]
    fn chart_fields_are_rendered_but_do_not_drive_global_ranking() {
        for (id, _) in ultros_app::market_report::visible_columns() {
            assert!(is_chart(id));
            assert!(report::columns().any(|f| f.0 == id));
            assert!(ultros_app::market_report::field(id).is_none());
        }
    }
}
