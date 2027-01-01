//! The few things halfling needs to know about a strftime format.

use std::fmt::Write as _;

use chrono::format::{Fixed, Item, Numeric, StrftimeItems};
use chrono::{DateTime, FixedOffset, TimeDelta, TimeZone};

/// Whether every specifier in `format` is one that can be formatted.
pub fn is_valid(format: &str) -> bool {
    if StrftimeItems::new(format).any(|item| item == Item::Error) {
        return false;
    }
    // Some specifiers parse but still fail to format a local time.
    format_time(&sample(), format).is_some()
}

/// Formats `time`, or `None` if the format cannot be applied to it.
pub fn format_time<Tz>(time: &DateTime<Tz>, format: &str) -> Option<String>
where
    Tz: TimeZone,
    Tz::Offset: std::fmt::Display,
{
    let mut out = String::new();
    // Not `to_string()`, which panics when formatting fails.
    write!(out, "{}", time.format(format)).ok()?;
    Some(out)
}

/// Whether the text changes from one second to the next.
pub fn shows_seconds(format: &str) -> bool {
    let first = sample();
    let second = first + TimeDelta::seconds(1);
    format_time(&first, format) != format_time(&second, format)
}

/// Whether hours are counted to twelve, as with `%I`.
pub fn has_half_days(format: &str) -> bool {
    StrftimeItems::new(format).any(|item| {
        matches!(
            item,
            Item::Numeric(Numeric::Hour12, _) | Item::Fixed(Fixed::LowerAmPm | Fixed::UpperAmPm)
        )
    })
}

/// An arbitrary time at the start of a minute.
fn sample() -> DateTime<FixedOffset> {
    DateTime::from_timestamp(1_800_000_000, 0)
        .expect("in range")
        .fixed_offset()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(rfc3339: &str) -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339(rfc3339).unwrap()
    }

    #[test]
    fn formats_the_default_clock() {
        let time = at("2026-03-05T07:08:09-07:00");
        assert_eq!(format_time(&time, "%b %-d  %H:%M").unwrap(), "Mar 5  07:08");
        assert_eq!(format_time(&time, "%H%n%M").unwrap(), "07\n08");
    }

    #[test]
    fn rejects_bad_specifiers() {
        assert!(!is_valid("%Q"));
        assert!(!is_valid("trailing %"));
        assert!(is_valid("%a %-d %b %H:%M:%S %Z"));
        assert!(is_valid("no specifiers"));
        assert!(is_valid("100%%"));
    }

    #[test]
    fn detects_half_days() {
        for format in ["%I:%M %p", "%-I:%M", "%l:%M", "%r", "%a %P"] {
            assert!(has_half_days(format), "{format}");
        }
        for format in ["%H:%M", "%R", "%T", "%k", "%%I", ""] {
            assert!(!has_half_days(format), "{format}");
        }
    }

    #[test]
    fn detects_seconds() {
        for format in ["%H:%M:%S", "%T", "%X", "%s"] {
            assert!(shows_seconds(format), "{format}");
        }
        for format in ["%H:%M", "%R", "%b %-d", "%%S", "%H%n%M"] {
            assert!(!shows_seconds(format), "{format}");
        }
    }
}
