//! Server-side price studies. Only an explicit request visits ClickHouse.
//! The initial item document streams its book first. Subsequent chart
//! requests render just this panel, using the same GET links as no-JS users.
use super::*;
use chrono::{DateTime, NaiveDateTime, Utc};
use std::sync::Arc;
use ultros_api_types::{
    PriceSeries,
    floor_history::FloorHistory,
    price_density::PriceDensity,
    price_series::{HqFilter, SeriesGroup},
    undercut_pressure::UndercutPressure,
    world_helper::WorldHelper,
};
use ultros_app::{
    ChartView,
    chart_query::{
        Overlays, RangePreset, chart_quality, chart_quality_param, dynamic_default_preset,
        resolve_range,
    },
    i18n::{Locale, td_string},
};
use ultros_charts::{
    charts::{ChartMode, grid::GridSort},
    data::grouping::{GroupLevel, available_group_levels},
};
mod comparison;
mod goal;
mod plots;
mod readings;
#[cfg(test)]
mod tests;

// Chart readings are stored in hundredths. Keep the same precision in
// the cursor, the text-only table and the difference between markets.
#[cfg_attr(not(test), allow(dead_code))]
fn gil_hundredths(value: i128) -> String {
    gil_hundredths_in(Locale::en, value)
}

fn gil_hundredths_in(locale: Locale, value: i128) -> String {
    let whole = i18n::gil_in(locale, value / 100);
    match value % 100 {
        0 => whole,
        cents if cents % 10 == 0 => format!("{whole}.{}", cents / 10),
        cents => format!("{whole}.{cents:02}"),
    }
}

fn mode_label(locale: Locale, mode: ChartMode) -> &'static str {
    if locale == Locale::en {
        return mode.label();
    }
    match mode {
        ChartMode::Price => td_string!(locale, chart_mode_price),
        ChartMode::Candles => td_string!(locale, chart_mode_candles),
        ChartMode::Range => td_string!(locale, chart_mode_range),
        ChartMode::Density => td_string!(locale, chart_mode_density),
    }
}

fn group_label(locale: Locale, level: GroupLevel) -> &'static str {
    if locale == Locale::en {
        return level.label();
    }
    match level {
        GroupLevel::Region => td_string!(locale, chart_color_region),
        GroupLevel::Datacenter => td_string!(locale, chart_color_datacenter),
        GroupLevel::World => td_string!(locale, chart_color_world),
    }
}

pub(super) const KEYS: &[&str] = &[
    "mode",
    "range",
    "group",
    "from",
    "to",
    "hq",
    "overlays",
    "floor",
    "pressure",
    "show",
    "cellscale",
    "sort",
    "values",
    "goal",
];

pub(super) fn open(q: &Query) -> bool {
    matches!(q.get("view"), "overlay" | "grid")
        || (q.get("view").is_empty() && KEYS.iter().any(|k| !q.get(k).is_empty()))
}

// Compact windows travel to both detailed charts and Classic. Only 90 days
// lacks a rolling preset. An explicit chart selection takes precedence.
fn expand_period(q: &mut Query, now: i64) {
    if ["range", "from", "to"]
        .iter()
        .any(|key| !q.get(key).is_empty())
    {
        return;
    }
    let preset = match q.get("period") {
        "7" => RangePreset::Week,
        "30" => RangePreset::Month,
        "365" => RangePreset::Year,
        "90" => {
            q.0.insert("from".into(), (now - 90 * 86_400).to_string());
            q.0.insert("to".into(), now.to_string());
            return;
        }
        _ => return,
    };
    q.0.insert("range".into(), preset.to_string());
}

// Keep the quick chart's window in sync when a study preset changes.
// Custom dates have no compact equivalent except the 90-day shortcut.
pub(super) fn sync_period(q: &mut Query, now: i64) {
    let period = match q.get("range") {
        "7d" => "7",
        "1mo" => "30",
        "1y" => "365",
        "" if q.get("from").is_empty() && q.get("to").is_empty() => {
            if open(q) {
                expand_period(q, now);
            }
            return;
        }
        "" if explicit_window(q).is_some_and(|(a, b)| a.abs_diff(b) == 90 * 86_400) => "90",
        _ => {
            q.0.remove("period");
            return;
        }
    };
    q.0.insert("period".into(), period.into());
}

pub(super) fn expand(q: &Query) -> String {
    let mut link = q.clone();
    expand_period(&mut link, Utc::now().timestamp());
    format!("{}#market-history", link.url(&[("view", "overlay")]))
}

