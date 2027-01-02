//! Parts of the week when new messages from a topic stay hidden.

use std::collections::BTreeMap;

use jiff::{
    Timestamp, ToSpan, ZonedDateTime,
    civil::{DateTime, Time},
};
use serde::Deserialize;

use super::config::TopicId;

/// The quiet hours in progress, by topic.
pub type QuietPeriods = BTreeMap<TopicId, QuietPeriod>;

/// Parts of the week when new messages from a topic stay hidden, unless they are urgent.
// `Deserialize` is for the old `config.toml`. The new file has them as in [`file_format`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct QuietHours {
    /// Whether they are in use.
    pub enabled: bool,
    /// When they start every day.
    pub start: Time,
    /// When they end. If this is before the start, it is on the next day. If it is the same time,
    /// only the quiet days are quiet.
    pub end: Time,
    /// Whether each day, from Sunday to Saturday, is quiet from midnight to midnight.
    pub days: [bool; 7],
}

impl Default for QuietHours {
    fn default() -> Self {
        Self {
            enabled: false,
            start: Time::constant(18, 0, 0, 0),
            end: Time::constant(9, 0, 0, 0),
            days: [true, false, false, false, false, false, true],
        }
    }
}

/// Quiet hours that are in progress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuietPeriod {
    /// Messages from before this time are not hidden.
    pub start: Timestamp,
    /// When the hidden messages show up, or `None` if every day is quiet.
    pub end: Option<ZonedDateTime>,
}

impl QuietHours {
    fn is_quiet(&self, at: DateTime) -> bool {
        let time = at.time();
        let weekday = usize::from(at.weekday().to_sunday_zero_offset().unsigned_abs());
        self.days.get(weekday).is_some_and(|quiet| *quiet)
            || if self.start <= self.end {
                (self.start..self.end).contains(&time)
            } else {
                self.start <= time || time < self.end
            }
    }

    /// All times from a week ago until a week from now when it may become quiet, or stop being
    /// quiet, in order.
    ///
    /// When the clocks change, a time of day can be skipped or come twice. The change itself can
    /// then start or end a period, so it is one of these times.
    fn changes(&self, now: &ZonedDateTime) -> Vec<ZonedDateTime> {
        let zone = now.time_zone();
        let clock_change = zone
            .following(now.saturating_sub(7.days()).timestamp())
            .next()
            .map(|change| change.timestamp().to_zoned_datetime(zone.clone()));
        let mut changes: Vec<_> = (-7..=8)
            .flat_map(|offset| {
                let date = now.date().saturating_add(offset.days());
                [Time::midnight(), self.start, self.end].map(|time| date.to_datetime(time))
            })
            .flat_map(|change| {
                // Usually twice the same time, which does no harm.
                let change = zone.to_ambiguous_zoned_datetime(change);
                [change.clone().earlier(), change.later()]
            })
            // A `Result` is like a list with one value, or none after an error.
            .flatten()
            .chain(clock_change)
            .collect();
        changes.sort_unstable();
        changes
    }

    /// The quiet period that is in progress at a time, or `None` if there is none.
    ///
    /// A quiet night before a quiet day is one period: with the default hours, the weekend lasts
    /// from Friday evening until Monday morning.
    ///
    /// # Arguments
    ///
    /// * `now` - The time, in the time zone of the user
    pub fn period(&self, now: &ZonedDateTime) -> Option<QuietPeriod> {
        if !self.enabled || !self.is_quiet(now.datetime()) {
            return None;
        }
        let changes = self.changes(now);
        let is_quiet = |change: &&ZonedDateTime| self.is_quiet(change.datetime());

        // Every week is the same, so a period that is not over after a week never ends.
        let end = changes
            .iter()
            .find(|change| *change > now && !is_quiet(change));
        let start = changes
            .iter()
            .rev()
            .skip_while(|change| *change > now)
            .take_while(is_quiet)
            .last()
            .filter(|_| end.is_some());
        Some(QuietPeriod {
            start: start.map_or(Timestamp::MIN, ZonedDateTime::timestamp),
            end: end.cloned(),
        })
    }
}

