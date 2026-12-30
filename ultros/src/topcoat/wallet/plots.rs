//! Small server-rendered charts. Balance points come from the same
//! carry-forward series as the full profile. Only group daily flow when
//! needed, preserving every day's contribution to income and expenditure.
use super::*;
use chrono::NaiveDate;
use std::fmt::Write;
use ultros_api_types::gil::{GilBalancePoint, GilDailyNet};

struct Mark {
    x: i64,
    y: i64,
    label: String,
}

struct Line<'a> {
    id: &'a str,
    name: &'a str,
    color: &'static str,
    hidden: bool,
    link: String,
    points: String,
}

const COLORS: [&str; 4] = ["tc-alt-a", "tc-alt-b", "tc-alt-c", "tc-alt-d"];

fn x_position(value: i64, start: i64, end: i64) -> i64 {
    if start == end {
        return 400;
    }
    6 + 788 * (value - start) / (end - start)
}

fn project(value: i64, low: i64, high: i64) -> i64 {
    if high == low {
        return 92;
    }
    let v = i128::from(value) - i128::from(low);
    172 - (160 * v / (i128::from(high) - i128::from(low))) as i64
}

fn toggle(q: &Query, hidden: &[&str], id: &str) -> String {
    let mut next = hidden.to_vec();
    if hidden.contains(&id) {
        next.retain(|key| *key != id);
    } else {
        next.push(id);
    }
    format!("{}#tc-wallet-charts", q.url(&[("hide", &next.join(","))]))
}

struct Balances<'a> {
    lines: Vec<Line<'a>>,
    marks: Vec<Mark>,
    low: i64,
    high: i64,
    limits: [String; 2],
}

fn balance<'a>(q: &Query, data: &'a GilDashboardResponse, locale: Locale) -> Balances<'a> {
    let is_en = locale == Locale::en;
    let total_label = if is_en {
        "Total"
    } else {
        td_string!(locale, gil_account_total)
    };
    let gil_unit = td_string!(locale, grid_unit_gil);
    let pocket_label = if is_en {
        "pocket"
    } else {
        td_string!(locale, gil_col_pocket)
    };
    let retainers_label = if is_en {
        "retainers"
    } else {
        td_string!(locale, gil_col_retainers)
    };
    let mut sources: Vec<(&str, &str, &str, &[GilBalancePoint])> =
        vec![("total", total_label, "tc-alt-total", &data.account_series)];
    // A one-character total is already that character's balance.
    if data.character_series.len() > 1 {
        for (i, c) in data.character_series.iter().enumerate() {
            if !c.points.is_empty() {
                sources.push((
                    &c.character_id,
                    &c.name,
                    COLORS[i % COLORS.len()],
                    &c.points,
                ));
            }
        }
    }
    // A native form submission before the wallet script loads may carry
    // hide=total into a single-character chart with no series toggles.
    let hidden: Vec<&str> = sources
        .iter()
        .filter(|(id, _, _, _)| sources.len() > 1 && q.get("hide").split(',').any(|v| v == *id))
        .map(|s| s.0)
        .collect();
    let points = sources
        .iter()
        .filter(|s| !hidden.contains(&s.0))
        .flat_map(|s| s.3);
    let low = points.clone().map(|p| p.total_gil).min().unwrap_or(0);
    let high = points.clone().map(|p| p.total_gil).max().unwrap_or(0);
    let start = points
        .clone()
        .map(|p| p.timestamp.timestamp_millis())
        .min()
        .unwrap_or(0);
    let end = points
        .map(|p| p.timestamp.timestamp_millis())
        .max()
        .unwrap_or(0);
    let mut marks = Vec::new();
    let lines = sources
        .into_iter()
        .map(|(id, name, color, series)| {
            let mut path = String::with_capacity(series.len() * 8);
            if !hidden.contains(&id) {
                let focus = marks.is_empty();
                for p in series {
                    let x = x_position(p.timestamp.timestamp_millis(), start, end);
                    let y = project(p.total_gil, low, high);
                    write!(path, "{x},{y} ").unwrap();
                    if focus {
                        let when = if is_en {
                            p.timestamp.format("%b %d, %Y %H:%M").to_string()
                        } else {
                            i18n::format_date_short(locale, p.timestamp)
                        };
                        marks.push(Mark {
                            x,
                            y,
                            label: format!(
                                "{when} UTC · {name} {} {gil_unit} · {} {pocket_label} · {} {retainers_label}",
                                i18n::gil_in(locale, p.total_gil),
                                i18n::gil_in(locale, p.pocket_gil),
                                i18n::gil_in(locale, p.retainer_gil)
                            ),
                        });
                    }
                }
                if series.len() == 1 {
                    path.push_str(&path.clone());
                }
            }
            Line {
                id,
                name,
                color,
                hidden: hidden.contains(&id),
                link: toggle(q, &hidden, id),
                points: path,
            }
        })
        .collect();
    Balances {
        lines,
        marks,
        low,
        high,
        limits: [start, end].map(|when| {
            chrono::DateTime::from_timestamp_millis(when)
                .map(|d| {
                    if end - start < 86_400_000 {
                        d.format("%H:%M").to_string()
                    } else if is_en {
                        d.format("%b %d, %Y").to_string()
                    } else {
                        i18n::format_date_day(locale, d.date_naive())
                    }
                })
                .unwrap_or_default()
        }),
    }
}