/// Listing shortcuts carry a price snapshot, never a live or account-bound
/// reference. Match the chart to the quality the player actually clicked.
pub(super) fn compare_listing(q: &Query, hq: bool, price: i32) -> String {
    let mut link = q.clone();
    for key in ["mode", "overlays", "show", "page", "values", "pick", "full"] {
        link.0.remove(key);
    }
    link.0.insert("goal".into(), price.to_string());
    link.0
        .insert("quality".into(), if hq { "hq" } else { "nq" }.into());
    // An explicit hq=false overrides quality=nq in legacy chart URLs.
    if hq {
        link.0.insert("hq".into(), "true".into());
    } else {
        link.0.remove("hq");
    }
    expand(&link)
}

struct Study {
    locale: Locale,
    query: Query,
    scope: String,
    item: i32,
    levels: Vec<GroupLevel>,
    group: GroupLevel,
    quality: HqFilter,
    mode: ChartMode,
    grid: bool,
    sort: GridSort,
    cellscale: bool,
    overlays: Overlays,
    floor: bool,
    pressure: bool,
    goal: Option<i32>,
    window: Option<(i64, i64)>,
    preset: Option<RangePreset>,
    date_error: Option<&'static str>,
    zones: Arc<WorldHelper>,
}

fn param<T: std::str::FromStr>(q: &Query, key: &str, default: T) -> Option<T> {
    match q.get(key) {
        "" => Some(default),
        value => value.parse().ok(),
    }
}

fn instant(text: &str) -> Option<i64> {
    // Also accept datetime-local submissions. Both the labels and the
    // server's form controls are UTC, including across DST transitions.
    text.parse::<u32>().ok().map(i64::from).or_else(|| {
        ["%Y-%m-%dT%H:%M", "%Y-%m-%dT%H:%M:%S"]
            .iter()
            .find_map(|fmt| {
                NaiveDateTime::parse_from_str(text, fmt)
                    .ok()
                    .map(|t| t.and_utc().timestamp())
            })
            .filter(|t| u32::try_from(*t).is_ok())
    })
}

fn explicit_window(q: &Query) -> Option<(i64, i64)> {
    Some((instant(q.get("from"))?, instant(q.get("to"))?))
}

pub(super) fn classic_compact_query(q: &Query, now: i64) -> String {
    let mut link = q.clone();
    expand_period(&mut link, now);
    // After leaving a study through another tab the saved dates may still
    // be UTC form values. Classic reads only the epoch form of the pair.
    if !link.get("range").is_empty() {
        link.0.remove("from");
        link.0.remove("to");
    } else if let Some((a, b)) = explicit_window(&link) {
        link.0.insert("from".into(), a.min(b).to_string());
        link.0.insert("to".into(), a.max(b).min(now).to_string());
    }
    classic_query(&link)
}

fn classic_query(q: &Query) -> String {
    // A plain listings or basket link seeds only the listing filter.
    // With a chart window the independent HQ override wins in both views.
    let hq = if !q.get("hq").is_empty() || !q.get("range").is_empty() || !q.get("from").is_empty() {
        let quality = chart_quality(q.get("hq"), q.get("quality")).unwrap_or_default();
        chart_quality_param(quality, q.get("quality"))
    } else {
        ""
    };
    q.url(&[
        ("full", "1"),
        ("market", ""),
        ("need", ""),
        ("quantity", q.get("need")),
        ("period", ""),
        ("values", ""),
        ("goal", ""),
        ("pressure", ""),
        ("hq", hq),
    ])
}

impl Study {
    #[cfg_attr(not(test), allow(dead_code))]
    fn new(
        q: &Query,
        scope: &str,
        item: i32,
        zones: Arc<WorldHelper>,
        latest: Option<i64>,
        now: i64,
    ) -> Option<Self> {
        Self::new_in(Locale::en, q, scope, item, zones, latest, now)
    }