/// Quiet hours in `config.json`, which the Mac app defines. Serde calls these functions for fields
/// with `#[serde(with = "...")]`.
pub mod file_format {
    use jiff::{SignedDuration, civil::Time};
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

    use super::QuietHours;

    // In alphabetical order, as the Mac app writes them.
    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct SavedQuietHours {
        /// The quiet days, where Sunday is 1.
        days: Vec<usize>,
        /// In minutes after midnight.
        end: i64,
        is_enabled: bool,
        /// In minutes after midnight.
        start: i64,
    }

    fn minutes(time: Time) -> i64 {
        time.duration_since(Time::midnight()).as_mins()
    }

    fn time<E>(minutes: i64) -> Result<Time, E>
    where
        E: Error,
    {
        let time = Time::midnight().checked_add(SignedDuration::from_mins(minutes));
        time.map_err(|_| E::custom(format!("{minutes} is not a time in minutes after midnight")))
    }

    /// Write quiet hours.
    pub fn serialize<S>(hours: &QuietHours, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let days = (1..).zip(&hours.days).filter(|(_, is_quiet)| **is_quiet);
        let saved = SavedQuietHours {
            days: days.map(|(day, _)| day).collect(),
            end: minutes(hours.end),
            is_enabled: hours.enabled,
            start: minutes(hours.start),
        };
        saved.serialize(serializer)
    }

    /// Read quiet hours.
    pub fn deserialize<'de, D>(deserializer: D) -> Result<QuietHours, D::Error>
    where
        D: Deserializer<'de>,
    {
        let saved = SavedQuietHours::deserialize(deserializer)?;
        Ok(QuietHours {
            enabled: saved.is_enabled,
            start: time(saved.start)?,
            end: time(saved.end)?,
            days: [1, 2, 3, 4, 5, 6, 7].map(|day| saved.days.contains(&day)),
        })
    }
}

#[cfg(test)]
pub mod tests {
    use jiff::tz::TimeZone;

    use super::*;
    use crate::backend::config::ServerId;

    /// Quiet hours that are in use, with the default times and no quiet days.
    pub fn nights() -> QuietHours {
        QuietHours {
            enabled: true,
            days: [false; 7],
            ..QuietHours::default()
        }
    }

    /// The default quiet hours, in use.
    fn nights_and_weekends() -> QuietHours {
        QuietHours {
            enabled: true,
            ..QuietHours::default()
        }
    }

    /// The clocks go back on November 1, 2026, and forward on March 14, 2027.
    fn toronto() -> TimeZone {
        TimeZone::posix("EST5EDT,M3.2.0,M11.1.0").unwrap()
    }

    /// A time in Toronto such as "2026-12-25 18:00", which is a Friday.
    fn date(text: &str) -> ZonedDateTime {
        let date: DateTime = text.parse().unwrap();
        date.to_zoned_datetime(toronto()).unwrap()
    }

    /// A time in Toronto that says which one it is if it comes twice: "2026-11-01 01:10-05".
    fn exact_date(text: &str) -> ZonedDateTime {
        let timestamp: Timestamp = text.parse().unwrap();
        timestamp.to_zoned_datetime(toronto())
    }

    fn period(start: &str, end: &str) -> QuietPeriod {
        QuietPeriod {
            start: date(start).timestamp(),
            end: Some(date(end)),
        }
    }

    /// A topic with quiet hours in progress, until a time such as "2026-12-25 18:00" if any.
    pub fn quiet_period(topic: &str, end: Option<&str>) -> (TopicId, QuietPeriod) {
        let period = QuietPeriod {
            start: Timestamp::MIN,
            end: end.map(date),
        };
        let topic = TopicId {
            server: ServerId::default(),
            name: topic.to_owned(),
        };
        (topic, period)
    }

