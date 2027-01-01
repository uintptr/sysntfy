import Observation
import SysntfyCore

/// What the user is typing in the settings, and why some of it was refused.
///
/// It belongs to the window rather than to the view, so that closing the window can save it.
@MainActor
@Observable
public final class SettingsForm {
    /// Address of the server.
    public var server: String
    /// Access token, which is empty if there is none.
    public var token: String
    /// Topic to add.
    public var newTopic = ""
    /// Why the address was refused, if it was.
    public private(set) var serverError: String?
    /// Why the last change to the topics was refused, if it was.
    public private(set) var topicError: String?
    private let session: Session

    /// Start with the settings in use.
    public init(session: Session) {
        self.session = session
        server = session.configuration.server
        token = session.configuration.tokenText
    }

    /// The topics in use.
    public var topics: [Topic] {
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
    ///
    /// The fields then show what is in use. With a new server, that is an empty token, unless the
    /// user typed one for it. The message then says so, although nothing was refused.
    public func saveServer() {
        let isNewToken = token != session.configuration.tokenText
        serverError = change {
            try $0.setServer(server)
            if isNewToken {
                $0.setToken(token)
            }
        }
        if serverError == nil {
            if !isNewToken, session.configuration.tokenText != token {
                serverError = """
                    The access token was for the old server. If this one needs a token, enter it \
                    again.
                    """
            }
            server = session.configuration.server
            token = session.configuration.tokenText
        }
    }

    /// Save everything that was typed.
    ///
    /// - Returns: Whether all of it was accepted
    public func finish() -> Bool {
        saveServer()
        addTopic()
        return serverError == nil && topicError == nil
    }

    /// Subscribe to the new topic.
    public func addTopic() {
        topicError = change { try $0.addTopics(newTopic) }
        if topicError == nil {
            newTopic = ""
        }
    }

    /// Unsubscribe from a topic.
    public func remove(_ topic: Topic) {
        topicError = change { $0.topics.removeAll { $0.id == topic.id } }
    }

    /// Replace the settings of a topic.
    public func update(_ topic: Topic) {
        topicError = change { $0.topics = $0.topics.map { $0.id == topic.id ? topic : $0 } }
    }
}
