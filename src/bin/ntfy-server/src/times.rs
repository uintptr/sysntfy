//! Times and durations in requests and settings.

use jiff::{SignedDuration, Span, SpanRelativeTo, Timestamp};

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
