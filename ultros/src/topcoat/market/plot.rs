//! Geometry for the server-rendered item history. Keep the comparison and
//! the accessible readings on exactly the same time and price axes.
use super::{PlotData, Sample, i18n};
use std::{collections::BTreeMap, fmt::Write};
use ultros_app::i18n::{Locale, td_string};

#[derive(Default)]
pub(super) struct Trace {
    pub segments: Vec<String>,
    pub bands: Vec<String>,
    /// Individual sales. Their line is a running median, not a path through
    /// every bargain and typo.
    pub dots: String,
    pub volume: String,
}

pub(super) struct Plot {
    pub lines: [Trace; 2],
    pub readings: Vec<String>,
    pub low: i32,
    pub high: i32,
    /// Observations beyond `high`, drawn on the top edge.
    pub clipped: usize,
    pub start: i64,
    pub end: i64,
    pub width: i64,
    pub latest_overlap: Option<String>,
    pub show_band: bool,
    pub split_quality: bool,
}

/// One stack listed at a hundred times the going rate would press every
/// other price into a flat line. Leave far outliers above the scale.
fn ceiling(mut prices: Vec<i32>) -> i32 {
    prices.sort_unstable();
    let Some(&top) = prices.last() else {
        return 0;
    };
    if prices.len() < 8 {
        return top;
    }
    let at = |part: usize| i64::from(prices[(prices.len() - 1) * part / 4]);
    let spread = (at(3) - at(1)).max(at(2) / 20).max(1);
    let fence = at(3) + 3 * spread;
    prices
        .iter()
        .rev()
        .copied()
        .find(|p| i64::from(*p) <= fence)
        .unwrap_or(top)
}

/// The middle of the neighbouring sales, five or nine at a time.
fn typical(run: &[(i64, &Sample)], index: usize) -> i32 {
    let reach = if run.len() < 40 { 2 } else { 4 }
        .min(index)
        .min(run.len() - 1 - index);
    let mut near = run[index - reach..=index + reach]
        .iter()
        .map(|(_, s)| s.price)
        .collect::<Vec<_>>();
    near.sort_unstable();
    near[near.len() / 2]
}

type Tick<'a> = (i64, [Option<&'a Sample>; 2]);

fn timeline<'a>(main: &'a PlotData, other: Option<&'a PlotData>) -> Vec<Tick<'a>> {
    if let Some(other) = other {
        let mut aligned = BTreeMap::<i64, [Option<&Sample>; 2]>::new();
        for (side, series) in [main, other].iter().enumerate() {
            for sample in &series.samples {
                aligned.entry(sample.timestamp).or_default()[side] = Some(sample);
            }
        }
        aligned.into_iter().collect()
    } else {
        // Recent transactions can share a timestamp and are independent
        // observations. Only aggregate history can be aligned by bucket.
        main.samples
            .iter()
            .map(|sample| (sample.timestamp, [Some(sample), None]))
            .collect()
    }
}

fn tick_time(locale: Locale, t: i64) -> String {
    chrono::DateTime::from_timestamp(t, 0)
        .map(|d| format!("{} UTC", i18n::format_date_short(locale, d)))
        .unwrap_or_default()
}

fn reading(locale: Locale, t: i64, names: [&str; 2], samples: [Option<&Sample>; 2]) -> String {
    let is_en = locale == Locale::en;
    let describe = |name: &str, sample: Option<&Sample>| match sample {
        Some(s) => {
            if is_en {
                format!(
                    "{name} {} gil × {} units",
                    i18n::gil_in(locale, s.price),
                    i18n::gil_in(locale, s.quantity)
                )
            } else {
                format!(
                    "{name} {} {} × {}",
                    i18n::gil_in(locale, s.price),
                    td_string!(locale, grid_unit_gil),
                    i18n::gil_in(locale, s.quantity)
                )
            }
        }
        None => {
            if is_en {
                format!("{name} no sales")
            } else {
                format!("{name} {}", td_string!(locale, no_data))
            }
        }
    };
    format!(
        "{} · {} · {}",
        tick_time(locale, t),
        describe(names[0], samples[0]),
        describe(names[1], samples[1])
    )
}