    fn new_in(
        locale: Locale,
        q: &Query,
        scope: &str,
        item: i32,
        zones: Arc<WorldHelper>,
        latest: Option<i64>,
        now: i64,
    ) -> Option<Self> {
        let mode = param(q, "mode", ChartMode::Price)?;
        let grid =
            param(q, "view", ChartView::Overlay)? == ChartView::Grid && mode != ChartMode::Density;
        let levels = available_group_levels(&zones, scope);
        let group = param(q, "group", levels[0])?;
        let group = if levels.contains(&group) {
            group
        } else {
            levels[0]
        };
        let quality = chart_quality(q.get("hq"), q.get("quality"))?;
        let mut date_error: Option<&'static str> = None;
        let preset = match q.get("range") {
            "" if !q.get("from").is_empty() || !q.get("to").is_empty() => None,
            "" => Some(dynamic_default_preset(latest, now)),
            value => Some(value.parse::<RangePreset>().ok()?),
        };
        let pair = if preset.is_none() {
            match explicit_window(q) {
                Some(pair) => Some(pair),
                None => {
                    date_error = Some("Enter both a valid UTC start and end date.");
                    None
                }
            }
        } else {
            None
        };
        let mut window = resolve_range(preset, pair, now);
        let mut query = q.clone();
        for key in ["range", "from", "to", "full"] {
            query.0.remove(key);
        }
        query
            .0
            .insert("view".into(), if grid { "grid" } else { "overlay" }.into());
        if let Some(preset) = preset {
            query.0.insert("range".into(), preset.to_string());
            // Preserve the open upper bound in the API. All requests for
            // this rolling chart within the same minute share a cache key.
            if let Some((start, _)) = &mut window {
                *start = start.div_euclid(60) * 60;
            }
        } else if let Some((from, to)) = window {
            if from >= now {
                date_error = Some("Start date must be in the past.");
                window = None;
            } else if from >= to {
                date_error = Some("Start date must be before end date.");
                window = None;
            } else {
                let to = to.min(now);
                window = Some((from, to));
                query.0.insert("from".into(), from.to_string());
                query.0.insert("to".into(), to.to_string());
            }
        }
        let mut study = Self {
            locale,
            query,
            scope: scope.into(),
            item,
            quality,
            group,
            mode,
            levels,
            window,
            preset,
            date_error,
            grid,
            overlays: param(q, "overlays", Overlays::default())?,
            sort: param(q, "sort", GridSort::Name)?,
            cellscale: param(q, "cellscale", false)?,
            goal: match q.get("goal") {
                "" => None,
                raw => Some(raw.parse::<i32>().ok().filter(|n| *n > 0)?),
            },
            floor: param(q, "floor", true)?,
            pressure: param(q, "pressure", true)?,
            zones,
        };
        // A candle overlay only draws one market. Use aligned cells for
        // a pair and retain the player's preferred layout for other modes.
        if study.mode == ChartMode::Candles && study.peer().is_some() {
            study.grid = true;
        }
        Some(study)
    }

    fn endpoint(&self, key: &str) -> String {
        let mut path = format!(
            "/api/v1/{key}/{}/{}?hq={}",
            self.scope,
            self.item,
            self.quality.as_str()
        );
        if let Some((from, to)) = self.window {
            path.push_str(&format!("&from={from}"));
            if self.preset.is_none() {
                path.push_str(&format!("&to={to}"));
            }
        }
        path
    }

    fn price_path(&self) -> String {
        let group = SeriesGroup::from(self.group);
        // Keep adaptive narrowing for sparse markets. All three modes reuse
        // the same series cache entry, including its raw-sale detail.
        let mut path = format!("{}&group={}", self.endpoint("price_series"), group.as_str());
        if let Some(peer) = self.peer() {
            path.push_str("&against=");
            path.extend(url::form_urlencoded::byte_serialize(peer.as_bytes()));
        }
        path
    }

    fn indexed(&self) -> bool {
        !self.grid && self.mode == ChartMode::Price && self.overlays.percent_change
    }
    fn has_floor(&self) -> bool {
        !self.grid && self.mode != ChartMode::Density && !self.indexed()
    }
    fn has_pressure(&self) -> bool {
        self.has_world() && self.mode != ChartMode::Density && !self.grid
    }
    fn has_world(&self) -> bool {
        self.levels.as_slice() == [GroupLevel::World]
    }
    fn link(&self, changes: &[(&str, &str)]) -> String {
        let mut params = changes.to_vec();
        if !changes.iter().any(|(key, _)| *key == "values") {
            params.push(("values", ""));
        }
        format!("{}#market-history", self.query.url(&params))
    }
    fn compact(&self) -> String {
        let mut query = self.query.clone();
        for &key in KEYS {
            if key != "hq" {
                query.0.remove(key);
            }
        }
        format!("{}#market-history", query.url(&[("view", "listings")]))
    }
    fn classic(&self) -> String {
        let mut q = self.query.clone();
        q.0.retain(|k, _| {
            matches!(
                k.as_str(),
                "lang" | "exclude-worlds" | "compare-buy-from" | "view" | "need" | "quality"
            ) || KEYS.contains(&k.as_str())
        });
        format!(
            "/item/{}/{}{}#market-history",
            self.scope,
            self.item,
            classic_query(&q)
        )
    }
}

fn format_time(at: i64, layout: &str) -> String {
    DateTime::from_timestamp(at, 0)
        .map(|time| time.format(layout).to_string())
        .unwrap_or_default()
}

