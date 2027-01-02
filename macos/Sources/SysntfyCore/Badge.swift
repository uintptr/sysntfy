import Foundation

/// The number on the icon of the iPhone app: how many messages are unread.
///
/// It also has to be right while the app is not running. So the app leaves a list of the unread
/// messages in the folder that it shares with its extension, which adds the ones that arrive later.
public struct Badge: Sendable {
    struct List: Codable {
        struct Entry: Codable {
            let notificationID: String
            /// Publication time of the message, in seconds since 1970.
            let time: Int
            /// When this phone got to know about it.
            let added: Date
            /// Hash of its topic, if only the notification is here. It tells which server the
            /// message will come from.
            var topic: String?
        }

        /// The unread messages, by identifier.
        var unread: [String: Entry] = [:]
        /// Notifications that the server took away, and when their messages were deleted. The app
        /// only finds out about that from its own connection, which can be much later. Also the ones
        /// whose message the user deleted in them, with its publication time.
        var removed: [String: Int] = [:]
        /// Messages that were lately read or deleted in the app. Their notifications can still
        /// arrive. It is `nil` in a file from before there was this.
        var done: Set<String>?

        /// Remember what was removed, and do not count it anymore.
        mutating func remove(_ removals: [Removal]) {
            for removal in removals {
                let id = removal.notificationID
                removed[id] = max(removal.time, removed[id] ?? 0)
            }
            unread = unread.filter { !isRemoved($0.value) }
        }

        func isRemoved(_ entry: Entry) -> Bool {
            removed[entry.notificationID].map { entry.time <= $0 } ?? false
        }

        func isDone(_ id: String, _ entry: Entry) -> Bool {
            done?.contains(id) == true || isRemoved(entry)
        }
    }

    private let file: URL

    /// - Parameter directory: The shared folder
    public init(directory: URL) {
        file = directory.appending(path: "unread.json")
    }

    /// Count what a notification says: a new message, deleted ones, or both.
    ///
    /// - Parameters:
    ///   - payload: What the server added to the notification
    ///   - notificationID: Identifier of the notification, if it is about a message for the app
    /// - Returns: The new number, or `nil` if the list cannot be used
    public func receive(_ payload: PushPayload, notificationID: String? = nil) -> Int? {
        update { list in
            list.remove(payload.removals)
            if let (id, entry) = Self.entry(payload, notificationID), !list.isDone(id, entry) {
                list.unread[id] = entry
            }
            return list.unread.count
        }
    }

    private static func entry(_ payload: PushPayload, _ notificationID: String?)
        -> (String, List.Entry)?
    {
        guard let notificationID, let id = payload.messageID else { return nil }
        let entry = List.Entry(
            notificationID: notificationID, time: payload.time, added: .now,
            topic: payload.topicHash)
        return (id, entry)
    }

    /// Whether the message of a notification was read or deleted before the notification arrived.
    ///
    /// - Parameters:
    ///   - payload: What the server added to the notification
    ///   - notificationID: Identifier of the notification, if it is about a message for the app
    public func isDone(_ payload: PushPayload, notificationID: String?) -> Bool {
        guard let (id, entry) = Self.entry(payload, notificationID) else { return false }
        return update { $0.isDone(id, entry) } ?? false
    }

    /// Count the unread messages of the app.
    ///
    /// - Returns: The new number, or `nil` if the list cannot be used
    @MainActor
    public func receive(from session: Session) -> Int? {
        update {
            session.update(&$0)
            return $0.unread.count
        }
    }

    /// - Returns: What `change` returns, or `nil` if the list cannot be used
    private func update<Result>(_ change: (inout List) -> Result) -> Result? {
        let descriptor = open(file.path(percentEncoded: false), O_RDWR | O_CREAT, 0o600)
        guard descriptor >= 0 else { return nil }
        let handle = FileHandle(fileDescriptor: descriptor)
        // This also ends the lock.
        defer { try? handle.close() }
        // The app and its extension can get here at the same moment. The second one waits.
        guard flock(descriptor, LOCK_EX) == 0 else { return nil }
        do {
            let data = try handle.readToEnd() ?? Data()
            var list = (try? JSONDecoder().decode(List.self, from: data)) ?? List()
            let result = change(&list)
            try handle.truncate(atOffset: 0)
            try handle.write(contentsOf: JSONEncoder().encode(list))
            return result
        } catch {
            return nil
        }
    }
}
