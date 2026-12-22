//! When something happened, the way people say it. The exact time stays in
//! the tooltip and in `datetime`, so nothing is lost to a rounded age.
use super::market::ago;
use ::topcoat::view::Unescaped;
use chrono::{DateTime, Utc};

pub(super) fn moment(at: DateTime<Utc>) -> Unescaped<String> {
    Unescaped::new_unchecked(render(at, Utc::now()))
}

// Only digits, letters from the formats below and `ago` reach the markup.
fn render(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let exact = at.format("%Y-%m-%d %H:%M UTC");
    let stamp = at.format("%Y-%m-%dT%H:%M:%SZ");
    let age = (now - at).num_seconds();
    // "212 days ago" takes longer to place than a date does.
    let text = if age < 60 * 86_400 {
        ago(age)
    } else {
        at.format("%b %-d, %Y").to_string()
    };
    format!(r#"<time datetime="{stamp}" title="{exact}">{text}</time>"#)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone};

    #[test]
    fn recent_is_an_age_and_old_is_a_date() {
        let now = Utc.with_ymd_and_hms(2026, 12, 22, 9, 30, 0).unwrap();
        assert_eq!(
            render(now - Duration::hours(3), now),
            r#"<time datetime="2026-12-22T06:30:00Z" title="2026-12-22 06:30 UTC">3 hours ago</time>"#
        );
        assert!(render(now - Duration::days(90), now).ends_with(">Sep 23, 2026</time>"));
        // A clock a little ahead of ours isn't "in the future".
        assert!(render(now + Duration::minutes(2), now).ends_with(">just now</time>"));
    }
}
