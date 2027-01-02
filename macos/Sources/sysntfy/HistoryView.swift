import SwiftUI
import SysntfyCore

/// The popover: a scrolling list of message cards.
struct HistoryView: View {
    let session: Session
    let openSettings: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            header
            if session.messages.isEmpty {
                empty.padding(.bottom, 28)
            } else {
                FittingHeight(max: 620) { list }
            }
            // Below the list, so that the "Delete" buttons stay under the mouse when it appears.
            Group {
                if let reason = session.failedDeletion {
                    Text("Deleted on this Mac only. \(reason)").foregroundStyle(.red)
                } else if session.hasWaitingDeletions {
                    Text(Session.waitingDeletionsText).foregroundStyle(.secondary)
                }
            }
            .padding(EdgeInsets(top: 8, leading: 16, bottom: 12, trailing: 16))
        }
        .frame(width: 420)
    }

    @ViewBuilder private var empty: some View {
        if session.status == .noTopics {
            ContentUnavailableView {
                Label("No Topics Yet", systemImage: "bell")
            } description: {
                Text("Add the ones you want to follow in the settings.")
            } actions: {
                Button("Open Settings", action: openSettings).buttonStyle(.borderedProminent)
            }
        } else {
            ContentUnavailableView(
                "No Notifications", systemImage: "bell",
                description: Text(
                    "New messages show up here, and stay for \(Session.historyDays) days."))
        }
    }

    private var header: some View {
        HStack(spacing: 14) {
            VStack(alignment: .leading, spacing: 1) {
                Text("Notifications").font(.title3.bold())
                // Always one line, so that the list below it stays where it is.
                Text(status)
                    .font(.subheadline)
                    .foregroundStyle(isOffline ? AnyShapeStyle(.red) : AnyShapeStyle(.secondary))
                    .lineLimit(1)
                    .help(status)
            }
            Spacer()
            Button("Mark All as Read", systemImage: "checkmark.circle", action: session.markAllRead)
                .disabled(session.unread.count == 0)
                .help("Mark All as Read")
            Button("Settings", systemImage: "gearshape", action: openSettings)
                .help("Settings")
        }
        .labelStyle(.iconOnly)
        .buttonStyle(.borderless)
        .imageScale(.large)
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
    }

    private var isOffline: Bool {
        if case .offline = session.status { true } else { false }
    }

    private var unread: String {
        session.unread.count > 0 ? "\(session.unread.count) unread" : "No unread notifications"
    }

    /// Explains why there may be messages that are not in the list.
    private var quiet: String? {
        guard let (topic, period) = session.quietPeriods.first else { return nil }
        guard session.quietPeriods.count == 1 else {
            return "\(session.quietPeriods.count) quiet topics"
        }
        let name = session.configuration.label(of: topic)
        guard let end = period.end else { return "\(name) is quiet" }
        return "\(name) is quiet until \(end.formatted(.dateTime.weekday().hour().minute()))"
    }

    private var status: String {
        switch session.status {
        case .online: [unread, quiet].compactMap { $0 }.joined(separator: " · ")
        case .noTopics: "No topics"
        case .connecting: "Connecting…"
        case .offline(let reason): "Offline. \(reason)"
        }
    }

    private var list: some View {
        ScrollView {
            // Lazy: only the cards on screen exist.
            LazyVStack(spacing: 8) {
                ForEach(session.messages) { MessageCard(session: session, stored: $0) }
                if session.hasOlder {
                    Button("Show Older Messages", action: session.loadOlder).padding(8)
                }
            }
            .padding(.horizontal, 12)
            .padding(.bottom, 12)
        }
    }
}
