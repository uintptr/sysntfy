import SwiftUI
import SysntfyCore
import SysntfyViews

/// A topic in the settings, with its quiet hours below its name if it has any.
struct TopicRow: View {
    @Binding var topic: Topic
    let remove: () -> Void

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
                    TimePicker("From", minutes: $topic.quietHours.start).labelsHidden()
                    Text("to")
                    TimePicker("To", minutes: $topic.quietHours.end).labelsHidden()
                    Spacer()
                    Text("All day")
                    DayPicker(days: $topic.quietHours.days)
                }
                .foregroundStyle(.secondary)
                .padding(.leading, 28)
            }
        }
    }
}
