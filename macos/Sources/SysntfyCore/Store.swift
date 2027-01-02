import Foundation
import SQLite3

/// A message together with its read state.
public struct StoredMessage: Equatable, Sendable, Identifiable {
    /// The message as received.
    public let message: Message
    /// Identifier of the server that it is from, which may not be in the settings anymore.
    public let server: Server.ID
    /// Whether the user has read it.
    public let isRead: Bool

    public var id: String { message.id }
    /// The topic that it is from.
    public var topic: TopicID { TopicID(server: server, name: message.topic) }
}

/// A deletion that its server does not know about yet. It is for a message and its other updates.
struct Deletion: Hashable, Sendable {
    let server: Server.ID
    let topic: String
    let sequence: String

    init(server: Server.ID, topic: String, sequence: String) {
        self.server = server
        self.topic = topic
        self.sequence = sequence
    }

    init(_ message: Message, from server: Server.ID) {
        self.init(server: server, topic: message.topic, sequence: message.sequence)
    }
}

/// Summary of the unread messages, for the menu bar icon.
public struct Unread: Equatable, Sendable {
    /// Number of unread messages.
    public var count = 0
    /// Whether at least one of them is urgent.
    public var isUrgent = false
}

/// Why the history database could not be used.
struct StoreError: LocalizedError {
    let reason: String

    var errorDescription: String? { "history database error: \(reason)" }
}

/// Local message history and image cache, kept in SQLite. The Rust app uses the same format, but
/// without `deleted_early`, which only the iPhone app needs.
///
/// It is not `Sendable`: the compiler refuses to share one between threads. A second thread opens
/// its own.
final class Store {
    private static let schema = """
        PRAGMA journal_mode = WAL;
        CREATE TABLE IF NOT EXISTS messages (
            sequence INTEGER PRIMARY KEY AUTOINCREMENT,
            id       TEXT    NOT NULL UNIQUE,
            time     INTEGER NOT NULL,
            priority INTEGER NOT NULL,
            read     INTEGER NOT NULL DEFAULT 0,
            body     TEXT    NOT NULL,
            server   TEXT    NOT NULL DEFAULT ''
        );
        CREATE INDEX IF NOT EXISTS messages_by_time ON messages (time);
        CREATE INDEX IF NOT EXISTS unread_messages ON messages (priority) WHERE read = 0;
        CREATE TABLE IF NOT EXISTS read_early (
            id    TEXT    PRIMARY KEY,
            saved INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS deletions (
            server   TEXT    NOT NULL,
            topic    TEXT    NOT NULL,
            sequence TEXT    NOT NULL,
            saved    INTEGER NOT NULL,
            failed   INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (server, topic, sequence)
        );
        CREATE TABLE IF NOT EXISTS deleted_early (
            server   TEXT    NOT NULL,
            topic    TEXT    NOT NULL,
            sequence TEXT    NOT NULL,
            time     INTEGER NOT NULL,
            PRIMARY KEY (server, topic, sequence)
        );
        CREATE TABLE IF NOT EXISTS topic_icons (
            address TEXT PRIMARY KEY,
            icons   TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS images (
            url   TEXT    PRIMARY KEY,
            saved INTEGER NOT NULL,
            data  BLOB    NOT NULL
        );
        """

    /// How long another connection's write may delay ours before it is an error.
    private static let busyTimeout: Int32 = 5000

    private let connection: OpaquePointer

    /// Open the database, creating it if needed.
    ///
    /// - Parameter path: A file, or `:memory:` for one that is gone once the store is
    init(path: String) throws {
        var connection: OpaquePointer?
        let result = sqlite3_open(path, &connection)
        // Even a failed attempt returns a connection, which holds the reason.
        guard let connection else { throw StoreError(reason: "out of memory") }
        self.connection = connection
        guard result == SQLITE_OK else { throw failure() }
        sqlite3_busy_timeout(connection, Self.busyTimeout)
        guard sqlite3_exec(connection, Self.schema, nil, nil, nil) == SQLITE_OK else {
            throw failure()
        }
        // Files from before there could be several servers.
        let server = "SELECT 1 FROM pragma_table_info('messages') WHERE name = 'server'"
        if try run(server, row: { $0.integer(0) }).isEmpty {
            try run("ALTER TABLE messages ADD COLUMN server TEXT NOT NULL DEFAULT ''")
        }
    }

    deinit {
        sqlite3_close(connection)
    }

    private func failure() -> StoreError {
        StoreError(reason: String(cString: sqlite3_errmsg(connection)))
    }

