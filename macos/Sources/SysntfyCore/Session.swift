import Foundation
import OSLog
import Observation

/// State of the connection to the server.
public enum ConnectionStatus: Equatable, Sendable {
    /// Nothing to connect to yet.
    case noTopics
    /// The first connection attempt is in progress.
    case connecting
    /// Messages are being received.
    case online
    /// The connection failed, with the reason.
    case offline(String)
}

/// Progress of the request behind an answer button.
public enum AnswerStatus: Equatable, Sendable {
    /// The request is on its way.
    case sending
    /// The server accepted the request.
    case sent
    /// The request failed, with the reason.
    case failed(String)
}

/// Receives, stores, and answers messages. This is all that the user interface talks to.
///
/// `@MainActor` means that it is only used on the main thread, like the user interface. Slow work
/// happens elsewhere, while the main thread does other things. `@Observable` makes SwiftUI redraw
/// whatever shows a property that has changed.
@MainActor
@Observable
public final class Session {
    /// Messages older than this are deleted from the history.
    public nonisolated static let historyDays = 30
    /// Messages loaded at first, and added by each ``loadOlder()``.
    static let pageLength = 100

    /// The settings in use.
    public private(set) var configuration: Configuration
    /// State of the connection to the server.
    public private(set) var status = ConnectionStatus.noTopics
    /// Summary of the unread messages, including ones that are not loaded.
    public private(set) var unread = Unread()
    /// The loaded messages, newest first.
    public private(set) var messages: [StoredMessage] = []
    /// The quiet hours in progress, by topic. The messages that they hide are not in ``unread`` or
    /// ``messages``.
    public private(set) var quietPeriods: [String: QuietPeriod] = [:]
    /// Why the last deletion did not reach the server, if it failed.
    public private(set) var failedDeletion: String?
    /// Icons and pictures of messages.
    public let images: ImageLoader

    private struct Answer: Hashable {
        let message: String
        let index: Int
    }

    private var answers: [Answer: AnswerStatus] = [:]
    /// How many messages to load: none while the history is not on screen.
    private var limit = 0
    private let directory: URL
    private let store: Store
    private let now: () -> Date
    private var stream: Task<Void, Never>?
    private static let logger = Logger(subsystem: "sysntfy", category: "session")

    /// Load the settings and the history, and connect to the server.
    ///
    /// - Parameters:
    ///   - directory: Where the files are. It is created if needed, and other users of this
    ///     computer cannot read it
    ///   - now: The clock, which tests replace
    public init(directory: URL, now: @escaping () -> Date = { .now }) throws {
        try FileManager.default.createDirectory(
            at: directory, withIntermediateDirectories: true,
            attributes: [.posixPermissions: 0o700])
        let database = directory.appending(path: "history.db").path(percentEncoded: false)
        self.directory = directory
        self.now = now
        configuration = try Configuration.load(from: directory)
        store = try Store(path: database)
        images = try ImageLoader(database: database)
        connect()
        refresh()
    }

    /// Replace the connection.
    private func connect() {
        stream?.cancel()
        stream = nil
        guard !configuration.topics.isEmpty else {
            status = .noTopics
            return
        }
        status = .connecting
        let events = MessageStream(configuration).events(after: attempt { try store.latestID() })
        // `weak` lets the session be freed while this task is waiting for an event.
        stream = Task { [weak self] in
            for await event in events {
                // An event can still arrive after the connection was replaced.
                guard let self, !Task.isCancelled else { return }
                receive(event)
            }
        }
    }

    /// Log a failure that the user can do nothing about.
    private func attempt<Result>(_ operation: () throws -> Result?) -> Result? {
        do {
            return try operation()
        } catch {
            Self.logger.error("\(error.localizedDescription)")
            return nil
        }
    }

    /// Drop expired messages, then bring the unread count and the loaded messages up to date.
    ///
    /// The connection reports something every minute or two, even if it is only a failure. So
    /// hidden messages show up soon after the quiet hours, without a timer.
    private func refresh() {
        let now = now()
        let cutoff = Int(now.timeIntervalSince1970) - Self.historyDays * 86_400
        attempt { try store.prune(before: cutoff) }
        quietPeriods = configuration.quietPeriods(at: now)
        unread = attempt { try store.unread(during: quietPeriods) } ?? unread
        messages = attempt { try store.recent(limit: limit, during: quietPeriods) } ?? messages
    }

    /// Process something that the connection reported.
    func receive(_ event: StreamEvent) {
        switch event {
        case .online: status = .online
        case .offline(let reason): status = .offline(reason)
        case .message(let message):
            attempt {
                if configuration.ignores(message.topic) {
                    try store.discard(message)
                } else {
                    try store.insert(message)
                }
            }
        case .deletion(let deletion): attempt { try store.apply(deletion: deletion) }
        }
        refresh()
    }

    private func loaded(_ id: String) -> Message? {
        messages.first { $0.id == id }?.message
    }

    /// Save new settings, and use them. If they cannot be saved, the old ones stay in use.
    public func save(_ configuration: Configuration) throws {
        try configuration.save(to: directory)
        let isSameStream = MessageStream(configuration) == MessageStream(self.configuration)
        self.configuration = configuration
        if !isSameStream {
            connect()
        }
        refresh()
    }

    /// Whether ``loadOlder()`` may find more messages.
    public var hasOlder: Bool {
        messages.count >= limit
    }

    /// Load the newest messages, and keep them up to date until ``unloadHistory()``.
    public func loadHistory() {
        limit = Self.pageLength
        refresh()
    }

    /// Load more messages.
    public func loadOlder() {
        limit += Self.pageLength
        refresh()
    }

    /// Free the loaded messages, and forget the failed deletion that the user has now seen.
    public func unloadHistory() {
        limit = 0
        messages = []
        failedDeletion = nil
        Task { await images.clear() }
    }

    /// Mark one message as read.
    public func markRead(_ id: String) {
        attempt { try store.markRead(id: id) }
        refresh()
    }

    /// Mark every message as read, except hidden ones, which the user has not seen yet.
    public func markAllRead() {
        attempt { try store.markAllRead(during: quietPeriods) }
        refresh()
    }

    /// Delete a loaded message here at once, and on the user's other devices in the background.
    ///
    /// This includes the other updates of the message, because the server deletes them together.
    public func delete(_ id: String) {
        guard let message = loaded(id) else { return }
        failedDeletion = nil
        if let request = URLRequest(deleting: message, using: configuration) {
            Task {
                do {
                    try await request.send()
                } catch {
                    failedDeletion = error.localizedDescription
                }
            }
        }
        attempt { try store.delete(message) }
        refresh()
    }

    /// Send the request behind a ``MessageButton/send(label:index:)`` in the background.
    ///
    /// The message then counts as read.
    ///
    /// - Parameters:
    ///   - id: Identifier of a loaded message
    ///   - index: Position given by the button
    public func answer(_ id: String, index: Int) {
        if let request = loaded(id)?.request(at: index).flatMap({ URLRequest($0) }) {
            let answer = Answer(message: id, index: index)
            answers[answer] = .sending
            Task {
                do {
                    try await request.send()
                    answers[answer] = .sent
                } catch {
                    answers[answer] = .failed(error.localizedDescription)
                }
            }
        }
        markRead(id)
    }

    /// Progress of ``answer(_:index:)``, or `nil` if that button was not used.
    public func answerStatus(_ id: String, index: Int) -> AnswerStatus? {
        answers[Answer(message: id, index: index)]
    }
}
