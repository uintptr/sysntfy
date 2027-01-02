import Observation
import SwiftUI
import SysntfyCore

/// What the user is typing in the settings, and why some of it was refused.
///
/// It belongs to the window rather than to the view, so that closing the window can save it.
@MainActor
@Observable
public final class SettingsForm {
    /// One for each server, including new ones that are not saved yet.
    public private(set) var servers: [ServerForm]
    fileprivate let session: Session

    /// Start with the settings in use.
    public init(session: Session) {
        self.session = session
        servers = session.configuration.servers.map { ServerForm(server: $0, session: session) }
    }

    /// What to call the parts of the settings about a server: the server itself, and its topics.
    /// They only need the name of the server if there are several.
    public func titles(of server: ServerForm) -> (server: String, topics: String) {
        if server.isNew { return ("New Server", "Topics") }
        return servers.count > 1 ? (server.name, "Topics on \(server.name)") : ("Server", "Topics")
    }

    /// Whether the user can change the pictures of topics of at least one server.
    public var hasTopicIcons: Bool {
        servers.contains { $0.hasTopicIcons }
    }

    /// Free the memory used by the pictures of topics. They stay in the cache on disk.
    public func freeImages() {
        Task { [images = session.images] in await images.clear() }
    }

    /// Whether something that was typed was refused.
    public var hasError: Bool {
        servers.contains { $0.serverError != nil || $0.topicError != nil }
    }

    /// Add an empty form for another server.
    ///
    /// - Returns: The identifier of the server
    public func addServer() -> Server.ID {
        let server = ServerForm(server: Server(), session: session)
        servers.append(server)
        return server.id
    }

    /// Whether a server can be removed. One always has to stay.
    public func canRemove(_ server: ServerForm) -> Bool {
        server.isNew || session.configuration.servers.count > 1
    }

    /// Remove a server with all its topics.
    public func remove(_ server: ServerForm) {
        if server.remove() {
            servers.removeAll { $0.id == server.id }
        }
    }

    /// Save the address and the token of a server, if it is still there.
    public func saveServer(_ id: Server.ID) {
        servers.first { $0.id == id }?.saveServer()
    }

    /// Save all addresses and tokens.
    ///
    /// - Returns: Whether there is nothing to say about that, or only what was said before
    public func saveServers() -> Bool {
        servers.reduce(true) { isDone, server in
            let isExplained = server.serverError != nil
            server.saveServer()
            return isDone && (isExplained || server.serverError == nil)
        }
    }

    /// Save everything that was typed.
    ///
    /// - Returns: Whether all of it was accepted
    public func finish() -> Bool {
        for server in servers {
            server.saveServer()
            server.addTopic()
        }
        return !hasError
    }
}

/// The part of the settings that is about one server.
@MainActor
@Observable
public final class ServerForm: Identifiable {
    /// Identifier of the server.
    public let id: Server.ID
    /// Address of the server.
    public var address: String
    /// Access token, which is empty if there is none.
    public var token: String
    /// Topic to add.
    public var newTopic = ""
    /// Whether the address and the token are on the screen, if there is not enough space for them
    /// all the time. At first, they are if the server still has to be set up.
    public var isOpen: Bool
    /// Why the address was refused, if it was.
    public private(set) var serverError: String?
    /// Why the last change to the topics was refused, if it was.
    public private(set) var topicError: String?
    private let session: Session
    private let original: Server

    fileprivate init(server: Server, session: Session) {
        (id, original, self.session) = (server.id, server, session)
        // The address of a new one is only a suggestion.
        address = session.configuration.server(server.id)?.address ?? ""
        token = server.tokenText
        isOpen = server.topics.isEmpty
    }

    /// The server as it is in use, or the new one.
    private var server: Server {
        session.configuration.server(id) ?? original
    }

    /// Whether the server is not saved yet.
    public var isNew: Bool {
        session.configuration.server(id) == nil
    }

    /// What to call the server.
    public var name: String {
        server.name
    }

    /// A topic in the list. SwiftUI mixes up the rows if two of them have the same identifier, and
    /// another server can have a topic with this name.
    public struct Row: Identifiable {
        public let id: TopicID
        public let topic: Topic
        /// Address of its picture, if it has one.
        let icon: URL?
    }

