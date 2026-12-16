//! Geometry for the server-rendered item history. Keep the comparison and
//! the accessible readings on exactly the same time and price axes.
use super::{PlotData, Sample, gil};
use std::{collections::BTreeMap, fmt::Write};

#[derive(Default)]
pub(super) struct Trace {
    pub segments: Vec<String>,
    pub bands: Vec<String>,
    pub volume: String,
}

pub(super) struct Plot {
    pub lines: [Trace; 2],
    pub readings: Vec<String>,
    pub low: i32,
    pub high: i32,
    pub start: i64,
    pub end: i64,
    pub width: i64,
    pub latest_overlap: Option<String>,
    pub show_band: bool,
    pub split_quality: bool,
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

fn tick_time(t: i64) -> String {
    chrono::DateTime::from_timestamp(t, 0)
        .map(|d| d.format("%b %d %H:%M UTC").to_string())
        .unwrap_or_default()
}

fn reading(t: i64, names: [&str; 2], samples: [Option<&Sample>; 2]) -> String {
    let describe = |name: &str, sample: Option<&Sample>| match sample {
        Some(s) => format!("{name} {} gil × {} units", gil(s.price), gil(s.quantity)),
        None => format!("{name} no sales"),
    };
    format!(
        "{} · {} · {}",
        tick_time(t),
        describe(names[0], samples[0]),
        describe(names[1], samples[1])
    )
}

fn spread(a: &Sample, b: &Sample, names: [&str; 2]) -> String {
    let diff = i64::from(a.price) - i64::from(b.price);
    let when = tick_time(a.timestamp);
    if diff == 0 {
        return format!(
            "{} and {} matched at {} gil · {when}",
            names[0],
            names[1],
            gil(a.price)
        );
    }
    let relation = if diff > 0 { "higher" } else { "lower" };
    let pct = 100.0 * diff.unsigned_abs() as f64 / f64::from(b.price);
    format!(
        "{} was {} gil {relation} than {} ({pct:.1}%) · {when}",
        names[0],
        gil(diff.abs()),
        names[1]
    )
}

pub(super) fn draw(main: &PlotData, other: Option<&PlotData>, names: [&str; 2]) -> Plot {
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
    let high = observations.clone().map(|s| limits(s).1).max().unwrap_or(0);
    let peak = observations.map(|s| s.quantity).max().unwrap_or(1).max(1);
    let project = |p: i32| {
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
        if start != end && interval.is_some() {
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
            readings.push(reading(*time, names, *samples));
        } else if let Some(sample) = samples[0] {
            readings.push(sample.label.clone());
        }
    }
    let latest_overlap = ticks
        .iter()
        .rev()
        .find_map(|(_, samples)| Some(spread(samples[0]?, samples[1]?, names)));
    let lines = std::array::from_fn(|index| {
        let mut trace = Trace::default();
        let mut run = Vec::<(i64, &Sample)>::new();
        let flush = |trace: &mut Trace, run: &mut Vec<(i64, &Sample)>| {
            if run.is_empty() {
                return;
            }
            let mut path = String::with_capacity(run.len() * 8);
            for (x, s) in run.iter() {
                write!(path, "{x},{} ", project(s.price)).unwrap();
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
        assert_eq!(view.lines[0].segments, ["6,139 531,139"]);
        assert_eq!(view.lines[1].segments, ["268,9 794,9"]);
        recent.samples.retain(|s| s.hq == Some(true));
        let hq = draw(&recent, None, ["A", ""]);
        assert!(!hq.split_quality);
        assert!(hq.lines[1].segments.is_empty());
        assert_eq!(hq.lines[0].segments, ["6,74 794,74"]);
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
