import Observation
import ServiceManagement
import SysntfyCore

/// What the user is typing in the settings, and why some of it was refused.
///
/// It belongs to the window rather than to the view, so that closing the window can save it.
@MainActor
@Observable
final class SettingsForm {
    var server: String
    var token: String
    var newTopic = ""
    private(set) var serverError: String?
    private(set) var topicError: String?
    private(set) var loginError: String?
    private let session: Session

    init(session: Session) {
        self.session = session
        server = session.configuration.server
        token = session.configuration.tokenText
    }

    var topics: [Topic] {
        session.configuration.topics
    }

    /// Save a change to the settings, if it is one.
    ///
    /// - Returns: The reason if that failed
    private func change(_ edit: (inout Configuration) throws -> Void) -> String? {
        var configuration = session.configuration
        do {
            try edit(&configuration)
            if configuration != session.configuration {
                try session.save(configuration)
            }
            return nil
        } catch {
            return error.localizedDescription
        }
    }

    /// Use the address and the token.
    func saveServer() {
        serverError = change {
            try $0.setServer(server)
            $0.setToken(token)
        }
    }

    /// Subscribe to the new topic.
    func addTopic() {
        topicError = change { try $0.addTopics(newTopic) }
        if topicError == nil {
            newTopic = ""
        }
    }

    /// Unsubscribe from a topic.
    func remove(_ topic: Topic) {
        topicError = change { $0.topics.removeAll { $0.id == topic.id } }
    }

    /// Replace the settings of a topic.
    func update(_ topic: Topic) {
        topicError = change { $0.topics = $0.topics.map { $0.id == topic.id ? topic : $0 } }
    }

    /// Whether macOS starts the app when the user logs in. macOS keeps this setting itself.
    var opensAtLogin = SMAppService.mainApp.status == .enabled {
        didSet {
            do {
                if opensAtLogin {
                    try SMAppService.mainApp.register()
                } else {
                    try SMAppService.mainApp.unregister()
                }
                loginError = nil
            } catch {
                loginError = error.localizedDescription
            }
        }
    }
}
