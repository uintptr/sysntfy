import SwiftUI
import SysntfyCore

/// A time of day, for the start or the end of quiet hours.
public struct TimePicker: View {
    private let title: String
    @Binding private var minutes: Int

    /// - Parameters:
    ///   - title: What the time is for
    ///   - minutes: The time, in minutes after midnight
    public init(_ title: String, minutes: Binding<Int>) {
        self.title = title
        _minutes = minutes
    }

    public var body: some View {
        let calendar = Calendar.current
        // Any day will do, as long as no hour is missing from it when the clocks change.
        let day = Date(timeIntervalSinceReferenceDate: 0)
        let time = Binding(
            get: { calendar.date(minutesAfterMidnight: minutes, on: day) ?? day },
            set: { minutes = calendar.minutesAfterMidnight($0) })
        DatePicker(title, selection: time, displayedComponents: .hourAndMinute)
    }
}

/// A button for each day of the week, in the order of the user's calendar.
public struct DayPicker: View {
    @Binding private var days: Set<Int>

    /// - Parameter days: The chosen days, as numbered by `Calendar`: Sunday is 1
    public init(days: Binding<Set<Int>>) {
        _days = days
    }

    public var body: some View {
        let calendar = Calendar.current
        HStack(spacing: 4) {
            ForEach(0..<7, id: \.self) { position in
                let index = (calendar.firstWeekday - 1 + position) % 7
                let name = calendar.standaloneWeekdaySymbols[index]
                Toggle(isOn: isChosen(day: index + 1)) {
                    Text(calendar.veryShortStandaloneWeekdaySymbols[index]).frame(width: 14)
                }
                .toggleStyle(.button)
                .help(name)
                .accessibilityLabel(name)
            }
        }
        // Seven buttons with larger text are too wide for an iPhone.
        .dynamicTypeSize(...DynamicTypeSize.large)
    }

    private func isChosen(day: Int) -> Binding<Bool> {
        Binding(
            get: { days.contains(day) },
            set: { _ in days.formSymmetricDifference([day]) })
    }
}
