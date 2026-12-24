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
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text("Notifications").font(.title2.bold())
                Spacer()
                if !session.messages.isEmpty {
                    Button("Mark All Read", action: session.markAllRead)
                        .disabled(session.unread.count == 0)
                }
                Button("Settings", systemImage: "gearshape", action: openSettings)
                    .labelStyle(.iconOnly)
                    .help("Settings")
            }
            status
            if let reason = session.failedDeletion {
                Text("Deleted on this Mac only. \(reason)").foregroundStyle(.red)
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
    }

    @ViewBuilder private var status: some View {
        switch session.status {
        case .online: EmptyView()
        case .noTopics where session.messages.isEmpty: EmptyView()
        case .noTopics: Text("No topics yet. Add one in the settings.").foregroundStyle(.secondary)
        case .connecting: Text("Connecting…").foregroundStyle(.secondary)
        case .offline(let reason): Text("Offline. \(reason)").foregroundStyle(.red)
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

/// Makes a scrolling list as tall as its content, up to a limit. By itself, it takes any height.
private struct FittingHeight: Layout {
    let max: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        // Without a proposed height, a list answers with the height of its content.
        let content = subviews.first?.sizeThatFits(.init(width: proposal.width, height: nil))
        return CGSize(
            width: proposal.width ?? content?.width ?? 0, height: min(content?.height ?? 0, max))
    }

    func placeSubviews(
        in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()
    ) {
        subviews.first?.place(at: bounds.origin, proposal: .init(bounds.size))
    }
}
