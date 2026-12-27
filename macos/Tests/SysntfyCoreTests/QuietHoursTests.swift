import Foundation
import Testing

@testable import SysntfyCore

/// A calendar in which the clocks go forward on March 14, 2027.
private let calendar = {
    var calendar = Calendar(identifier: .gregorian)
    calendar.timeZone = TimeZone(identifier: "America/Toronto")!
    return calendar
}()

/// A time such as "2026-12-25 18:00". December 25 is a Friday.
private func date(_ text: String) throws -> Date {
    try Date(
        text.replacing(" ", with: "T") + ":00",
        strategy: Date.ISO8601FormatStyle(timeZone: calendar.timeZone)
            .year().month().day().time(includingFractionalSeconds: false))
}

@Suite struct QuietHoursTests {
    @Test(arguments: [
        ("2026-12-24 18:00", "2026-12-24 18:00", "2026-12-25 09:00"),
        ("2026-12-25 08:59", "2026-12-24 18:00", "2026-12-25 09:00"),
        // The weekend and the nights around it are one period.
        ("2026-12-25 18:00", "2026-12-25 18:00", "2026-12-28 09:00"),
        ("2026-12-26 12:00", "2026-12-25 18:00", "2026-12-28 09:00"),
        ("2026-12-28 08:59", "2026-12-25 18:00", "2026-12-28 09:00"),
        ("2027-03-14 12:00", "2027-03-12 18:00", "2027-03-15 09:00"),
    ])
    func periodLastsUntilItIsLoudAgain(now: String, start: String, end: String) throws {
        let period = try quietHours().period(at: date(now), in: calendar)

        #expect(try period == QuietPeriod(start: date(start), end: date(end)))
    }

    @Test(arguments: ["2026-12-24 17:59", "2026-12-25 09:00", "2026-12-28 09:00"])
    func otherTimesAreNotQuiet(now: String) throws {
        #expect(try quietHours().period(at: date(now), in: calendar) == nil)
    }

    @Test func hoursCanBeWithinOneDay() throws {
        let lunch = quietHours(from: 12 * 60, to: 13 * 60 + 30, days: [])

        let period = try lunch.period(at: date("2026-12-26 13:29"), in: calendar)

        #expect(try period?.start == date("2026-12-26 12:00"))
        #expect(try period?.end == date("2026-12-26 13:30"))
        #expect(try lunch.period(at: date("2026-12-26 13:30"), in: calendar) == nil)
        #expect(try lunch.period(at: date("2026-12-26 11:59"), in: calendar) == nil)
    }

    @Test func sameStartAndEndLeavesOnlyTheDays() throws {
        let weekend = quietHours(from: 60, to: 60)

        let period = try weekend.period(at: date("2026-12-27 23:59"), in: calendar)

        #expect(try period?.start == date("2026-12-26 00:00"))
        #expect(try period?.end == date("2026-12-28 00:00"))
        #expect(try weekend.period(at: date("2026-12-25 23:59"), in: calendar) == nil)
    }

    @Test func allDaysCanBeQuiet() throws {
        let period = try quietHours(days: Set(1...7)).period(
            at: date("2026-12-25 12:00"), in: calendar)

        #expect(period == QuietPeriod(start: .distantPast, end: nil))
    }

    @Test func nothingIsQuietUnlessEnabled() throws {
        var off = quietHours()
        off.isEnabled = false

        #expect(try off.period(at: date("2026-12-26 12:00"), in: calendar) == nil)
    }
}
