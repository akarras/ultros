//! Compare peers on the very same buckets. Never fill a missing sale
//! using an older observation from the other market.
use super::*;
use ultros_api_types::{price_series::PriceBucket, world_helper::AnyResult};

fn level(location: AnyResult<'_>) -> GroupLevel {
    match location {
        AnyResult::World(_) => GroupLevel::World,
        AnyResult::Datacenter(_) => GroupLevel::Datacenter,
        AnyResult::Region(_) => GroupLevel::Region,
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct Gap {
    pub at: i64,
    /// Primary minus peer. Preserve fractions until presentation.
    difference: i128,
    units: i128,
}

impl Gap {
    pub fn latest(mode: ChartMode, primary: &[PriceBucket], other: &[PriceBucket]) -> Option<Self> {
        let metric = |b: &PriceBucket| {
            if b.sales == 0 || b.units <= 0 {
                return None;
            }
            Some(match mode {
                ChartMode::Price => (i128::from(b.gil), i128::from(b.units)),
                ChartMode::Candles => (i128::from(b.close), 1),
                ChartMode::Range => (i128::from(b.p50), 1),
                ChartMode::Density => return None,
            })
        };
        let mut right = other.iter().rev().peekable();
        for left in primary.iter().rev() {
            while right.peek().is_some_and(|r| r.ts > left.ts) {
                right.next();
            }
            let r = right.peek()?;
            if r.ts == left.ts
                && let (Some((a, x)), Some((b, y))) = (metric(left), metric(r))
            {
                return Some(Self {
                    at: left.ts.and_utc().timestamp(),
                    difference: a * y - b * x,
                    units: x * y,
                });
            }
        }
        None
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn label(&self, primary: &str, peer: &str) -> String {
        self.label_in(Locale::en, primary, peer)
    }

    pub(super) fn label_in(&self, locale: Locale, primary: &str, peer: &str) -> String {
        let n = self.difference.abs();
        if n == 0 {
            return "Same price in both markets".into();
        }
        let lower = if self.difference < 0 { primary } else { peer };
        let gil_unit = td_string!(locale, grid_unit_gil);
        // Keep the comparison exact until display. Scaling a product of
        // two 64-bit values by 100 directly can overflow i128.
        let cents = (n as f64 / self.units as f64 * 100.).round() as i128;
        if cents == 0 {
            return format!("{lower} lower by less than 0.01 {gil_unit}");
        }
        let amount = gil_hundredths_in(locale, cents);
        format!("{lower} lower by {amount} {gil_unit}")
    }
}

impl Study {
    /// Only peer markets have a disjoint world mapping at one group level.
    /// Density renders a single price histogram for the primary market.
    pub(super) fn peer(&self) -> Option<&str> {
        if self.mode == ChartMode::Density || self.group != self.levels[0] {
            return None;
        }
        let name = self.query.get("against");
        if name.is_empty() || name == self.scope {
            return None;
        }
        let other = self.zones.lookup_world_by_name(name)?;
        (level(other) == self.group).then_some(name)
    }

    pub(super) fn comparison_hint(&self, panel: Option<&plots::Panel>) -> Option<String> {
        if self.query.get("against").is_empty() {
            return None;
        }
        let Some(peer) = self.peer() else {
            return Some(format!("{} only", self.scope));
        };
        let panel = panel?;
        Some(if self.indexed() {
            "Indexed prices".into()
        } else if let Some(gap) = &panel.gap {
            gap.label_in(self.locale, &self.scope, peer)
        } else if panel.keys.iter().any(|k| !k.active) {
            "One market hidden".into()
        } else {
            "No matching intervals".into()
        })
    }

    pub(super) async fn comparison_html(&self, panel: Option<&plots::Panel>) -> Option<String> {
        let selected = self.query.get("against");
        if self.mode == ChartMode::Density {
            return Some(if selected.is_empty() {
                String::new()
            } else {
                markup! {
                    <p class="tc-study-message">"Density shows "(&self.scope)" only. "
                        <a data-topcoat-link="intent" data-study="restore-compare" href=(self.link(&[("mode","price")]))>"Back to comparison"</a>
                    </p>
                }
            });
        }
        let mut choices = self
            .zones
            .iter()
            .filter(|p| level(*p) == self.levels[0] && p.get_name() != self.scope)
            // Peers travel in the URL by name. A region and its only
            // datacenter can share that name. Match the resolution in
            // peer() so choosing a DC never silently compares a region.
            .filter(|p| {
                self.zones
                    .lookup_world_by_name(p.get_name())
                    .is_some_and(|other| level(other) == self.levels[0])
            })
            .map(|p| p.get_name().to_owned())
            .collect::<Vec<_>>();
        choices.sort_unstable();
        let measure = match self.mode {
            ChartMode::Price => "weighted average",
            ChartMode::Candles => "close",
            ChartMode::Range => "median",
            ChartMode::Density => return None,
        };
        let locale = self.locale;
        let is_en = locale == Locale::en;
        let peer = self.peer();
        let placeholder = if is_en {
            format!("Choose {}", self.levels[0].label().to_lowercase())
        } else {
            group_label(locale, self.levels[0]).to_owned()
        };
        let compare_label = td_string!(locale, item_compare_action);
        let remove_label = td_string!(locale, lists_workspace_remove);
        Some(markup! {
            <div class="tc-pair">
                <form class="tc-pair-form" method="get" data-tc-browse="true" action="#market-history">
                    for (k,v) in &self.query.0 {
                        if !matches!(k.as_str(),"against"|"values"|"show"|"group") && !v.is_empty() {
                            <input type="hidden" name=(k) value=(v)>
                        }
                    }
                    <label for="tc-peer">(&self.scope)" vs"</label>
                    <select id="tc-peer" name="against" data-place="true" required="required" data-study="peer">
                        <option value="">(placeholder)</option>
                        for place in &choices {
                            <option selected=(peer==Some(place.as_str()))>(place)</option>
                        }
                    </select>
                    <button type="submit" class="tc-view-button">(compare_label)</button>
                    if !selected.is_empty(){
                        <a data-topcoat-link="intent" data-study="clear-peer" href=(self.link(&[("against",""),("show","")]))>(remove_label)</a>
                    }
                </form>
                if let Some(peer)=peer {
                    if let Some(panel)=panel {
                        <div class="tc-gap" role="status" aria-atomic="true">
                            if self.indexed(){
                                <span>"Indexed to each market’s first sale"</span>
                            } else if let Some(gap)=&panel.gap {
                                let gap_when = DateTime::from_timestamp(gap.at, 0)
                                    .map(|dt| i18n::format_date_short(locale, dt))
                                    .unwrap_or_default();
                                <strong>(gap.label_in(locale, &self.scope, peer))</strong>
                                <span>"Shared "(measure)" · "(gap_when)" UTC"</span>
                            } else if panel.keys.iter().any(|k| !k.active) {
                                <a data-topcoat-link="intent" data-study="show-pair" href=(self.link(&[("show","")]))>"Show both to compare"</a>
                            } else {
                                <span>"No intervals with sales in both markets"</span>
                            }
                        </div>
                    }
                } else if !selected.is_empty(){
                    <span>"Showing "(&self.scope)" only. "
                        <a data-topcoat-link="intent" href=(self.compact())>"Compare with "(selected)" on the quick chart"</a>
                    </span>
                }
            </div>
        })
    }
}
