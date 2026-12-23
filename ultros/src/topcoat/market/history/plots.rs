//! Keep every calculated value, axis, patch band and mark in sync with
//! the shared chart library. The browser receives drawings and the sparse
//! numeric inspection points, never a copy of the game data or raw sales.
use super::*;
use ultros_api_types::{
    game_history::{track_for_region, visible_patches},
    price_series::PriceBucket,
    undercut_pressure::{PressureState, PressureSummary},
    world_helper::AnySelector,
};
use ultros_app::chart_query::{encode_show, parse_show};
use ultros_charts::{
    charts::{
        MilestoneSpec,
        grid::{GridOptions, build_price_grid},
        price_density::{DensityChartOptions, build_price_density_chart},
        price_history::{PriceChartOptions, build_price_history_chart},
        undercut_pressure::{PressurePaneOptions, build_undercut_pressure_chart, pane_height},
    },
    scene::{Color, Scene},
    theme::Theme,
};

const WIDTH: f32 = 880.0;
const HEIGHT: f32 = 339.0;

#[derive(Default)]
pub(super) struct Panel {
    pub guide: super::goal::Guide,
    pub gap: Option<super::comparison::Gap>,
    pub domain: Option<(i64, i64)>,
    pub interval: i64,
    pub units: i64,
    pub sales: i64,
    pub average: Option<i32>,
    pub low: Option<i32>,
    pub high: Option<i32>,
    pub names: Vec<String>,
    pub keys: Vec<Key>,
    pub lanes: Vec<(Option<String>, Scene)>,
    pub points: Vec<Point>,
    pub footer: Option<Scene>,
    pub summary: Option<PressureSummary>,
    pub coverage: Option<i64>,
    pub observed_floor: bool,
    pub messages: Vec<String>,
}

pub(super) struct Key {
    pub name: String,
    pub color: String,
    pub active: bool,
    pub suppressed: bool,
    pub toggle: String,
    pub isolate: String,
}

// Numeric tuple under each chart, matched by workspace-study.js. Integers
// preserve prices and avoid encoding long fractional pixel coordinates.
// [epoch seconds, tenths of an SVG pixel, floor, pressure, observations].
// Pressure is [state, cuts, trims, sellers]. Each sale observation contains
// [legend index, hundredths of gil or %, units, sales, mode-specific fields].
// Density uses [0, band low, band high, sales in band, sales in column].
#[derive(serde::Serialize)]
pub(super) struct Point(
    pub i64,
    pub i32,
    pub Option<u32>,
    pub Option<[u32; 4]>,
    pub Vec<Vec<i64>>,
);

fn theme() -> Theme {
    let mut theme = Theme::site();
    // Unique marks allow CSS to bind these semantic colors to the active
    // palette without changing the shared PNG renderer or chart layout.
    theme.palette[0] = Color::hex("#b6a2ff");
    theme.market_average = Color::hex("#ffda91");
    theme.trend = Color::hex("#ff99aa");
    theme.volume = Color::hex("#9683dd");
    theme.font_family = "inherit".into();
    theme
}

fn hex(c: Color) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
}

fn pressure_at(data: &UndercutPressure, ts: i64) -> Option<[u32; 4]> {
    let end = data.buckets.partition_point(|b| b.start <= ts);
    let b = data.buckets.get(end.checked_sub(1)?)?;
    if ts >= b.start + data.bucket_seconds {
        return None;
    }
    let phase = match b.state {
        PressureState::Unknown => return None,
        PressureState::Calm => 1,
        PressureState::Churn => 2,
        PressureState::War => 3,
    };
    Some([phase, b.cuts, b.trims, u32::from(b.sellers)])
}

fn observation(mode: ChartMode, idx: usize, value: f64, b: &PriceBucket) -> Vec<i64> {
    let mut record = vec![
        idx as i64,
        (value * 100.).round() as i64,
        b.units,
        i64::from(b.sales),
    ];
    match mode {
        ChartMode::Candles => record.extend([b.open, b.high, b.low, b.close].map(i64::from)),
        ChartMode::Range => record.extend([b.p25, b.p50, b.p75].map(i64::from)),
        _ => {}
    }
    record
}

// Inspect both ends of a flat run. Hundreds of unchanged listing
// samples beyond the last sale should not bury the sale in the table.
fn append_point(points: &mut Vec<Point>, next: Point) {
    let same = |p: &Point| p.4.is_empty() && p.2 == next.2 && p.3 == next.3;
    if next.4.is_empty()
        && let [.., a, b] = points.as_slice()
        && same(a)
        && same(b)
    {
        points.pop();
    }
    points.push(next);
}

