import SwiftUI
import SysntfyCore

/// A topic in the settings, with its quiet hours below its name if it has any.
struct TopicRow: View {
    @Binding var topic: Topic
    let remove: () -> Void

    private let calendar = Calendar.current

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                TopicTile(topic: topic.name, size: 20).opacity(topic.isEnabled ? 1 : 0.4)
                Text(topic.name).foregroundStyle(topic.isEnabled ? .primary : .secondary)
                Spacer()
                Toggle("Quiet Hours", systemImage: "moon", isOn: $topic.quietHours.isEnabled)
                    .symbolVariant(topic.quietHours.isEnabled ? .fill : .none)
                    .labelStyle(.iconOnly)
                    .toggleStyle(.button)
                    .buttonStyle(.borderless)
                    .help("Quiet Hours")
                Button("Remove", systemImage: "minus.circle", action: remove)
                    .labelStyle(.iconOnly)
                    .buttonStyle(.borderless)
                    .help("Remove")
                Toggle("Show messages from \(topic.name)", isOn: $topic.isEnabled)
                    .labelsHidden()
                    .toggleStyle(.switch)
            }
            if topic.quietHours.isEnabled {
                HStack {
                    timePicker("From", $topic.quietHours.start)
                    Text("to")
                    timePicker("To", $topic.quietHours.end)
                    Spacer()
                    Text("All day")
                    days
                }
                .foregroundStyle(.secondary)
                .padding(.leading, 28)
            }
        }
    }

    /// A button for each day of the week, in the order of the user's calendar.
    private var days: some View {
        HStack(spacing: 4) {
            ForEach(0..<7, id: \.self) { position in
                let index = (calendar.firstWeekday - 1 + position) % 7
                let name = calendar.standaloneWeekdaySymbols[index]
                Toggle(isOn: isQuiet(day: index + 1)) {
                    Text(calendar.veryShortStandaloneWeekdaySymbols[index]).frame(width: 14)
                }
                .toggleStyle(.button)
                .help(name)
                .accessibilityLabel(name)
            }
        }
    }

    private func isQuiet(day: Int) -> Binding<Bool> {
        Binding(
            get: { topic.quietHours.days.contains(day) },
            set: { _ in topic.quietHours.days.formSymmetricDifference([day]) })
    }

    private func timePicker(_ title: String, _ minutes: Binding<Int>) -> some View {
        // Any day will do, as long as no hour is missing from it when the clocks change.
        let day = Date(timeIntervalSinceReferenceDate: 0)
        let time = Binding(
            get: { calendar.date(minutesAfterMidnight: minutes.wrappedValue, on: day) ?? day },
            set: { minutes.wrappedValue = calendar.minutesAfterMidnight($0) })
        return DatePicker(title, selection: time, displayedComponents: .hourAndMinute)
            .labelsHidden()
    }
}