fn duration_in(locale: Locale, value: i64) -> String {
    if locale == Locale::en {
        for (step, unit) in [(86_400, "d"), (3_600, "h"), (60, "min")] {
            if value >= step && value % step == 0 {
                return format!("{} {unit}", value / step);
            }
        }
        return format!("{value} s");
    }
    if value >= 86_400 && value % 86_400 == 0 {
        td_string!(locale, market_history_interval_days, value = value / 86_400)
    } else if value >= 3_600 && value % 3_600 == 0 {
        td_string!(locale, market_history_interval_hours, value = value / 3_600)
    } else if value >= 60 && value % 60 == 0 {
        td_string!(locale, market_history_interval_minutes, value = value / 60)
    } else {
        format!("{value} s")
    }
}

impl Study {
    fn layers(&self) -> Vec<(&'static str, &'static str, bool, String)> {
        let locale = self.locale;
        let is_en = locale == Locale::en;
        let mut layers = Vec::new();
        if self.grid {
            layers.push((
                "Separate scales",
                if is_en {
                    "Separate scales"
                } else {
                    td_string!(locale, chart_scale_per_cell)
                },
                self.cellscale,
                self.link(&[("cellscale", if self.cellscale { "" } else { "true" })]),
            ));
            layers.push((
                "Largest move first",
                if is_en {
                    "Largest move first"
                } else {
                    td_string!(locale, chart_sort_change)
                },
                self.sort == GridSort::Change,
                self.link(&[(
                    "sort",
                    if self.sort == GridSort::Change {
                        ""
                    } else {
                        "change"
                    },
                )]),
            ));
        } else {
            let o = self.overlays;
            let mut toggle =
                |study_key: &'static str, label: &'static str, active, next: Overlays| {
                    layers.push((
                        study_key,
                        label,
                        active,
                        self.link(&[("overlays", &next.to_string())]),
                    ));
                };
            if self.mode != ChartMode::Density {
                if !self.indexed() {
                    toggle(
                        "Average",
                        if is_en {
                            "Average"
                        } else {
                            td_string!(locale, chart_toggle_market_avg)
                        },
                        o.market_average,
                        Overlays {
                            market_average: !o.market_average,
                            ..o
                        },
                    );
                    toggle(
                        "Trend",
                        td_string!(locale, chart_legend_trend),
                        o.trend,
                        Overlays {
                            trend: !o.trend,
                            ..o
                        },
                    );
                }
                toggle(
                    "Volume",
                    if is_en {
                        "Volume"
                    } else {
                        td_string!(locale, chart_legend_quantity)
                    },
                    o.quantity,
                    Overlays {
                        quantity: !o.quantity,
                        ..o
                    },
                );
                if self.mode == ChartMode::Price {
                    toggle(
                        "% change",
                        if is_en {
                            "% change"
                        } else {
                            td_string!(locale, chart_percent_change)
                        },
                        o.percent_change,
                        Overlays {
                            percent_change: !o.percent_change,
                            ..o
                        },
                    );
                }
            }
            toggle(
                "Patches",
                if is_en {
                    "Patches"
                } else {
                    td_string!(locale, chart_toggle_patches)
                },
                o.patches,
                Overlays {
                    patches: !o.patches,
                    ..o
                },
            );
            if self.has_floor() {
                layers.push((
                    "Listing floor",
                    if is_en {
                        "Listing floor"
                    } else {
                        td_string!(locale, a11y_floor)
                    },
                    self.floor,
                    self.link(&[("floor", if self.floor { "false" } else { "" })]),
                ));
            }
            if self.has_pressure() {
                layers.push((
                    "Undercuts",
                    td_string!(locale, retainers_undercuts_tab),
                    self.pressure,
                    self.link(&[("pressure", if self.pressure { "false" } else { "" })]),
                ));
            }
        }
        layers
    }

