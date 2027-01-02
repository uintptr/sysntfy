import CryptoKit
import Foundation

// Notifications on the iPhone. Apple delivers them, but must not learn what a message says. So they
// only have the identifier of a message, and hashes instead of names.

private func hash(_ text: String) -> String {
    SHA256.hash(data: Data(text.utf8)).map { String(format: "%02x", $0) }.joined()
}

private func notificationID(topic: String, sequence: String) -> String {
    hash("\(topic)/\(sequence)")
}

extension Message {
    /// Identifier of the notification about this message. All its updates have the same one.
    public var notificationID: String {
        SysntfyCore.notificationID(topic: topic, sequence: sequence)
    }
}

/// A notification that has to go away, because its message was read or deleted.
public struct Removal: Equatable, Sendable {
    /// The ``Message/notificationID`` of the message.
    let notificationID: String
    /// Publication time of the message, or of its deletion, in seconds since 1970. An update of the
    /// message has the same identifier. So if the notification is about a newer one, it stays.
    let time: Int

    init(notificationID: String, time: Int) {
        self.notificationID = notificationID
        self.time = time
    }

    /// - Parameters:
    ///   - message: The message, or its deletion
    ///   - time: When it was deleted here, if it was. All its updates until then are gone too
    init(_ message: Message, deletedAt time: Int? = nil) {
        notificationID = message.notificationID
        self.time = time ?? message.time
    }

    /// - Parameters:
    ///   - deletion: What was deleted
    ///   - time: Publication time of its last update that is gone
    init(_ deletion: Deletion, until time: Int) {
        notificationID = SysntfyCore.notificationID(
            topic: deletion.topic, sequence: deletion.sequence)
        self.time = time
    }

    /// Find out which notifications have to go away.
    ///
    /// - Parameters:
    ///   - removals: What was read or deleted
    ///   - times: The notifications on the screen, by identifier, with the publication time of their
    ///     message. It is 0 if that is unknown
    /// - Returns: Their identifiers
    public static func identifiers(
        for removals: [Removal], onScreen times: [String: Int]
    ) -> [String] {
        removals.filter { removal in
            times[removal.notificationID].map { $0 <= removal.time } ?? false
        }.map(\.notificationID)
    }
}

/// What the server adds to a notification.
public struct PushPayload: Equatable, Sendable {
    /// Notifications that have to go away.
    public let removals: [Removal]
    /// Identifier of the message that the notification is about.
    public let messageID: String?
    /// Publication time of that message, in seconds since 1970, or 0 if it is unknown.
    public let time: Int
    /// Whether the notification only says that others have to go away. iOS shows it anyway, so the
    /// extension has to take it away too. The silent ones, which Apple made for this, often arrive
    /// many minutes late.
    public var isOnlyRemoval: Bool { messageID == nil && !removals.isEmpty }
    /// Identifies the topic and its server.
    public let topicHash: String?
    /// Whether the message has a high or urgent priority. This is known without the message.
    let isUrgent: Bool

    /// Read the content of a notification. Anything in it can be missing.
    public init(_ content: [AnyHashable: Any]) {
        let fields = content["ntfy"] as? [String: Any] ?? [:]
        removals = (fields["remove"] as? [String: Int] ?? [:]).map(Removal.init)
        time = fields["time"] as? Int ?? 0
        topicHash = fields["topic"] as? String
        messageID = fields["message_id"] as? String
        let aps = content["aps"] as? [String: Any]
        isUrgent = aps?["interruption-level"] as? String == "time-sensitive"
    }
}

extension Server {
    /// How a notification identifies a topic.
    func hash(of topic: Topic) -> String {
        SysntfyCore.hash("\(address)/\(topic.name)")
    }
}

extension Configuration {
    // The app that shows the notification only has a few seconds, and away from home, a server
    // with a private address does not answer at all.
    private static let session = URLSession.ephemeral(silence: 10, total: 10)