fn spread(locale: Locale, a: &Sample, b: &Sample, names: [&str; 2]) -> String {
    let diff = i64::from(a.price) - i64::from(b.price);
    let when = tick_time(locale, a.timestamp);
    let gil_unit = td_string!(locale, grid_unit_gil);
    if diff == 0 {
        return format!(
            "{} and {} matched at {} {gil_unit} · {when}",
            names[0],
            names[1],
            i18n::gil_in(locale, a.price)
        );
    }
    let relation = if diff > 0 { "higher" } else { "lower" };
    let pct = 100.0 * diff.unsigned_abs() as f64 / f64::from(b.price);
    format!(
        "{} was {} {gil_unit} {relation} than {} ({pct:.1}%) · {when}",
        names[0],
        i18n::gil_in(locale, diff.abs()),
        names[1]
    )
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn draw(main: &PlotData, other: Option<&PlotData>, names: [&str; 2]) -> Plot {
    draw_in(Locale::en, main, other, names)
}

pub(super) fn draw_in(
    locale: Locale,
    main: &PlotData,
    other: Option<&PlotData>,
    names: [&str; 2],
) -> Plot {
    let ticks = timeline(main, other);
    let split_quality = other.is_none()
        && main.interval.is_none()
        && main.samples.iter().any(|s| s.hq == Some(true))
        && main.samples.iter().any(|s| s.hq == Some(false));
    let start = ticks.first().map_or(0, |row| row.0);
    let end = ticks.last().map_or(0, |row| row.0);
    let interval = main
        .interval
        .or_else(|| other.and_then(|p| p.interval))
        .filter(|n| *n > 0);
    let show_band = other.is_none()
        && main.samples.iter().all(|s| s.quartiles.is_some())
        && main
            .samples
            .iter()
            .any(|s| s.quartiles.is_some_and(|(a, b)| a < b));
    let observations = ticks.iter().flat_map(|(_, values)| values.iter().flatten());
    let limits = |s: &Sample| {
        s.quartiles
            .filter(|_| show_band)
            .unwrap_or((s.price, s.price))
    };
    let low = observations.clone().map(|s| limits(s).0).min().unwrap_or(0);
    let high = ceiling(observations.clone().map(|s| limits(s).1).collect());
    let clipped = observations.clone().filter(|s| s.price > high).count();
    let peak = observations.map(|s| s.quantity).max().unwrap_or(1).max(1);
    let project = |p: i32| {
        let p = p.min(high);
        if low == high {
            74
        } else {
            139 - 130 * (i64::from(p) - i64::from(low)) / (i64::from(high) - i64::from(low))
        }
    };
    let slots = interval
        .map_or(ticks.len() as i64, |seconds| 1 + (end - start) / seconds)
        .max(1);
    let width = (560 / slots / if other.is_some() { 2 } else { 1 }).clamp(1, 12);
    let horizontal = |index: usize, time: i64| {
        if start != end {
            6 + 788 * (time - start) / (end - start)
        } else if ticks.len() < 2 {
            400
        } else {
            6 + 788 * index as i64 / (ticks.len() - 1) as i64
        }
    };
    let mut readings = Vec::with_capacity(ticks.len());
    for (time, samples) in &ticks {
        if other.is_some() {
            readings.push(reading(locale, *time, names, *samples));
        } else if let Some(sample) = samples[0] {
            readings.push(sample.label.clone());
        }
    }
    let latest_overlap = ticks
        .iter()
        .rev()
        .find_map(|(_, samples)| Some(spread(locale, samples[0]?, samples[1]?, names)));
    let lines = std::array::from_fn(|index| {
        let mut trace = Trace::default();
        let mut run = Vec::<(i64, &Sample)>::new();
        let flush = |trace: &mut Trace, run: &mut Vec<(i64, &Sample)>| {
            if run.is_empty() {
                return;
            }
            let mut path = String::with_capacity(run.len() * 8);
            for (i, (x, s)) in run.iter().enumerate() {
                let price = if interval.is_some() {
                    s.price
                } else {
                    write!(trace.dots, "M{x} {}h0", project(s.price)).unwrap();
                    typical(run, i)
                };
                write!(path, "{x},{} ", project(price)).unwrap();
            }
            // A zero-length round-capped polyline is a dot for an isolated sale.
            if run.len() == 1 {
                path.push_str(&path.clone());
            }
            path.pop();
            trace.segments.push(path);
            if show_band && run.len() > 1 {
                let mut band = String::with_capacity(run.len() * 16);
                for (x, s) in run.iter() {
                    write!(band, "{x},{} ", project(limits(s).1)).unwrap();
                }
                for (x, s) in run.iter().rev() {
                    write!(band, "{x},{} ", project(limits(s).0)).unwrap();
                }
                trace.bands.push(band);
            }
            run.clear();
        };
        for (i, (time, samples)) in ticks.iter().enumerate() {
            // Keep the individual sale's chronological slot, even when
            // two sales of different qualities have the same timestamp.
            let sample = if split_quality {
                samples[0].filter(|s| s.hq == Some(index == 1))
            } else {
                samples[index]
            };
            let Some(s) = sample else {
                continue;
            };
            if let Some((_, prev)) = run.last()
                && interval.is_some_and(|step| s.timestamp - prev.timestamp > step)
            {
                flush(&mut trace, &mut run);
            }
            let x = horizontal(i, *time);
            run.push((x, s));
            let height = 40_i64.saturating_mul(s.quantity.max(0)) / peak;
            write!(trace.volume, "M{x} 193v-{height}").unwrap();
        }
        flush(&mut trace, &mut run);
        trace
    });
    Plot {
        lines,
        readings,
        low,
        high,
        clipped,
        start,
        end,
        width,
        latest_overlap,
        show_band,
        split_quality,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn history(values: &[(i64, i32)]) -> PlotData {
        PlotData {
            wire: serde_json::Value::Null,
            interval: Some(3600),
            samples: values
                .iter()
                .map(|&(hour, price)| Sample {
                    timestamp: hour * 3600,
                    hq: None,
                    quartiles: Some((price - 5, price + 5)),
                    price,
                    quantity: 2,
                    label: price.to_string(),
                })
                .collect(),
        }
    }
    #[test]
    fn mixed_sales_use_distinct_traces_without_losing_simultaneous_trades() {
        let mut recent = history(&[(2, 10), (2, 40), (3, 10), (3, 40)]);
        recent.interval = None;
        for (i, sale) in recent.samples.iter_mut().enumerate() {
            sale.hq = Some(i % 2 == 1);
            sale.quartiles = None;
        }
        let view = draw(&recent, None, ["A", ""]);
        assert!(view.split_quality);
        assert_eq!(view.readings, ["10", "40", "10", "40"]);
        assert_eq!(view.lines[0].segments, ["6,139 794,139"]);
        assert_eq!(view.lines[1].segments, ["6,9 794,9"]);
        assert_eq!(view.lines[1].dots, "M6 9h0M794 9h0");
        recent.samples.retain(|s| s.hq == Some(true));
        let hq = draw(&recent, None, ["A", ""]);
        assert!(!hq.split_quality);
        assert!(hq.lines[1].segments.is_empty());
        assert_eq!(hq.lines[0].segments, ["6,74 794,74"]);
    }

    #[test]
    fn an_overpriced_sale_stays_off_the_scale_without_disappearing() {
        let mut values = (0..12)
            .map(|hour| (hour, 100 + hour as i32))
            .collect::<Vec<_>>();
        values[5].1 = 90_000;
        let mut recent = history(&values);
        recent.interval = None;
        for sale in &mut recent.samples {
            sale.quartiles = None;
        }
        let view = draw(&recent, None, ["A", ""]);
        assert_eq!((view.low, view.high, view.clipped), (100, 111, 1));
        assert_eq!(view.readings[5], "90000");
        // The sale sits on the top edge. The line follows its neighbours.
        assert!(view.lines[0].dots.contains(" 9h0"));
        assert!(
            !view.lines[0].segments[0]
                .split(' ')
                .nth(5)
                .unwrap()
                .ends_with(",9")
        );
        // Too few sales to call any of them unusual.
        recent.samples.truncate(6);
        assert_eq!(draw(&recent, None, ["A", ""]).high, 90_000);
    }

    #[test]
    fn comparison_uses_union_of_sales_and_last_shared_bucket() {
        let a = history(&[(0, 100), (2, 75), (3, 60)]);
        let b = history(&[(1, 75), (2, 100), (5, 150)]);
        let view = draw(&a, Some(&b), ["A", "B"]);
        assert_eq!(
            (view.low, view.high, view.start, view.end),
            (60, 150, 0, 5 * 3600)
        );
        assert_eq!(view.readings.len(), 5);
        assert!(view.readings[0].contains("B no sales"));
        assert!(view.readings[1].contains("A no sales"));
        assert_eq!(view.lines[0].segments.len(), 2);
        assert_eq!(view.lines[1].segments.len(), 2);
        assert!(!view.show_band);
        assert!(
            view.latest_overlap
                .unwrap()
                .contains("A was 25 gil lower than B (25.0%)")
        );
    }

    #[test]
    fn no_overlap_never_creates_a_spread_and_gaps_break_bands() {
        let a = history(&[(0, 100), (1, 100), (5, 150), (6, 130)]);
        let b = history(&[(4, 20)]);
        assert!(draw(&a, Some(&b), ["A", "B"]).latest_overlap.is_none());
        let single = draw(&a, None, ["A", ""]);
        assert_eq!(single.lines[0].bands.len(), 2);
        assert_eq!(single.lines[0].segments.len(), 2);
        assert_eq!((single.low, single.high), (95, 155));
    }
}
