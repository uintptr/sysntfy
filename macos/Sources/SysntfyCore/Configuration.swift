import Foundation

/// An ntfy access token. Printing or logging it does not reveal it.
struct Token: Equatable, Sendable, Codable, CustomStringConvertible {
    let secret: String

    var description: String { "<token>" }

    init(_ secret: String) {
        self.secret = secret
    }

    init(from decoder: Decoder) throws {
        secret = try decoder.singleValueContainer().decode(String.self)
    }

    func encode(to encoder: Encoder) throws {
        var value = encoder.singleValueContainer()
        try value.encode(secret)
    }
}

/// A topic to subscribe to.
public struct Topic: Equatable, Sendable, Codable, Identifiable {
    /// Name on the server.
    public let name: String
    /// Whether to show messages from this topic, rather than ignore them.
    public var isEnabled = true
    /// When to hide new messages from this topic until later.
    public var quietHours = QuietHours()

    public var id: String { name }
}

/// A topic on one of the servers.
public struct TopicID: Hashable, Sendable {
    /// Identifier of the server in the settings.
    public let server: Server.ID
    /// Name on the server.
    public let name: String

    public init(server: Server.ID, name: String) {
        (self.server, self.name) = (server, name)
    }
}

extension Topic {
    /// Swift would write this by itself, but then refuse files from before there were quiet hours.
    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        name = try values.decode(String.self, forKey: .name)
        isEnabled = try values.decode(Bool.self, forKey: .isEnabled)
        quietHours =
            try values.decodeIfPresent(QuietHours.self, forKey: .quietHours) ?? QuietHours()
    }
}

/// Why something typed in the settings was refused.
enum ConfigurationError: LocalizedError, Equatable {
    case invalidServer
    case insecureServer
    case knownServer
    case invalidTopic(String)

    var errorDescription: String? {
        switch self {
        case .invalidServer: "The address must start with https:// or http://"
        case .insecureServer: "On the iPhone, the address must start with https://"
        case .knownServer: "This server is already in the settings."
        case .invalidTopic(let name):
            "“\(name)” is not a topic: use up to 64 letters, digits, “-” or “_”"
        }
    }
}

/// An ntfy server, and what to get from it.
public struct Server: Equatable, Sendable, Codable, Identifiable {
    /// Stays the same when the address changes. The history has it for each message.
    public let id: String
    /// Address of the server, without a slash at the end.
    public fileprivate(set) var address = "https://ntfy.sh"
    /// Topics to subscribe to.
    public var topics: [Topic] = []
    private(set) var token: Token?

    /// The access token as text to edit, which is empty if there is none.
    public var tokenText: String {
        token?.secret ?? ""
    }

    /// The address without `https://`, to tell the servers apart.
    public var name: String {
        address.firstRange(of: "://").map { String(address[$0.upperBound...]) } ?? address
    }

    /// A server that is not in the settings yet.
    public init() {
        self.init(id: UUID().uuidString)
    }

    /// - Parameter id: Empty for the server from before there could be several. The messages in the
    ///   history that do not say where they are from belong to it
    fileprivate init(id: String) {
        self.id = id
    }

    #if os(iOS)
        // iOS only allows connections without encryption in the home network, and the phone needs
        // the server everywhere.
        private static let allowsHTTP = false
    #else
        private static let allowsHTTP = true
    #endif

    /// Change the server. If it is on another computer, this forgets the token, which must only be
    /// sent to the server that it is for.
    ///
    /// Spaces around the address and slashes at its end are removed. The name of the server becomes
    /// lowercase, and the usual port is left out: notifications on the iPhone are recognized by the
    /// address, so there can only be one way to write it.
    public mutating func setAddress(_ text: String) throws {
        try setAddress(text, allowsHTTP: Self.allowsHTTP)
    }

