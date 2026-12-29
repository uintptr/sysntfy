import Foundation
import SQLite3

/// A message together with its read state.
public struct StoredMessage: Equatable, Sendable, Identifiable {
    /// The message as received.
    public let message: Message
    /// Whether the user has read it.
    public let isRead: Bool

    public var id: String { message.id }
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

/// Local message history and image cache, kept in SQLite. The Rust app uses the same format.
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
            body     TEXT    NOT NULL
        );
        CREATE INDEX IF NOT EXISTS messages_by_time ON messages (time);
        CREATE INDEX IF NOT EXISTS unread_messages ON messages (priority) WHERE read = 0;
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

    /// Add a message as unread. A message that is already stored is left untouched.
    func insert(_ message: Message) throws {
        let body = String(decoding: try JSONEncoder().encode(message), as: UTF8.self)
        try run(
            "INSERT OR IGNORE INTO messages (id, time, priority, body) VALUES (?, ?, ?, ?)",
            [.text(message.id), .integer(message.time), .integer(message.priority), .text(body)])
    }

    /// Remember a message without keeping it, as if it had been stored and deleted.
    ///
    /// This way, a message from an ignored topic does not arrive again once the topic is enabled.
    func discard(_ message: Message) throws {
        try run(
            "INSERT OR IGNORE INTO messages (id, time, priority, read, body) VALUES (?, ?, ?, 1, '')",
            [.text(message.id), .integer(message.time), .integer(message.priority)])
    }

    /// Mark one message as read.
    func markRead(id: String) throws {
        try run("UPDATE messages SET read = 1 WHERE id = ?", [.text(id)])
    }

    /// Condition for the messages that quiet hours do not hide, with ``values(for:)``.
    ///
    /// `CASE` makes sure that SQLite does not look for the topic in the empty body of a deleted
    /// message, which would be an error.
    private static let isVisible = """
        CASE WHEN priority < ? AND body != '' THEN NOT EXISTS (
            SELECT 1 FROM json_each(?) WHERE key = json_extract(body, '$.topic') AND value <= time
        ) ELSE 1 END
        """

    private func values(for quiet: [String: QuietPeriod]) throws -> [Value] {
        let starts = quiet.mapValues { Int($0.start.timeIntervalSince1970) }
        let json = String(decoding: try JSONEncoder().encode(starts), as: UTF8.self)
        return [.integer(Message.urgentPriority), .text(json)]
    }

    /// Mark every message as read, except the ones that quiet hours hide.
    func markAllRead(during quiet: [String: QuietPeriod] = [:]) throws {
        try run(
            "UPDATE messages SET read = 1 WHERE read = 0 AND \(Self.isVisible)", values(for: quiet))
    }

    /// Delete a message and its other updates, which have the same topic and sequence.
    ///
    /// Their content is erased, but empty rows stay until ``prune(before:)`` removes them. The rows
    /// stop the server from delivering the messages again, and keep ``latestID()`` right.
    func delete(_ message: Message) throws {
        // As in `isVisible`, `CASE` keeps SQLite away from the empty body of deleted messages.
        try run(
            """
            UPDATE messages SET read = 1, body = '' WHERE CASE WHEN body != '' THEN
                json_extract(body, '$.topic') = ?
                AND ifnull(json_extract(body, '$.sequence_id'), id) = ?
            END
            """, [.text(message.topic), .text(message.sequence)])
    }

    /// Delete a message because the server says so.
    ///
    /// After a reconnection, the server can repeat a deletion that is already done. By then, there
    /// may be a new message with the same sequence, which has to stay. So the deletion is
    /// remembered like a discarded message, and only done once.
    func apply(deletion: Message) throws {
        let done = try run("SELECT id FROM messages WHERE id = ?", [.text(deletion.id)]) {
            $0.text(0)
        }
        guard done.isEmpty else { return }
        try delete(deletion)
        try discard(deletion)
    }

    /// Count the unread messages, except the ones that quiet hours hide.
    func unread(during quiet: [String: QuietPeriod] = [:]) throws -> Unread {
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

    /// Load the newest messages, newest first, except the ones that quiet hours hide.
    func recent(limit: Int, during quiet: [String: QuietPeriod] = [:]) throws -> [StoredMessage] {
        let decoder = JSONDecoder()
        return try run(
            """
            SELECT body, read FROM messages WHERE body != '' AND \(Self.isVisible)
            ORDER BY time DESC, sequence DESC LIMIT ?
            """, values(for: quiet) + [.integer(limit)]
        ) {
            StoredMessage(
                message: try decoder.decode(Message.self, from: $0.data(0)),
                isRead: $0.integer(1) != 0)
        }
    }

    /// Identifier of the last message received, used to resume the stream.
    func latestID() throws -> String? {
        try run("SELECT id FROM messages ORDER BY sequence DESC LIMIT 1") { $0.text(0) }.first
    }

    /// Delete messages and cached images from before a time, in seconds since 1970.
    func prune(before cutoff: Int) throws {
        try run("DELETE FROM messages WHERE time < ?", [.integer(cutoff)])
        try run("DELETE FROM images WHERE saved < ?", [.integer(cutoff)])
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
