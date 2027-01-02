import SwiftUI
import SysntfyCore

/// The main screen: all messages, newest first.
struct HistoryView: View {
    let model: AppModel
    let session: Session
    @State private var showsSettings = false

    var body: some View {
        NavigationStack {
            List {
                ForEach(problems, id: \.self) { problem in
                    Label(problem, systemImage: "exclamationmark.triangle").foregroundStyle(.red)
                }
                if session.hasWaitingDeletions {
                    Label(Session.waitingDeletionsText, systemImage: "clock")
                        .foregroundStyle(.secondary)
                }
                ForEach(session.messages) { stored in
                    let delete = Button("Delete", systemImage: "trash", role: .destructive) {
                        session.delete(stored.id)
                    }
                    MessageRow(session: session, stored: stored)
                        .swipeActions { delete }
                        .contextMenu { delete }
                }
                if session.hasOlder {
                    Button("Show Older Messages", action: session.loadOlder)
                }
            }
            .listStyle(.plain)
            .overlay {
                if session.messages.isEmpty { empty }
            }
            .navigationTitle("Notifications")
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button(
                        "Mark All as Read", systemImage: "checkmark.circle",
                        action: session.markAllRead
                    )
                    .disabled(session.unread.count == 0)
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button("Settings", systemImage: "gearshape") { showsSettings = true }
                }
            }
        }
        .sheet(isPresented: $showsSettings) { SettingsView(model: model, session: session) }
        .onChange(of: session.configuration, model.update)
        // If a server could not be told about this phone, it may work now.
        .onChange(of: session.statuses) {
            if session.statuses.values.contains(.online) { model.update() }
        }
    }

    private var problems: [String] {
        var problems: [String] = []
        if case .offline(let reason) = session.status {
            problems.append("Offline. \(reason)")
        }
        if let reason = session.failedDeletion {
            problems.append("Deleted on this iPhone only. \(reason)")
        }
        return problems
    }

    @ViewBuilder private var empty: some View {
        if session.status == .noTopics {
            ContentUnavailableView {
                Label("No Topics Yet", systemImage: "bell")
            } description: {
                Text("Add your server, and the topics you want to follow, in the settings.")
            } actions: {
                Button("Open Settings") { showsSettings = true }.buttonStyle(.borderedProminent)
            }
        } else {
            ContentUnavailableView(
                "No Notifications", systemImage: "bell",
                description: Text(
                    "New messages show up here, and stay for \(Session.historyDays) days."))
        }
    }
}