    async fn controls(&self, from: i64, to: i64) -> Option<String> {
        let locale = self.locale;
        let is_en = locale == Locale::en;
        let q = &self.query;
        let mode = self.mode;
        let quality = match self.quality {
            HqFilter::Hq => td_string!(locale, lists_workspace_hq),
            HqFilter::Nq => td_string!(locale, lists_workspace_nq),
            HqFilter::Any => td_string!(locale, all_qualities),
        };
        let custom = self.preset.is_none();
        let date = |ts| format_time(ts, "%Y-%m-%dT%H:%M:%S");
        let layers = self.layers();
        let modes = [
            ChartMode::Price,
            ChartMode::Candles,
            ChartMode::Range,
            ChartMode::Density,
        ];
        let views = [
            ("overlay", td_string!(locale, chart_view_overlay)),
            ("grid", td_string!(locale, chart_view_grid)),
        ];
        let windows = [
            (
                RangePreset::Week,
                if is_en {
                    "7D"
                } else {
                    td_string!(locale, chart_range_7d)
                },
            ),
            (
                RangePreset::Month,
                if is_en {
                    "1M"
                } else {
                    td_string!(locale, chart_range_1mo)
                },
            ),
            (
                RangePreset::Year,
                if is_en {
                    "1Y"
                } else {
                    td_string!(locale, chart_range_1y)
                },
            ),
            (RangePreset::All, td_string!(locale, chart_range_all)),
        ];
        let heading = if is_en {
            "Market history"
        } else {
            td_string!(locale, market_history_aria)
        };
        let classic_label = if is_en {
            "Classic view ↗︎".to_owned()
        } else {
            format!("{} ↗︎", td_string!(locale, labs_topcoat_return))
        };
        let options_label = if is_en {
            "Chart options"
        } else {
            td_string!(locale, chart_toolbar_overlays)
        };
        let hq_only_label = td_string!(locale, hq_only);
        let next_quality = |selected| {
            let next = if self.quality == selected {
                HqFilter::Any
            } else {
                selected
            };
            chart_quality_param(next, q.get("quality"))
        };
        Some(markup! {
            <header class="tc-study-head">
                <div>
                    <h2 tabindex="-1">(heading)</h2>
                    <span>(&self.scope) if let Some(peer)=self.peer(){" + "(peer)} " · "(quality)</span>
                </div>
                <div>
                    <a data-topcoat-link="intent" href=(self.compact())>"Quick comparison"</a>
                    <a href=(self.classic())>(classic_label)</a>
                </div>
            </header>
            <div class="tc-study-bar">
                <nav aria-label="Chart type" class="tc-switch">
                    for kind in modes {
                        <a data-topcoat-link="intent" data-study=(kind.to_string()) href=(self.link(&[("mode",&kind.to_string()),("view",if q.get("view")=="grid" && kind!=ChartMode::Density{"grid"}else{"overlay"})])) aria-current=((mode==kind).to_string())>(mode_label(locale, kind))</a>
                    }
                </nav>
                <div class="tc-windows">
                    <nav aria-label="Chart interval" class="tc-switch">
                        for (key,label) in windows {
                            <a data-topcoat-link="intent" data-study=(key.to_string()) href=(self.link(&[("range",&key.to_string()),("from",""),("to","")])) aria-current=((self.preset==Some(key)).to_string())>(label)</a>
                        }
                    </nav>
                    <details class="tc-dates" data-custom=(custom.to_string()) open=(self.date_error.is_some())>
                        <summary>"Dates"</summary>
                        <form method="get" data-tc-browse="true" action="#market-history">
                            for (k,v) in &q.0 {
                                if !matches!(k.as_str(),"range"|"from"|"to"|"values") && !v.is_empty() {
                                    <input type="hidden" name=(k) value=(v)>
                                }
                            }
                            <label>"Start · UTC"<input type="datetime-local" step="1" required="required" name="from" min="1970-01-01T00:00:00" value=(date(from))></label>
                            <label>"End · UTC"<input type="datetime-local" step="1" required="required" name="to" min="1970-01-01T00:00:00" value=(date(to))></label>
                            <button class="tc-button">"Apply dates"</button>
                        </form>
                    </details>
                </div>
            </div>
            <details class="tc-study-options">
                <summary>(options_label)<span>(layers.iter().filter(|(_,_,on,_)|*on).map(|(_,label,_,_)|*label).collect::<Vec<_>>().join(" · "))</span></summary>
                <div class="tc-study-rows">
                if mode!=ChartMode::Density && self.levels.len()>1 {
                    <nav class="tc-switch" aria-label="Group prices by">
                        for level in &self.levels {
                            <a data-topcoat-link="intent" data-study=(level.to_string()) href=(self.link(&[("group",&level.to_string()),("show",""),("against","")])) aria-current=((*level==self.group).to_string())>(group_label(locale, *level))</a>
                        }
                    </nav>
                }
                if mode==ChartMode::Candles && self.peer().is_some() {
                    <span class="tc-muted">"Candles use a grid to show both markets."</span>
                } else if mode!=ChartMode::Density && (self.levels.len()>1 || self.peer().is_some()) {
                    <nav class="tc-switch" aria-label="Chart layout">
                        for (key,label) in views {
                            <a data-topcoat-link="intent" data-study=(key) href=(self.link(&[("view",key)])) aria-current=((key==q.get("view")).to_string())>(label)</a>
                        }
                    </nav>
                }
                <nav class="tc-study-toggles" aria-label="Chart options">
                    for (study_key,label,active,url) in &layers{
                        <a data-topcoat-link="intent" data-study=(study_key) aria-current=(active.to_string()) href=(url)>(label)</a>
                    }
                    <a data-topcoat-link="intent" data-study="nq" href=(self.link(&[("hq",next_quality(HqFilter::Nq))])) aria-current=((self.quality==HqFilter::Nq).to_string())>(td_string!(locale, lists_workspace_nq))</a>
                    <a data-topcoat-link="intent" data-study="hq" href=(self.link(&[("hq",next_quality(HqFilter::Hq))])) aria-current=((self.quality==HqFilter::Hq).to_string())>(hq_only_label)</a>
                </nav>
                </div>
            </details>
        })
    }

