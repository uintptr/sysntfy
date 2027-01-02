import Foundation

/// Parts of the week when new messages from a topic stay hidden, unless they are urgent.
public struct QuietHours: Equatable, Sendable, Codable {
    /// Whether they are in use.
    public var isEnabled = false
    /// When they start every day, in minutes after midnight.
    public var start = 18 * 60
    /// When they end, in minutes after midnight. If this is before the start, it is on the next
    /// day. If it is the same time, only the quiet days are quiet.
    public var end = 9 * 60
    /// Days that are quiet from midnight to midnight, as numbered by `Calendar`: Sunday is 1.
    public var days: Set<Int> = [1, 7]

    private func isQuiet(at date: Date, _ calendar: Calendar) -> Bool {
        let minutes = calendar.minutesAfterMidnight(date)
        return days.contains(calendar.component(.weekday, from: date))
            || (start <= end
                ? start <= minutes && minutes < end : start <= minutes || minutes < end)
    }

    /// All times from a week ago until a week from now when it may become quiet, or stop being
    /// quiet, in order.
    ///
    /// When the clocks change, a time of day can be skipped or come twice. The change itself can
    /// then start or end a period, so it is one of these times.
    private func changes(around now: Date, _ calendar: Calendar) -> [Date] {
        var changes = (-7...8).flatMap { offset -> [Date] in
            guard let day = calendar.date(byAdding: .day, value: offset, to: now) else { return [] }
            // Usually twice the same time, which does no harm.
            return [Calendar.RepeatedTimePolicy.first, .last].flatMap { policy in
                [0, start, end].compactMap {
                    calendar.date(minutesAfterMidnight: $0, on: day, ifRepeated: policy)
                }
            }
        }
        let weekAgo = now.addingTimeInterval(-7 * 86_400)
        if let change = calendar.timeZone.nextDaylightSavingTimeTransition(after: weekAgo) {
            changes.append(change)
        }
        return changes.sorted()
    }

    /// The quiet period that is in progress at a time, or `nil` if there is none.
    ///
    /// A quiet night before a quiet day is one period: with the default settings, the weekend lasts
    /// from Friday evening until Monday morning.
    func period(at now: Date, in calendar: Calendar = .current) -> QuietPeriod? {
        guard isEnabled, isQuiet(at: now, calendar) else { return nil }
        let changes = changes(around: now, calendar)
        let loud = changes.filter { !isQuiet(at: $0, calendar) }
        let lastLoud = loud.last { $0 <= now }
        // Every week is the same, so a period that is not over after a week never ends.
        return QuietPeriod(
            start: lastLoud.flatMap { last in changes.first { $0 > last } } ?? .distantPast,
            end: loud.first { $0 > now })
    }
}

extension QuietHours {
    /// Swift would write this by itself, but then the days would be in another order every time,
    /// and the Linux app writes the same file.
    public func encode(to encoder: Encoder) throws {
        var values = encoder.container(keyedBy: CodingKeys.self)
        try values.encode(isEnabled, forKey: .isEnabled)
        try values.encode(start, forKey: .start)
        try values.encode(end, forKey: .end)
        try values.encode(days.sorted(), forKey: .days)
    }
}

/// Quiet hours that are in progress.
public struct QuietPeriod: Equatable, Sendable {
    /// Messages from before this time are not hidden.
    let start: Date
    /// When the hidden messages show up, or `nil` if every day is quiet.
    public let end: Date?
}

extension Calendar {
    /// The time of day, in minutes.
    public func minutesAfterMidnight(_ date: Date) -> Int {
        component(.hour, from: date) * 60 + component(.minute, from: date)
    }

    /// A time of day, in minutes, on the same day as a date.
    ///
    /// When the clocks go back, the same time comes twice, and `policy` says which one to return.
    public func date(
        minutesAfterMidnight minutes: Int, on day: Date,
        ifRepeated policy: RepeatedTimePolicy = .first
    ) -> Date? {
        date(
            bySettingHour: minutes / 60, minute: minutes % 60, second: 0, of: day,
            repeatedTimePolicy: policy)
    }
}
