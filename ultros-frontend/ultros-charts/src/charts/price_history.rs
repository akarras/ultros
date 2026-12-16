//! Layout for the sale-history market chart: a VWAP line per series with
//! the raw sales as dimmed dots behind it, and a volume lane along the
//! bottom. One function builds the whole picture so the server PNG and the
//! web chart (PR 2) can never drift apart.
//!
//! All bucketing and world-hierarchy grouping happens server-side now (see
//! `ultros_api_types::price_series`); this layout only resolves series ids
//! to display names, lays out geometry, and draws.

use std::collections::BTreeMap;

use chrono::{NaiveDateTime, TimeDelta};
use itertools::Itertools;
use ultros_api_types::floor_history::FloorHistory;
use ultros_api_types::price_series::{PriceBucket, PriceSeries, SeriesGroup};
use ultros_api_types::world_helper::{AnySelector, WorldHelper};

use crate::charts::ChartMode;
use crate::data::grouping::GroupLevel;
use crate::data::stats::{median, robust_price_domain};
use crate::data::trend::least_squares;
use crate::scale::{LinearScale, TimeScale, format_percent, short_number};
use crate::scene::{Color, Node, Scene, Stroke, TextAnchor, estimate_text_width};
use crate::svg::{band_path_d, dots_path_d, rects_path_d, vlines_path_d};
use crate::theme::Theme;

/// Buckets with fewer sale rows than this render as a wick-only tick in
/// candle mode: "range known, direction unknown". Two sales do not make an
/// open/close trend.
pub const MIN_CANDLE_SALES: u32 = 3;

#[derive(Clone, Debug)]
pub struct PriceChartOptions {
    pub width: f32,
    pub height: f32,
    pub show_market_average: bool,
    pub show_trendline: bool,
    pub show_volume: bool,
    /// Drawn in the title row, so only meaningful when `title` is set
    /// (the web chart renders its legend as HTML chips instead).
    pub show_legend: bool,
    /// Card title (item name); `None` hides the title row (web — the page
    /// already shows the item name).
    pub title: Option<String>,
    /// `data:image/png;base64,…` icon shown beside the title.
    pub icon_data_uri: Option<String>,
    /// User-selected day window (7/30/90); `None`/0 = derive from data span.
    pub days_range: Option<i32>,
    /// Ignored: grouping is now decided server-side and carried on the
    /// `PriceSeries` payload (`series.group`), which is authoritative. Kept
    /// on the struct because the frontend still sets it (Task 13 wires the
    /// request, not this layout).
    pub group_level: Option<GroupLevel>,
    /// Shift applied to axis/tooltip LABELS so the browser can show
    /// viewer-local times. Bucket boundaries and geometry stay UTC-aligned;
    /// keep 0 for SSR and PNG so server and first client render agree.
    pub utc_offset_minutes: i32,
    /// Series names the user hid via the legend. They stay in the model's
    /// `series` metadata (flagged `hidden`) but draw nothing, feed no hover
    /// values, and don't influence the axes.
    pub hidden_series: Vec<String>,
    /// Price-lane rendering mode. `Density` falls back to `Price` here —
    /// density has its own layout and payload.
    pub mode: crate::charts::ChartMode,
    /// Patch milestone bands (spec 4); empty = off. See
    /// [`crate::charts::MilestoneSpec`] for the contract (sorted, includes
    /// the latest patch before the window).
    pub milestones: Vec<crate::charts::MilestoneSpec>,
    /// Rebase every series to 0% at its first plotted bucket (spec 3's
    /// "Index to % change"). Honoured in `Price` mode only; the y-axis
    /// becomes percent and gil-valued overlays (market average, trendline,
    /// raw dots) are suppressed as meaningless on that axis.
    pub index_to_percent: bool,
    /// Scope-wide observed listing state, drawn on the same gil axis as sales.
    /// Not applied to percent-indexed charts or density/grid layouts.
    pub listing_floor: Option<FloorHistory>,
    /// Exact requested window, shared by sales and listing observations.
    pub time_range: Option<(i64, i64)>,
    /// War spans (unix seconds, `[start, end)`) shaded behind the series.
    /// Empty = off, so exports and every other caller are unchanged.
    pub war_spans: Vec<(i64, i64)>,
    pub theme: Theme,
}

impl Default for PriceChartOptions {
    fn default() -> Self {
        Self {
            width: 960.0,
            height: 540.0,
            show_market_average: true,
            show_trendline: false,
            show_volume: true,
            show_legend: true,
            title: None,
            icon_data_uri: None,
            days_range: None,
            group_level: None,
            utc_offset_minutes: 0,
            hidden_series: Vec::new(),
            mode: crate::charts::ChartMode::Price,
            milestones: Vec::new(),
            index_to_percent: false,
            listing_floor: None,
            time_range: None,
            war_spans: Vec::new(),
            theme: Theme::dark_card(),
        }
    }
}

/// Trim a segment to the horizontal band `[y_top, y_bottom]`, preserving
/// slope — used to keep the trendline inside the price lane.
fn clip_segment_to_band(
    (x1, y1): (f32, f32),
    (x2, y2): (f32, f32),
    y_top: f32,
    y_bottom: f32,
) -> Option<((f32, f32), (f32, f32))> {
    if y1 == y2 {
        return (y1 >= y_top && y1 <= y_bottom).then_some(((x1, y1), (x2, y2)));
    }
    let t_for = |y: f32| (y - y1) / (y2 - y1);
    let (ta, tb) = (t_for(y_top), t_for(y_bottom));
    let (t_min, t_max) = if ta < tb { (ta, tb) } else { (tb, ta) };
    let t0 = t_min.max(0.0);
    let t1 = t_max.min(1.0);
    if t0 >= t1 {
        return None;
    }
    let point_at = |t: f32| (x1 + t * (x2 - x1), y1 + t * (y2 - y1));
    Some((point_at(t0), point_at(t1)))
}

