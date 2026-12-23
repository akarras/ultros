use super::{
    plots::{Panel, Point},
    *,
};
use ultros_api_types::undercut_pressure::{PressureSummary, WarStatus};
use ultros_charts::{
    scene::{Node, Scene},
    svg::scene_to_svg,
};

fn scene_html(scene: &Scene) -> Option<String> {
    // This serializer also serves trusted image exports. Here it is inline
    // HTML, so reject image nodes and non-geometry attributes. Text nodes
    // (including axis labels) are escaped by scene_to_svg itself.
    fn safe(value: &str) -> bool {
        !value.contains(['<', '>', '"', '\'', '&'])
    }
    if !safe(&scene.font_family)
        || scene.nodes.iter().any(|node| match node {
            Node::Image { .. } => true,
            Node::Path { d, .. } => !safe(d),
            _ => false,
        })
    {
        return None;
    }
    Some(scene_to_svg(scene).replacen("<svg ", r#"<svg preserveAspectRatio="none" "#, 1))
}

fn interval_label(locale: Locale, from: i64, to: i64) -> String {
    let format_ts = |ts: i64| {
        let Some(dt) = DateTime::from_timestamp(ts, 0) else {
            return String::new();
        };
        if to - from > 86400 * 356 {
            i18n::format_date_day(locale, dt.date_naive())
        } else if to - from > 86400 * 3 {
            if locale == Locale::en {
                dt.format("%b %d").to_string()
            } else {
                i18n::format_date_day(locale, dt.date_naive())
            }
        } else {
            i18n::format_date_short(locale, dt)
        }
    };
    format!("{} – {} UTC", format_ts(from), format_ts(to))
}

fn floor_lifetime(locale: Locale, secs: i64) -> String {
    if locale == Locale::en {
        if secs >= 86400 {
            format!("{:.1} days", secs as f64 / 86400.)
        } else if secs >= 3600 {
            format!("{:.1} hours", secs as f64 / 3600.)
        } else if secs >= 60 {
            format!("{} min", secs / 60)
        } else {
            format!("{secs} s")
        }
    } else if secs >= 86400 {
        td_string!(
            locale,
            undercut_pressure_days,
            n = format!("{:.1}", secs as f64 / 86400.)
        )
    } else if secs >= 3600 {
        td_string!(
            locale,
            undercut_pressure_hours,
            n = format!("{:.1}", secs as f64 / 3600.)
        )
    } else if secs >= 60 {
        td_string!(locale, undercut_pressure_minutes, n = secs / 60)
    } else {
        format!("{secs} s")
    }
}

fn counted(locale: Locale, value: impl Into<i128>, unit: &str) -> String {
    let value = value.into();
    let suffix = if value == 1 { "" } else { "s" };
    format!("{} {unit}{suffix}", i18n::gil_in(locale, value))
}

async fn pressure_summary(
    locale: Locale,
    s: &PressureSummary,
    panel: &Panel,
    world: Option<&str>,
) -> Option<String> {
    let is_en = locale == Locale::en;
    let trend = s.floor_trend_24h.map(|n| format!("{:+.1}%", n * 100.));
    let status = match s.war {
        WarStatus::None => {
            if is_en {
                "No price war".to_owned()
            } else {
                td_string!(locale, undercut_pressure_war_none).to_owned()
            }
        }
        WarStatus::Active => {
            if is_en {
                "Active price war".into()
            } else {
                td_string!(locale, undercut_pressure_war_active).to_owned()
            }
        }
        WarStatus::Ended { at } => {
            let when = DateTime::from_timestamp(at, 0)
                .map(|dt| i18n::format_date_short(locale, dt))
                .unwrap_or_default();
            format!("Ended {when} UTC")
        }
    };
    let detail = s.last_war.as_ref().map(|w| {
        format!(
            "{} · {}",
            counted(locale, w.undercuts, "cut"),
            counted(locale, w.sellers, "seller")
        )
    });
    let duration = s
        .floor_holds_median_secs
        .map(|secs| floor_lifetime(locale, secs));
    let contested = s
        .contested_share
        .map(|n| format!("{:.1}% of tracked hours", n * 100.));
    let rate = s
        .typical_undercuts_per_hour
        .map(|n| format!("{n:.1} undercuts/h"));
    let total = u64::from(s.episodes_left) + u64::from(s.episodes_undercut);
    let result = if total > 0 {
        format!(
            "{:.0}% undercut",
            100. * f64::from(s.episodes_undercut) / total as f64
        )
    } else {
        "No completed runs".into()
    };
    let title = td_string!(locale, undercut_pressure_title);
    let cuts_label = if is_en {
        "Cuts"
    } else {
        td_string!(locale, undercut_pressure_legend_cuts)
    };
    let trims_label = if is_en {
        "Trims"
    } else {
        td_string!(locale, undercut_pressure_legend_trims)
    };
    let sales_label = td_string!(locale, undercut_pressure_legend_sales);
    let trend_heading = if is_en {
        "Floor · last 24h"
    } else {
        td_string!(locale, undercut_pressure_card_trend)
    };
    let holds_heading = if is_en {
        "Median floor lifetime"
    } else {
        td_string!(locale, undercut_pressure_card_holds)
    };
    let outcome_heading = if is_en {
        "Floor changes"
    } else {
        td_string!(locale, undercut_pressure_card_outcome)
    };
    let coverage_str = panel.coverage.and_then(|start| {
        DateTime::from_timestamp(start, 0).map(|dt| i18n::format_date_day(locale, dt.date_naive()))
    });
    Some(markup! {
        <div class="tc-pressure-label">
            <h3>(title) if let Some(world)=world {" · "(world)}</h3>
            if panel.footer.is_some(){
                <span class="tc-cuts">(cuts_label)</span><span class="tc-trims">(trims_label)</span><span class="tc-sale-line">(sales_label)</span>
                <span class="tc-muted">"Strip shows calm, churn and price wars"</span>
            }else{
                <span class="tc-muted">"No undercuts in tracked intervals"</span>
            }
            if let Some(start)=&coverage_str {
                <span class="tc-muted">"Tracking since "(start)</span>
            }
        </div>
        <dl class="tc-pressure-stats">
            <div><dt>(trend_heading)</dt><dd>(trend.as_deref().unwrap_or("Not tracked"))</dd>
                <dd>(status)</dd>
                if let Some(text)=detail{<dd>(text)</dd>}
            </div>
            <div><dt>"Competition"</dt><dd>(rate.as_deref().unwrap_or("—"))</dd>
                if let Some(text)=contested{<dd>(text)" contested"</dd>}
            </div>
            <div><dt>(holds_heading)</dt><dd>(duration.as_deref().unwrap_or("—"))</dd>
                <dd>"Time before the cheapest offer changed"</dd>
            </div>
            <div><dt>(outcome_heading)</dt><dd>(result)</dd><dd>(i18n::gil_in(locale, s.episodes_left))" left the board · "(i18n::gil_in(locale, s.episodes_undercut))" undercut"</dd></div>
        </dl>
    })
}

fn describe(
    locale: Locale,
    point: &Point,
    names: &[String],
    mode: ChartMode,
    percent: bool,
) -> String {
    let gil_unit = td_string!(locale, grid_unit_gil);
    let mut values = vec![];
    for record in &point.4 {
        match (mode, record.as_slice()) {
            (ChartMode::Density, [_, lo, hi, count, total]) => values.push(format!(
                "{} · busiest band {}–{} {gil_unit} ({})",
                counted(locale, *total, "sale"),
                i18n::gil_in(locale, *lo),
                i18n::gil_in(locale, *hi),
                counted(locale, *count, "sale")
            )),
            (_, [i, price, units, sales, extra @ ..]) => {
                let label = names.get(*i as usize).map_or("", String::as_str);
                let price = match extra {
                    [open, high, low, close] => format!(
                        "open {}, high {}, low {}, close {} {gil_unit}",
                        i18n::gil_in(locale, *open),
                        i18n::gil_in(locale, *high),
                        i18n::gil_in(locale, *low),
                        i18n::gil_in(locale, *close)
                    ),
                    [p25, p50, p75] => {
                        format!(
                            "{}–{} {gil_unit}, {} {}",
                            i18n::gil_in(locale, *p25),
                            i18n::gil_in(locale, *p75),
                            td_string!(locale, chart_stat_median),
                            i18n::gil_in(locale, *p50)
                        )
                    }
                    _ if percent => format!("{:+.2}%", *price as f64 / 100.),
                    _ => format!(
                        "{} {gil_unit}",
                        gil_hundredths_in(locale, i128::from(*price))
                    ),
                };
                values.push(format!(
                    "{label} · {price} · {} · {}",
                    counted(locale, *units, "unit"),
                    counted(locale, *sales, "sale")
                ));
            }
            _ => {}
        }
    }
    if let Some(floor) = point.2 {
        values.push(format!("Floor {} {gil_unit}", i18n::gil_in(locale, floor)));
    }
    if let Some([phase, cuts, trims, sellers]) = point.3 {
        let phase = match phase {
            3 => {
                if locale == Locale::en {
                    "Price war"
                } else {
                    td_string!(locale, undercut_pressure_state_war)
                }
            }
            2 => td_string!(locale, undercut_pressure_state_churn),
            _ => td_string!(locale, undercut_pressure_state_calm),
        };
        values.push(format!(
            "{phase} · {} · {} · {}",
            counted(locale, cuts, "cut"),
            counted(locale, trims, "trim"),
            counted(locale, sellers, "seller")
        ));
    }
    values.join(" / ")
}

impl Study {
    async fn values(&self, panel: &Panel) -> Option<String> {
        let locale = self.locale;
        let is_en = locale == Locale::en;
        let count = panel.points.len();
        let open = self
            .query
            .get("values")
            .parse::<usize>()
            .is_ok_and(|n| n > 0);
        let size = (64 / panel.names.len().max(1)).clamp(4, 24);
        let page = self.query.page_for("values", count, size);
        let total = count.div_ceil(size);
        let link = |n: usize| {
            self.link(&[("values", &n.to_string())])
                .replace("#market-history", "#tc-readings")
        };
        let samples = panel.points.iter().rev().skip((page - 1) * size).take(size);
        let page_word = td_string!(locale, search_result_type_page);
        let col_time = if is_en {
            "Time · UTC".to_owned()
        } else {
            format!("{} · UTC", td_string!(locale, a11y_time))
        };
        let col_values = if is_en {
            "Values"
        } else {
            td_string!(locale, grid_query_value)
        };
        Some(markup! {
            <div id="tc-readings">
                <div class="tc-value-nav">
                    <a data-topcoat-link="intent" data-study="values" href=(if open{self.link(&[])}else{link(1)}) aria-expanded=(open.to_string())>
                        (if open{"Hide readings".to_string()}else{format!("View all {} readings",i18n::gil_in(locale, count as i64))})
                    </a>
                    if open{
                        <nav aria-label="Chart readings">
                            if page>1{<a data-topcoat-link="intent" data-study="newer" href=(link(page-1))>"← Newer"</a>}
                            if is_en {
                                <span>"Page "(page)" of "(total)</span>
                            } else {
                                <span>(page_word)" "(page)" / "(total)</span>
                            }
                            if page<total{<a data-topcoat-link="intent" data-study="older" href=(link(page+1))>"Older →"</a>}
                        </nav>
                    }
                </div>
                if open{
                    <table>
                        <caption>(if is_en{"Market history"}else{td_string!(locale, market_history_aria)})" · "(self.scope.as_str()) if let Some(peer)=self.peer(){" + "(peer)} " · "(mode_label(locale, self.mode))</caption>
                        <thead><tr><th scope="col">(col_time)</th><th scope="col">(col_values)</th></tr></thead>
                        <tbody>
                            for p in samples{
                                <tr><th scope="row">(format_time(p.0,"%Y-%m-%d %H:%M"))</th><td>(describe(locale, p,&panel.names,self.mode,self.indexed()))</td></tr>
                            }
                        </tbody>
                    </table>
                }
            </div>
        })
    }

    async fn legend_html(&self, panel: &Panel) -> Option<String> {
        let cap = (!self.grid).then(|| self.mode.series_cap()).flatten();
        Some(markup! {
            <div class="tc-study-keys">
                if !panel.keys.is_empty(){
                    <nav aria-label="Visible markets">
                        for key in &panel.keys{
                            if panel.keys.len()>1{
                                <span class="tc-series-control" data-tone=(&key.color)>
                                    <a data-topcoat-link="intent" data-study="market" href=(&key.toggle)
                                        aria-current=((key.active && !key.suppressed).to_string())
                                        title=(if cap==Some(1){"Plot this market"}else if key.active && !key.suppressed{"Hide this market"}else{"Show this market"})>
                                        <i aria-hidden="true"></i>(&key.name)
                                    </a>
                                    if cap!=Some(1){
                                        <a data-topcoat-link="intent" data-study="isolate" href=(&key.isolate) aria-label=(format!("Only show {}",key.name))>"Only"</a>
                                    }
                                </span>
                            }else{
                                <span class="tc-series-control" data-tone=(&key.color)><i aria-hidden="true"></i>(&key.name)</span>
                            }
                        }
                        if !self.query.get("show").is_empty(){
                            <a data-topcoat-link="intent" data-study="reset-markets" href=(self.link(&[("show","")]))>"Reset markets"</a>
                        }
                    </nav>
                }
            </div>
        })
    }

    pub(super) async fn panel(&self, panel: &Panel) -> Option<String> {
        let locale = self.locale;
        let is_en = locale == Locale::en;
        let density = self.mode == ChartMode::Density;
        let description = match self.mode {
            ChartMode::Price if self.indexed() => "Change from each market’s first traded price",
            ChartMode::Price => "Volume-weighted sale prices",
            ChartMode::Range => "Middle 50% of sale prices and median",
            ChartMode::Candles => "Open, high, low and close",
            ChartMode::Density => "Sales by price · brighter cells mean more sales",
        };
        let span = self
            .window
            .or(panel.domain)
            .map(|(from, to)| interval_label(locale, from, to));
        let mut html = markup! {
            <div class="tc-study-caption">
                <p>(description)
                    if panel.interval>0{" · "(duration_in(locale, panel.interval))(if is_en{" intervals"}else{""})}
                </p>
                if let Some(span)=span{<span>(span)</span>}
            </div>
        };
        let notices = markup! {
            for message in &panel.messages{
                <p class="tc-study-message">(message)</p>
            }
        };
        html.push_str(&self.legend_html(panel).await?);
        let Some(last) = panel.points.last() else {
            html.push_str(&notices);
            html.push_str(&markup!{
                <p class="tc-note" role="status">(if is_en{"No observations for this selection. "}else{td_string!(locale, chart_no_sales_in_window)}) if !is_en{" "}
                    <a data-topcoat-link="intent" data-study="reset" href=(self.link(&[("range","all"),("from",""),("to",""),("show",""),("hq","false")]))>"Show all markets, dates and qualities"</a>
                </p>
            });
            return Some(html);
        };
        let points = serde_json::to_string(&panel.points).ok()?;
        let labels = serde_json::to_string(&panel.names).ok()?;
        let n = panel.points.len() - 1;
        let cursor = panel
            .points
            .iter()
            .rposition(|p| !p.4.is_empty())
            .unwrap_or(n);
        let sample = &panel.points[cursor];
        let summary = describe(locale, sample, &panel.names, self.mode, self.indexed());
        let first = &panel.points[0];
        let sample_time = DateTime::from_timestamp(sample.0, 0)
            .map(|dt| {
                format!(
                    "{} · {} UTC",
                    i18n::format_date_day(locale, dt.date_naive()),
                    dt.format("%H:%M")
                )
            })
            .unwrap_or_default();
        let avg_label = if is_en {
            "Weighted average "
        } else {
            td_string!(locale, market_history_avg_sale)
        };
        let floor_key = if is_en {
            "Listing floor"
        } else {
            td_string!(locale, a11y_floor)
        };
        let trend_key = td_string!(locale, chart_legend_trend);
        html.push_str(&markup!{
            <div class="tc-study-facts">
                <span><strong>(i18n::gil_in(locale, panel.sales))</strong>(if panel.sales==1{" sale"}else{" sales"})</span>
                if !density{
                    <span><strong>(i18n::gil_in(locale, panel.units))</strong>(if panel.units==1{" unit"}else{" units"})</span>
                    if panel.average.is_some(){
                        <span class="tc-average">(avg_label) if !is_en{" "}<strong class="tc-gil">(amount_in(locale, panel.average))</strong></span>
                        <span>"Low / high "<strong class="tc-gil">(amount_in(locale, panel.low))" / "(amount_in(locale, panel.high))</strong></span>
                    }
                    if panel.observed_floor{<span class="tc-floor-key">if self.peer().is_some(){(&self.scope)" · "}(floor_key)</span>}
                    if self.mode==ChartMode::Candles{
                        <span class="tc-rise">"↑ Up"</span><span class="tc-fall">"↓ Down"</span>
                    }
                    if !self.grid && !self.indexed() && self.overlays.trend{<span class="tc-trend-key">(trend_key)</span>}
                }else{
                    <span class="tc-ramp">"Fewer"<i aria-hidden="true"></i>"More"</span>
                }
            </div>
            <div class="tc-probe" data-points=(points) data-series=(labels)
                data-unit=(panel.interval) data-mode=(self.mode.to_string()) data-indexed=(self.indexed().to_string())>
                <div><time>(sample_time)</time>
                    if n > 0 { <small class="tc-reading-index" hidden="hidden" aria-hidden="true">(i18n::gil_in(locale, (cursor + 1) as u64))" / "(i18n::gil_in(locale, (n + 1) as u64))</small> }
                    <span>(&summary)</span>
                </div>
                if n > 0 {
                    <div class="tc-read-steps" hidden="hidden">
                        <button type="button" class="tc-view-button" title="Previous reading" aria-label="Previous reading" aria-disabled=(if cursor == 0 { "true" } else { "false" })>"←"</button>
                        <input type="range" min="0" max=(n) value=(cursor) step="1" aria-label="Inspect historical readings">
                        <button type="button" class="tc-view-button" title="Next reading" aria-label="Next reading" aria-disabled=(if cursor == n { "true" } else { "false" })>"→"</button>
                        <output class="tc-sr"></output>
                    </div>
                } else {
                    <input type="range" hidden="hidden" min="0" max=(n) value=(cursor) step="1" aria-label="Inspect historical readings">
                }
            </div>
        });
        if self.grid {
            html.push_str("<div class=\"tc-study-grid\">");
        }
        for (index, (name, scene)) in panel.lanes.iter().enumerate() {
            html.push_str("<figure class=\"tc-study-plot\">");
            if let Some(name) = name {
                html.push_str(&markup! {<figcaption>(name)
                if let Some(note)=panel.guide.outside(index) {
                    <small class="tc-goal-out">(note)</small>
                }
                <span></span></figcaption>});
            }
            html.push_str("<div class=\"tc-scene\" aria-hidden=\"true\">");
            html.push_str(&scene_html(scene)?);
            if let Some(footer) = &panel.footer {
                html.push_str(&scene_html(footer)?);
            }
            html.push_str("</div></figure>");
        }
        if self.grid {
            html.push_str("</div>");
        }
        if last.0 > first.0 {
            let zoom_label = td_string!(locale, npc_map_zoom_in);
            html.push_str(&markup!{
                <div class="tc-slice" hidden="hidden">
                    <button class="tc-slice-mode" type="button" aria-pressed="false">"Select interval"</button>
                    <span>"Drag across the plot or set a start and end."</span>
                    <button type="button" data-edge="from">"Set start"</button>
                    <button type="button" data-edge="to">"Set end"</button>
                    <a data-topcoat-link="intent" data-study="zoom" hidden="hidden">(zoom_label)</a>
                </div>
            });
        }
        html.push_str(&notices);
        if let Some(summary) = &panel.summary {
            html.push_str(
                &pressure_summary(
                    locale,
                    summary,
                    panel,
                    self.peer().map(|_| self.scope.as_str()),
                )
                .await?,
            );
        }
        html.push_str(&self.values(panel).await?);
        Some(html)
    }
}
