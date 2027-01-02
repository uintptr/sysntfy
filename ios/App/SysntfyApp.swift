import SwiftUI
import SysntfyCore

@main
struct SysntfyApp: App {
    @UIApplicationDelegateAdaptor private var delegate: AppDelegate
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            Group {
                if let session = delegate.model.session {
                    HistoryView(model: delegate.model, session: session)
                } else if let failure = delegate.model.failure {
                    ContentUnavailableView(
                        "sysntfy cannot open its files", systemImage: "exclamationmark.triangle",
                        description: Text(failure))
                }
            }
            .onChange(of: phase, initial: true) {
                switch phase {
                case .active: delegate.model.enterForeground()
                case .background: delegate.model.enterBackground()
                // For example while the Notification Center covers the app, or the list of all apps,
                // where the user can close it.
                default: delegate.model.updateBadge()
                }
            }
        }
        .backgroundTask(.appRefresh(AppModel.deletionsTask)) {
            await delegate.model.sendDeletions()
        }
    }
}