    #[test]
    fn period_lasts_until_it_is_loud_again() {
        for (now, start, end) in [
            ("2026-12-24 18:00", "2026-12-24 18:00", "2026-12-25 09:00"),
            ("2026-12-25 08:59", "2026-12-24 18:00", "2026-12-25 09:00"),
            // The weekend and the nights around it are one period.
            ("2026-12-25 18:00", "2026-12-25 18:00", "2026-12-28 09:00"),
            ("2026-12-26 12:00", "2026-12-25 18:00", "2026-12-28 09:00"),
            ("2026-12-28 08:59", "2026-12-25 18:00", "2026-12-28 09:00"),
            ("2027-03-14 12:00", "2027-03-12 18:00", "2027-03-15 09:00"),
        ] {
            let found = nights_and_weekends().period(&date(now));

            assert_eq!(found, Some(period(start, end)), "{now}");
        }
    }

    #[test]
    fn period_can_start_or_end_when_the_clocks_change() {
        let (night, late, early) = ((18, 0), (2, 30), (1, 30));
        for (from, to, now, start, end) in [
            // From 2:00 to 3:00, so 2:30 is skipped.
            (
                late,
                (6, 0),
                "2027-03-14 03:10-04",
                "2027-03-14 03:00-04",
                "2027-03-14 06:00-04",
            ),
            (
                night,
                late,
                "2027-03-14 01:59-05",
                "2027-03-13 18:00-05",
                "2027-03-14 03:00-04",
            ),
            // From 2:00 back to 1:00, so 1:30 comes twice.
            (
                night,
                early,
                "2026-11-01 01:10-04",
                "2026-10-31 18:00-04",
                "2026-11-01 01:30-04",
            ),
            (
                night,
                early,
                "2026-11-01 01:10-05",
                "2026-11-01 01:00-05",
                "2026-11-01 01:30-05",
            ),
            (
                early,
                (6, 0),
                "2026-11-01 01:40-04",
                "2026-11-01 01:30-04",
                "2026-11-01 01:00-05",
            ),
            (
                early,
                (6, 0),
                "2026-11-01 01:40-05",
                "2026-11-01 01:30-05",
                "2026-11-01 06:00-05",
            ),
        ] {
            let hours = QuietHours {
                start: Time::constant(from.0, from.1, 0, 0),
                end: Time::constant(to.0, to.1, 0, 0),
                ..nights()
            };

            let found = hours.period(&exact_date(now)).unwrap();

            assert_eq!(found.start, exact_date(start).timestamp(), "{now}");
            assert_eq!(found.end, Some(exact_date(end)), "{now}");
        }
    }

    #[test]
    fn other_times_are_not_quiet() {
        for now in ["2026-12-24 17:59", "2026-12-25 09:00", "2026-12-28 09:00"] {
            assert_eq!(nights_and_weekends().period(&date(now)), None, "{now}");
        }
    }

    #[test]
    fn hours_can_be_within_one_day() {
        let lunch = QuietHours {
            start: Time::constant(12, 0, 0, 0),
            end: Time::constant(13, 30, 0, 0),
            ..nights()
        };

        assert_eq!(
            lunch.period(&date("2026-12-26 13:29")),
            Some(period("2026-12-26 12:00", "2026-12-26 13:30"))
        );
        assert_eq!(lunch.period(&date("2026-12-26 13:30")), None);
        assert_eq!(lunch.period(&date("2026-12-26 11:59")), None);
    }

    #[test]
    fn same_start_and_end_leaves_only_the_days() {
        let weekend = QuietHours {
            start: Time::constant(1, 0, 0, 0),
            end: Time::constant(1, 0, 0, 0),
            ..nights_and_weekends()
        };

        assert_eq!(
            weekend.period(&date("2026-12-27 23:59")),
            Some(period("2026-12-26 00:00", "2026-12-28 00:00"))
        );
        assert_eq!(weekend.period(&date("2026-12-25 23:59")), None);
    }

    #[test]
    fn all_days_can_be_quiet() {
        let always = QuietHours {
            days: [true; 7],
            ..nights()
        };

        let expected = QuietPeriod {
            start: Timestamp::MIN,
            end: None,
        };
        assert_eq!(always.period(&date("2026-12-25 12:00")), Some(expected));
    }

    #[test]
    fn nothing_is_quiet_unless_enabled() {
        let off = QuietHours::default();

        assert_eq!(off.period(&date("2026-12-26 12:00")), None);
    }
}