    async fn load(&self, api: &SsrApi) -> Option<plots::Panel> {
        if self.mode == ChartMode::Density {
            // For a bounded density window read only the cells. For all
            // history get the actual data domain first, like the live chart.
            let mut path = format!("{}&price_bins=32", self.endpoint("price_density"));
            if self.window.is_none() {
                let series = read::<PriceSeries>(api, self.price_path()).await?;
                if !series.is_empty() {
                    let from = series.from.and_utc().timestamp();
                    let to = series.to.and_utc().timestamp() + series.bucket_seconds;
                    path.push_str(&format!("&from={from}&to={to}"));
                }
            }
            let density = read::<PriceDensity>(api, path).await?;
            return self.density(&density);
        }
        let prices = async {
            let series = read::<PriceSeries>(api, self.price_path()).await?;
            let pressure = if self.has_pressure() && self.pressure && series.bucket_seconds > 0 {
                let path = format!(
                    "{}&bucket={}",
                    self.endpoint("undercut_pressure"),
                    series.bucket_seconds
                );
                read::<UndercutPressure>(api, path).await
            } else {
                None
            };
            Some((series, pressure))
        };
        let floor = async {
            if self.has_floor() && self.floor {
                read::<FloorHistory>(api, self.endpoint("floor_history")).await
            } else {
                None
            }
        };
        let (sales, floor) = futures::join!(prices, floor);
        let (series, pressure) = sales?;
        self.sales(&series, floor, pressure.as_ref())
    }

    async fn html(&self, api: &SsrApi) -> Option<String> {
        let panel = if self.date_error.is_some() {
            None
        } else {
            self.load(api).await
        };
        self.render(panel, Utc::now().timestamp()).await
    }

    async fn render(&self, panel: Option<plots::Panel>, now: i64) -> Option<String> {
        let locale = self.locale;
        let is_en = locale == Locale::en;
        let (from, to) = self
            .window
            .or_else(|| panel.as_ref()?.domain)
            .unwrap_or((now - 604_800, now));
        let mut html = String::from(
            "<section id=\"market-history\" class=\"tc-study\" aria-label=\"Detailed market history\">",
        );
        html.push_str(&self.controls(from, to).await?);
        let detail = panel.as_ref();
        html.push_str("<details class=\"tc-study-plan\">");
        html.push_str(&markup!{
            <summary>"Compare & goal"
                <span class="tc-plan-summary">
                    if let Some(note)=self.comparison_hint(detail) { <b>(note)</b> }
                    if let Some(goal)=self.goal {
                        if self.active_goal().is_none(){
                            <span>"Goal hidden in this view"</span>
                        } else if let Some(p)=detail.filter(|p| p.guide.count>0) {
                            <span>(i18n::gil_in(locale, p.guide.hits as i64))" / "(i18n::gil_in(locale, p.guide.count as i64))" at or below "<strong class="tc-gil">(i18n::gil_in(locale, goal))</strong></span>
                        } else {
                            <span>"Goal "<strong class="tc-gil">(i18n::gil_in(locale, goal))</strong></span>
                        }
                    }
                </span>
            </summary>
        });
        html.push_str("<div class=\"tc-study-tools\">");
        html.push_str(&self.comparison_html(detail).await?);
        html.push_str(&self.goal_html(detail).await?);
        html.push_str("</div></details>");
        if let Some(error) = self.date_error {
            html.push_str(&markup! {
                <p class="tc-note" role="alert">(error)" "
                    <a data-topcoat-link="intent" href=(self.link(&[("range","7d"),("from",""),("to","")]))>"Use last 7 days"</a>" or "
                    <a data-topcoat-link="intent" href=(self.compact())>"check recent sales"</a>"."
                </p>
            });
        } else if let Some(panel) = panel {
            html.push_str(&self.panel(&panel).await?);
        } else {
            let unavail = if is_en {
                "History is temporarily unavailable. "
            } else {
                td_string!(locale, market_history_unavailable)
            };
            let retry_label = td_string!(locale, connected_regions_retry);
            html.push_str(&markup! {
                <p class="tc-note" role="status">(unavail) if !is_en{" "}
                    <a data-topcoat-link="intent" href=(self.link(&[])) data-study="retry">(retry_label)</a>" · "
                    <a data-topcoat-link="intent" href=(self.compact())>(if is_en{"check recent sales"}else{td_string!(locale, sale_history)})</a>
                </p>
            });
        }
        html.push_str("</section>");
        Some(html)
    }
}