    /// A value for a `?` in a query.
    private enum Value {
        case integer(Int)
        case text(String)
        case blob(Data)
    }

    /// The current row of a query.
    private struct Row {
        let statement: OpaquePointer

        func integer(_ column: Int32) -> Int {
            Int(sqlite3_column_int64(statement, column))
        }

        func data(_ column: Int32) -> Data {
            guard let bytes = sqlite3_column_blob(statement, column) else { return Data() }
            return Data(bytes: bytes, count: Int(sqlite3_column_bytes(statement, column)))
        }

        func text(_ column: Int32) -> String {
            String(decoding: data(column), as: UTF8.self)
        }
    }

    /// Run a query, and convert each row of its result.
    @discardableResult
    private func run<Result>(
        _ query: String, _ values: [Value] = [], row convert: (Row) throws -> Result
    ) throws -> [Result] {
        // Tells SQLite to copy a value, because Swift may free it before the query runs.
        let copy = unsafeBitCast(-1, to: sqlite3_destructor_type.self)
        var statement: OpaquePointer?
        guard sqlite3_prepare_v2(connection, query, -1, &statement, nil) == SQLITE_OK,
            let statement
        else { throw failure() }
        defer { sqlite3_finalize(statement) }

        for (position, value) in zip(Int32(1)..., values) {
            let result =
                switch value {
                case .integer(let number): sqlite3_bind_int64(statement, position, Int64(number))
                case .text(let text): sqlite3_bind_text(statement, position, text, -1, copy)
                case .blob(let data):
                    data.withUnsafeBytes {
                        sqlite3_bind_blob64(
                            statement, position, $0.baseAddress, UInt64($0.count), copy)
                    }
                }
            guard result == SQLITE_OK else { throw failure() }
        }

        var results: [Result] = []
        while true {
            switch sqlite3_step(statement) {
            case SQLITE_ROW: results.append(try convert(Row(statement: statement)))
            case SQLITE_DONE: return results
            default: throw failure()
            }
        }
    }

    private func run(_ query: String, _ values: [Value] = []) throws {
        try run(query, values) { _ in }
    }

    /// Add a row, unless the message already has one. Without a body, it counts as read and deleted.
    ///
    /// - Returns: Whether the row is new
    private func add(_ message: Message, from server: Server.ID, body: String) throws -> Bool {
        let added = try run(
            """
            INSERT OR IGNORE INTO messages (id, time, priority, body, server, read)
            VALUES (?1, ?2, ?3, ?4, ?5,
                ?4 = '' OR EXISTS (SELECT 1 FROM read_early WHERE id = ?1))
            RETURNING id
            """,
            [
                .text(message.id), .integer(message.time), .integer(message.priority), .text(body),
                .text(server),
            ]
        ) { $0.text(0) }
        return !added.isEmpty
    }

    /// Add a message that just arrived, or remember it as deleted if ``deleteEarly(_:until:)`` was
    /// faster.
    ///
    /// If a deletion of an older update is still waiting, it is forgotten: the server would now also
    /// delete this one, which the user has not seen.
    private func receive(_ message: Message, from server: Server.ID, body: String) throws {
        let deletion = Deletion(message, from: server)
        let isDeleted = try !run(
            """
            SELECT 1 FROM deleted_early WHERE server = ? AND topic = ? AND sequence = ? AND time >= ?
            """, values(for: deletion) + [.integer(message.time)], row: { $0.integer(0) }
        ).isEmpty
        if try add(message, from: server, body: isDeleted ? "" : body), !isDeleted {
            try forget(deletion)
        }
    }

    /// Add a message as unread, unless ``markRead(id:at:)`` was faster. A message that is already
    /// stored is left untouched.
    func insert(_ message: Message, from server: Server.ID) throws {
        let body = String(decoding: try JSONEncoder().encode(message), as: UTF8.self)
        try receive(message, from: server, body: body)
    }

    /// Remember a message without keeping it, as if it had been stored and deleted.
    ///
    /// This way, a message from an ignored topic does not arrive again once the topic is enabled.
    /// It also ends a waiting deletion, because other devices may show it.
    func discard(_ message: Message, from server: Server.ID) throws {
        try receive(message, from: server, body: "")
    }

    /// Mark one message as read.
    ///
    /// If it is not here yet, this is remembered: a tap on a notification opens the app, which only
    /// then gets the message. If the message has a link, that is even later, because the tap goes
    /// to another app. The time decides when this is forgotten.
    func markRead(id: String, at time: Int) throws {
        let changed = try run("UPDATE messages SET read = 1 WHERE id = ? RETURNING id", [.text(id)])
        {
            $0.text(0)
        }
        if changed.isEmpty {
            try run(
                "INSERT OR REPLACE INTO read_early (id, saved) VALUES (?, ?)",
                [.text(id), .integer(time)])
        }
    }

