//! What an item is worth, and where to get it. Everything here comes from
//! completed sales. An asking price never counts as evidence of value.
use super::gil;

const DAY: i64 = 86_400;

#[derive(Clone, Copy)]
pub(super) struct Sold {
    pub at: i64,
    pub price: i32,
}

/// What the middle half of recent buyers paid.
#[derive(Debug, PartialEq, Clone)]
pub(super) struct Fair {
    pub low: i32,
    pub mid: i32,
    pub high: i32,
    pub sales: usize,
    pub days: i64,
    /// Sales too far from the others to describe a usual price.
    pub ignored: usize,
    pub last: i64,
    /// The latest sales all sit well away from the range. Too few to move it.
    pub drift: Option<(usize, i32)>,
}

fn quartile(sorted: &[i32], part: usize) -> i32 {
    sorted[((sorted.len() - 1) * part + 2) / 4]
}

/// `sales` holds one quality. Prefer the shortest window with enough of them,
/// so a season-old price never outvotes this week.
pub(super) fn fair(sales: &[Sold], now: i64) -> Option<Fair> {
    let mut sales = sales.iter().filter(|s| s.price > 0).collect::<Vec<_>>();
    sales.sort_by_key(|s| std::cmp::Reverse(s.at));
    let (days, count) = [(14, 12), (30, 8), (90, 8)]
        .into_iter()
        .find_map(|(days, least)| {
            let n = sales.partition_point(|s| s.at >= now - days * DAY);
            (n >= least).then_some((days, n))
        })?;
    let window = &sales[..count];
    let sort = |rows: &[&Sold]| {
        let mut prices = rows.iter().map(|s| s.price).collect::<Vec<_>>();
        prices.sort_unstable();
        prices
    };
    let all = sort(window);
    let (q1, mid, q3) = (quartile(&all, 1), quartile(&all, 2), quartile(&all, 3));
    let reach = 3 * i64::from((q3 - q1).max(mid / 20).max(1));
    let usual =
        |p: i32| i64::from(p) >= i64::from(q1) - reach && i64::from(p) <= i64::from(q3) + reach;
    let kept = all
        .iter()
        .copied()
        .filter(|p| usual(*p))
        .collect::<Vec<_>>();
    let (low, mid, high) = (quartile(&kept, 1), quartile(&kept, 2), quartile(&kept, 3));
    let run = |away: &dyn Fn(i32) -> bool| window.iter().take_while(|s| away(s.price)).count();
    let above = run(&|p| i64::from(p) * 2 > i64::from(high) * 3);
    let below = run(&|p| i64::from(p) * 3 < i64::from(low) * 2);
    let streak = above.max(below);
    let drift = (streak >= 2).then(|| (streak, quartile(&sort(&window[..streak]), 2)));
    Some(Fair {
        low,
        mid,
        high,
        sales: count,
        days,
        ignored: all.len() - kept.len(),
        last: window[0].at,
        drift,
    })
}

impl Fair {
    pub(super) fn confidence(&self, suspicious: bool) -> (&'static str, &'static str) {
        let spread = f64::from(self.high - self.low) / f64::from(self.mid.max(1));
        if suspicious || self.sales < 12 || spread > 0.8 || self.drift.is_some_and(|d| d.0 >= 4) {
            ("low", "Low confidence")
        } else if self.sales >= 20 && self.days <= 30 && spread <= 0.35 && self.drift.is_none() {
            ("high", "High confidence")
        } else {
            ("medium", "Medium confidence")
        }
    }

    pub(super) fn range(&self) -> String {
        let (low, high) = (short(self.low), short(self.high));
        if low == high {
            return low;
        }
        // "72–80K", not "72K–80K".
        match (low.strip_suffix(['K', 'M']), high.chars().last()) {
            (Some(number), Some(unit)) if low.ends_with(unit) => format!("{number}–{high}"),
            _ => format!("{low}–{high}"),
        }
    }
}

/// Three figures are enough to decide by. Small prices stay exact.
pub(super) fn short(price: i32) -> String {
    let scaled = |unit: f64, suffix: &str| {
        let n = f64::from(price) / unit;
        let digits = if n < 10. {
            2
        } else if n < 100. {
            1
        } else {
            0
        };
        let text = format!("{n:.digits$}");
        let text = if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.')
        } else {
            &text
        };
        format!("{text}{suffix}")
    };
    match price {
        ..10_000 => gil(price),
        // Would round up to "1000K".
        10_000..999_500 => scaled(1e3, "K"),
        _ => scaled(1e6, "M"),
    }
}