async fn read<T: DeserializeOwned>(api: &SsrApi, path: String) -> Option<T> {
    tokio::time::timeout(std::time::Duration::from_secs(8), public_get(api, &path))
        .await
        .ok()
        .flatten()
}

pub(super) fn prepare(
    site: &Site<'_>,
    q: &Query,
    scope: &str,
    id: i32,
    latest: Option<i64>,
) -> Option<(
    String,
    impl std::future::Future<Output = String> + Send + 'static + use<>,
)> {
    let api = site.api.clone();
    let locale = site.locale;
    let study = Study::new_in(
        locale,
        q,
        scope,
        id,
        site.state.world_helper.clone(),
        latest,
        Utc::now().timestamp(),
    )?;
    let fallback = if locale == Locale::en {
        "<p>Unable to render this chart.</p>".to_owned()
    } else {
        format!("<p>{}</p>", td_string!(locale, market_history_unavailable))
    };
    Some((study.classic(), async move {
        study.html(&api).await.unwrap_or(fallback)
    }))
}

#[cfg(test)]
mod date_validation_tests {
    use super::*;
    use ultros_api_types::world::{Datacenter, Region, World, WorldData};

    const NOW: i64 = 1_780_000_024;

    fn sample_zones() -> Arc<WorldHelper> {
        Arc::new(WorldHelper::new(WorldData {
            regions: vec![Region {
                id: 3,
                name: "North-America".into(),
                datacenters: vec![Datacenter {
                    id: 4,
                    name: "Aether".into(),
                    region_id: 3,
                    worlds: vec![World {
                        id: 1,
                        datacenter_id: 4,
                        name: "Gilgamesh".into(),
                    }],
                }],
            }],
        }))
    }

    #[test]
    fn compact_chart_handoff_uses_one_interval_and_independent_quality_filters() {
        let handoff = |params: &str| {
            let q = Query::parse(&format!("/item/5057?{params}").parse().unwrap());
            let query = classic_compact_query(&q, NOW);
            let classic = Query::parse(&format!("/item/Aether/5057{query}").parse().unwrap());
            for key in ["market", "period", "need", "goal", "pressure", "values"] {
                assert!(!classic.0.contains_key(key), "{query}");
            }
            classic
        };
        let plain = handoff("");
        assert_eq!(plain.0.len(), 1);
        assert_eq!(plain.get("full"), "1");
        let basket = handoff("view=basket&quality=hq&need=35");
        assert_eq!((basket.get("quality"), basket.get("hq")), ("hq", ""));
        let nq = handoff("period=30&quality=nq");
        assert_eq!((nq.get("quality"), nq.get("hq")), ("nq", "nq"));
        let nq = handoff("period=7&quality=hq&hq=nq");
        assert_eq!((nq.get("quality"), nq.get("hq")), ("hq", "nq"));
        for (period, range) in [("7", "7d"), ("30", "1mo"), ("365", "1y")] {
            let q = handoff(&format!("period={period}&quality=nq&hq=true"));
            assert_eq!(q.get("range"), range);
            assert_eq!((q.get("from"), q.get("to")), ("", ""));
            assert_eq!((q.get("quality"), q.get("hq")), ("nq", "true"));
        }
        let q = handoff(
            "period=90&quality=hq&market=Aether&need=35&exclude-worlds=73&exclude-worlds=54",
        );
        assert_eq!(explicit_window(&q), Some((NOW - 90 * 86_400, NOW)));
        assert_eq!(q.get("range"), "");
        assert_eq!((q.get("quality"), q.get("hq")), ("hq", "true"));
        assert_eq!(q.get("quantity"), "35");
        assert_eq!(q.get("exclude-worlds"), "73,54");
        let q = handoff(
            "view=sales&period=30&quality=hq&hq=false&from=2024-01-01T00%3A00&to=1704067210",
        );
        assert_eq!((q.get("from"), q.get("to")), ("1704067200", "1704067210"));
        assert_eq!(q.get("range"), "");
        assert_eq!((q.get("quality"), q.get("hq")), ("hq", "false"));
        let q = handoff("period=90&range=all&from=1&to=10&goal=85&values=1&pressure=false");
        assert_eq!(q.get("range"), "all");
        assert_eq!((q.get("from"), q.get("to")), ("", ""));
    }