    /// Condition for the messages that quiet hours do not hide, with ``values(for:)``.
    ///
    /// `CASE` makes sure that SQLite does not look for the topic in the empty body of a deleted
    /// message, which would be an error.
    private static let isVisible = """
        CASE WHEN priority < ? AND body != '' THEN NOT EXISTS (
            SELECT 1 FROM json_each(?)
            WHERE key = server || '/' || json_extract(body, '$.topic') AND value <= time
        ) ELSE 1 END
        """

    private func values(for quiet: [TopicID: QuietPeriod]) throws -> [Value] {
        let starts: [String: Int] = quiet.reduce(into: [:]) {
            $0["\($1.key.server)/\($1.key.name)"] = Int($1.value.start.timeIntervalSince1970)
        }
        let json = String(decoding: try JSONEncoder().encode(starts), as: UTF8.self)
        return [.integer(Message.urgentPriority), .text(json)]
    }

    /// Mark every message as read, except the ones that quiet hours hide.
    ///
    /// - Returns: The messages that were unread
    func markAllRead(during quiet: [TopicID: QuietPeriod] = [:]) throws -> [Message] {
        let decoder = JSONDecoder()
        return try run(
            "UPDATE messages SET read = 1 WHERE read = 0 AND \(Self.isVisible) RETURNING body",
            values(for: quiet)
        ) {
            try decoder.decode(Message.self, from: $0.data(0))
        }
    }

    /// Condition for a message and its other updates, with ``values(for:from:)``. They have the
    /// same topic and sequence.
    ///
    /// As in `isVisible`, `CASE` keeps SQLite away from the empty body of deleted messages.
    private static let isUpdate = """
        CASE WHEN body != '' THEN server = ? AND json_extract(body, '$.topic') = ?
            AND ifnull(json_extract(body, '$.sequence_id'), id) = ?
        END
        """

    private func values(for message: Message, from server: Server.ID) -> [Value] {
        [.text(server), .text(message.topic), .text(message.sequence)]
    }

    /// Delete a message and its other updates.
    ///
    /// Their content is erased, but empty rows stay until ``prune(before:)`` removes them. The rows
    /// stop the server from delivering the messages again, and keep ``latestID(from:)`` right.
    func delete(_ deletion: Deletion) throws {
        try run(
            "UPDATE messages SET read = 1, body = '' WHERE \(Self.isUpdate)",
            values(for: deletion))
    }

    /// Delete a message whose notification is here, but which may not have arrived yet.
    ///
    /// The app only gets messages while it is open, which can be much later. This is not remembered
    /// like a discarded message, because after it, ``latestID(from:)`` would skip older ones.
    ///
    /// - Parameters:
    ///   - deletion: What to delete
    ///   - time: Publication time of the message. Later updates of it are not deleted when they
    ///     arrive
    func deleteEarly(_ deletion: Deletion, until time: Int) throws {
        try delete(deletion)
        // Apple can deliver the notification of an older update after the one of a newer one.
        try run(
            """
            INSERT INTO deleted_early (time, server, topic, sequence) VALUES (?, ?, ?, ?)
            ON CONFLICT DO UPDATE SET time = max(time, excluded.time)
            """, [.integer(time)] + values(for: deletion))
    }

    /// The notifications of the messages from ``deleteEarly(_:until:)``.
    func deletedEarly() throws -> [Removal] {
        try run("SELECT server, topic, sequence, time FROM deleted_early") {
            Removal(
                Deletion(server: $0.text(0), topic: $0.text(1), sequence: $0.text(2)),
                until: $0.integer(3))
        }
    }

    /// Remember that a server has to be told about a deletion, until ``forget(_:)``.
    func remember(_ deletion: Deletion, at time: Int) throws {
        try run(
            """
            INSERT OR REPLACE INTO deletions (saved, server, topic, sequence) VALUES (?, ?, ?, ?)
            """, [.integer(time)] + values(for: deletion))
    }

    /// Forget a deletion, because its server knows about it, or does not have to anymore.
    func forget(_ deletion: Deletion) throws {
        try run(
            "DELETE FROM deletions WHERE server = ? AND topic = ? AND sequence = ?",
            values(for: deletion))
    }