    /// The topics in use.
    public var topics: [Row] {
        let (server, icons) = (server, session.topicIcons[server.address])
        return server.topics.map {
            Row(id: TopicID(server: id, name: $0.name), topic: $0, icon: icons?[$0.name])
        }
    }

    /// Whether the server has pictures of topics, which the user can then change.
    var hasTopicIcons: Bool {
        session.topicIcons[server.address] != nil
    }

    /// Where the pictures of topics come from.
    var images: ImageLoader {
        session.images
    }

    /// Save a change to the server, if it is one.
    ///
    /// - Returns: The reason if that failed
    private func change(_ edit: (inout Server) throws -> Void) -> String? {
        var (server, configuration) = (server, session.configuration)
        do {
            try edit(&server)
            try configuration.update(server)
            try save(configuration)
            return nil
        } catch {
            return error.localizedDescription
        }
    }

    private func save(_ configuration: Configuration) throws {
        if configuration != session.configuration {
            try session.save(configuration)
        }
    }

    /// Use the address and the token. A new server without anything typed yet stays as it is.
    ///
    /// The fields then show what is in use. With another server, that is an empty token, unless the
    /// user typed one for it. The message then says so, although nothing was refused.
    public func saveServer() {
        if isNew, address.isEmpty, token.isEmpty, newTopic.isEmpty {
            serverError = nil
            return
        }
        let isNewToken = token != server.tokenText
        serverError = change {
            try $0.setAddress(address)
            if isNewToken {
                $0.setToken(token)
            }
        }
        if serverError == nil {
            if !isNewToken, server.tokenText != token {
                serverError = """
                    The access token was for the old server. If this one needs a token, enter it \
                    again.
                    """
            }
            address = server.address
            token = server.tokenText
        }
    }

    /// Subscribe to the new topic. If the server is new too, it has to be saved first.
    public func addTopic() {
        if isNew {
            saveServer()
        }
        guard !isNew else { return }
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

    /// Change the picture of a topic for everyone who uses the server.
    ///
    /// - Parameter picture: Reads the file with the new picture. Without it, the topic has none
    ///   anymore
    func changeIcon(of topic: TopicID, to picture: (() async throws -> Data)?) async {
        do {
            if let picture {
                try await session.setIcon(of: topic, to: picture())
            } else {
                try await session.deleteIcon(of: topic)
            }
            topicError = nil
        } catch {
            topicError = error.localizedDescription
        }
    }

    /// Remove the server from the settings.
    ///
    /// - Returns: Whether that worked
    fileprivate func remove() -> Bool {
        var configuration = session.configuration
        configuration.remove(id)
        do {
            try save(configuration)
            return true
        } catch {
            serverError = error.localizedDescription
            return false
        }
    }
}

/// Gets the pictures of topics while a view is on the screen.
///
/// This is a type of its own, because release builds do not link when a public function returns what
/// `task(id:)` returns: the apps then look for a symbol of SwiftUI that only this module has.
private struct TopicIconUpdates: ViewModifier {
    let form: SettingsForm

    func body(content: Content) -> some View {
        content.task(id: form.session.topicIconSources) { await form.session.updateTopicIcons() }
    }
}

extension View {
    /// Get the pictures of topics while this view is on the screen, without making anything wait.
    public func topicIcons(for form: SettingsForm) -> some View {
        modifier(TopicIconUpdates(form: form))
    }
}

/// Removes a server from the settings, after a question, because its token is then gone too.
public struct RemoveServerButton: View {
    private let form: SettingsForm
    private let server: ServerForm
    @State private var isAsking = false

    public init(form: SettingsForm, server: ServerForm) {
        (self.form, self.server) = (form, server)
    }

    public var body: some View {
        Button("Remove Server", role: .destructive) {
            if server.isNew {
                form.remove(server)
            } else {
                isAsking = true
            }
        }
        .confirmationDialog(
            "Remove \(server.name)?", isPresented: $isAsking, titleVisibility: .visible
        ) {
            Button("Remove Server", role: .destructive) { form.remove(server) }
        } message: {
            Text("This also removes its topics and its access token.")
        }
    }
}
