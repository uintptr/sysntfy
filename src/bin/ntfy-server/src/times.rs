//! Times and durations in requests and settings.

use jiff::{
    RoundMode, SignedDuration, Span, SpanRelativeTo, SpanRound, Timestamp, Unit,
    fmt::friendly::{Designator, Spacing, SpanPrinter},
};

/// Read a duration, such as "30m", "1h30m" or "2 days".
///
/// # Returns
///
/// Its length in seconds, or `None` if it is not a duration
pub fn duration<S>(text: S) -> Option<i64>
where
    S: AsRef<str>,
{
    let span: Span = text.as_ref().trim().parse().ok()?;
    span.to_duration(SpanRelativeTo::days_are_24_hours())
        .ok()
        .map(|duration: SignedDuration| duration.as_secs())
}

/// Write a duration for people, such as "3 days 4 hours". This leaves out what is less important.
///
/// # Arguments
///
/// * `seconds` - Its length
///
/// # Returns
///
/// The text, which is empty for a duration of more than 9999 years
pub fn describe(seconds: i64) -> String {
    let smallest = if seconds < 86_400 {
        Unit::Minute
    } else {
        Unit::Hour
    };
    let rounding = SpanRound::new()
        .largest(Unit::Day)
        .smallest(smallest)
        .mode(RoundMode::Trunc)
        .days_are_24_hours();
    let printer = SpanPrinter::new()
        .designator(Designator::Verbose)
        .spacing(Spacing::BetweenUnitsAndDesignators)
        .zero_unit(Unit::Minute);
    Span::new()
        .try_seconds(seconds)
        .and_then(|span| span.round(rounding))
        .map(|span| printer.span_to_string(&span))
        .unwrap_or_default()
}

/// Read a time in the future: seconds since the Unix epoch, "2027-01-31T10:00:00Z", or a duration
/// from now.
///
/// ntfy also understands texts such as "tomorrow, 10am", which this does not.
///
/// # Arguments
///
/// * `text` - The time
/// * `now` - The current time, in seconds since the Unix epoch
///
/// # Returns
///
/// The time in seconds since the Unix epoch, or `None` if it is not one
pub fn future<S>(text: S, now: i64) -> Option<i64>
where
    S: AsRef<str>,
{
    let text = text.as_ref().trim();
    if let Ok(time) = text.parse::<i64>() {
        return (time >= now).then_some(time);
    }
    duration(text)
        .and_then(|seconds| now.checked_add(seconds))
        .or_else(|| text.parse().ok().map(Timestamp::as_second))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        for (text, seconds) in [
            ("30m", 1800),
            ("1h30m", 5400),
            ("168h", 604_800),
            ("7d", 604_800),
            ("2 days", 172_800),
            ("10 min", 600),
            (" 45s ", 45),
        ] {
            assert_eq!(duration(text), Some(seconds), "{text}");
        }
        for text in ["", "5", "soon", "10x"] {
            assert_eq!(duration(text), None, "{text}");
        }
    }

    #[test]
    fn durations_for_people() {
        for (seconds, text) in [
            (59, "0 minutes"),
            (60, "1 minute"),
            (43_200, "12 hours"),
            (5_430, "1 hour 30 minutes"),
            (604_800, "7 days"),
            (277_199, "3 days 4 hours"),
            (i64::MAX, ""),
        ] {
            assert_eq!(describe(seconds), text);
        }
    }

    #[test]
    fn times_in_the_future() {
        assert_eq!(future("1700000060", 1_700_000_000), Some(1_700_000_060));
        assert_eq!(future("1m", 1_700_000_000), Some(1_700_000_060));
        assert_eq!(
            future("2023-11-14T22:14:20Z", 1_700_000_000),
            Some(1_700_000_060)
        );
        assert_eq!(future("1699999999", 1_700_000_000), None);
        assert_eq!(future("tomorrow, 10am", 1_700_000_000), None);
    }
}
