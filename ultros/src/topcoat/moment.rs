//! When something happened, the way people say it. The exact time stays in
//! the tooltip and in `datetime`, so nothing is lost to a rounded age.
use super::{i18n, market::ago_in};
use ::topcoat::view::Unescaped;
use chrono::{DateTime, Utc};
use ultros_app::i18n::Locale;

pub(super) fn moment(at: DateTime<Utc>) -> Unescaped<String> {
    moment_in(Locale::en, at)
}

#[allow(dead_code)]
pub(super) fn moment_in(locale: Locale, at: DateTime<Utc>) -> Unescaped<String> {
    Unescaped::new_unchecked(render_in(locale, at, Utc::now()))
}

// Only digits, letters from the formats below and `ago_in` reach the markup.
fn render_in(locale: Locale, at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let exact = at.format("%Y-%m-%d %H:%M UTC");
    let stamp = at.format("%Y-%m-%dT%H:%M:%SZ");
    let age = (now - at).num_seconds();
    // "212 days ago" takes longer to place than a date does.
    let text = if age < 60 * 86_400 {
        ago_in(locale, age)
    } else {
        i18n::format_date_day(locale, at.date_naive())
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
            render_in(Locale::en, now - Duration::hours(3), now),
            r#"<time datetime="2026-12-22T06:30:00Z" title="2026-12-22 06:30 UTC">3 hours ago</time>"#
        );
        assert!(
            render_in(Locale::en, now - Duration::days(90), now).ends_with(">Sep 23, 2026</time>")
        );
        // A clock a little ahead of ours isn't "in the future".
        assert!(
            render_in(Locale::en, now + Duration::minutes(2), now).ends_with(">just now</time>")
        );
    }

    #[test]
    fn localized_moment_formats_japanese_relative_age_and_date() {
        let now = Utc.with_ymd_and_hms(2026, 12, 22, 9, 30, 0).unwrap();
        assert_eq!(
            render_in(Locale::ja, now - Duration::hours(3), now),
            r#"<time datetime="2026-12-22T06:30:00Z" title="2026-12-22 06:30 UTC">3時間前</time>"#
        );
        assert!(
            render_in(Locale::ja, now - Duration::minutes(12), now).ends_with(">12分前</time>")
        );
        assert!(
            render_in(Locale::ja, now - Duration::days(90), now).ends_with(">2026/9/23</time>")
        );
        assert!(
            render_in(Locale::ja, now + Duration::minutes(2), now).ends_with(">たった今</time>")
        );
    }
}
