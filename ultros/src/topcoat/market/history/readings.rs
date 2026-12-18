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

fn interval_label(from: i64, to: i64) -> String {
    let fmt = if to - from > 86400 * 356 {
        "%b %d, %Y"
    } else if to - from > 86400 * 3 {
        "%b %d"
    } else {
        "%b %d %H:%M"
    };
    format!("{} – {} UTC", format_time(from, fmt), format_time(to, fmt))
}

fn floor_lifetime(secs: i64) -> String {
    if secs >= 86400 {
        format!("{:.1} days", secs as f64 / 86400.)
    } else if secs >= 3600 {
        format!("{:.1} hours", secs as f64 / 3600.)
    } else if secs >= 60 {
        format!("{} min", secs / 60)
    } else {
        format!("{secs} s")
    }
}

fn counted(value: impl Into<i128>, unit: &str) -> String {
    let value = value.into();
    let suffix = if value == 1 { "" } else { "s" };
    format!("{} {unit}{suffix}", gil(value))
}

async fn pressure_summary(
    s: &PressureSummary,
    panel: &Panel,
    world: Option<&str>,
) -> Option<String> {
    let trend = s.floor_trend_24h.map(|n| format!("{:+.1}%", n * 100.));
    let status = match s.war {
        WarStatus::None => "No price war".to_owned(),
        WarStatus::Active => "Active price war".into(),
        WarStatus::Ended { at } => format!("Ended {} UTC", format_time(at, "%b %d %H:%M")),
    };
    let detail = s.last_war.as_ref().map(|w| {
        format!(
            "{} · {}",
            counted(w.undercuts, "cut"),
            counted(w.sellers, "seller")
        )
    });
    let duration = s.floor_holds_median_secs.map(floor_lifetime);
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
    Some(markup! {
        <div class="tc-pressure-label">
            <h3>"Undercut pressure" if let Some(world)=world {" · "(world)}</h3>
            if panel.footer.is_some(){
                <span class="tc-cuts">"Cuts"</span><span class="tc-trims">"Trims"</span><span class="tc-sale-line">"Sales"</span>
                <span class="tc-muted">"Strip shows calm, churn and price wars"</span>
            }else{
                <span class="tc-muted">"No undercuts in tracked intervals"</span>
            }
            if let Some(start)=panel.coverage {
                <span class="tc-muted">"Tracking since "(format_time(start,"%b %d, %Y"))</span>
            }
        </div>
        <dl class="tc-pressure-stats">
            <div><dt>"Floor · last 24h"</dt><dd>(trend.as_deref().unwrap_or("Not tracked"))</dd>
                <dd>(status)</dd>
                if let Some(text)=detail{<dd>(text)</dd>}
            </div>
            <div><dt>"Competition"</dt><dd>(rate.as_deref().unwrap_or("—"))</dd>
                if let Some(text)=contested{<dd>(text)" contested"</dd>}
            </div>
            <div><dt>"Median floor lifetime"</dt><dd>(duration.as_deref().unwrap_or("—"))</dd>
                <dd>"Time before the cheapest offer changed"</dd>
            </div>
            <div><dt>"Floor changes"</dt><dd>(result)</dd><dd>(gil(s.episodes_left))" left the board · "(gil(s.episodes_undercut))" undercut"</dd></div>
        </dl>
    })
}

fn describe(point: &Point, names: &[String], mode: ChartMode, percent: bool) -> String {
    let mut values = vec![];
    for record in &point.4 {
        match (mode, record.as_slice()) {
            (ChartMode::Density, [_, lo, hi, count, total]) => values.push(format!(
                "{} · busiest band {}–{} gil ({})",
                counted(*total, "sale"),
                gil(*lo),
                gil(*hi),
                counted(*count, "sale")
            )),
            (_, [i, price, units, sales, extra @ ..]) => {
                let label = names.get(*i as usize).map_or("", String::as_str);
                let price = match extra {
                    [open, high, low, close] => format!(
                        "open {}, high {}, low {}, close {} gil",
                        gil(*open),
                        gil(*high),
                        gil(*low),
                        gil(*close)
                    ),
                    [p25, p50, p75] => {
                        format!("{}–{} gil, median {}", gil(*p25), gil(*p75), gil(*p50))
                    }
                    _ if percent => format!("{:+.2}%", *price as f64 / 100.),
                    _ => format!("{} gil", gil_hundredths(i128::from(*price))),
                };
                values.push(format!(
                    "{label} · {price} · {} · {}",
                    counted(*units, "unit"),
                    counted(*sales, "sale")
                ));
            }
            _ => {}
        }
    }
    if let Some(floor) = point.2 {
        values.push(format!("Floor {} gil", gil(floor)));
    }
    if let Some([phase, cuts, trims, sellers]) = point.3 {
        let phase = match phase {
            3 => "Price war",
            2 => "Churn",
            _ => "Calm",
        };
        values.push(format!(
            "{phase} · {} · {} · {}",
            counted(cuts, "cut"),
            counted(trims, "trim"),
            counted(sellers, "seller")
        ));
    }
    values.join(" / ")
}