fn ends(locale: Locale, day: Option<&GilDailyNet>) -> String {
    day.and_then(|row| NaiveDate::parse_from_str(&row.day, "%Y-%m-%d").ok())
        .map(|d| date_label_in(locale, d))
        .unwrap_or_default()
}

#[derive(Default)]
struct Flow {
    earned: i128,
    spent: i128,
    net: i128,
}

struct Bars {
    marks: Vec<Mark>,
    gains: String,
    losses: String,
    width: i64,
    days: i64,
    /// Where no change sits. It moves so the taller side gets the room.
    zero: i64,
    best: i128,
    worst: i128,
}

fn date_label_in(locale: Locale, day: NaiveDate) -> String {
    if locale == Locale::en {
        day.format("%b %-d, %Y").to_string()
    } else {
        i18n::format_date_day(locale, day)
    }
}

/// Bin long timelines into equal calendar spans, never one bar per
/// observed day irrespective of gaps. Empty spans have no bar or reading.
#[allow(dead_code)]
fn flows(daily: &[GilDailyNet]) -> Option<Bars> {
    flows_in(daily, Locale::en)
}

fn flows_in(daily: &[GilDailyNet], locale: Locale) -> Option<Bars> {
    let is_en = locale == Locale::en;
    let date = |row: &GilDailyNet| NaiveDate::parse_from_str(&row.day, "%Y-%m-%d").ok();
    let from = date(daily.first()?)?;
    let to = date(daily.last()?)?;
    let count = (to - from).num_days() + 1;
    let days = (count + 89) / 90;
    let last = (count - 1) / days;
    let mut bins = BTreeMap::<i64, Flow>::new();
    for row in daily {
        let bin = bins
            .entry((date(row)? - from).num_days() / days)
            .or_default();
        bin.net += i128::from(row.net);
        bin.earned += i128::from(row.earned);
        bin.spent += i128::from(row.spent);
    }
    let best = bins.values().map(|b| b.net).max().unwrap_or(0).max(0);
    let worst = bins.values().map(|b| b.net).min().unwrap_or(0).min(0);
    let span = (best - worst).max(1);
    let zero = if best == worst {
        92
    } else {
        12 + (160 * best / span) as i64
    };
    let mut marks = Vec::new();
    let mut gains = String::new();
    let mut losses = String::new();
    let width = (560 / (last + 1)).clamp(2, 16);
    let net_label = if is_en {
        "net"
    } else {
        td_string!(locale, gil_col_period_net)
    };
    let earned_label = if is_en {
        "earned"
    } else {
        td_string!(locale, gil_gross_in_out)
    };
    let spent_label = if is_en {
        "spent"
    } else {
        td_string!(locale, cost)
    };
    for (slot, flow) in bins {
        let x = if last == 0 {
            400
        } else {
            10 + 780 * slot / last
        };
        let h = if flow.net == 0 {
            0
        } else {
            ((flow.net.abs() * 160 / span).max(1) * flow.net.signum()) as i64
        };
        let a = from + chrono::Duration::days(slot * days);
        let b = to.min(a + chrono::Duration::days(days - 1));
        let when = if a == b {
            date_label_in(locale, a)
        } else {
            format!(
                "{} – {}",
                date_label_in(locale, a),
                date_label_in(locale, b)
            )
        };
        marks.push(Mark {
            x,
            y: zero - h,
            label: format!(
                "{when} · {} {net_label} · {} {earned_label} · {} {spent_label}",
                i18n::gil_in(locale, flow.net),
                i18n::gil_in(locale, flow.earned),
                i18n::gil_in(locale, flow.spent)
            ),
        });
        if h != 0 {
            let path = if h < 0 { &mut losses } else { &mut gains };
            write!(path, "M{x} {zero}v{}", -h).unwrap();
        }
    }
    Some(Bars {
        marks,
        gains,
        losses,
        width,
        days,
        zero,
        best,
        worst,
    })
}

