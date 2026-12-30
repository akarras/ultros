use super::{plots::Panel, *};
use ultros_api_types::price_series::PriceBucket;
use ultros_charts::{
    scale::{GilAxis, PricePosition},
    scene::{Color, Node, Scene, Stroke},
};

/// Counts use the same visible markets and bucket statistic as the chart.
/// A qualifying average never means every individual sale met the goal.
#[derive(Default)]
pub(super) struct Guide {
    pub hits: usize,
    pub count: usize,
    pub positions: Vec<PricePosition>,
}

impl Guide {
    pub fn observe(&mut self, mode: ChartMode, bucket: &PriceBucket, goal: i32) {
        if bucket.sales == 0 || bucket.units <= 0 {
            return;
        }
        let at_or_below = match mode {
            // Compare before rounding the displayed VWAP, including fractions
            // too small to survive the chart cursor's fixed-point encoding.
            ChartMode::Price => {
                i128::from(bucket.gil) <= i128::from(goal) * i128::from(bucket.units)
            }
            ChartMode::Range => bucket.p50 <= goal,
            ChartMode::Candles => bucket.close <= goal,
            ChartMode::Density => return,
        };
        self.count += 1;
        self.hits += usize::from(at_or_below);
    }

    pub fn draw(&mut self, scene: &mut Scene, axis: GilAxis, goal: i32) {
        let position = axis.locate(goal);
        self.positions.push(position);
        if let PricePosition::At(y) = position {
            scene.nodes.push(Node::Line {
                x1: axis.left,
                y1: y,
                x2: axis.right,
                y2: y,
                stroke: Stroke {
                    color: Color::hex("#66d9ff"),
                    width: 2.,
                    dash: Some((8., 4.)),
                },
            });
        }
    }

    pub fn outside(&self, lane: usize) -> Option<&'static str> {
        match self.positions.get(lane)? {
            PricePosition::Above => Some("Goal above chart"),
            PricePosition::Below => Some("Goal below chart"),
            PricePosition::At(_) => None,
        }
    }
}

impl Study {
    pub(super) fn active_goal(&self) -> Option<i32> {
        self.goal
            .filter(|_| self.mode != ChartMode::Density && !self.indexed())
    }

    pub(super) async fn goal_html(&self, panel: Option<&Panel>) -> Option<String> {
        let locale = self.locale;
        let is_en = locale == Locale::en;
        let active = self.active_goal();
        let summary = panel.map(|p| &p.guide);
        let measure = match self.mode {
            ChartMode::Price => "weighted averages",
            ChartMode::Candles => "closing prices",
            ChartMode::Range => "medians",
            ChartMode::Density => "",
        };
        let goal = self.goal.map(|n| n.to_string()).unwrap_or_default();
        let input_id = "tc-goal-price";
        let clear_label = td_string!(locale, inbox_clear_all);
        let alert_label = if is_en {
            if self.quality == HqFilter::Nq {
                "Any-quality alert ↗︎".to_owned()
            } else {
                "Create alert ↗︎".to_owned()
            }
        } else {
            format!("{} ↗︎", td_string!(locale, item_view_price_alert_button))
        };
        let goal_unit = format!(" · {}", td_string!(locale, grid_unit_gil));
        Some(markup! {
            <div class="tc-goal">
                <form method="get" data-tc-browse="true" action="#market-history" class="tc-goal-form">
                    for (key,value) in &self.query.0 {
                        if !matches!(key.as_str(),"goal"|"values") && !value.is_empty() {
                            <input type="hidden" name=(key) value=(value)>
                        }
                    }
                    <label for=(input_id)>(if is_en{"Price goal"}else{td_string!(locale, lists_workspace_target_price)})<span>(if is_en{" · gil/unit"}else{&goal_unit})</span></label>
                    <input type="number" id=(input_id) name="goal" min="1" max="2147483647"
                        step="1" required="required" inputmode="numeric" value=(&goal)
                        data-study="goal" placeholder="1200">
                    <button class="tc-view-button" type="submit">(if self.goal.is_some(){if is_en{"Update"}else{td_string!(locale, save)}}else if is_en{"Set goal"}else{td_string!(locale, save)})</button>
                </form>
                if let Some(price)=self.goal {
                    <div class="tc-goal-actions">
                        <a data-topcoat-link="intent" data-study="clear-goal" href=(self.link(&[("goal","")]))>(clear_label)</a>
                        <a class="tc-alert-goal" href=(self.query.nav(format!("/alerts?tab=new&kind=price&item={}&market={}&price={price}{}",self.item,self.scope,if self.quality==HqFilter::Hq{"&hq=1"}else{""})))>(alert_label)</a>
                    </div>
                    <div class="tc-goal-info" role="status" aria-atomic="true">
                        <strong class="tc-gil">(i18n::gil_in(locale, price))</strong>
                        if active.is_none() {
                            <span>"Goal hidden on "(if self.indexed(){"percentage"}else{"density"})" charts"</span>
                        } else if let Some(guide)=summary {
                            if guide.count>0 {
                                <span><b>(i18n::gil_in(locale, guide.hits as i64))" / "(i18n::gil_in(locale, guide.count as i64))</b>" "(measure)" at or below goal"</span>
                            } else {
                                <span>"No sale intervals to compare"</span>
                            }
                            if !self.grid {
                                if let Some(note)=guide.outside(0){<span class="tc-goal-out">(note)</span>}
                            }
                        }
                    </div>
                }
            </div>
        })
    }
}