    mutating func setAddress(_ text: String, allowsHTTP: Bool) throws {
        let refusal: ConfigurationError = allowsHTTP ? .invalidServer : .insecureServer
        var typed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        while typed.hasSuffix("/") {
            typed.removeLast()
        }
        guard !typed.contains(where: \.isWhitespace), webURL(typed) != nil,
            var parts = URLComponents(string: typed)
        else { throw refusal }
        parts.scheme = parts.scheme?.lowercased()
        parts.host = parts.host?.lowercased()
        if parts.port == (parts.scheme == "https" ? 443 : 80) {
            parts.port = nil
        }
        guard let cleaned = parts.string, allowsHTTP || parts.scheme == "https" else {
            throw refusal
        }
        // Older versions saved the name of the server as it was typed.
        if parts.host != URLComponents(string: address)?.host?.lowercased() {
            token = nil
        }
        address = cleaned
    }

    /// Change the access token. A blank one means no token.
    public mutating func setToken(_ text: String) {
        let secret = text.trimmingCharacters(in: .whitespacesAndNewlines)
        token = secret.isEmpty ? nil : Token(secret)
    }

    /// Add topics, separated by commas or spaces. Ones that are already there are left alone.
    public mutating func addTopics(_ text: String) throws {
        var added = topics
        for name in text.split(whereSeparator: { $0 == "," || $0.isWhitespace }) {
            guard name.wholeMatch(of: /[A-Za-z0-9_-]{1,64}/) != nil else {
                throw ConfigurationError.invalidTopic(String(name))
            }
            if !added.contains(where: { $0.name == name }) {
                added.append(Topic(name: String(name)))
            }
        }
        topics = added
    }

    /// Whether messages from a topic are to be discarded.
    func ignores(_ topic: String) -> Bool {
        topics.contains { $0.name == topic && !$0.isEnabled }
    }
}

extension Server {
    /// The part of ``Configuration`` that there was before there could be several servers.
    private struct Single: Decodable {
        let server: String
        let topics: [Topic]
        let token: Token?
    }

    /// Read a file from before there could be several servers.
    fileprivate init(single data: Data) throws {
        let single = try JSONDecoder().decode(Single.self, from: data)
        self.init(id: "")
        (address, topics, token) = (single.server, single.topics, single.token)
    }
}

/// The settings: the servers, and everything about them. There is always at least one.
public struct Configuration: Equatable, Sendable, Codable {
    /// In the order in which they were added.
    public private(set) var servers = [Server(id: "")]

    /// Whether there are topics to subscribe to.
    public var hasTopics: Bool {
        servers.contains { !$0.topics.isEmpty }
    }

    /// Find a server.
    public func server(_ id: Server.ID) -> Server? {
        servers.first { $0.id == id }
    }

    /// Add a server, or replace the one with the same identifier. Notifications are recognized by
    /// the address, so each one can only be there once.
    public mutating func update(_ server: Server) throws {
        let others = servers.filter { $0.id != server.id }
        guard !others.contains(where: { $0.address == server.address }) else {
            throw ConfigurationError.knownServer
        }
        if let index = servers.firstIndex(where: { $0.id == server.id }) {
            servers[index] = server
        } else {
            servers.append(server)
        }
    }

    /// Remove a server and its topics, unless it is the only one.
    public mutating func remove(_ id: Server.ID) {
        if servers.count > 1 {
            servers.removeAll { $0.id == id }
        }
    }

    /// The quiet hours in progress at a time, by topic.
    func quietPeriods(at now: Date) -> [TopicID: QuietPeriod] {
        servers.reduce(into: [:]) { periods, server in
            for topic in server.topics {
                periods[TopicID(server: server.id, name: topic.name)] =
                    topic.quietHours.period(at: now)
            }
        }
    }

    /// What to call a topic: its name, and the one of its server if others have such a topic too.
    public func label(of topic: TopicID) -> String {
        let servers = servers.filter { $0.topics.contains { $0.name == topic.name } }
        guard servers.contains(where: { $0.id != topic.server }),
            let server = server(topic.server)
        else { return topic.name }
        return "\(topic.name) (\(server.name))"
    }
}

// Files. The Linux app uses the same format, so that both can share a file: a change to it needs
// the same change in `src/bin/sysntfy/src/backend/config.rs`.
extension Configuration {
    private static func file(in directory: URL) -> URL {
        directory.appending(path: "config.json")
    }