pub(super) async fn charts(
    q: &Query,
    data: &GilDashboardResponse,
    locale: Locale,
) -> Option<String> {
    let is_en = locale == Locale::en;
    let Balances {
        lines,
        marks,
        low,
        high,
        limits,
    } = balance(q, data, locale);
    let bars = flows_in(&data.daily_net, locale);
    let balance_heading = if is_en {
        "Balance over time"
    } else {
        td_string!(locale, gil_balance_chart_title)
    };
    let show_all_label = if is_en {
        "Show all"
    } else {
        td_string!(locale, chart_filter_all)
    };
    let high_label = if is_en {
        "High"
    } else {
        td_string!(locale, chart_stat_max)
    };
    let low_label = if is_en {
        "Low"
    } else {
        td_string!(locale, chart_stat_min)
    };
    let chart_values_label = if is_en {
        "Chart values"
    } else {
        td_string!(locale, a11y_chart_data)
    };
    let net_heading = if is_en {
        "Net income"
    } else {
        td_string!(locale, gil_daily_net_chart_title)
    };
    let no_daily_msg = if is_en {
        "No daily activity in this period."
    } else {
        td_string!(locale, gil_no_transactions)
    };
    Some(markup! {
        <div class="tc-charts" id="tc-wallet-charts">
            <section>
                <div class="tc-title"><h2>(balance_heading)</h2>
                    if lines.iter().any(|line| line.hidden) {<a href=(format!("{}#tc-wallet-charts",q.url(&[("hide","")])))>(show_all_label)</a>}
                </div>
                if lines.len()>1 {
                    <nav class="tc-series" aria-label=(if is_en { "Toggle balance series" } else { balance_heading })>
                        for line in &lines {
                            <a class=(line.color) href=(&line.link) data-series=(line.id)
                                aria-label=(format!("{} {} series",if line.hidden{"Show"}else{"Hide"},line.name))
                                data-hidden=(line.hidden.to_string())>
                                (line.name)
                            </a>
                        }
                    </nav>
                }
                if !marks.is_empty() {
                    <div class="tc-axis"><span>(high_label)" "<span class="tc-gil">(i18n::gil_in(locale, high))</span></span><span>(low_label)" "<span class="tc-gil">(i18n::gil_in(locale, low))</span></span></div>
                    <svg class="tc-plot" role="img" aria-label=(if is_en { "Gil balances over time. See chart values for the first visible series." } else { balance_heading }) viewBox="0 0 800 185" preserveAspectRatio="none">
                        <path d="M0 12H800 M0 92H800 M0 172H800" stroke="currentColor" opacity=".16"></path>
                        for line in &lines {
                            if !line.points.is_empty() {
                                <polyline class=(line.color) points=(&line.points) stroke="currentColor" fill="none" stroke-linecap="round" stroke-linejoin="round" vector-effect="non-scaling-stroke">
                                    <title>(line.name)</title>
                                </polyline>
                            }
                        }
                    </svg>
                    <div class="tc-axis tc-time"><span>(&limits[0])</span><span>"UTC"</span><span>(&limits[1])</span></div>
                    <output class="tc-reading" aria-live="off">(marks.last().map(|m|m.label.as_str()).unwrap_or_default())</output>
                    <details class="tc-chart-table"><summary>(chart_values_label)</summary>
                        <ol>for m in &marks {<li data-x=(m.x) data-y=(m.y)>(&m.label)</li>}</ol>
                    </details>
                } else {
                    <p class="tc-note">(if is_en { "No visible balances. Show a series or select a different period." } else { no_daily_msg })</p>
                }
            </section>
            <section>
                <div class="tc-title"><h2>(net_heading)</h2>
                    if let Some(chart)=&bars {
                        <span class="tc-dim">(if chart.days==1{if is_en { "Per day".into() } else { td_string!(locale, gil_daily_avg).to_owned() }}else{format!("Per {} days",chart.days)})</span>
                    }
                </div>
                if let Some(chart)=&bars {
                    <div class="tc-axis">
                        if chart.best>0 {<span>(if is_en { "Best" } else { high_label })" "<span class="tc-gil tc-gain">"+"(i18n::gil_in(locale, chart.best))</span></span>}
                        if chart.worst<0 {<span>(if is_en { "Worst" } else { low_label })" "<span class="tc-gil tc-loss">"−"(i18n::gil_in(locale, -chart.worst))</span></span>}
                    </div>
                    <svg class="tc-plot" role="img" aria-label=(if is_en { "Net income. Gains above zero, losses below. See chart values for exact amounts." } else { net_heading }) viewBox="0 0 800 185" preserveAspectRatio="none">
                        <path d="M0 12H800 M0 172H800" stroke="currentColor" opacity=".16"></path>
                        <path d=(format!("M0 {}H800",chart.zero)) stroke="currentColor" opacity=".6"></path>
                        if !chart.gains.is_empty() {<path class="tc-gain" fill="none" stroke="currentColor" stroke-width=(chart.width) d=(&chart.gains)></path>}
                        if !chart.losses.is_empty() {<path class="tc-loss" fill="none" stroke="currentColor" stroke-width=(chart.width) d=(&chart.losses)></path>}
                    </svg>
                    <div class="tc-axis tc-time">
                        <span>(ends(locale, data.daily_net.first()))</span>
                        <span>"UTC"</span>
                        <span>(ends(locale, data.daily_net.last()))</span>
                    </div>
                    <output class="tc-reading" aria-live="off">(chart.marks.last().map(|m|m.label.as_str()).unwrap_or_default())</output>
                    <details class="tc-chart-table"><summary>(chart_values_label)</summary>
                        <ol>for m in &chart.marks {<li data-x=(m.x) data-y=(m.y)>(&m.label)</li>}</ol>
                    </details>
                } else {
                    <p class="tc-note">(no_daily_msg)</p>
                }
            </section>
        </div>
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(date: &str, net: i64) -> GilDailyNet {
        GilDailyNet {
            day: date.into(),
            net,
            earned: net.max(0),
            spent: (-net).max(0),
            transfer_net: 0,
        }
    }

    #[test]
    fn daily_flows_keep_real_gaps_and_directions() {
        assert!(flows(&[]).is_none());
        let chart = flows(&[
            day("2026-01-01", -30),
            day("2026-01-02", 0),
            day("2026-01-11", 10),
        ])
        .unwrap();
        assert_eq!(chart.marks.len(), 3);
        assert_eq!(chart.marks[1].x, 88);
        // Three quarters of the movement was down, so the line sits high.
        assert_eq!(chart.zero, 52);
        assert_eq!(chart.marks[1].y, 52);
        assert_eq!((chart.marks[0].y, chart.marks[2].y), (172, 12));
        assert_eq!(project(i64::MIN, i64::MIN, i64::MAX), 172);
        assert_eq!(project(i64::MAX, i64::MIN, i64::MAX), 12);
        assert_eq!(project(998, 998, 998), 92);
    }

    #[test]
    fn bucketed_days_preserve_both_gross_flows_and_partial_intervals() {
        let chart = flows(&[
            day("2026-01-01", 500),
            day("2026-01-02", -450),
            day("2026-04-01", 42),
        ])
        .unwrap();
        assert_eq!(chart.days, 2);
        assert_eq!(chart.marks.len(), 2);
        assert_eq!((chart.best, chart.worst), (50, 0));
        assert_eq!(chart.zero, 172);
        assert!(
            chart.marks[0]
                .label
                .contains("50 net · 500 earned · 450 spent")
        );
        assert!(chart.marks[1].label.starts_with("Apr 1, 2026 · 42 net"));
    }
}