fn bucket_at(buckets: &[PriceBucket], ts: i64) -> Option<&PriceBucket> {
    buckets
        .binary_search_by_key(&ts, |b| b.ts.and_utc().timestamp())
        .ok()
        .map(|index| &buckets[index])
}

impl Study {
    fn milestones(&self, domain: Option<(i64, i64)>) -> Vec<MilestoneSpec> {
        if !self.overlays.patches {
            return vec![];
        }
        let Some((start, end)) = self.window.or(domain) else {
            return vec![];
        };
        let Some(scope) = self.zones.lookup_world_by_name(&self.scope) else {
            return vec![];
        };
        let track = track_for_region(&self.zones.get_region(scope).name);
        let mut patches = Vec::new();
        for p in visible_patches(track, (end - start).max(1)) {
            let Some(at) = p.released.and_hms_opt(0, 0, 0) else {
                continue;
            };
            let ts = at.and_utc().timestamp();
            if ts >= end {
                break;
            }
            // The last patch before the left edge colors the first band.
            if ts <= start {
                patches.clear();
            }
            patches.push(MilestoneSpec {
                start: at,
                version: p.version,
                ex_version: p.ex_version,
            });
        }
        patches
    }

    pub(super) fn density(&self, data: &PriceDensity) -> Option<Panel> {
        let mut panel = Panel {
            interval: data.bucket_seconds,
            ..Panel::default()
        };
        let mut columns = BTreeMap::<i64, Vec<_>>::new();
        for c in &data.cells {
            columns
                .entry(c.ts.and_utc().timestamp())
                .or_default()
                .push(c);
        }
        if columns.is_empty() {
            return Some(panel);
        }
        panel.domain = Some((
            *columns.first_key_value()?.0,
            *columns.last_key_value()?.0 + panel.interval,
        ));
        let model = build_price_density_chart(
            data,
            &DensityChartOptions {
                width: WIDTH,
                height: HEIGHT,
                theme: theme(),
                milestones: self.milestones(panel.domain),
                ..Default::default()
            },
        );
        panel.sales = model.total_sales as i64;
        panel.points = model
            .hover
            .buckets
            .iter()
            .filter_map(|b| {
                let cells = columns.get(&b.ts)?;
                let peak = cells
                    .iter()
                    .max_by_key(|c| (c.n, std::cmp::Reverse(c.bin)))?;
                let (lo, hi) = data.bin_bounds(peak.bin);
                let value = vec![
                    0,
                    lo.floor() as i64,
                    hi.ceil() as i64,
                    i64::from(peak.n),
                    b.volume,
                ];
                Some(Point(
                    b.ts,
                    (b.x * 10.).round() as i32,
                    None,
                    None,
                    vec![value],
                ))
            })
            .collect();
        panel.lanes.push((None, model.scene));
        Some(panel)
    }