#[derive(Clone, Debug, PartialEq)]
pub struct SeriesInfo {
    pub name: String,
    pub color: Color,
    /// True when the user hid this series via the legend; it stays listed so
    /// the legend can offer un-hiding.
    pub hidden: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChartStats {
    pub n: usize,
    pub market_average: Option<i32>,
    pub median: Option<i32>,
    pub min: i32,
    pub max: i32,
}

/// One hoverable time bucket: pixel x of the bucket center, a display label
/// (already offset to viewer time), per-series `(y_px, vwap)` (None where a
/// series has no sales in the bucket), and total volume.
#[derive(Clone, Debug, PartialEq)]
pub struct HoverBucket {
    /// Bucket start, unix seconds.
    pub ts: i64,
    pub x: f32,
    pub label: String,
    pub series_values: Vec<Option<(f32, f64)>>,
    pub volume: i64,
    pub listing_floor: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HoverModel {
    /// Vertical extent for the crosshair line.
    pub plot_top: f32,
    pub plot_bottom: f32,
    /// Sorted by x ascending.
    pub buckets: Vec<HoverBucket>,
}

impl HoverModel {
    /// Index of the bucket whose center is closest to pixel `x`.
    pub fn nearest_index(&self, x: f32) -> Option<usize> {
        if self.buckets.is_empty() {
            return None;
        }
        let i = self.buckets.partition_point(|b| b.x < x);
        if i == 0 {
            return Some(0);
        }
        if i >= self.buckets.len() {
            return Some(self.buckets.len() - 1);
        }
        if (x - self.buckets[i - 1].x) <= (self.buckets[i].x - x) {
            Some(i - 1)
        } else {
            Some(i)
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PriceChartModel {
    /// Excludes the volume pane. Empty and percentage plots have no gil axis.
    pub gil_axis: Option<crate::scale::GilAxis>,
    pub scene: Scene,
    pub hover: HoverModel,
    pub series: Vec<SeriesInfo>,
    pub stats: Option<ChartStats>,
    /// The level the server actually grouped at (`series.group`, mapped).
    pub group_level: GroupLevel,
    /// `TimeScale` start/end in unix seconds, so panes under the chart can
    /// share its x axis exactly. `None` when nothing was drawn.
    pub time_domain: Option<(i64, i64)>,
}

/// One `PriceSeriesEntry` resolved to a display name, dropping ids the
/// world helper doesn't recognize.
struct ResolvedSeries {
    id: i32,
    name: String,
    buckets: Vec<PriceBucket>,
}

/// Map a raw sale's world id up to the id space of `group` (world id
/// unchanged; datacenter/region id of the world it belongs to) — the same
/// hierarchy walk the server used to build `series.series`, needed here only
/// to bucket `series.raw` sales back onto their series for the dot layer.
fn series_id_for_world(
    world_helper: &WorldHelper,
    group: SeriesGroup,
    world_id: i32,
) -> Option<i32> {
    match group {
        SeriesGroup::World => Some(world_id),
        SeriesGroup::Datacenter => world_helper
            .lookup_selector(AnySelector::World(world_id))
            .and_then(|r| r.as_world())
            .map(|w| w.datacenter_id),
        SeriesGroup::Region => {
            let world = world_helper
                .lookup_selector(AnySelector::World(world_id))
                .and_then(|r| r.as_world())?;
            let datacenter = world_helper
                .lookup_selector(AnySelector::Datacenter(world.datacenter_id))
                .and_then(|r| r.as_datacenter())?;
            Some(datacenter.region_id)
        }
    }
}

/// Resolve the last observed listing state at a time, preserving empty boards
/// and refusing to extrapolate beyond the response's observation window.
fn listing_at(floor: &FloorHistory, timestamp: i64) -> Option<u32> {
    if timestamp < floor.from || timestamp > floor.to {
        return None;
    }
    floor
        .points
        .iter()
        .rev()
        .find(|p| p.timestamp <= timestamp)
        .and_then(|p| p.price)
        .filter(|p| *p > 0)
}

fn listing_paths(
    floor: &FloorHistory,
    time: &TimeScale,
    price: &LinearScale,
    from: NaiveDateTime,
    to: NaiveDateTime,
) -> Vec<String> {
    let mut points = BTreeMap::new();
    points.insert(from, listing_at(floor, from.and_utc().timestamp()));
    for p in &floor.points {
        if let Some(ts) = chrono::DateTime::from_timestamp(p.timestamp, 0).map(|t| t.naive_utc())
            && ts >= from
            && ts <= to
        {
            points.insert(ts, p.price.filter(|p| *p > 0));
        }
    }
    // Stop exactly at the source window; do not draw a stale price to the
    // end of a longer sales window.
    let end = chrono::DateTime::from_timestamp(floor.to, 0)
        .map(|t| t.naive_utc())
        .unwrap_or(to)
        .min(to);
    if end >= from {
        points.insert(end, listing_at(floor, end.and_utc().timestamp()));
    }
    let mut paths = Vec::new();
    let mut path = String::new();
    for (ts, value) in points {
        let x = time.scale(ts);
        if let Some(value) = value {
            let y = price.scale(f64::from(value));
            if path.is_empty() {
                path = format!("M{x:.2},{y:.2}");
            } else {
                path.push_str(&format!(" H{x:.2} V{y:.2}"));
            }
        } else if !path.is_empty() {
            path.push_str(&format!(" H{x:.2}"));
            paths.push(std::mem::take(&mut path));
        }
    }
    if !path.is_empty() {
        paths.push(path);
    }
    paths
}

pub fn build_price_history_chart(
    world_helper: &WorldHelper,
    series: &PriceSeries,
    options: &PriceChartOptions,
) -> PriceChartModel {
    let theme = &options.theme;
    let mut scene = Scene {
        width: options.width,
        height: options.height,
        background: theme.background,
        font_family: theme.font_family.clone(),
        nodes: Vec::new(),
    };

    let group_level = GroupLevel::from(series.group);
    let bucket_secs = series.bucket_seconds;

    let mut resolved: Vec<ResolvedSeries> = series
        .series
        .iter()
        .filter_map(|entry| {
            let selector = match series.group {
                SeriesGroup::Region => AnySelector::Region(entry.id),
                SeriesGroup::Datacenter => AnySelector::Datacenter(entry.id),
                SeriesGroup::World => AnySelector::World(entry.id),
            };
            let name = world_helper
                .lookup_selector(selector)?
                .get_name()
                .to_string();
            Some(ResolvedSeries {
                id: entry.id,
                name,
                buckets: entry.buckets.clone(),
            })
        })
        .collect();
    resolved.sort_by(|a, b| a.name.cmp(&b.name));

    let is_hidden = |name: &str| options.hidden_series.iter().any(|h| h == name);
    let series_info: Vec<SeriesInfo> = resolved
        .iter()
        .enumerate()
        .map(|(index, s)| SeriesInfo {
            name: s.name.clone(),
            color: theme.palette[index % theme.palette.len()],
            hidden: is_hidden(&s.name),
        })
        .collect();
    let series_color = |index: usize| theme.palette[index % theme.palette.len()];

    // User-hidden plus mode-suppressed: modes with a series cap draw only
    // the first `cap` visible series (spec: "shows only the first and
    // surfaces a hint"). Suppressed series stay in `series_info` so the
    // legend and the frontend hint can still name them. Axes, stats, volume
    // and hover all consult this vector so they reflect what is drawn.
    let mut draw_hidden: Vec<bool> = series_info.iter().map(|s| s.hidden).collect();
    if let Some(cap) = options.mode.series_cap() {
        let mut seen = 0usize;
        for slot in draw_hidden.iter_mut() {
            if !*slot {
                seen += 1;
                if seen > cap {
                    *slot = true;
                }
            }
        }
    }
    let visible_count = draw_hidden.iter().filter(|h| !**h).count();

    let all_visible_buckets = || {
        resolved
            .iter()
            .enumerate()
            .filter(|(i, _)| !draw_hidden[*i])
            .flat_map(|(_, s)| s.buckets.iter())
    };

    // ── Indexed % change ────────────────────────────────────────────────
    // Each visible series rebases to its first plotted bucket; a series
    // without a priceable bucket keeps raw values (it draws nothing anyway).
    let percent = options.index_to_percent && options.mode == ChartMode::Price;
    let percent_bases: Vec<Option<f64>> = resolved
        .iter()
        .enumerate()
        .map(|(index, s)| {
            (percent && !draw_hidden[index])
                .then(|| s.buckets.iter().find_map(|b| b.vwap()))
                .flatten()
                .filter(|base| *base > 0.0)
        })
        .collect();
    let series_value = |index: usize, vwap: f64| -> f64 {
        match percent_bases.get(index).copied().flatten() {
            Some(base) => (vwap / base - 1.0) * 100.0,
            None => vwap,
        }
    };

    let floor = options
        .listing_floor
        .as_ref()
        .filter(|_| !percent && options.mode != ChartMode::Density);
    let floor_times = floor
        .into_iter()
        .flat_map(|f| &f.points)
        .filter(|p| p.price.is_some_and(|price| price > 0))
        .filter_map(|p| chrono::DateTime::from_timestamp(p.timestamp, 0).map(|t| t.naive_utc()));
    let Some((mut first_ts, mut last_ts)) = all_visible_buckets()
        .map(|b| b.ts)
        .chain(floor_times)
        .minmax()
        .into_option()
    else {
        scene.nodes.push(Node::Text {
            x: options.width / 2.0,
            y: options.height / 2.0,
            content: "No recent sales".to_string(),
            size: 22.0,
            color: theme.text_muted,
            anchor: TextAnchor::Middle,
            bold: false,
        });
        return PriceChartModel {
            gil_axis: None,
            scene,
            hover: HoverModel {
                plot_top: 0.0,
                plot_bottom: 0.0,
                buckets: Vec::new(),
            },
            series: series_info,
            stats: None,
            group_level,
            time_domain: None,
        };
    };
    if let Some((from, to)) = options.time_range.filter(|(from, to)| from < to)
        && let (Some(from), Some(to)) = (
            chrono::DateTime::from_timestamp(from, 0),
            chrono::DateTime::from_timestamp(to, 0),
        )
    {
        first_ts = from.naive_utc();
        last_ts = to.naive_utc();
    }
    let (min_price, max_price) = all_visible_buckets()
        .flat_map(|b| [b.low, b.high])
        .minmax()
        .into_option()
        .unwrap_or((0, 0));

    let stats = {
        let n: usize = all_visible_buckets().map(|b| b.sales as usize).sum();
        let total_gil: i64 = all_visible_buckets().map(|b| b.gil).sum();
        let total_units: i64 = all_visible_buckets().map(|b| b.units).sum();
        let market_average = (total_units > 0).then(|| (total_gil / total_units) as i32);
        let p50s: Vec<i32> = all_visible_buckets().map(|b| b.p50).collect();
        (n > 0).then_some(ChartStats {
            n,
            market_average,
            median: median(&p50s),
            min: min_price,
            max: max_price,
        })
    };

    // ── Geometry ────────────────────────────────────────────────────────
    let title_height = if options.title.is_some() { 56.0 } else { 12.0 };
    let margin_left = 68.0;
    let margin_right = 16.0;
    let margin_bottom = 32.0;
    let plot_left = margin_left;
    let plot_right = options.width - margin_right;
    let plot_top = title_height;
    let plot_bottom = options.height - margin_bottom;
    let plot_height = plot_bottom - plot_top;
    let (volume_top, price_bottom) = if options.show_volume {
        let volume_height = plot_height * 0.22;
        (
            plot_bottom - volume_height,
            plot_bottom - volume_height - 10.0,
        )
    } else {
        (plot_bottom, plot_bottom)
    };

    let time = TimeScale::new(first_ts, last_ts, (plot_left, plot_right));

    for &(start, end) in &options.war_spans {
        let (Some(a), Some(b)) = (
            chrono::DateTime::from_timestamp(start, 0),
            chrono::DateTime::from_timestamp(end, 0),
        ) else {
            continue;
        };
        let x0 = time.scale(a.naive_utc()).clamp(plot_left, plot_right);
        let x1 = time.scale(b.naive_utc()).clamp(plot_left, plot_right);
        if x1 > x0 {
            scene.nodes.push(Node::Rect {
                x: x0,
                y: plot_top,
                width: x1 - x0,
                height: price_bottom - plot_top,
                rx: 0.0,
                fill: Color::rgb(227, 73, 72).with_alpha(0.12),
            });
        }
    }

    // Don't anchor the price axis at zero: gil prices cluster far above it
    // and the signal is the variation. `robust_price_domain` also keeps a
    // laundered sale from flattening the rest of the history against the
    // floor (#1068) — which means marks derived from raw `low`/`high` can now
    // land outside the lane, so everything below clips to `plot_top..
    // price_bottom`. In % mode the domain comes from the rebased values
    // instead, and may go negative.
    let mut price_domain = if percent {
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for (index, s) in resolved.iter().enumerate() {
            if draw_hidden[index] {
                continue;
            }
            for b in &s.buckets {
                if let Some(v) = b.vwap() {
                    let v = series_value(index, v);
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
            }
        }
        if lo.is_finite() && hi.is_finite() {
            let pad = ((hi - lo) * 0.05).max(0.1);
            (lo - pad, hi + pad)
        } else {
            (0.0, 1.0)
        }
    } else {
        robust_price_domain(all_visible_buckets()).unwrap_or((0.0, 1.0))
    };
    if let Some(floor) = floor {
        let mut prices: Vec<f64> = floor
            .points
            .iter()
            .filter(|p| {
                p.timestamp >= first_ts.and_utc().timestamp()
                    && p.timestamp <= last_ts.and_utc().timestamp()
            })
            .filter_map(|p| p.price.filter(|price| *price > 0).map(f64::from))
            .collect();
        if let Some(seed) = listing_at(floor, first_ts.and_utc().timestamp()) {
            prices.push(f64::from(seed));
        }
        if let Some((lo, hi)) = prices.into_iter().minmax().into_option() {
            let pad = ((hi - lo) * 0.05).max(hi * 0.02).max(1.0);
            let floor_domain = ((lo - pad).max(0.0), hi + pad);
            price_domain = if stats.is_none() {
                floor_domain
            } else {
                (
                    price_domain.0.min(floor_domain.0),
                    price_domain.1.max(floor_domain.1),
                )
            };
        }
    }
    let price = LinearScale::new(price_domain, (price_bottom, plot_top));

    // ── Patch milestone bands (behind everything, spec 4) ───────────────
    // Each spec starts a band tinted by its expansion's hue, alternating
    // lightness between consecutive patches so neighbours separate without
    // a line; a single edge line marks expansion boundaries. Bands clamp to
    // the visible window; the caller includes the latest patch released
    // before the window so the leading stretch is tinted too. Nothing is
    // drawn over the data, so bands compose with candles and ribbons
    // identically.
    if !options.milestones.is_empty() {
        let mut parity_ex = u8::MAX;
        let mut parity = false;
        for (i, spec) in options.milestones.iter().enumerate() {
            // Alternation follows the patch sequence, not the render set,
            // so a band half-outside the window still alternates correctly
            // against its neighbour.
            if spec.ex_version == parity_ex {
                parity = !parity;
            } else {
                parity_ex = spec.ex_version;
                parity = false;
            }
            let band_end = options
                .milestones
                .get(i + 1)
                .map(|next| next.start)
                .unwrap_or(last_ts)
                .min(last_ts);
            let band_start = spec.start.max(first_ts);
            if band_end <= band_start {
                continue;
            }
            let x1 = time.scale(band_start);
            let x2 = time.scale(band_end);
            let hue =
                theme.expansion_hues[spec.ex_version as usize % theme.expansion_hues.len().max(1)];
            scene.nodes.push(Node::Rect {
                x: x1,
                y: plot_top,
                width: x2 - x1,
                height: plot_bottom - plot_top,
                rx: 0.0,
                fill: hue.with_alpha(if parity { 0.09 } else { 0.05 }),
            });
            if spec.version.is_multiple_of(100) && spec.start > first_ts && spec.start < last_ts {
                scene.nodes.push(Node::Line {
                    x1,
                    y1: plot_top,
                    x2: x1,
                    y2: plot_bottom,
                    stroke: Stroke {
                        color: theme.text_muted.with_alpha(0.35),
                        width: 1.0,
                        dash: None,
                    },
                });
            }
            if x2 - x1 >= 48.0 {
                scene.nodes.push(Node::Text {
                    x: (x1 + x2) / 2.0,
                    y: plot_top + 14.0,
                    content: ultros_api_types::game_history::version_label(spec.version),
                    size: 12.0,
                    color: theme.text_muted.with_alpha(0.8),
                    anchor: TextAnchor::Middle,
                    bold: false,
                });
            }
        }
    }

    // ── Grid + axis labels ──────────────────────────────────────────────
    for tick in price.ticks(5) {
        let y = price.scale(tick);
        scene.nodes.push(Node::Line {
            x1: plot_left,
            y1: y,
            x2: plot_right,
            y2: y,
            stroke: Stroke {
                color: theme.grid,
                width: 1.0,
                dash: None,
            },
        });
        scene.nodes.push(Node::Text {
            x: plot_left - 8.0,
            y: y + 4.0,
            content: if percent {
                format_percent(tick)
            } else {
                short_number(tick.round() as i32)
            },
            size: 13.0,
            color: theme.text_muted,
            anchor: TextAnchor::End,
            bold: false,
        });
    }
    let x_tick_target = ((options.width / 150.0) as usize).clamp(3, 8);
    for tick in time.ticks(x_tick_target, options.utc_offset_minutes) {
        let x = time.scale(tick.ts);
        scene.nodes.push(Node::Text {
            x,
            y: plot_bottom + 20.0,
            content: tick.label,
            size: 13.0,
            color: theme.text_muted,
            anchor: TextAnchor::Middle,
            bold: false,
        });
    }

    // ── Volume lane ─────────────────────────────────────────────────────
    let mut volume_by_bucket: BTreeMap<NaiveDateTime, i64> = BTreeMap::new();
    for bucket in all_visible_buckets() {
        *volume_by_bucket.entry(bucket.ts).or_insert(0) += bucket.units;
    }
    if options.show_volume
        && let Some(max_volume) = volume_by_bucket.values().copied().max()
    {
        let volume = LinearScale::new((0.0, max_volume as f64), (plot_bottom, volume_top));
        let bucket_px =
            time.scale(first_ts + TimeDelta::seconds(bucket_secs)) - time.scale(first_ts);
        let bar_width = (bucket_px * 0.8).max(1.0);
        for (&start, &quantity) in &volume_by_bucket {
            let center = start + TimeDelta::seconds(bucket_secs / 2);
            let x = time.scale(center);
            let left = (x - bar_width / 2.0).max(plot_left);
            let right = (x + bar_width / 2.0).min(plot_right);
            if right <= left {
                continue;
            }
            let top = volume.scale(quantity as f64);
            scene.nodes.push(Node::Rect {
                x: left,
                y: top,
                width: right - left,
                height: (plot_bottom - top).max(1.0),
                rx: 1.0,
                fill: theme.volume.with_alpha(0.7),
            });
        }
    }

    // ── Raw sale dots (under the lines, Price mode only) ────────────────
    // Only drawn when the payload carries individual sales — dense windows
    // omit `raw` and show only the VWAP lines. Candle/Range modes already
    // express intra-bucket spread, so dots would be noise there.
    if options.mode == ChartMode::Price
        && !percent
        && let Some(raw) = &series.raw
    {
        for (index, s) in resolved.iter().enumerate() {
            if draw_hidden[index] {
                continue;
            }
            let color = series_color(index);
            let points: Vec<(f32, f32)> = raw
                .iter()
                .filter(|sale| {
                    series_id_for_world(world_helper, series.group, sale.world_id) == Some(s.id)
                })
                .filter_map(|sale| {
                    let y = price.scale(sale.price_per_item as f64);
                    // Dropped rather than clamped: an outlying sale pinned to
                    // the edge of the lane would claim a price it never had.
                    // `stats.max`/`stats.min` still report the true extremes.
                    (y >= plot_top && y <= price_bottom).then(|| (time.scale(sale.sold_date), y))
                })
                .collect();
            if let Some(d) = dots_path_d(&points, 2.0) {
                scene.nodes.push(Node::Path {
                    d,
                    fill: Some(color.with_alpha(0.35)),
                    stroke: None,
                });
            }
        }
    }

    // ── Hover values (every mode) ───────────────────────────────────────
    // Hover values are VWAP in every mode — the tooltip's one number stays
    // consistent as the user flips modes.
    let mut hover_map: BTreeMap<NaiveDateTime, Vec<Option<(f32, f64)>>> = BTreeMap::new();
    for (index, s) in resolved.iter().enumerate() {
        if draw_hidden[index] {
            continue;
        }
        for bucket in &s.buckets {
            let Some(vwap) = bucket.vwap() else {
                continue;
            };
            let value = series_value(index, vwap);
            hover_map
                .entry(bucket.ts)
                .or_insert_with(|| vec![None; resolved.len()])[index] =
                Some((price.scale(value), value));
        }
    }

    // ── Price lane, per mode ────────────────────────────────────────────
    let half_bucket = TimeDelta::seconds(bucket_secs / 2);
    match options.mode {
        ChartMode::Price | ChartMode::Density => {
            // VWAP polyline per series, area fill when a single series is
            // visible. (`Density` never reaches this layout in practice —
            // it has its own — but falls back to Price rendering if it does.)
            for (index, s) in resolved.iter().enumerate() {
                if draw_hidden[index] {
                    continue;
                }
                let color = series_color(index);
                let line: Vec<(f32, f32)> = s
                    .buckets
                    .iter()
                    .filter_map(|b| {
                        b.vwap().map(|v| {
                            (
                                time.scale(b.ts + half_bucket),
                                price
                                    .scale(series_value(index, v))
                                    .clamp(plot_top, price_bottom),
                            )
                        })
                    })
                    .collect();
                if line.len() > 1 {
                    if visible_count == 1 {
                        scene.nodes.push(Node::Area {
                            points: line.clone(),
                            baseline_y: price_bottom,
                            fill: color.with_alpha(0.08),
                        });
                    }
                    scene.nodes.push(Node::Polyline {
                        points: line,
                        stroke: Stroke {
                            color,
                            width: 2.0,
                            dash: None,
                        },
                    });
                }
            }
        }
        ChartMode::Candles => {
            if let Some((_, s)) = resolved.iter().enumerate().find(|(i, _)| !draw_hidden[*i]) {
                let bucket_px =
                    time.scale(first_ts + TimeDelta::seconds(bucket_secs)) - time.scale(first_ts);
                let body_w = (bucket_px * 0.6).clamp(1.5, 18.0);
                let mut up: Vec<(f32, f32, f32, f32)> = Vec::new();
                let mut down: Vec<(f32, f32, f32, f32)> = Vec::new();
                let mut wicks: Vec<(f32, f32, f32)> = Vec::new();
                for b in &s.buckets {
                    let x = time.scale(b.ts + half_bucket);
                    // Trim to the lane and drop the mark entirely when the
                    // bucket sits wholly off-axis, rather than smearing it
                    // along the edge.
                    if let Some(((_, y_high), (_, y_low))) = clip_segment_to_band(
                        (x, price.scale(b.high as f64)),
                        (x, price.scale(b.low as f64)),
                        plot_top,
                        price_bottom,
                    ) {
                        wicks.push((x, y_high, y_low));
                    }
                    if b.sales < MIN_CANDLE_SALES {
                        continue; // wick-only tick: range known, direction unknown
                    }
                    let Some(((_, y_open), (_, y_close))) = clip_segment_to_band(
                        (x, price.scale(b.open as f64)),
                        (x, price.scale(b.close as f64)),
                        plot_top,
                        price_bottom,
                    ) else {
                        continue;
                    };
                    let height = (y_open - y_close).abs().max(1.2);
                    let rect = (
                        x - body_w / 2.0,
                        // The 1.2px floor can push a body that was clipped
                        // flush to the bottom back out of the lane.
                        y_open.min(y_close).min(price_bottom - height).max(plot_top),
                        body_w,
                        height,
                    );
                    if b.close >= b.open {
                        up.push(rect);
                    } else {
                        down.push(rect);
                    }
                }
                if let Some(d) = vlines_path_d(&wicks) {
                    scene.nodes.push(Node::Path {
                        d,
                        fill: None,
                        stroke: Some(Stroke {
                            color: theme.text_muted.with_alpha(0.8),
                            width: 1.0,
                            dash: None,
                        }),
                    });
                }
                if let Some(d) = rects_path_d(&up) {
                    scene.nodes.push(Node::Path {
                        d,
                        fill: Some(theme.candle_up),
                        stroke: None,
                    });
                }
                if let Some(d) = rects_path_d(&down) {
                    scene.nodes.push(Node::Path {
                        d,
                        fill: Some(theme.candle_down),
                        stroke: None,
                    });
                }
            }
        }
        ChartMode::Range => {
            let visible: Vec<usize> = (0..resolved.len()).filter(|i| !draw_hidden[*i]).collect();
            // Ribbon edges and the median line clamp to the lane: a filled
            // band running to the edge reads as "continues past the view",
            // which is exactly what happened.
            let curve = |s: &ResolvedSeries, f: fn(&PriceBucket) -> i32| -> Vec<(f32, f32)> {
                s.buckets
                    .iter()
                    .map(|b| {
                        (
                            time.scale(b.ts + half_bucket),
                            price.scale(f(b) as f64).clamp(plot_top, price_bottom),
                        )
                    })
                    .collect()
            };
            // Bands for every drawn series first, medians after, so the p50
            // lines always read on top of both ribbons.
            for &i in &visible {
                let s = &resolved[i];
                let color = series_color(i);
                if let Some(d) = band_path_d(&curve(s, |b| b.high), &curve(s, |b| b.low)) {
                    scene.nodes.push(Node::Path {
                        d,
                        fill: Some(color.with_alpha(0.08)),
                        stroke: None,
                    });
                }
                if let Some(d) = band_path_d(&curve(s, |b| b.p75), &curve(s, |b| b.p25)) {
                    scene.nodes.push(Node::Path {
                        d,
                        fill: Some(color.with_alpha(0.20)),
                        stroke: None,
                    });
                }
            }
            for &i in &visible {
                let s = &resolved[i];
                let p50 = curve(s, |b| b.p50);
                if p50.len() > 1 {
                    scene.nodes.push(Node::Polyline {
                        points: p50,
                        stroke: Stroke {
                            color: series_color(i),
                            width: 2.0,
                            dash: None,
                        },
                    });
                }
            }
        }
    }

    // ── Overlays ────────────────────────────────────────────────────────
    if options.show_market_average
        && !percent
        && let Some(market_average) = stats.as_ref().and_then(|s| s.market_average)
    {
        let y = price.scale(market_average as f64);
        // The average is gil-weighted, so a laundered sale can drag it off
        // the axis. Drawing it clamped to an edge would misstate it; the
        // caption already carries the number.
        if y >= plot_top && y <= price_bottom {
            scene.nodes.push(Node::Line {
                x1: plot_left,
                y1: y,
                x2: plot_right,
                y2: y,
                stroke: Stroke {
                    color: theme.market_average.with_alpha(0.9),
                    width: 1.5,
                    dash: Some((2.0, 4.0)),
                },
            });
        }
    }
    if options.show_trendline && !percent {
        let points: Vec<(f64, f64)> = all_visible_buckets()
            .filter_map(|b| {
                b.vwap().map(|vwap| {
                    let center_ts = b.ts.and_utc().timestamp() as f64 + bucket_secs as f64 / 2.0;
                    (center_ts, vwap)
                })
            })
            .collect();
        if let Some((slope, intercept)) = least_squares(&points) {
            let x1 = first_ts.and_utc().timestamp() as f64;
            let x2 = last_ts.and_utc().timestamp() as f64;
            let start = (time.scale(first_ts), price.scale(intercept + slope * x1));
            let end = (time.scale(last_ts), price.scale(intercept + slope * x2));
            if let Some(((x1, y1), (x2, y2))) =
                clip_segment_to_band(start, end, plot_top, price_bottom)
            {
                scene.nodes.push(Node::Line {
                    x1,
                    y1,
                    x2,
                    y2,
                    stroke: Stroke {
                        color: theme.trend.with_alpha(0.8),
                        width: 1.5,
                        dash: Some((6.0, 4.0)),
                    },
                });
            }
        }
    }

    // ── Title row: icon + title left, legend chips right ───────────────
    if let Some(title) = &options.title {
        let mut x = 16.0;
        if let Some(icon) = &options.icon_data_uri {
            scene.nodes.push(Node::Image {
                x,
                y: 8.0,
                width: 40.0,
                height: 40.0,
                href: icon.clone(),
            });
            x += 48.0;
        }
        scene.nodes.push(Node::Text {
            x,
            y: 36.0,
            content: title.clone(),
            size: 24.0,
            color: theme.text,
            anchor: TextAnchor::Start,
            bold: true,
        });
    }
    if options.show_legend && options.title.is_some() && resolved.len() > 1 {
        // Right-aligned row of "● Name" chips, positioned by an estimated
        // advance width (there is no text metrics engine on this side).
        let mut x = plot_right;
        for (index, s) in resolved.iter().enumerate().rev() {
            x -= estimate_text_width(&s.name, 13.0);
            scene.nodes.push(Node::Text {
                x,
                y: 32.0,
                content: s.name.clone(),
                size: 13.0,
                color: theme.text,
                anchor: TextAnchor::Start,
                bold: false,
            });
            x -= 12.0;
            scene.nodes.push(Node::Circle {
                cx: x + 4.0,
                cy: 28.0,
                r: 4.0,
                fill: series_color(index),
            });
            x -= 14.0;
        }
    }

    // Draw the scope-wide floor above the sale marks, with exact steps and
    // independent empty-board gaps. Never add it to sale counts or volume.
    if let Some(floor) = floor {
        for d in listing_paths(floor, &time, &price, first_ts, last_ts) {
            scene.nodes.push(Node::Path {
                d,
                fill: None,
                stroke: Some(Stroke {
                    color: Color::hex("#4de0c1"),
                    width: 2.5,
                    dash: None,
                }),
            });
        }
        let sale_hover_span = hover_map
            .keys()
            .map(|start| *start + TimeDelta::seconds(bucket_secs / 2))
            .minmax()
            .into_option();
        for p in &floor.points {
            if let Some(ts) =
                chrono::DateTime::from_timestamp(p.timestamp, 0).map(|t| t.naive_utc())
                && ts >= first_ts
                && ts <= last_ts
                // Preserve the original sales inspection targets. Hundreds
                // of listing samples must not crowd out a candle's tooltip.
                // Extend inspection only beyond sales, or for floor-only data.
                && sale_hover_span.is_none_or(|(from, to)| ts < from || ts > to)
            {
                // Existing sale hover keys are bucket starts; shift synthetic
                // listing anchors back half a bucket so the common center
                // calculation places them at their actual observation time.
                hover_map
                    .entry(ts - TimeDelta::seconds(bucket_secs / 2))
                    .or_insert_with(|| vec![None; resolved.len()]);
            }
        }
    }
    let label_format = if bucket_secs < 86_400 {
        "%m-%d %H:%M"
    } else {
        "%Y-%m-%d"
    };
    let hover_buckets: Vec<HoverBucket> = hover_map
        .into_iter()
        .map(|(start, series_values)| {
            let center = start + TimeDelta::seconds(bucket_secs / 2);
            let display = center + TimeDelta::minutes(options.utc_offset_minutes as i64);
            HoverBucket {
                ts: start.and_utc().timestamp(),
                x: time.scale(center),
                label: display.format(label_format).to_string(),
                series_values,
                volume: volume_by_bucket.get(&start).copied().unwrap_or(0),
                listing_floor: floor.and_then(|f| listing_at(f, center.and_utc().timestamp())),
            }
        })
        .collect();

    let time_domain = {
        let (a, b) = (
            first_ts.and_utc().timestamp(),
            last_ts.and_utc().timestamp(),
        );
        Some(if a == b { (a - 1800, b + 1800) } else { (a, b) })
    };

    PriceChartModel {
        gil_axis: (!percent).then_some(crate::scale::GilAxis {
            left: plot_left,
            right: plot_right,
            scale: price,
        }),
        scene,
        hover: HoverModel {
            plot_top,
            plot_bottom,
            buckets: hover_buckets,
        },
        series: series_info,
        stats,
        group_level,
        time_domain,
    }
}

pub fn build_price_history_scene(
    world_helper: &WorldHelper,
    series: &PriceSeries,
    options: &PriceChartOptions,
) -> Scene {
    build_price_history_chart(world_helper, series, options).scene
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Node;
    use crate::test_util::{bucket, two_world_series, world_helper};
    use ultros_api_types::CompactSale;
    use ultros_api_types::price_series::PriceSeriesEntry;

    fn count(scene: &crate::scene::Scene, predicate: impl Fn(&Node) -> bool) -> usize {
        scene.nodes.iter().filter(|n| predicate(n)).count()
    }

    fn milestone_specs() -> Vec<crate::charts::MilestoneSpec> {
        // Fixture data spans 10 days from 1_700_006_400. One spec before
        // the window (leading band), two inside — the second starting a new
        // expansion.
        let spec = |secs: i64, version: u16, ex: u8| crate::charts::MilestoneSpec {
            start: crate::test_util::ts(secs),
            version,
            ex_version: ex,
        };
        vec![
            spec(1_700_006_400 - 5 * 86_400, 650, 4),
            spec(1_700_006_400 + 2 * 86_400, 655, 4),
            spec(1_700_006_400 + 6 * 86_400, 700, 5),
        ]
    }

    #[test]
    fn milestone_bands_tile_the_window_behind_the_data() {
        let scene = build_price_history_scene(
            &world_helper(),
            &two_world_series(),
            &PriceChartOptions {
                milestones: milestone_specs(),
                show_market_average: false,
                ..Default::default()
            },
        );
        // Bands are the very first nodes — behind grid lines and data.
        assert!(
            matches!(scene.nodes[0], Node::Rect { .. }),
            "first node must be a milestone band"
        );
        let bands: Vec<(f32, f32, f32)> = scene
            .nodes
            .iter()
            .filter_map(|n| match n {
                Node::Rect { x, width, rx, .. } if *rx == 0.0 => Some((*x, *width, x + width)),
                _ => None,
            })
            .collect();
        assert_eq!(bands.len(), 3, "leading band + two in-window bands");
        // Tiling: each band ends where the next begins, and together they
        // span the plot area (68 .. 960-16) with no gaps or overlaps.
        for pair in bands.windows(2) {
            assert!(
                (pair[0].2 - pair[1].0).abs() < 0.51,
                "bands must tile without gaps/overlaps: {pair:?}"
            );
        }
        assert!(
            (bands[0].0 - 68.0).abs() < 0.51,
            "first band starts at plot left"
        );
        assert!(
            (bands.last().unwrap().2 - (960.0 - 16.0)).abs() < 0.51,
            "last band ends at plot right"
        );
        // Expansion boundary: exactly one solid vertical line at the 7.0
        // band start (dashed lines are overlays; market avg is off).
        let boundary_lines = scene
            .nodes
            .iter()
            .filter(|n| {
                matches!(n, Node::Line { x1, x2, stroke, .. }
                    if x1 == x2 && stroke.dash.is_none() && stroke.width == 1.0
                        && stroke.color.a < 0.5)
            })
            .count();
        assert_eq!(boundary_lines, 1, "one expansion-boundary line (7.0)");
    }

    #[test]
    fn milestone_bands_alternate_within_an_expansion_and_recolor_across() {
        let scene = build_price_history_scene(
            &world_helper(),
            &two_world_series(),
            &PriceChartOptions {
                milestones: milestone_specs(),
                show_market_average: false,
                ..Default::default()
            },
        );
        let fills: Vec<crate::scene::Color> = scene
            .nodes
            .iter()
            .filter_map(|n| match n {
                Node::Rect { rx, fill, .. } if *rx == 0.0 => Some(*fill),
                _ => None,
            })
            .collect();
        assert_eq!(fills.len(), 3);
        // 6.5 and 6.55 share a hue but alternate alpha; 7.0 changes hue.
        assert_eq!(
            (fills[0].r, fills[0].g, fills[0].b),
            (fills[1].r, fills[1].g, fills[1].b)
        );
        assert_ne!(
            fills[0].a, fills[1].a,
            "consecutive patches alternate lightness"
        );
        assert_ne!(
            (fills[1].r, fills[1].g, fills[1].b),
            (fills[2].r, fills[2].g, fills[2].b),
            "a new expansion changes hue"
        );
        // Wide bands carry their version label.
        let labels: Vec<&str> = scene
            .nodes
            .iter()
            .filter_map(|n| match n {
                Node::Text { content, .. } => Some(content.as_str()),
                _ => None,
            })
            .collect();
        assert!(labels.contains(&"6.55"), "band label present: {labels:?}");
    }

    #[test]
    fn empty_milestones_render_identically_to_before() {
        let with = build_price_history_scene(
            &world_helper(),
            &two_world_series(),
            &PriceChartOptions::default(),
        );
        let without = build_price_history_scene(
            &world_helper(),
            &two_world_series(),
            &PriceChartOptions {
                milestones: Vec::new(),
                ..Default::default()
            },
        );
        assert_eq!(with, without);
    }

    #[test]
    fn renders_lines_volume_and_labels() {
        let scene = build_price_history_scene(
            &world_helper(),
            &two_world_series(),
            &PriceChartOptions {
                title: Some("Test Item".to_string()),
                ..Default::default()
            },
        );
        let polylines = count(&scene, |n| matches!(n, Node::Polyline { .. }));
        assert_eq!(polylines, 2, "one VWAP line per world series");
        let bars = count(&scene, |n| matches!(n, Node::Rect { .. }));
        assert!(bars >= 1, "volume lane bars");
        let texts: Vec<_> = scene
            .nodes
            .iter()
            .filter_map(|n| match n {
                Node::Text { content, .. } => Some(content.as_str()),
                _ => None,
            })
            .collect();
        assert!(texts.contains(&"Test Item"));
        assert!(texts.contains(&"Gilgamesh"), "legend entries present");
    }

    #[test]
    fn raw_sales_present_draw_one_path_per_visible_series_and_no_circles() {
        let mut series = two_world_series();
        let raw: Vec<CompactSale> = (0..500)
            .map(|i| CompactSale {
                quantity: 1,
                price_per_item: 1_000 + i % 50,
                hq: false,
                sold_date: crate::test_util::ts(1_700_006_400 + (i as i64 * 1_000) % 864_000),
                world_id: 1 + (i % 2),
            })
            .collect();
        series.raw = Some(raw);
        let scene =
            build_price_history_scene(&world_helper(), &series, &PriceChartOptions::default());
        let paths = count(&scene, |n| matches!(n, Node::Path { .. }));
        assert_eq!(paths, 2, "one dot-path per visible series");
        let circles = count(&scene, |n| matches!(n, Node::Circle { .. }));
        assert_eq!(circles, 0, "raw sales must not emit per-sale Circle nodes");
    }

    #[test]
    fn raw_absent_draws_no_dot_paths() {
        let series = two_world_series();
        assert!(series.raw.is_none());
        let scene =
            build_price_history_scene(&world_helper(), &series, &PriceChartOptions::default());
        assert_eq!(count(&scene, |n| matches!(n, Node::Path { .. })), 0);
    }

    #[test]
    fn single_series_gets_area_fill() {
        let mut series = two_world_series();
        series.series.truncate(1);
        let scene =
            build_price_history_scene(&world_helper(), &series, &PriceChartOptions::default());
        assert_eq!(count(&scene, |n| matches!(n, Node::Area { .. })), 1);
        assert_eq!(count(&scene, |n| matches!(n, Node::Polyline { .. })), 1);
    }

    #[test]
    fn empty_series_renders_no_data_card() {
        let empty = PriceSeries {
            bucket_seconds: 86_400,
            group: SeriesGroup::World,
            from: crate::test_util::ts(0),
            to: crate::test_util::ts(0),
            series: Vec::new(),
            raw: None,
        };
        let scene =
            build_price_history_scene(&world_helper(), &empty, &PriceChartOptions::default());
        let has_no_data_text = scene
            .nodes
            .iter()
            .any(|n| matches!(n, Node::Text { content, .. } if content == "No recent sales"));
        assert!(has_no_data_text);
    }

    #[test]
    fn unresolvable_series_ids_are_dropped_not_shown_as_numbers() {
        let mut series = two_world_series();
        series.series.push(PriceSeriesEntry {
            id: 999,
            buckets: vec![bucket(1_700_006_400, 100, 120, 90, 105, 2)],
        });
        let model =
            build_price_history_chart(&world_helper(), &series, &PriceChartOptions::default());
        assert_eq!(
            model.series.len(),
            2,
            "unknown world id 999 must be dropped"
        );
        assert!(model.series.iter().all(|s| s.name != "999"));
    }

    /// A one-world series with `n` daily buckets; `sales_per_bucket` drives
    /// the sparse-candle rule.
    fn one_world_series(n: usize, sales_per_bucket: u32) -> PriceSeries {
        let buckets = (0..n)
            .map(|i| {
                let mut b = bucket(1_700_006_400 + i as i64 * 86_400, 100, 120, 90, 105, 2);
                b.sales = sales_per_bucket;
                b
            })
            .collect();
        PriceSeries {
            bucket_seconds: 86_400,
            group: SeriesGroup::World,
            from: crate::test_util::ts(1_700_006_400),
            to: crate::test_util::ts(1_700_006_400 + n as i64 * 86_400),
            series: vec![PriceSeriesEntry { id: 1, buckets }],
            raw: None,
        }
    }

    /// A market that trends from 1,000 to 1,380 gil with a ±40 spread — the
    /// spread matters, because the outlier fence needs some ordinary
    /// variation to measure against.
    fn trending_series(n: usize) -> PriceSeries {
        let buckets = (0..n)
            .map(|i| {
                let mid = 1_000 + i as i32 * 20;
                let mut b = bucket(
                    1_700_006_400 + i as i64 * 86_400,
                    mid,
                    mid + 40,
                    mid - 40,
                    mid,
                    2,
                );
                b.sales = 5;
                b
            })
            .collect();
        PriceSeries {
            bucket_seconds: 86_400,
            group: SeriesGroup::World,
            from: crate::test_util::ts(1_700_006_400),
            to: crate::test_util::ts(1_700_006_400 + n as i64 * 86_400),
            series: vec![PriceSeriesEntry { id: 1, buckets }],
            raw: None,
        }
    }

    /// [`trending_series`] plus one bucket priced a thousand times the market.
    fn laundered_series(n: usize) -> PriceSeries {
        const LAUNDERED: i32 = 1_000_000;
        let mut series = trending_series(n);
        let ts_secs = 1_700_006_400 + n as i64 * 86_400;
        let mut outlier = bucket(ts_secs, LAUNDERED, LAUNDERED, LAUNDERED, LAUNDERED, 2);
        outlier.sales = 5;
        series.series[0].buckets.push(outlier);
        series.to = crate::test_util::ts(ts_secs + 86_400);
        series
    }

    /// Every path helper writes one `M` per mark, so counting them counts the
    /// marks that survived clipping.
    fn subpaths(d: &str) -> usize {
        d.matches('M').count()
    }

    #[test]
    fn a_laundered_sale_no_longer_flattens_the_price_lane() {
        let model = build_price_history_chart(
            &world_helper(),
            &laundered_series(20),
            &PriceChartOptions {
                show_market_average: false,
                ..Default::default()
            },
        );
        let lane = model.hover.plot_bottom - model.hover.plot_top;
        // Hover ys are the unclamped scale positions, so this measures the
        // axis rather than the clipping. The 20 ordinary buckets come first.
        let ordinary: Vec<f32> = model
            .hover
            .buckets
            .iter()
            .take(20)
            .filter_map(|b| b.series_values.first().copied().flatten().map(|(y, _)| y))
            .collect();
        assert_eq!(ordinary.len(), 20, "every ordinary bucket should hover");
        let spread = ordinary.iter().copied().fold(f32::MIN, f32::max)
            - ordinary.iter().copied().fold(f32::MAX, f32::min);
        // Before the fix this was ~0.05% of the lane: the real history was a
        // flat line on the floor under a single 1,000,000 gil sale.
        assert!(
            spread > lane * 0.25,
            "the real market must use the lane: {spread:.1}px of {lane:.1}px"
        );
        // The extreme is still reported numerically even though it's off-axis.
        assert_eq!(model.stats.expect("stats").max, 1_000_000);
    }

    #[test]
    fn the_vwap_line_stays_inside_the_price_lane() {
        let model = build_price_history_chart(
            &world_helper(),
            &laundered_series(20),
            &PriceChartOptions {
                show_market_average: false,
                ..Default::default()
            },
        );
        let (top, bottom) = (model.hover.plot_top, model.hover.plot_bottom);
        for node in &model.scene.nodes {
            if let Node::Polyline { points, .. } = node {
                for (_, y) in points {
                    assert!(
                        (top..=bottom).contains(y),
                        "line point y={y} escaped {top}..{bottom}"
                    );
                }
            }
        }
    }

    #[test]
    fn candle_marks_outside_the_lane_are_dropped_not_smeared_on_the_edge() {
        let scene =
            build_price_history_scene(&world_helper(), &laundered_series(20), &candle_options());
        let wicks: usize = scene
            .nodes
            .iter()
            .filter_map(|n| match n {
                Node::Path {
                    d,
                    fill: None,
                    stroke: Some(_),
                } => Some(subpaths(d)),
                _ => None,
            })
            .sum();
        let bodies: usize = scene
            .nodes
            .iter()
            .filter_map(|n| match n {
                Node::Path {
                    d, fill: Some(_), ..
                } => Some(subpaths(d)),
                _ => None,
            })
            .sum();
        // 21 buckets in, 20 drawn: the laundered one is wholly off-axis, so
        // it contributes neither a wick pinned to the top edge nor a body.
        assert_eq!(wicks, 20, "one wick per on-axis bucket");
        assert_eq!(bodies, 20, "one body per on-axis bucket");
    }

    #[test]
    fn a_laundered_sale_is_dropped_from_the_raw_dot_layer() {
        let mut series = laundered_series(20);
        let mut raw: Vec<CompactSale> = (0..20)
            .map(|i| CompactSale {
                quantity: 1,
                price_per_item: 1_000 + i * 20,
                hq: false,
                sold_date: crate::test_util::ts(1_700_006_400 + i as i64 * 86_400),
                world_id: 1,
            })
            .collect();
        raw.push(CompactSale {
            quantity: 1,
            price_per_item: 1_000_000,
            hq: false,
            sold_date: crate::test_util::ts(1_700_006_400 + 20 * 86_400),
            world_id: 1,
        });
        series.raw = Some(raw);

        let scene = build_price_history_scene(
            &world_helper(),
            &series,
            &PriceChartOptions {
                show_market_average: false,
                ..Default::default()
            },
        );
        let dots: usize = scene
            .nodes
            .iter()
            .filter_map(|n| match n {
                Node::Path {
                    d,
                    fill: Some(_),
                    stroke: None,
                } => Some(subpaths(d)),
                _ => None,
            })
            .sum();
        assert_eq!(
            dots, 20,
            "the off-axis sale must be dropped, not pinned to the lane edge"
        );
    }

    #[test]
    fn a_clean_series_keeps_the_domain_it_always_had() {
        // The fence only pulls bounds inward, so nothing without outliers may
        // shift: min(low)..max(high) with 5% padding, as before.
        let model = build_price_history_chart(
            &world_helper(),
            &trending_series(20),
            &PriceChartOptions {
                show_market_average: false,
                ..Default::default()
            },
        );
        let stats = model.stats.expect("stats");
        assert_eq!((stats.min, stats.max), (960, 1_420));
        // The topmost gridline label is generated from the padded domain; if
        // the fence had bitten, the axis would stop short of the real high.
        let labels: Vec<&str> = model
            .scene
            .nodes
            .iter()
            .filter_map(|n| match n {
                Node::Text {
                    content,
                    anchor: TextAnchor::End,
                    ..
                } => Some(content.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            labels.contains(&"1.40K"),
            "axis should still reach the real high: {labels:?}"
        );
    }

    fn candle_options() -> PriceChartOptions {
        PriceChartOptions {
            mode: ChartMode::Candles,
            show_market_average: false,
            ..Default::default()
        }
    }

    #[test]
    fn candles_batch_into_single_digit_node_count() {
        let scene = build_price_history_scene(
            &world_helper(),
            &one_world_series(2_000, 5),
            &candle_options(),
        );
        let paths = count(&scene, |n| matches!(n, Node::Path { .. }));
        assert!(
            paths <= 3,
            "2,000 candles must batch into <= 3 Path nodes, got {paths}"
        );
        assert!(paths >= 2, "expected wick + body paths");
        assert_eq!(
            count(&scene, |n| matches!(n, Node::Polyline { .. })),
            0,
            "no VWAP line in candle mode"
        );
    }

    #[test]
    fn sparse_buckets_render_wick_only_ticks() {
        // sales < 3 per bucket: range known, direction unknown -> no bodies.
        let scene =
            build_price_history_scene(&world_helper(), &one_world_series(10, 2), &candle_options());
        let fills = count(&scene, |n| matches!(n, Node::Path { fill: Some(_), .. }));
        assert_eq!(fills, 0, "sparse buckets must not grow candle bodies");
        let strokes = count(&scene, |n| {
            matches!(
                n,
                Node::Path {
                    stroke: Some(_),
                    fill: None,
                    ..
                }
            )
        });
        assert_eq!(strokes, 1, "one batched wick path");
    }

    #[test]
    fn flat_prices_keep_a_visible_body_floor() {
        // open == close == high == low: bodies get the 1.2px floor rather
        // than disappearing.
        let mut series = one_world_series(5, 5);
        for b in &mut series.series[0].buckets {
            b.open = 100;
            b.close = 100;
            b.high = 100;
            b.low = 100;
        }
        let scene = build_price_history_scene(&world_helper(), &series, &candle_options());
        let body_d = scene
            .nodes
            .iter()
            .find_map(|n| match n {
                Node::Path {
                    d, fill: Some(_), ..
                } => Some(d.clone()),
                _ => None,
            })
            .expect("flat candles must still emit a body path");
        assert!(
            body_d.contains("v1.2"),
            "zero-height bodies floor at 1.2px: {body_d}"
        );
    }

    #[test]
    fn candles_draw_only_the_first_visible_series() {
        let model =
            build_price_history_chart(&world_helper(), &two_world_series(), &candle_options());
        // Metadata keeps both series (legend + the frontend's hint need them)…
        assert_eq!(model.series.len(), 2);
        // …but only one series' candles draw: the fixture trends up
        // (close > open, sales = 3), so exactly one up-body path exists.
        let fills = count(&model.scene, |n| {
            matches!(n, Node::Path { fill: Some(_), .. })
        });
        assert_eq!(fills, 1, "one body path for the single drawn series");
    }

    fn range_options() -> PriceChartOptions {
        PriceChartOptions {
            mode: ChartMode::Range,
            show_market_average: false,
            ..Default::default()
        }
    }

    #[test]
    fn range_mode_emits_two_bands_and_a_median_per_series_median_last() {
        let model =
            build_price_history_chart(&world_helper(), &two_world_series(), &range_options());
        let bands = model
            .scene
            .nodes
            .iter()
            .filter(|n| matches!(n, Node::Path { fill: Some(_), .. }))
            .count();
        assert_eq!(bands, 4, "low-high + p25-p75 band per series, two series");
        let polylines: Vec<usize> = model
            .scene
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(i, n)| matches!(n, Node::Polyline { .. }).then_some(i))
            .collect();
        assert_eq!(polylines.len(), 2, "one p50 median line per series");
        let last_band = model
            .scene
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(i, n)| matches!(n, Node::Path { fill: Some(_), .. }).then_some(i))
            .max()
            .unwrap();
        assert!(
            polylines.iter().all(|i| *i > last_band),
            "medians draw after every band"
        );
    }

    #[test]
    fn range_mode_caps_at_two_visible_series() {
        let mut series = two_world_series();
        // A third resolvable series (world 3 = Behemoth in the fixture tree).
        let mut third = series.series[0].clone();
        third.id = 3;
        series.series.push(third);
        let model = build_price_history_chart(&world_helper(), &series, &range_options());
        assert_eq!(model.series.len(), 3, "metadata keeps all three");
        let medians = model
            .scene
            .nodes
            .iter()
            .filter(|n| matches!(n, Node::Polyline { .. }))
            .count();
        assert_eq!(medians, 2, "third series is mode-suppressed");
    }

    #[test]
    fn percent_mode_rebases_each_series_to_zero_at_its_first_bucket() {
        let model = build_price_history_chart(
            &world_helper(),
            &two_world_series(),
            &PriceChartOptions {
                index_to_percent: true,
                show_market_average: true, // must be ignored in % mode
                show_trendline: true,      // likewise
                ..Default::default()
            },
        );
        // Both series start at 0%: the first hover bucket carries ~0 each.
        let first = model.hover.buckets.first().unwrap();
        for v in first.series_values.iter().flatten() {
            assert!(v.1.abs() < 1e-9, "first bucket rebases to 0%, got {}", v.1);
        }
        // Fixture trends +9%: later values are positive percents, not gil.
        let last = model.hover.buckets.last().unwrap();
        for v in last.series_values.iter().flatten() {
            assert!(
                (0.0..50.0).contains(&v.1),
                "expected a small positive percent, got {}",
                v.1
            );
        }
        // Gil-valued overlays must not draw on a % axis.
        let dashed_lines = model
            .scene
            .nodes
            .iter()
            .filter(|n| matches!(n, Node::Line { stroke, .. } if stroke.dash.is_some()))
            .count();
        assert_eq!(dashed_lines, 0, "market average / trendline suppressed");
        // Axis labels are percent-formatted.
        assert!(
            model
                .scene
                .nodes
                .iter()
                .any(|n| matches!(n, Node::Text { content, .. } if content.ends_with('%'))),
            "y-axis renders percent labels"
        );
    }

    #[test]
    fn percent_flag_is_ignored_outside_price_mode() {
        let with = build_price_history_chart(
            &world_helper(),
            &two_world_series(),
            &PriceChartOptions {
                index_to_percent: true,
                mode: ChartMode::Range,
                show_market_average: false,
                ..Default::default()
            },
        );
        let without = build_price_history_chart(
            &world_helper(),
            &two_world_series(),
            &PriceChartOptions {
                index_to_percent: false,
                mode: ChartMode::Range,
                show_market_average: false,
                ..Default::default()
            },
        );
        assert_eq!(with.scene, without.scene);
    }

    #[test]
    fn clip_keeps_inside_segments_and_trims_crossings() {
        // Fully inside: unchanged
        assert_eq!(
            clip_segment_to_band((0.0, 5.0), (10.0, 6.0), 0.0, 10.0),
            Some(((0.0, 5.0), (10.0, 6.0)))
        );
        // Crosses the bottom: trimmed at y=10, slope preserved
        let ((ax, ay), (bx, by)) =
            clip_segment_to_band((0.0, 0.0), (10.0, 20.0), 0.0, 10.0).unwrap();
        assert_eq!((ax, ay), (0.0, 0.0));
        assert_eq!((bx, by), (5.0, 10.0));
        // Entirely outside: dropped
        assert_eq!(
            clip_segment_to_band((0.0, 20.0), (10.0, 30.0), 0.0, 10.0),
            None
        );
    }

    #[test]
    fn volume_bars_stay_inside_plot_bounds() {
        let scene = build_price_history_scene(
            &world_helper(),
            &two_world_series(),
            &PriceChartOptions::default(),
        );
        for node in &scene.nodes {
            if let Node::Rect { x, width, .. } = node {
                assert!(*x >= 68.0 - 0.01, "bar starts left of plot: {x}");
                assert!(x + width <= 960.0 - 16.0 + 0.01, "bar ends right of plot");
            }
        }
    }

    #[test]
    fn hiding_volume_emits_no_bars() {
        let scene = build_price_history_scene(
            &world_helper(),
            &two_world_series(),
            &PriceChartOptions {
                show_volume: false,
                ..Default::default()
            },
        );
        assert_eq!(count(&scene, |n| matches!(n, Node::Rect { .. })), 0);
        assert_eq!(count(&scene, |n| matches!(n, Node::Polyline { .. })), 2);
    }

    #[test]
    fn trendline_stays_inside_the_price_lane() {
        let scene = build_price_history_scene(
            &world_helper(),
            &two_world_series(),
            &PriceChartOptions {
                show_trendline: true,
                show_market_average: false,
                ..Default::default()
            },
        );
        // With market average off and no title, the only dashed Line nodes
        // are gridless overlays: exactly one trendline.
        let trend_lines: Vec<_> = scene
            .nodes
            .iter()
            .filter_map(|n| match n {
                Node::Line { y1, y2, stroke, .. } if stroke.dash.is_some() => Some((*y1, *y2)),
                _ => None,
            })
            .collect();
        assert_eq!(trend_lines.len(), 1);
        let (y1, y2) = trend_lines[0];
        // No title → plot_top = 12; volume lane top boundary = price_bottom.
        // Just assert the broad invariant: inside the drawing area, above the
        // bottom margin.
        for y in [y1, y2] {
            assert!(
                (12.0..=540.0 - 32.0).contains(&y),
                "trendline endpoint y={y} escaped"
            );
        }
    }

    #[test]
    fn model_exposes_hover_buckets_series_and_stats() {
        let model = build_price_history_chart(
            &world_helper(),
            &two_world_series(),
            &PriceChartOptions::default(),
        );
        assert_eq!(model.series.len(), 2);
        assert!(!model.hover.buckets.is_empty());
        for bucket in &model.hover.buckets {
            assert_eq!(bucket.series_values.len(), 2);
            assert!(!bucket.label.is_empty());
        }
        // sorted by x
        assert!(model.hover.buckets.windows(2).all(|w| w[0].x <= w[1].x));
        let stats = model.stats.expect("stats for non-empty series");
        assert_eq!(stats.n, 60, "10 buckets x 2 series x 3 sales/bucket");
        assert!(stats.min <= stats.max);
        assert!(stats.market_average.is_some());
    }

    #[test]
    fn nearest_index_snaps_to_the_closest_bucket() {
        let hover = HoverModel {
            plot_top: 0.0,
            plot_bottom: 100.0,
            buckets: [10.0_f32, 20.0, 30.0]
                .iter()
                .map(|x| HoverBucket {
                    ts: 0,
                    x: *x,
                    label: String::new(),
                    series_values: Vec::new(),
                    volume: 0,
                    listing_floor: None,
                })
                .collect(),
        };
        assert_eq!(hover.nearest_index(-5.0), Some(0));
        assert_eq!(hover.nearest_index(14.0), Some(0));
        assert_eq!(hover.nearest_index(16.0), Some(1));
        assert_eq!(hover.nearest_index(99.0), Some(2));
        let empty = HoverModel {
            plot_top: 0.0,
            plot_bottom: 0.0,
            buckets: Vec::new(),
        };
        assert_eq!(empty.nearest_index(10.0), None);
    }

    #[test]
    fn model_exposes_time_domain_and_hover_timestamps() {
        let helper = crate::test_util::world_helper();
        let series = crate::test_util::synthetic_price_series();
        let model = build_price_history_chart(&helper, &series, &PriceChartOptions::default());
        let (start, end) = model.time_domain.expect("domain");
        assert!(start < end);
        let first_bucket = series
            .series
            .iter()
            .flat_map(|s| &s.buckets)
            .map(|b| b.ts.and_utc().timestamp())
            .min()
            .unwrap();
        assert_eq!(model.hover.buckets.first().unwrap().ts, first_bucket);
    }

    #[test]
    fn war_spans_draw_one_rect_each_and_default_off() {
        let helper = crate::test_util::world_helper();
        let series = crate::test_util::synthetic_price_series();
        let plain = build_price_history_chart(&helper, &series, &PriceChartOptions::default());
        let (start, end) = plain.time_domain.unwrap();
        let shaded = build_price_history_chart(
            &helper,
            &series,
            &PriceChartOptions {
                war_spans: vec![(start, start + (end - start) / 4)],
                ..Default::default()
            },
        );
        let rects = |m: &PriceChartModel| {
            m.scene
                .nodes
                .iter()
                .filter(|n| matches!(n, Node::Rect { .. }))
                .count()
        };
        assert_eq!(rects(&shaded), rects(&plain) + 1);
    }

    #[test]
    fn scene_function_delegates_to_the_model() {
        let scene = build_price_history_scene(
            &world_helper(),
            &two_world_series(),
            &PriceChartOptions::default(),
        );
        let model = build_price_history_chart(
            &world_helper(),
            &two_world_series(),
            &PriceChartOptions::default(),
        );
        assert_eq!(scene, model.scene);
    }

    #[test]
    fn hidden_series_are_excluded_from_drawing_but_kept_in_metadata() {
        let model = build_price_history_chart(
            &world_helper(),
            &two_world_series(),
            &PriceChartOptions {
                hidden_series: vec!["Gilgamesh".to_string()],
                ..Default::default()
            },
        );
        // Both series stay in metadata (the legend needs the hidden one to
        // offer un-hiding), flagged appropriately.
        assert_eq!(model.series.len(), 2);
        assert!(model.series.iter().any(|s| s.hidden));
        assert!(model.series.iter().any(|s| !s.hidden));
        // Only the visible series draws — and a single visible series gets
        // the area fill.
        let polylines = model
            .scene
            .nodes
            .iter()
            .filter(|n| matches!(n, Node::Polyline { .. }))
            .count();
        assert_eq!(polylines, 1);
        let areas = model
            .scene
            .nodes
            .iter()
            .filter(|n| matches!(n, Node::Area { .. }))
            .count();
        assert_eq!(areas, 1);
        // Hover keeps full-length series_values with None at the hidden slot
        // (series sort by name: Adamantoise=0, Gilgamesh=1).
        for bucket in &model.hover.buckets {
            assert_eq!(bucket.series_values.len(), 2);
            assert!(bucket.series_values[1].is_none());
        }
    }

    #[test]
    fn hiding_every_series_yields_the_no_data_card_but_keeps_metadata() {
        let model = build_price_history_chart(
            &world_helper(),
            &two_world_series(),
            &PriceChartOptions {
                hidden_series: vec!["Gilgamesh".to_string(), "Adamantoise".to_string()],
                ..Default::default()
            },
        );
        assert!(model.hover.buckets.is_empty());
        assert_eq!(model.series.len(), 2, "legend must still offer un-hiding");
    }

    #[test]
    fn hover_volume_corresponds_to_bucket_sales() {
        let model = build_price_history_chart(
            &world_helper(),
            &two_world_series(),
            &PriceChartOptions::default(),
        );
        // Every bucket in the fixture carries 2 units per series, 2 series,
        // 10 buckets each -> 40 total units across the hover buckets.
        let total: i64 = model.hover.buckets.iter().map(|b| b.volume).sum();
        assert_eq!(total, 40);
        for bucket in &model.hover.buckets {
            assert!(
                bucket.series_values.iter().any(|v| v.is_some()),
                "no orphan hover buckets"
            );
            assert!(
                bucket.volume > 0,
                "aligned volume for every populated bucket"
            );
        }
    }

    #[test]
    fn buckets_with_zero_units_are_skipped_as_vwap_gaps() {
        let mut series = two_world_series();
        // Zero out units on one bucket of the first series: vwap() is None,
        // so it must be skipped as a gap, not rendered as a zero.
        series.series[0].buckets[0].units = 0;
        series.series[0].buckets[0].gil = 0;
        let model =
            build_price_history_chart(&world_helper(), &series, &PriceChartOptions::default());
        // 9 remaining buckets from series[0] (Gilgamesh) plus 10 from
        // series[1] (Adamantoise) union to 10 hover buckets (the gap bucket
        // is still populated by the other series).
        assert_eq!(model.hover.buckets.len(), 10);
        let gap_bucket = model
            .hover
            .buckets
            .iter()
            .min_by(|a, b| a.x.partial_cmp(&b.x).unwrap())
            .unwrap();
        // Gilgamesh sorts after Adamantoise (index 1); its slot is None at
        // the gap timestamp.
        assert!(gap_bucket.series_values[1].is_none());
        assert!(gap_bucket.series_values[0].is_some());
    }

    #[test]
    fn empty_series_yield_empty_model_with_no_data_scene() {
        let empty = PriceSeries {
            bucket_seconds: 86_400,
            group: SeriesGroup::World,
            from: crate::test_util::ts(0),
            to: crate::test_util::ts(0),
            series: Vec::new(),
            raw: None,
        };
        let model =
            build_price_history_chart(&world_helper(), &empty, &PriceChartOptions::default());
        assert!(model.hover.buckets.is_empty());
        assert!(model.stats.is_none());
        assert!(
            model
                .scene
                .nodes
                .iter()
                .any(|n| matches!(n, Node::Text { content, .. } if content == "No recent sales"))
        );
    }

    #[test]
    fn group_level_reflects_the_payloads_group_not_options() {
        let mut series = two_world_series();
        series.group = SeriesGroup::Datacenter;
        series.series = vec![PriceSeriesEntry {
            id: 1,
            buckets: vec![bucket(1_700_006_400, 100, 120, 90, 105, 2)],
        }];
        let model = build_price_history_chart(
            &world_helper(),
            &series,
            &PriceChartOptions {
                // Deliberately mismatched with `series.group` — must be ignored.
                group_level: Some(GroupLevel::World),
                ..Default::default()
            },
        );
        assert_eq!(model.group_level, GroupLevel::Datacenter);
    }
    #[test]
    fn listing_steps_preserve_gaps_and_stop_at_the_observed_window() {
        use ultros_api_types::floor_history::FloorPoint;
        let dt = |ts| chrono::DateTime::from_timestamp(ts, 0).unwrap().naive_utc();
        let floor = FloorHistory {
            from: 0,
            to: 30,
            bucket_seconds: 10,
            points: vec![
                FloorPoint {
                    timestamp: 0,
                    price: Some(100),
                },
                FloorPoint {
                    timestamp: 10,
                    price: None,
                },
                FloorPoint {
                    timestamp: 20,
                    price: Some(200),
                },
                FloorPoint {
                    timestamp: 30,
                    price: Some(200),
                },
            ],
        };
        let time = TimeScale::new(dt(0), dt(40), (0.0, 400.0));
        let price = LinearScale::new((0.0, 200.0), (200.0, 0.0));
        assert_eq!(
            listing_paths(&floor, &time, &price, dt(0), dt(40)),
            vec!["M0.00,100.00 H100.00", "M200.00,0.00 H300.00 V0.00"]
        );
        assert_eq!(listing_at(&floor, 15), None);
        assert_eq!(listing_at(&floor, 35), None);
    }

    #[test]
    fn listing_overlay_keeps_real_candles_and_sale_totals_in_each_price_mode() {
        use ultros_api_types::floor_history::FloorPoint;
        let sales = one_world_series(20, 5);
        let from = sales.from.and_utc().timestamp();
        let to = sales.to.and_utc().timestamp() + sales.bucket_seconds;
        let floor = FloorHistory {
            from,
            to,
            bucket_seconds: sales.bucket_seconds / 2,
            points: (0..=40)
                .map(|i| FloorPoint {
                    timestamp: from + (to - from) * i / 40,
                    price: Some(if i == 40 { 150 } else { 100 }),
                })
                .collect(),
        };
        for mode in [ChartMode::Price, ChartMode::Candles, ChartMode::Range] {
            let mut options = PriceChartOptions {
                mode,
                show_market_average: false,
                ..Default::default()
            };
            let original = build_price_history_chart(&world_helper(), &sales, &options);
            options.listing_floor = Some(floor.clone());
            options.time_range = Some((from, to));
            let combined = build_price_history_chart(&world_helper(), &sales, &options);
            assert_eq!(
                combined.stats, original.stats,
                "listing observations are never sales"
            );
            assert!(combined.scene.nodes.iter().any(|node| matches!(node, Node::Path {stroke:Some(stroke), ..} if stroke.color == Color::hex("#4de0c1"))));
            let bodies = |model: &PriceChartModel| {
                model
                    .scene
                    .nodes
                    .iter()
                    .filter(|node| matches!(node, Node::Path { fill: Some(_), .. }))
                    .count()
            };
            if mode == ChartMode::Candles {
                assert!(bodies(&combined) > 0);
                assert_eq!(bodies(&combined), bodies(&original));
            }
            assert!(
                combined
                    .hover
                    .buckets
                    .iter()
                    .any(|b| b.listing_floor == Some(150))
            );
            let sale_count = combined
                .hover
                .buckets
                .iter()
                .filter(|b| b.series_values.iter().any(Option::is_some))
                .count();
            assert!(
                combined.hover.buckets.len() <= original.hover.buckets.len() + 4,
                "listing samples must not crowd out sale hover targets"
            );
            assert_eq!(
                sale_count,
                original.hover.buckets.len(),
                "every original candle remains inspectable"
            );
            assert_eq!(
                combined.hover.buckets.iter().map(|b| b.volume).sum::<i64>(),
                original.hover.buckets.iter().map(|b| b.volume).sum::<i64>()
            );
        }
    }

    #[test]
    fn listing_only_market_has_a_chart_and_no_invented_sales() {
        use ultros_api_types::floor_history::FloorPoint;
        let mut sales = one_world_series(1, 5);
        sales.series.clear();
        let from = sales.from.and_utc().timestamp();
        let to = from + 3600;
        let model = build_price_history_chart(
            &world_helper(),
            &sales,
            &PriceChartOptions {
                listing_floor: Some(FloorHistory {
                    from,
                    to,
                    bucket_seconds: 3600,
                    points: vec![
                        FloorPoint {
                            timestamp: from,
                            price: Some(500),
                        },
                        FloorPoint {
                            timestamp: to,
                            price: Some(600),
                        },
                    ],
                }),
                time_range: Some((from, to)),
                ..Default::default()
            },
        );
        assert_eq!(model.stats, None);
        assert_eq!(model.hover.buckets.len(), 2);
        assert!(
            model
                .hover
                .buckets
                .iter()
                .all(|b| b.volume == 0 && b.series_values.is_empty())
        );
    }
}
