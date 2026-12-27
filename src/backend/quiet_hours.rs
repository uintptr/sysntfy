//! Parts of the week when new messages from a topic stay hidden.

use std::collections::BTreeMap;

use jiff::{
    Timestamp, ToSpan, ZonedDateTime,
    civil::{DateTime, Time},
};
use serde::{Deserialize, Serialize};

/// The quiet hours in progress, by topic.
pub type QuietPeriods = BTreeMap<String, QuietPeriod>;

/// Parts of the week when new messages from a topic stay hidden, unless they are urgent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
        // All times when it may become quiet, or stop being quiet. Every week is the same, so a
        // period that is not over after a week never ends.
        let mut changes: Vec<_> = (-7..=8)
            .flat_map(|offset| {
                let date = now.date().saturating_add(offset.days());
                [Time::midnight(), self.start, self.end].map(|time| date.to_datetime(time))
            })
            .filter_map(|change| change.to_zoned_datetime(now.time_zone().clone()).ok())
            .collect();
        changes.sort_unstable();
        let is_quiet = |change: &&ZonedDateTime| self.is_quiet(change.datetime());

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

#[cfg(test)]
pub mod tests {
    use jiff::tz::TimeZone;

    use super::*;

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

    /// A time in Toronto such as "2026-12-25 18:00", which is a Friday.
    ///
    /// The clocks go forward on March 14, 2027.
    fn date(text: &str) -> ZonedDateTime {
        let toronto = TimeZone::posix("EST5EDT,M3.2.0,M11.1.0").unwrap();
        let date: DateTime = text.parse().unwrap();
        date.to_zoned_datetime(toronto).unwrap()
    }

    fn period(start: &str, end: &str) -> QuietPeriod {
        QuietPeriod {
            start: date(start).timestamp(),
            end: Some(date(end)),
        }
    }

    /// A topic with quiet hours in progress, until a time such as "2026-12-25 18:00" if any.
    pub fn quiet_period(topic: &str, end: Option<&str>) -> (String, QuietPeriod) {
        let period = QuietPeriod {
            start: Timestamp::MIN,
            end: end.map(date),
        };
        (topic.to_owned(), period)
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