    /// Remember that a deletion could not be sent at once.
    func markFailed(_ deletion: Deletion) throws {
        try run(
            "UPDATE deletions SET failed = 1 WHERE server = ? AND topic = ? AND sequence = ?",
            values(for: deletion))
    }

    private func values(for deletion: Deletion) -> [Value] {
        [.text(deletion.server), .text(deletion.topic), .text(deletion.sequence)]
    }

    /// Load the deletions that servers do not know about yet, oldest first.
    ///
    /// - Parameter hasFailed: Whether to leave out the ones that were not tried yet
    func deletions(hasFailed: Bool = false) throws -> [Deletion] {
        try run(
            "SELECT server, topic, sequence FROM deletions WHERE failed >= ? ORDER BY rowid",
            [.integer(hasFailed ? 1 : 0)]
        ) { Deletion(server: $0.text(0), topic: $0.text(1), sequence: $0.text(2)) }
    }

    /// Do what the server says about a message, unless that is already done.
    ///
    /// After a reconnection, the server can repeat itself. By then, there may be a new message with
    /// the same sequence, which has to stay as it is. So the event is remembered like a discarded
    /// message.
    ///
    /// - Returns: Whether it was new
    private func once(
        _ event: Message, from server: Server.ID, _ change: () throws -> Void
    ) throws -> Bool {
        let done = try run("SELECT id FROM messages WHERE id = ?", [.text(event.id)]) {
            $0.text(0)
        }
        guard done.isEmpty else { return false }
        try change()
        return try add(event, from: server, body: "")
    }

    /// Delete a message, and its other updates, because the server says so.
    ///
    /// - Returns: Whether that was new
    func apply(deletion: Message, from server: Server.ID) throws -> Bool {
        try once(deletion, from: server) {
            let deletion = Deletion(deletion, from: server)
            try delete(deletion)
            // It may be the one from here, if the reply to it got lost.
            try forget(deletion)
        }
    }

    /// Mark a message, and its other updates, as read because the server says so.
    ///
    /// - Returns: Whether that was new
    func apply(reading: Message, from server: Server.ID) throws -> Bool {
        try once(reading, from: server) {
            let message = values(for: reading, from: server)
            try run("UPDATE messages SET read = 1 WHERE \(Self.isUpdate)", message)
            // Events arrive in order, and only the last update can be answered.
            let last = try run(
                """
                SELECT id FROM messages WHERE \(Self.isUpdate) ORDER BY sequence DESC LIMIT 1
                """, message
            ) { $0.text(0) }
            if let answer = reading.answer, let id = last.first {
                try save(answer, to: id)
            }
        }
    }

    /// Mark a message and its older updates as read, and keep the answer to its question.
    ///
    /// This is for the reply to an answer from here, which can be faster or slower than the
    /// connection. So the message may not be here yet, or there is already a newer update, which
    /// stays unread. And the event is not remembered, because after it, ``latestID(from:)`` would
    /// skip what the connection has not delivered yet.
    ///
    /// - Parameters:
    ///   - id: Identifier of the message that was answered
    ///   - event: What the server told everyone about it
    ///   - server: The server
    func apply(answerTo id: String, _ event: Message, from server: Server.ID) throws {
        try run(
            """
            UPDATE messages SET read = 1 WHERE \(Self.isUpdate)
            AND sequence <= ifnull((SELECT sequence FROM messages WHERE id = ?), sequence)
            """, values(for: event, from: server) + [.text(id)])
        if let answer = event.answer {
            try save(answer, to: id)
        }
    }

    /// Add an answer to a message, if it has a question without one.
    private func save(_ answer: Answer, to id: String) throws {
        func has(_ action: String) -> String {
            """
            EXISTS (SELECT 1 FROM json_each(body, '$.actions')
                WHERE json_extract(value, '$.action') = '\(action)')
            """
        }
        let action = String(
            decoding: try JSONEncoder().encode(Action.answer(answer)), as: UTF8.self)
        try run(
            """
            UPDATE messages SET body = json_insert(body, '$.actions[#]', json(?)) WHERE id = ?
            AND CASE WHEN body != '' THEN \(has("question")) AND NOT \(has("answer")) END
            """, [.text(action), .text(id)])
    }

    /// Count the unread messages, except the ones that quiet hours hide.
    func unread(during quiet: [TopicID: QuietPeriod] = [:]) throws -> Unread {
        let summary = try run(
            """
            SELECT COUNT(*), COALESCE(MAX(priority), 0) FROM messages
            WHERE read = 0 AND \(Self.isVisible)
            """, values(for: quiet)
        ) {
            Unread(count: $0.integer(0), isUrgent: $0.integer(1) >= Message.urgentPriority)
        }
        return summary.first ?? Unread()
    }

