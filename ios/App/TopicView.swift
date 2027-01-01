import SwiftUI
import SysntfyCore
import SysntfyViews

/// The settings of one topic.
struct TopicView: View {
    @Binding var topic: Topic
    let remove: () -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        Form {
            Section {
                Toggle("Show Messages", isOn: $topic.isEnabled)
            } footer: {
                Text("While this is off, new messages are ignored. They do not show up later.")
            }
            Section {
                Toggle("Quiet Hours", systemImage: "moon", isOn: $topic.quietHours.isEnabled)
                if topic.quietHours.isEnabled {
                    TimePicker("From", minutes: $topic.quietHours.start)
                    TimePicker("To", minutes: $topic.quietHours.end)
                    VStack(alignment: .leading, spacing: 10) {
                        Text("Quiet all day on")
                        DayPicker(days: $topic.quietHours.days)
                    }
                }
            } footer: {
                Text(
                    """
                    Notifications then arrive without a sound, and do not light up the screen. \
                    Messages with a high priority are not affected.
                    """)
            }
            .disabled(!topic.isEnabled)
            Section {
                Button("Remove Topic", role: .destructive) {
                    dismiss()
                    remove()
                }
            }
        }
        .navigationTitle(topic.name)
        .navigationBarTitleDisplayMode(.inline)
    }
}