    /// Find the topic with a hash from a notification, and its server.
    func source(_ topicHash: String?) -> (server: Server, topic: Topic)? {
        for server in servers {
            for topic in server.topics where server.hash(of: topic) == topicHash {
                return (server, topic)
            }
        }
        return nil
    }

    /// The topic that a notification is about, if it is one in the settings.
    public func topic(of payload: PushPayload) -> Topic? {
        source(payload.topicHash)?.topic
    }

    /// Get the message that a notification is about.
    ///
    /// This asks again if the connection fails, for example because the phone is just leaving the
    /// Wi-Fi, or the server is starting. But it does not after waiting in vain for an answer, which
    /// takes most of the time that there is.
    ///
    /// The server tells Apple about a message just before it stores it. So if it is not there yet,
    /// this asks once more.
    ///
    /// - Parameters:
    ///   - payload: What the server added to the notification
    ///   - retry: How long to wait before asking again. It is more after that
    /// - Returns: The message, or `nil` if the server does not have it
    public func message(
        for payload: PushPayload, retry: Duration = .seconds(1)
    ) async throws -> Message? {
        guard let (server, topic) = source(payload.topicHash), let id = payload.messageID,
            let url = URL(string: server.address)
        else { return nil }
        var request = URLRequest(
            url: url.appending(components: topic.name, "json").appending(queryItems: [
                URLQueryItem(name: "poll", value: "1"), URLQueryItem(name: "id", value: id),
            ]))
        request.authorize(with: server.token)
        var isMissing = false
        for delay in [retry, retry * 3, retry * 5] {
            do {
                if let message = try await Self.message(id, from: request) { return message }
                if isMissing { return nil }
                isMissing = true
            } catch  where Self.isTemporary(error) {}
            try await Task.sleep(for: delay)
        }
        return try await Self.message(id, from: request)
    }

    private static func message(_ id: String, from request: URLRequest) async throws -> Message? {
        let (data, response) = try await session.data(for: request)
        try ServerError.check(response)
        for line in data.split(separator: UInt8(ascii: "\n")) {
            if case .message(let message) = try JSONDecoder().decode(StreamLine.self, from: line),
                message.id == id
            {
                return message
            }
        }
        return nil
    }

    private static func isTemporary(_ error: any Error) -> Bool {
        switch error {
        case let error as URLError: error.code != .timedOut
        case ServerError.status(500...): true
        default: false
        }
    }
}

/// Decides which notifications do not make a sound.
///
/// This is a copy of a part of the settings. After a restart, iOS keeps the settings locked until
/// the phone is unlocked for the first time, but notifications already arrive. This copy can be read
/// then, because it has nothing secret in it: Apple gets the same hashes of the topics.
public struct Silence: Equatable, Sendable, Codable {
    private struct Rule: Equatable, Sendable, Codable {
        let isEnabled: Bool
        let quietHours: QuietHours
    }

    /// By the hash of the topic.
    private let rules: [String: Rule]

    public init(_ configuration: Configuration) {
        rules = configuration.servers.reduce(into: [:]) { rules, server in
            for topic in server.topics {
                rules[server.hash(of: topic)] = Rule(
                    isEnabled: topic.isEnabled, quietHours: topic.quietHours)
            }
        }
    }

    /// Whether a notification should not make a sound, because its topic has quiet hours now, or is
    /// turned off. The server may not know yet that it is off.
    public func isQuiet(_ payload: PushPayload, at now: Date = .now) -> Bool {
        guard let rule = payload.topicHash.flatMap({ rules[$0] }) else { return false }
        return !rule.isEnabled || (!payload.isUrgent && rule.quietHours.period(at: now) != nil)
    }

    private static func file(in directory: URL) -> URL {
        directory.appending(path: "silence.json")
    }

    /// Read the copy.
    public static func load(from directory: URL) throws -> Self {
        try JSONDecoder().decode(Self.self, from: Data(contentsOf: file(in: directory)))
    }

    /// Save the copy, so that it can always be read.
    public func save(to directory: URL) throws {
        try JSONEncoder().encode(self)
            .write(to: Self.file(in: directory), options: [.atomic, .noFileProtection])
    }
}