    private static func contents(of file: URL) throws -> Data? {
        do {
            return try Data(contentsOf: file)
        } catch CocoaError.fileReadNoSuchFile {
            return nil
        }
    }

    /// Load the configuration, or return the default one if there is no file.
    public static func load(from directory: URL) throws -> Self {
        if let data = try contents(of: file(in: directory)) {
            do {
                return try JSONDecoder().decode(Self.self, from: data)
            } catch DecodingError.keyNotFound(let key, _) where key.stringValue == "servers" {
                return Self(servers: [try Server(single: data)])
            }
        }
        if let data = try contents(of: directory.appending(path: "config.toml")) {
            let text = String(decoding: data, as: UTF8.self)
            // Version 1.0.7 of that app could have several servers, and its file is different.
            if !text.contains("[[servers]]") {
                return try Self(rustFile: text)
            }
        }
        return Self()
    }

    /// Read the `config.toml` that the Rust app had before. This only understands what it wrote.
    init(rustFile text: String) throws {
        // The settings of the app, then a table such as "[quiet_hours.cron]" for each topic whose
        // quiet hours are not the default ones.
        let sections = text.split(separator: "[quiet_hours.", omittingEmptySubsequences: false)
        let settings = sections[0]
        var server = Server(id: "")
        if let address = Self.values("server", in: settings).first {
            try server.setAddress(address)
        }
        server.setToken(Self.values("token", in: settings).first ?? "")
        try server.addTopics(Self.values("topics", in: settings).joined(separator: " "))
        let ignored = Self.values("ignored", in: settings)
        for index in server.topics.indices {
            let name = server.topics[index].name
            server.topics[index].isEnabled = !ignored.contains(name)
            if let table = sections.dropFirst().first(where: { $0.hasPrefix(name + "]") }) {
                server.topics[index].quietHours = Self.quietHours(rustTable: table)
            }
        }
        servers = [server]
    }

    /// The value of a key in a TOML file, or each value if it is a list.
    private static func values(_ key: String, in section: Substring) -> [String] {
        // A key, then a string, a word such as `true`, or a list, which can span several lines.
        let entry = #/^(?<key>\w+) *= *(?<value>"[^"]*"|\w+|\[[^\]]*\])/#.anchorsMatchLineEndings()
        let value = section.matches(of: entry).first { $0.output.key == key }?.output.value ?? ""
        return value.matches(of: /"([^"]*)"|\w+/).map { String($0.output.1 ?? $0.output.0) }
    }

    private static func quietHours(rustTable table: Substring) -> QuietHours {
        /// Minutes after midnight, from a time such as "18:00:00".
        func minutes(_ key: String) -> Int? {
            let parts = values(key, in: table).first?.split(separator: ":").compactMap { Int($0) }
            guard let parts, parts.count >= 2 else { return nil }
            return parts[0] * 60 + parts[1]
        }
        var hours = QuietHours()
        hours.isEnabled = values("enabled", in: table) == ["true"]
        hours.start = minutes("start") ?? hours.start
        hours.end = minutes("end") ?? hours.end
        // One `true` or `false` for each day from Sunday, which is 1 here, to Saturday.
        let days = values("days", in: table)
        hours.days = Set((1...7).filter { days.count == 7 && days[$0 - 1] == "true" })
        return hours
    }

    /// Save the configuration to a file that only the current user can read.
    ///
    /// The text goes to a temporary file that then replaces the old one, so a crash never leaves
    /// half a file behind. If the file is a link, such as to a repository that several computers
    /// share, it stays one.
    func save(to directory: URL) throws {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
        let file = Self.file(in: directory).resolvingSymlinksInPath().path(percentEncoded: false)
        let temporary = file + ".tmp"
        let isCreated = FileManager.default.createFile(
            atPath: temporary, contents: try encoder.encode(self),
            attributes: [.posixPermissions: 0o600])
        guard isCreated, rename(temporary, file) == 0 else {
            throw CocoaError(.fileWriteUnknown, userInfo: [NSFilePathErrorKey: file])
        }
    }
}
