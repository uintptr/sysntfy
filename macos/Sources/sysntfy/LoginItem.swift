import Observation
import ServiceManagement

/// The setting to open the app at login.
@MainActor
@Observable
final class LoginItem {
    private(set) var error: String?

    /// Whether macOS starts the app when the user logs in. macOS keeps this setting itself.
    var isEnabled = SMAppService.mainApp.status == .enabled {
        didSet {
            do {
                if isEnabled {
                    try SMAppService.mainApp.register()
                } else {
                    try SMAppService.mainApp.unregister()
                }
                error = nil
            } catch {
                self.error = error.localizedDescription
            }
        }
    }
}
