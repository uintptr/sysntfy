import SwiftUI
import SysntfyCore

/// A topic in the settings, with its quiet hours below its name if it has any.
public struct TopicRow: View {
    @Binding private var topic: Topic
    private let remove: () -> Void

    /// - Parameters:
    ///   - topic: The topic, which the controls change
    ///   - remove: Unsubscribe from the topic
    public init(topic: Binding<Topic>, remove: @escaping () -> Void) {
        _topic = topic
        self.remove = remove
    }

    #if os(macOS)
        private static let tileSize: CGFloat = 20
    #else
        private static let tileSize: CGFloat = 28
    #endif

    public var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                TopicTile(topic: topic.name, size: Self.tileSize)
                    .opacity(topic.isEnabled ? 1 : 0.4)
                Text(topic.name).foregroundStyle(topic.isEnabled ? .primary : .secondary)
                Spacer()
                Toggle("Quiet Hours", systemImage: "moon", isOn: $topic.quietHours.isEnabled)
                    .symbolVariant(topic.quietHours.isEnabled ? .fill : .none)
                    .labelStyle(.iconOnly)
                    .toggleStyle(.button)
                    .buttonStyle(.borderless)
                    .help("Quiet Hours")
                #if os(macOS)
                    Button("Remove", systemImage: "minus.circle", action: remove)
                        .labelStyle(.iconOnly)
                        .buttonStyle(.borderless)
                        .help("Remove")
                #endif
                Toggle("Show messages from \(topic.name)", isOn: $topic.isEnabled)
                    .labelsHidden()
                    .toggleStyle(.switch)
            }
            if topic.quietHours.isEnabled {
                // Uses the first one that is not too wide, which is the second one on an iPhone.
                ViewThatFits(in: .horizontal) {
                    HStack {
                        times
                        Spacer()
                        days
                    }
                    .padding(.leading, Self.tileSize + 8)
                    VStack(alignment: .leading) {
                        HStack { times }
                        days
                    }
                }
                .foregroundStyle(.secondary)
            }
        }
        #if os(iOS)
            .swipeActions { Button("Remove", role: .destructive, action: remove) }
            // Otherwise, the line below starts at the letter in the picture of the topic.
            .alignmentGuide(.listRowSeparatorLeading) { $0[.leading] }
        #endif
    }

    @ViewBuilder private var times: some View {
        TimePicker("From", minutes: $topic.quietHours.start).labelsHidden()
        Text("to")
        TimePicker("To", minutes: $topic.quietHours.end).labelsHidden()
    }

    @ViewBuilder private var days: some View {
        Text("All day")
        DayPicker(days: $topic.quietHours.days)
    }
}