    #[test]
    fn studies_and_compact_charts_share_the_selected_window_and_quality() {
        let zones = sample_zones();
        for (period, range) in [("7", "7d"), ("30", "1mo"), ("365", "1y"), ("90", "")] {
            let path = format!("/item/5057?view=grid&period={period}&quality=hq&hq=nq");
            let mut q = Query::parse(&path.parse().unwrap());
            sync_period(&mut q, NOW);
            assert_eq!(q.get("range"), range);
            if period == "90" {
                assert_eq!(explicit_window(&q), Some((NOW - 90 * 86_400, NOW)));
            }
            let study = Study::new(&q, "Gilgamesh", 5057, zones.clone(), None, NOW).unwrap();
            assert!(study.price_path().contains("hq=nq"));
            for link in [study.compact(), study.classic()] {
                assert!(
                    link.contains("hq=nq") && link.contains("quality=hq"),
                    "{link}"
                );
            }
            assert!(study.compact().contains(&format!("period={period}")));
        }
        for view in ["listings", "overlay"] {
            let path = format!("/item/5057?view={view}&range=7d&period=30");
            let mut q = Query::parse(&path.parse().unwrap());
            sync_period(&mut q, NOW);
            assert_eq!(q.get("period"), "7");
        }
    }

    #[tokio::test]
    async fn hq_chart_toggle_overrides_the_listing_filter_and_keeps_classic_dates() {
        let zones = sample_zones();
        for (flag, active) in [("", true), ("&hq=true", true), ("&hq=false", false)] {
            let path = format!(
                "/item/5057?quality=hq&need=35&from=2024-01-01T00%3A00&to=1704067210{flag}"
            );
            let q = Query::parse(&path.parse().unwrap());
            let study = Study::new(&q, "Gilgamesh", 5057, zones.clone(), None, NOW).unwrap();
            let html = study.render(None, NOW).await.unwrap();
            assert!(html.contains("data-study=\"hq\""));
            assert_eq!(study.quality == HqFilter::Hq, active);
            assert!(html.contains(if active { "hq=false" } else { "hq=true" }));
            let classic = study.classic();
            assert_eq!(classic.contains("hq=true"), active);
            assert_eq!(classic.contains("hq=false"), !active);
            assert!(classic.contains("quality=hq") && !classic.contains("need="));
            assert!(classic.contains("quantity=35") && classic.contains("from=1704067200"));
        }
    }

    #[tokio::test]
    async fn invalid_custom_dates_stay_in_topcoat_and_render_inline_alert() {
        let zones = sample_zones();
        let cases = [
            // Equal bounds (from == to)
            (
                "from=1704067200&to=1704067200",
                "Start date must be before end date.",
            ),
            // Future start (from >= now)
            (
                "from=1780000100&to=1780000200",
                "Start date must be in the past.",
            ),
            // Start exactly at now (from >= now)
            (
                "from=1780000024&to=1780003624",
                "Start date must be in the past.",
            ),
            // Malformed or incomplete custom dates
            (
                "from=2026-02-30T08%3A33&to=1704067200",
                "Enter both a valid UTC start and end date.",
            ),
            (
                "from=1704067200",
                "Enter both a valid UTC start and end date.",
            ),
        ];

        for (params, expected_msg) in cases {
            let q = Query::parse(&format!("/item/Gilgamesh/5057?{params}").parse().unwrap());
            let study = Study::new(&q, "Gilgamesh", 5057, zones.clone(), None, NOW)
                .unwrap_or_else(|| panic!("invalid dates must not kick to Classic: {params}"));
            assert_eq!(study.date_error, Some(expected_msg), "{params}");
            assert_eq!(study.window, None, "{params}");
            let html = study
                .render(None, NOW)
                .await
                .expect("should render inline validation alert");
            assert!(html.contains("role=\"alert\""), "{params}: {html}");
            assert!(html.contains(expected_msg), "{params}: {html}");
            assert!(
                html.contains("class=\"tc-dates\"") && html.contains("open"),
                "dates disclosure should stay open on error: {params}"
            );
            assert!(
                !html.contains("History is temporarily unavailable"),
                "must show validation alert instead of outage fallback: {params}"
            );
        }

        // Valid custom dates continue to work with no alert.
        let q = Query::parse(
            &"/item/Gilgamesh/5057?from=1704067200&to=1704070800"
                .parse()
                .unwrap(),
        );
        let valid = Study::new(&q, "Gilgamesh", 5057, zones, None, NOW).unwrap();
        assert_eq!(valid.date_error, None);
        assert_eq!(valid.window, Some((1_704_067_200, 1_704_070_800)));
    }
}