    /// Load all unread messages.
    func unreadMessages() throws -> [Message] {
        let decoder = JSONDecoder()
        return try run("SELECT body FROM messages WHERE read = 0") {
            try decoder.decode(Message.self, from: $0.data(0))
        }
    }

    /// Find out which messages have not arrived yet, and were not read early either.
    func missing(from ids: some Collection<String>) throws -> Set<String> {
        let json = String(decoding: try JSONEncoder().encode(Array(ids)), as: UTF8.self)
        let missing = try run(
            """
            SELECT value FROM json_each(?) WHERE value NOT IN (SELECT id FROM messages)
            AND value NOT IN (SELECT id FROM read_early)
            """, [.text(json)]
        ) { $0.text(0) }
        return Set(missing)
    }

    /// Find the messages from after a time that were read or deleted, also before they arrived.
    func done(since time: Int) throws -> Set<String> {
        let done = try run(
            """
            SELECT id FROM messages WHERE read = 1 AND time >= ?1
            UNION SELECT id FROM read_early WHERE saved >= ?1
            """, [.integer(time)]
        ) { $0.text(0) }
        return Set(done)
    }

    /// Load the newest messages, newest first, except the ones that quiet hours hide.
    func recent(limit: Int, during quiet: [TopicID: QuietPeriod] = [:]) throws -> [StoredMessage] {
        let decoder = JSONDecoder()
        return try run(
            """
            SELECT body, server, read FROM messages WHERE body != '' AND \(Self.isVisible)
            ORDER BY time DESC, sequence DESC LIMIT ?
            """, values(for: quiet) + [.integer(limit)]
        ) {
            StoredMessage(
                message: try decoder.decode(Message.self, from: $0.data(0)),
                server: $0.text(1), isRead: $0.integer(2) != 0)
        }
    }

    /// Identifier of the last message received from a server, used to resume the stream.
    func latestID(from server: Server.ID) throws -> String? {
        try run(
            "SELECT id FROM messages WHERE server = ? ORDER BY sequence DESC LIMIT 1",
            [.text(server)]
        ) { $0.text(0) }.first
    }

    /// Delete everything from before a time, in seconds since 1970.
    func prune(before cutoff: Int) throws {
        try run("DELETE FROM messages WHERE time < ?", [.integer(cutoff)])
        try run("DELETE FROM read_early WHERE saved < ?", [.integer(cutoff)])
        try run("DELETE FROM deletions WHERE saved < ?", [.integer(cutoff)])
        try run("DELETE FROM deleted_early WHERE time < ?", [.integer(cutoff)])
        try run("DELETE FROM images WHERE saved < ?", [.integer(cutoff)])
    }

    /// Keep the list of the pictures of topics, as the server sent it.
    ///
    /// - Parameters:
    ///   - icons: The list, or `nil` if the server has no pictures of topics
    ///   - address: Address of the server. With another address, it may be another server, whose
    ///     topics have other pictures
    func saveTopicIcons(_ icons: [TopicIcon]?, from address: String) throws {
        guard let icons else {
            return try run("DELETE FROM topic_icons WHERE address = ?", [.text(address)])
        }
        let json = String(decoding: try JSONEncoder().encode(icons), as: UTF8.self)
        try run(
            "INSERT OR REPLACE INTO topic_icons (address, icons) VALUES (?, ?)",
            [.text(address), .text(json)])
    }

    /// Load the lists of the pictures of topics, by the address of their server.
    func topicIcons() throws -> [String: [TopicIcon]] {
        let decoder = JSONDecoder()
        let lists = try run("SELECT address, icons FROM topic_icons") {
            ($0.text(0), try decoder.decode([TopicIcon].self, from: $0.data(1)))
        }
        return Dictionary(uniqueKeysWithValues: lists)
    }

    /// Look up the downloaded file of a cached image.
    func image(_ url: URL) throws -> Data? {
        try run("SELECT data FROM images WHERE url = ?", [.text(url.absoluteString)]) {
            $0.data(0)
        }.first
    }

    /// Cache the downloaded file of an image. The time decides when it expires.
    func saveImage(_ url: URL, _ data: Data, at time: Int) throws {
        try run(
            "INSERT OR REPLACE INTO images (url, saved, data) VALUES (?, ?, ?)",
            [.text(url.absoluteString), .integer(time), .blob(data)])
    }
}