/// How an asking price compares with what people pay. Names the price it is
/// measured from, as a wide range has no obvious one.
pub(super) fn against(price: i32, fair: &Fair) -> String {
    let ratio = f64::from(price) / f64::from(fair.mid.max(1));
    let usual = format!("the usual {}", short(fair.mid));
    if price >= fair.low && price <= fair.high {
        "inside that range".into()
    } else if ratio >= 1.95 {
        let digits = usize::from(ratio < 10.);
        format!("{ratio:.digits$}× {usual}")
    } else if price > fair.high {
        format!("{:.0}% above {usual}", (ratio - 1.) * 100.)
    } else {
        format!("{:.0}% below {usual}", ((1. - ratio) * 100.).max(1.))
    }
}

pub(in crate::topcoat) fn ago(seconds: i64) -> String {
    let (n, unit) = match seconds.max(0) {
        ..60 => return "just now".into(),
        s @ ..3600 => (s / 60, "minute"),
        s @ ..DAY => (s / 3600, "hour"),
        s => (s / DAY, "day"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;
    fn sold(rows: &[(i64, i32)]) -> Vec<Sold> {
        rows.iter()
            .map(|&(days, price)| Sold {
                at: NOW - days * DAY,
                price,
            })
            .collect()
    }

    #[test]
    fn a_few_jumped_sales_are_reported_without_becoming_the_price() {
        let mut rows = (0..4).map(|n| (n, 290_000)).collect::<Vec<_>>();
        rows.extend((0..24).map(|n| (4 + n % 9, 72_000 + n as i32 * 300)));
        let fair = fair(&sold(&rows), NOW).unwrap();
        assert_eq!((fair.days, fair.sales, fair.ignored), (14, 28, 4));
        assert!(fair.low >= 72_000 && fair.high < 79_000);
        assert_eq!(fair.drift, Some((4, 290_000)));
        assert_eq!(fair.confidence(false).0, "low");
        assert_eq!(against(289_702, &fair), "3.8× the usual 75.6K");
        assert_eq!(fair.range(), "73.8–77.1K");
    }

    #[test]
    fn a_thin_history_has_no_fair_price() {
        assert_eq!(fair(&[], NOW), None);
        let year = (0..8).map(|n| (n * 40, 500)).collect::<Vec<_>>();
        assert_eq!(fair(&sold(&year), NOW), None);
        let season = (0..8).map(|n| (n * 10, 500)).collect::<Vec<_>>();
        let fair = fair(&sold(&season), NOW).unwrap();
        assert_eq!((fair.days, fair.low, fair.high), (90, 500, 500));
        assert_eq!(fair.range(), "500");
        assert_eq!(fair.confidence(false).0, "low");
    }

    #[test]
    fn recent_sales_outvote_an_older_price() {
        let mut rows = (0..14).map(|n| (n, 100)).collect::<Vec<_>>();
        rows.extend((20..60).map(|n| (n, 900)));
        let fair = fair(&sold(&rows), NOW).unwrap();
        assert_eq!((fair.mid, fair.days, fair.drift), (100, 14, None));
    }

    #[test]
    fn amounts_and_comparisons_read_plainly() {
        for (price, text) in [
            (68, "68"),
            (9_999, "9,999"),
            (10_000, "10K"),
            (68_825, "68.8K"),
            (289_702, "290K"),
            (999_700, "1M"),
            (1_250_000, "1.25M"),
        ] {
            assert_eq!(short(price), text);
        }
        let fair = Fair {
            low: 90,
            mid: 100,
            high: 110,
            sales: 30,
            days: 14,
            ignored: 0,
            last: NOW,
            drift: None,
        };
        assert_eq!(against(110, &fair), "inside that range");
        assert_eq!(against(140, &fair), "40% above the usual 100");
        assert_eq!(against(50, &fair), "50% below the usual 100");
        assert_eq!(against(1_200, &fair), "12× the usual 100");
        assert_eq!(fair.confidence(false).0, "high");
        assert_eq!(fair.confidence(true).0, "low");
        assert_eq!(ago(59), "just now");
        assert_eq!(ago(3_600), "1 hour ago");
        assert_eq!(ago(3 * DAY + 5), "3 days ago");
    }
}
