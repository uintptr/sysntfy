//! Times and durations in requests and settings.

use std::fmt;

use jiff::{
    RoundMode, SignedDuration, Span, SpanRelativeTo, SpanRound, Timestamp, Unit,
    fmt::friendly::{Designator, Spacing, SpanPrinter},
};

const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// How many pieces a [`Period`] has at most.
const MOST_PIECES: i64 = 30;

/// How long these pieces can be, if that is enough for the whole period.
const PIECES: [i64; 10] = [
    MINUTE,
    5 * MINUTE,
    15 * MINUTE,
    30 * MINUTE,
    HOUR,
    2 * HOUR,
    3 * HOUR,
    6 * HOUR,
    12 * HOUR,
    DAY,
];

/// The time from some point until now, in pieces of the same length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Period {
    length: i64,
    piece: i64,
}

impl Period {
    /// Make a period with a fitting length of its pieces.
    ///
    /// # Arguments
    ///
    /// * `length` - Its length in seconds, of which only whole minutes count, and at least one
    pub fn new(length: i64) -> Self {
        let length = (length / MINUTE).max(1).saturating_mul(MINUTE);
        let piece = PIECES
            .into_iter()
            .find(|piece| piece.saturating_mul(MOST_PIECES) >= length)
            .unwrap_or_else(|| {
                // Whole days, rounded up.
                let days = length.saturating_sub(1) / (MOST_PIECES * DAY);
                days.saturating_add(1).saturating_mul(DAY)
            });
        Self { length, piece }
    }

    /// Its length, in seconds.
    pub fn length(&self) -> i64 {
        self.length
    }

    /// The length of each piece in seconds. Only the oldest piece can be shorter.
    pub fn piece(&self) -> i64 {
        self.piece
    }

    /// Get where the pieces begin and end.
    ///
    /// # Arguments
    ///
    /// * `now` - The current time, in seconds since the Unix epoch
    ///
    /// # Returns
    ///
    /// Both times of each piece. The first piece is the newest one
    pub fn pieces(self, now: i64) -> impl Iterator<Item = (i64, i64)> {
        let start = now.saturating_sub(self.length);
        // `move` copies what the closures use into them, since they outlive this function.
        (0..MOST_PIECES)
            .map(move |index| now.saturating_sub(index.saturating_mul(self.piece)))
            .take_while(move |end| *end > start)
            .map(move |end| (end.saturating_sub(self.piece).max(start), end))
    }

    /// Its length as a number and a unit, which is "minute", "hour" or "day".
    pub fn words(&self) -> (i64, &'static str) {
        match self.length {
            // "24 hours" and "36 hours" are easier to understand than days.
            length if length > 2 * DAY && length % DAY == 0 => (length / DAY, "day"),
            length if length % HOUR == 0 => (length / HOUR, "hour"),
            length => (length / MINUTE, "minute"),
        }
    }
}

// This is what `to_string` and `{}` use.
impl fmt::Display for Period {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (number, unit) = self.words();
        write!(
            formatter,
            "{number} {unit}{}",
            if number == 1 { "" } else { "s" }
        )
    }
}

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
    fn periods_have_a_name_and_not_too_many_pieces() {
        for (length, name, piece, count) in [
            (0, "1 minute", MINUTE, 1),
            (1859, "30 minutes", MINUTE, 30),
            (HOUR, "1 hour", 5 * MINUTE, 12),
            (90 * MINUTE, "90 minutes", 5 * MINUTE, 18),
            (6 * HOUR, "6 hours", 15 * MINUTE, 24),
            (DAY, "24 hours", HOUR, 24),
            (31 * HOUR, "31 hours", 2 * HOUR, 16),
            (3 * DAY, "3 days", 3 * HOUR, 24),
            (7 * DAY, "7 days", 6 * HOUR, 28),
            (30 * DAY, "30 days", DAY, 30),
            (31 * DAY, "31 days", 2 * DAY, 16),
            (365 * DAY, "365 days", 13 * DAY, 29),
        ] {
            let period = Period::new(length);

            assert_eq!(period.to_string(), name);
            assert_eq!(period.piece(), piece, "{name}");
            assert_eq!(period.pieces(0).count(), count, "{name}");
            // The form on the start page sends the same words.
            assert_eq!(duration(name), Some(period.length()));
        }
        assert!(Period::new(i64::MAX).pieces(0).count() <= 30);
    }

    #[test]
    fn the_oldest_piece_of_a_period_can_be_shorter() {
        let pieces: Vec<_> = Period::new(31 * HOUR).pieces(100 * HOUR).collect();

        assert_eq!(pieces.first().unwrap(), &(98 * HOUR, 100 * HOUR));
        assert_eq!(pieces.last().unwrap(), &(69 * HOUR, 70 * HOUR));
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