impl Study {
    async fn values(&self, panel: &Panel) -> Option<String> {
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
        Some(markup! {
            <div id="tc-readings">
                <div class="tc-value-nav">
                    <a data-topcoat-link="intent" data-study="values" href=(if open{self.link(&[])}else{link(1)}) aria-expanded=(open.to_string())>
                        (if open{"Hide readings".to_string()}else{format!("View all {} readings",gil(count as i64))})
                    </a>
                    if open{
                        <nav aria-label="Chart readings">
                            if page>1{<a data-topcoat-link="intent" data-study="newer" href=(link(page-1))>"← Newer"</a>}
                            <span>"Page "(page)" of "(total)</span>
                            if page<total{<a data-topcoat-link="intent" data-study="older" href=(link(page+1))>"Older →"</a>}
                        </nav>
                    }
                </div>
                if open{
                    <table>
                        <caption>"Market history · "(self.scope.as_str()) if let Some(peer)=self.peer(){" + "(peer)} " · "(self.mode.label())</caption>
                        <thead><tr><th scope="col">"Time · UTC"</th><th scope="col">"Values"</th></tr></thead>
                        <tbody>
                            for p in samples{
                                <tr><th scope="row">(format_time(p.0,"%Y-%m-%d %H:%M"))</th><td>(describe(p,&panel.names,self.mode,self.indexed()))</td></tr>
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
            .map(|(from, to)| interval_label(from, to));
        let mut html = markup! {
            <div class="tc-study-caption">
                <p>(description)
                    if panel.interval>0{" · "(duration(panel.interval))" intervals"}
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
                <p class="tc-note" role="status">"No observations for this selection. "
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
        let summary = describe(sample, &panel.names, self.mode, self.indexed());
        let first = &panel.points[0];
        html.push_str(&markup!{
            <div class="tc-study-facts">
                <span><strong>(gil(panel.sales))</strong>(if panel.sales==1{" sale"}else{" sales"})</span>
                if !density{
                    <span><strong>(gil(panel.units))</strong>(if panel.units==1{" unit"}else{" units"})</span>
                    if panel.average.is_some(){
                        <span class="tc-average">"Weighted average "<strong class="tc-gil">(amount(panel.average))</strong></span>
                        <span>"Low / high "<strong class="tc-gil">(amount(panel.low))" / "(amount(panel.high))</strong></span>
                    }
                    if panel.observed_floor{<span class="tc-floor-key">if self.peer().is_some(){(&self.scope)" · "}"Listing floor"</span>}
                    if self.mode==ChartMode::Candles{
                        <span class="tc-rise">"↑ Up"</span><span class="tc-fall">"↓ Down"</span>
                    }
                    if !self.grid && !self.indexed() && self.overlays.trend{<span class="tc-trend-key">"Trend"</span>}
                }else{
                    <span class="tc-ramp">"Fewer"<i aria-hidden="true"></i>"More"</span>
                }
            </div>
            <div class="tc-probe" data-points=(points) data-series=(labels)
                data-unit=(panel.interval) data-mode=(self.mode.to_string()) data-indexed=(self.indexed().to_string())>
                <div><time>(format_time(sample.0,"%b %d, %Y · %H:%M UTC"))</time>
                    if n > 0 { <small class="tc-reading-index" hidden="hidden" aria-hidden="true">(gil((cursor + 1) as u64))" / "(gil((n + 1) as u64))</small> }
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
            html.push_str(&markup!{
                <div class="tc-slice" hidden="hidden">
                    <button class="tc-slice-mode" type="button" aria-pressed="false">"Select interval"</button>
                    <span>"Drag across the plot or set a start and end."</span>
                    <button type="button" data-edge="from">"Set start"</button>
                    <button type="button" data-edge="to">"Set end"</button>
                    <a data-topcoat-link="intent" data-study="zoom" hidden="hidden">"Zoom in"</a>
                </div>
            });
        }
        html.push_str(&notices);
        if let Some(summary) = &panel.summary {
            html.push_str(
                &pressure_summary(summary, panel, self.peer().map(|_| self.scope.as_str())).await?,
            );
        }
        html.push_str(&self.values(panel).await?);
        Some(html)
    }
}