    fn legend(&self, names: &[String], hidden: &[String], shown: &[String]) -> Vec<Key> {
        let palette = theme().palette;
        let url = |next: &[String]| {
            self.link(&[("show", encode_show(next, names).as_deref().unwrap_or(""))])
        };
        names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let active = !hidden.contains(name);
                let mut next = hidden.to_vec();
                if active {
                    next.push(name.clone());
                } else {
                    next.retain(|n| n != name);
                }
                // A one-series chart should select the requested candle series
                // immediately, rather than just showing a disabled-looking key.
                let isolate = url(&names
                    .iter()
                    .filter(|n| *n != name)
                    .cloned()
                    .collect::<Vec<_>>());
                let cap = if self.grid {
                    Some(ultros_charts::charts::grid::GRID_CELL_CAP)
                } else {
                    self.mode.series_cap()
                };
                let toggle = if !shown.contains(name) && cap.is_some_and(|cap| shown.len() >= cap) {
                    // Keep the first markets pinned, replacing the last lane
                    // with the one the viewer explicitly chose.
                    let keep = &shown[..shown.len() - 1];
                    url(&names
                        .iter()
                        .filter(|n| *n != name && !keep.contains(n))
                        .cloned()
                        .collect::<Vec<_>>())
                } else if next.len() == names.len() {
                    url(&[])
                } else {
                    url(&next)
                };
                Key {
                    name: name.clone(),
                    active,
                    color: hex(palette[i % palette.len()]),
                    suppressed: active && !shown.contains(name),
                    toggle,
                    isolate,
                }
            })
            .collect()
    }

    pub(super) fn sales(
        &self,
        series: &PriceSeries,
        floor: Option<FloorHistory>,
        pressure: Option<&UndercutPressure>,
    ) -> Option<Panel> {
        let rows: BTreeMap<String, _> = series
            .series
            .iter()
            .filter_map(|entry| {
                let selector = match series.group {
                    SeriesGroup::World => AnySelector::World(entry.id),
                    SeriesGroup::Datacenter => AnySelector::Datacenter(entry.id),
                    SeriesGroup::Region => AnySelector::Region(entry.id),
                };
                let name = self.zones.lookup_selector(selector)?.get_name().to_string();
                Some((name, entry.buckets.as_slice()))
            })
            .collect();
        let names: Vec<_> = rows.keys().cloned().collect();
        let hidden = parse_show(self.query.get("show"), &names);
        let mut active: Vec<_> = names
            .iter()
            .filter(|n| !hidden.contains(n))
            .cloned()
            .collect();
        let mut panel = Panel {
            interval: series.bucket_seconds,
            domain: (!series.is_empty()).then(|| {
                (
                    series.from.and_utc().timestamp(),
                    series.to.and_utc().timestamp() + series.bucket_seconds,
                )
            }),
            ..Panel::default()
        };
        let mut total = 0i128;
        if self.grid {
            let model = build_price_grid(
                &self.zones,
                series,
                &GridOptions {
                    mode: self.mode,
                    sort: self.sort,
                    shared_y: !self.cellscale,
                    hidden_series: hidden.clone(),
                    theme: theme(),
                    ..Default::default()
                },
            );
            if model.overflow > 0 {
                if self.locale == Locale::en {
                    panel.messages.push(format!(
                        "{} more markets. Choose specific markets below to bring them into view.",
                        model.overflow
                    ));
                } else {
                    panel.messages.push(
                        td_string!(self.locale, chart_grid_more)
                            .replace("{n}", &model.overflow.to_string()),
                    );
                }
            }
            active = model.cells.iter().map(|cell| cell.name.clone()).collect();
            for (index, ts) in model.union.timestamps.iter().enumerate() {
                let ts = ts.and_utc().timestamp();
                let values = model
                    .cells
                    .iter()
                    .enumerate()
                    .filter_map(|(i, cell)| {
                        let value = cell.values.get(index).copied().flatten()?;
                        Some(observation(
                            self.mode,
                            i,
                            value,
                            bucket_at(rows.get(&cell.name)?, ts)?,
                        ))
                    })
                    .collect();
                panel.points.push(Point(
                    ts,
                    (model.xs[index] * 10.).round() as i32,
                    None,
                    None,
                    values,
                ));
            }
            panel.lanes = model
                .cells
                .into_iter()
                .map(|mut cell| {
                    if let Some(goal) = self.active_goal() {
                        panel.guide.draw(&mut cell.scene, cell.gil_axis, goal);
                    }
                    (Some(cell.name), cell.scene)
                })
                .collect();
        } else {
            if let Some(cap) = self.mode.series_cap()
                && active.len() > cap
            {
                panel.messages.push(format!("Showing {cap} of {} markets. Select a market below or switch to Grid to see each one.",active.len()));
                active.truncate(cap);
            }
            panel.observed_floor = floor
                .as_ref()
                .is_some_and(|f| f.points.iter().any(|p| p.price.is_some()));
            if self.floor && self.has_floor() && !panel.observed_floor {
                panel.messages.push(
                    if floor.is_none() {
                        if self.locale == Locale::en {
                            "Listing history is unavailable."
                        } else {
                            td_string!(self.locale, market_history_floor_error)
                        }
                    } else if self.locale == Locale::en {
                        "No listing prices were recorded in this window."
                    } else {
                        td_string!(self.locale, market_history_no_listings)
                    }
                    .into(),
                );
            }
            if self.pressure && self.has_pressure() && pressure.is_none() {
                panel.messages.push(
                    if self.locale == Locale::en {
                        "Undercut history is unavailable."
                    } else {
                        td_string!(self.locale, undercut_pressure_unavailable)
                    }
                    .into(),
                );
            }
            let mut model = build_price_history_chart(
                &self.zones,
                series,
                &PriceChartOptions {
                    width: WIDTH,
                    height: HEIGHT,
                    theme: theme(),
                    mode: self.mode,
                    show_market_average: self.overlays.market_average,
                    show_trendline: self.overlays.trend,
                    show_volume: self.overlays.quantity,
                    show_legend: false,
                    index_to_percent: self.indexed(),
                    hidden_series: hidden.clone(),
                    time_range: self.window,
                    listing_floor: floor,
                    milestones: self.milestones(panel.domain),
                    war_spans: pressure
                        .map(|p| p.wars.iter().map(|w| (w.start, w.end)).collect())
                        .unwrap_or_default(),
                    ..Default::default()
                },
            );
            panel.domain = model.time_domain.or(panel.domain);
            // Hover slots include explicitly hidden and mode-capped series
            // while the compact browser legend only lists drawn series.
            let order: Vec<_> = model
                .series
                .iter()
                .map(|s| active.iter().position(|name| name == &s.name))
                .collect();
            let first_sale = model
                .hover
                .buckets
                .iter()
                .find(|b| b.series_values.iter().any(Option::is_some))
                .map(|b| b.ts);
            for b in &model.hover.buckets {
                let values = b
                    .series_values
                    .iter()
                    .enumerate()
                    .filter_map(|(i, v)| {
                        let value = v.as_ref()?.1;
                        let slot = order[i]?;
                        let price = bucket_at(rows.get(&active[slot])?, b.ts)?;
                        Some(observation(self.mode, slot, value, price))
                    })
                    .collect::<Vec<_>>();
                if values.is_empty() && b.listing_floor.is_none() {
                    continue;
                }
                // Sales use bucket starts. The shared engine offsets synthetic
                // floor-only points so its centered marker lands on the actual
                // observation. Restore that instant for the table and URLs.
                let ts = if values.is_empty() {
                    let t = b.ts + panel.interval / 2;
                    if first_sale.is_some_and(|first| b.ts < first && t >= first) {
                        continue;
                    }
                    t
                } else {
                    b.ts
                };
                let reading = Point(
                    ts,
                    (b.x * 10.).round() as i32,
                    b.listing_floor,
                    pressure.and_then(|p| pressure_at(p, ts)),
                    values,
                );
                append_point(&mut panel.points, reading);
            }
            if !panel.points.is_empty() {
                if let (Some(goal), Some(axis)) = (self.active_goal(), model.gil_axis) {
                    panel.guide.draw(&mut model.scene, axis, goal);
                }
                panel.lanes.push((None, model.scene));
            }
            if let Some(p) = pressure {
                if p.buckets.iter().any(|b| b.state != PressureState::Unknown) {
                    panel.summary = Some(p.summary.clone());
                    panel.coverage = p.coverage_from;
                    if let Some(time_domain) = model.time_domain
                        && p.buckets.iter().any(|b| b.cuts > 0 || b.trims > 0)
                    {
                        let counts = active
                            .iter()
                            .flat_map(|name| {
                                rows[name]
                                    .iter()
                                    .map(|b| (b.ts.and_utc().timestamp(), b.sales))
                            })
                            .collect::<Vec<_>>();
                        let pane = build_undercut_pressure_chart(
                            p,
                            &counts,
                            &PressurePaneOptions {
                                width: WIDTH,
                                height: (pane_height(WIDTH) * 0.55).round(),
                                time_domain,
                                palette: Default::default(),
                            },
                        );
                        panel.footer = Some(pane.scene);
                    }
                } else {
                    panel
                        .messages
                        .push("Undercut tracking has no observations in this window.".into());
                }
            }
        }
        if let Some(peer) = self.peer()
            && active.len() == 2
            && !self.indexed()
            && let (Some(a), Some(b)) = (rows.get(&self.scope), rows.get(peer))
        {
            panel.gap = super::comparison::Gap::latest(self.mode, a, b);
        }
        let goal = self.active_goal();
        for b in active.iter().flat_map(|name| rows[name]) {
            if let Some(goal) = goal {
                panel.guide.observe(self.mode, b, goal);
            }
            total += i128::from(b.gil);
            panel.units += b.units;
            panel.sales += i64::from(b.sales);
            panel.low = Some(panel.low.map_or(b.low, |v| v.min(b.low)));
            panel.high = Some(panel.high.map_or(b.high, |v| v.max(b.high)));
        }
        if panel.units > 0 {
            panel.average = i32::try_from(total / i128::from(panel.units)).ok();
        }
        panel.keys = self.legend(&names, &hidden, &active);
        panel.names = active;
        Some(panel)
    }
}
