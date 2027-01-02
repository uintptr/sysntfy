import Foundation
import OSLog
import Observation

/// State of the connection to a server, or to all of them.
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

/// Progress of an answer, or of the request behind a button.
public enum AnswerStatus: Equatable, Sendable {
    /// It is on its way.
    case sending
    /// The server accepted it.
    case sent
    /// It failed, with the reason.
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
    /// What to tell the user while ``hasWaitingDeletions``.
    public nonisolated static let waitingDeletionsText =
        "Not deleted on your other devices yet. This is done once the server can be reached."
    /// Messages loaded at first, and added by each ``loadOlder()``.
    static let pageLength = 100

    /// The settings in use.
    public private(set) var configuration: Configuration
    /// State of the connection to each server that has topics, by its identifier.
    public private(set) var statuses: [Server.ID: ConnectionStatus] = [:]
    /// Summary of the unread messages, including ones that are not loaded.
    public private(set) var unread = Unread()
    /// The loaded messages, newest first.
    public private(set) var messages: [StoredMessage] = []
    /// The quiet hours in progress, by topic. The messages that they hide are not in ``unread`` or
    /// ``messages``.
    public private(set) var quietPeriods: [TopicID: QuietPeriod] = [:]
    /// Why a server refused the last deletion, if it did.
    public private(set) var failedDeletion: String?
    /// Whether a deletion could not be sent yet, because its server cannot be reached. It is sent
    /// later, even if the app was closed in between.
    public private(set) var hasWaitingDeletions = false
    /// Addresses of the pictures of topics, by the address of the server and the name of the topic.
    /// Only our own server has them, so others are not in here. See ``updateTopicIcons()``.
    public private(set) var topicIcons: [String: [String: URL]] = [:]
    /// Icons and pictures of messages and topics.
    public let images: ImageLoader
    /// Called when messages were deleted or read. The iPhone app then takes their notifications off
    /// the screen.
    @ObservationIgnored public var onRemoval: @MainActor ([Removal]) async -> Void = { _ in }

    /// An action of a message. The question has no index, since there is only one.
    private struct ActionID: Hashable {
        let message: String
        let index: Int?
    }

    private var answers: [ActionID: AnswerStatus] = [:]
    /// The deletions that are on their way right now, and whether the user deleted a newer update of
    /// the message since. That one may have come to the server after the deletion.
    private var sending: [Deletion: Bool] = [:]
    /// How long to wait before each new attempt to send a deletion, for example while the phone
    /// changes from Wi-Fi to the mobile network. After the last one, it waits for the connection.
    var deletionRetries: [Duration] = [.seconds(2), .seconds(4), .seconds(8), .seconds(16)]
    /// How many seconds after the user deleted a message these attempts can start. The device may
    /// sleep during a pause, and then does not have the newer updates from that time yet.
    private static let retryTime = 60
    /// Everything that a server sent before this time has arrived.
    private var lastCaughtUp: [Server.ID: Date] = [:]
    /// When the user last changed the picture of a topic, by the address of the server.
    private var lastIconChange: [String: ContinuousClock.Instant] = [:]
    /// How many messages to load: none while the history is not on screen.
    private var limit = 0
    private let directory: URL
    private let store: Store
    private let now: () -> Date
    /// The open connections, by server.
    private var connections: [Server.ID: (stream: MessageStream, task: Task<Void, Never>)] = [:]
    /// The last ``perform(_:)``, which is done when all of them are.
    private var work: Task<Void, Never>?
    private var isPaused: Bool
    private let hidesQuietMessages: Bool
    private static let logger = Logger(subsystem: "sysntfy", category: "session")

    /// Load the settings and the history, and connect to the servers.
    ///
    /// - Parameters:
    ///   - directory: Where the files are. It is created if needed, and other users of this
    ///     computer cannot read it
    ///   - history: Where the history is, if that is another directory. On the iPhone, the one with
    ///     the settings is shared, and iOS ends an app that has a database open there
    ///   - isPaused: Whether to wait for ``resume()`` before connecting
    ///   - hidesQuietMessages: Whether quiet hours hide new messages. On the iPhone, they only
    ///     silence the notifications
    ///   - now: The clock, which tests replace
    public init(
        directory: URL, history: URL? = nil, isPaused: Bool = false,
        hidesQuietMessages: Bool = true, now: @escaping () -> Date = { .now }
    ) throws {
        for directory in [directory, history ?? directory] {
            try FileManager.default.createDirectory(
                at: directory, withIntermediateDirectories: true,
                attributes: [.posixPermissions: 0o700])
        }
        let database = (history ?? directory).appending(path: "history.db")
            .path(percentEncoded: false)
        self.directory = directory
        self.isPaused = isPaused
        self.hidesQuietMessages = hidesQuietMessages
        self.now = now
        configuration = try Configuration.load(from: directory)
        store = try Store(path: database)
        images = try ImageLoader(database: database)
        connect()
        refresh()
    }

    /// The worst of ``statuses``. If it is a failure, and there are several servers, the reason
    /// starts with the name of the server.
    public var status: ConnectionStatus {
        let all = configuration.servers.compactMap { server in
            statuses[server.id].map { (server.name, $0) }
        }
        for case (let name, .offline(let reason)) in all {
            return .offline(all.count > 1 ? "\(name): \(reason)" : reason)
        }
        guard !all.isEmpty else { return .noTopics }
        return all.contains { $0.1 == .connecting } ? .connecting : .online
    }

    /// Open and close connections, so that they match the settings. The others stay as they are.
    private func connect() {
        let wanted: [Server.ID: MessageStream] = configuration.servers.reduce(into: [:]) {
            $0[$1.id] = $1.topics.isEmpty ? nil : MessageStream($1)
        }
        for (id, connection) in connections where isPaused || connection.stream != wanted[id] {
            connection.task.cancel()
            connections[id] = nil
        }
        statuses = statuses.filter { connections[$0.key] != nil }
        for (id, stream) in wanted where connections[id] == nil {
            statuses[id] = .connecting
            if !isPaused {
                connections[id] = (stream, listen(to: stream, of: id))
            }
        }
    }

    private func listen(to stream: MessageStream, of server: Server.ID) -> Task<Void, Never> {
        let events = stream.events(after: attempt { try store.latestID(from: server) })
        // `weak` lets the session be freed while this task is waiting for an event.
        return Task { [weak self] in
            for await event in events {
                // An event can still arrive after the connection was replaced.
                guard let self, !Task.isCancelled else { return }
                receive(event, from: server)
            }
        }
    }

    /// Close the connections until ``resume()``, because iOS stops apps that are not on the screen.
    ///
    /// This also forgets the failures that the user has now seen, so that images are tried again.
    ///
    /// - Parameter wasOnScreen: Whether the user could see them
    public func pause(wasOnScreen: Bool = true) {
        isPaused = true
        connect()
        if wasOnScreen {
            forgetFailures()
        }
    }

    private func forgetFailures() {
        failedDeletion = nil
        Task { await images.clear() }
    }

    /// Connect again after ``pause()``, at once. This gets everything that was missed.
    public func resume() {
        guard isPaused else { return }
        isPaused = false
        connect()
        refresh()
    }

    /// Start something that ``finish()`` waits for.
    private func perform(_ operation: @escaping @MainActor () async -> Void) {
        // All of them run at the same time. Each one only waits at its end for the one before.
        work = Task { [work] in
            await operation()
            await work?.value
        }
    }

    /// Wait until everything that the user did is sent, or has failed.
    public func finish() async {
        // Something that the user did can start more, such as taking a notification away.
        var last: Task<Void, Never>?
        repeat {
            last = work
            await last?.value
        } while work != last
    }

    private func remove(_ removals: [Removal]) {
        guard !removals.isEmpty else { return }
        perform { [onRemoval] in await onRemoval(removals) }
    }

    /// The time in seconds since 1970, as in messages.
    private var time: Int {
        Int(now().timeIntervalSince1970)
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
    /// Each connection reports something every minute or two, even if it is only a failure. So
    /// hidden messages show up soon after the quiet hours, without a timer.
    private func refresh() {
        attempt { try store.prune(before: time - Self.historyDays * 86_400) }
        quietPeriods = hidesQuietMessages ? configuration.quietPeriods(at: now()) : [:]
        unread = attempt { try store.unread(during: quietPeriods) } ?? unread
        messages = attempt { try store.recent(limit: limit, during: quietPeriods) } ?? messages
        // Without topics, there is no connection that says when the server can be reached.
        hasWaitingDeletions = (attempt { try store.deletions(hasFailed: true) } ?? [])
            .contains { configuration.server($0.server)?.topics.isEmpty == false }
    }

    /// Process something that the connection to a server reported.
    func receive(_ event: StreamEvent, from server: Server.ID) {
        switch event {
        case .online: statuses[server] = .online
        case .caughtUp:
            statuses[server] = .online
            lastCaughtUp[server] = now()
            sendDeletions(to: server)
        case .offline(let reason): statuses[server] = .offline(reason)
        case .message(let message):
            attempt {
                if configuration.server(server)?.ignores(message.topic) == true {
                    try store.discard(message, from: server)
                } else {
                    try store.insert(message, from: server)
                }
            }
        case .deletion(let deletion):
            if attempt({ try store.apply(deletion: deletion, from: server) }) == true {
                remove([Removal(deletion)])
            }
        case .reading(let reading):
            if attempt({ try store.apply(reading: reading, from: server) }) == true {
                remove([Removal(reading)])
            }
        }
        refresh()
    }

    private func loaded(_ id: String) -> StoredMessage? {
        messages.first { $0.id == id }
    }

    /// Whether a message has arrived, or was read before that. It may be deleted by now.
    public func hasReceived(_ id: String) -> Bool {
        attempt { try store.missing(from: [id]).isEmpty } ?? false
    }

    /// Save new settings, and use them. If they cannot be saved, the old ones stay in use.
    public func save(_ configuration: Configuration) throws {
        try configuration.save(to: directory)
        self.configuration = configuration
        connect()
        refresh()
    }

    /// The servers whose pictures of topics are of interest. If this changes, for example because
    /// one has another address, ``updateTopicIcons()`` is needed again.
    public var topicIconSources: [Server] {
        configuration.servers.filter { !$0.topics.isEmpty }.map {
            var server = $0
            server.topics = []
            return server
        }
    }

    /// Bring ``topicIcons`` up to date: at once with the ones from the last time, and then with what
    /// each server says. Without an answer, they stay as they are.
    public func updateTopicIcons() async {
        for (address, icons) in attempt({ try store.topicIcons() }) ?? [:] {
            show(icons, from: address)
        }
        // All servers at the same time, so that one that does not answer only delays its own.
        await withTaskGroup(of: Void.self) { group in
            for server in topicIconSources {
                group.addTask { await self.updateTopicIcons(from: server) }
            }
        }
    }

    private func updateTopicIcons(from server: Server) async {
        let start = ContinuousClock.now
        do {
            let icons = try await server.topicIcons()
            // A change that the user made in the meantime may not be in this list.
            if let change = lastIconChange[server.address], start < change { return }
            save(icons, from: server.address)
        } catch {
            Self.logger.info("no list of topic icons: \(error.localizedDescription)")
        }
    }

    private func show(_ icons: [TopicIcon]?, from address: String) {
        let urls = icons.map { icons in
            Dictionary(
                icons.compactMap { icon in webURL(icon.url).map { (icon.topic, $0) } },
                uniquingKeysWith: { first, _ in first })
        }
        // Otherwise, SwiftUI would draw everything again.
        if topicIcons[address] != urls {
            topicIcons[address] = urls
        }
    }

    private func save(_ icons: [TopicIcon]?, from address: String) {
        attempt { try store.saveTopicIcons(icons, from: address) }
        show(icons, from: address)
    }

    /// Set the picture of a topic for everyone who uses its server.
    ///
    /// - Parameters:
    ///   - topic: The topic
    ///   - file: Any picture. The server gets a small square one
    public func setIcon(of topic: TopicID, to file: Data) async throws {
        try await changeIcon(of: topic) { server in
            // Away from the main thread, because a photo can take a moment.
            let picture = try await Task.detached { try topicPicture(from: file) }.value
            return try await server.setIcon(of: topic.name, to: picture)
        }
    }

    /// Delete the picture of a topic for everyone who uses its server.
    public func deleteIcon(of topic: TopicID) async throws {
        try await changeIcon(of: topic) {
            try await $0.deleteIcon(of: topic.name)
            return nil
        }
    }

    /// Change the picture of a topic. ``finish()`` waits for it.
    ///
    /// - Parameter change: Tells the server, and returns the new picture if there is one
    private func changeIcon(
        of topic: TopicID, _ change: @escaping @MainActor (Server) async throws -> TopicIcon?
    ) async throws {
        let request = Task {
            guard let server = configuration.server(topic.server) else { return }
            let icon = try await change(server)
            lastIconChange[server.address] = .now
            let others = try store.topicIcons()[server.address]?.filter { $0.topic != topic.name }
            save((others ?? []) + (icon.map { [$0] } ?? []), from: server.address)
        }
        perform { _ = await request.result }
        try await request.value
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

    /// Free the loaded messages, and forget the refused deletion that the user has now seen.
    public func unloadHistory() {
        limit = 0
        messages = []
        forgetFailures()
    }

    /// Mark one message as read, also if it has not arrived yet.
    public func markRead(_ id: String) {
        attempt { try store.markRead(id: id, at: time) }
        remove(loaded(id).map { [Removal($0.message)] } ?? [])
        refresh()
    }

    /// Mark every message as read, except hidden ones, which the user has not seen yet.
    public func markAllRead() {
        let messages = attempt { try store.markAllRead(during: quietPeriods) } ?? []
        remove(messages.map { Removal($0) })
        refresh()
    }

    /// Bring a list of unread messages up to date.
    ///
    /// If only the notification about a message arrived so far, it stays in the list, unless its
    /// server would have delivered the message by now. And if only the notification says that a
    /// message was deleted, it is not counted, although it is still here. Neither are the older
    /// updates of a message that was deleted in its notification.
    func update(_ list: inout Badge.List) {
        attempt {
            let early = try store.deletedEarly()
            list.remove(early)
            let missing = try store.missing(from: list.unread.keys)
            let late = list.unread.filter { id, entry in
                guard missing.contains(id), let (server, _) = configuration.source(entry.topic)
                else { return false }
                return entry.added > lastCaughtUp[server.id] ?? .distantPast
            }
            let here = try store.unreadMessages().map {
                (
                    $0.id,
                    Badge.List.Entry(
                        notificationID: $0.notificationID, time: $0.time, added: $0.date)
                )
            }
            let deleted = Set(here.map(\.1).filter(list.isRemoved).map(\.notificationID))
                .union(early.map(\.notificationID))
            list.unread = late.merging(here.filter { !list.isRemoved($0.1) }) { _, new in new }
            list.removed = list.removed.filter { deleted.contains($0.key) }
            // The server lets Apple try for 12 hours to deliver a notification.
            list.done = try store.done(since: time - 86_400)
        }
    }

    /// Delete a loaded message here at once, and on the user's other devices in the background.
    ///
    /// This includes the other updates of the message, because the server deletes them together. If
    /// the server cannot be reached, it gets this later. If it is not in the settings anymore, the
    /// message is only deleted here.
    public func delete(_ id: String) {
        guard let stored = loaded(id) else { return }
        let message = stored.message
        let deletion = Deletion(message, from: stored.server)
        deleteHere(deletion)
        startSending(deletion)
        // The clock of the server, which set the time of the message, can be ahead of this one.
        remove([Removal(message, deletedAt: max(time, message.time))])
        refresh()
    }

    /// Delete the message of a notification, as in ``delete(_:)``. It may not have arrived yet.
    ///
    /// iOS has already taken the notification away. If its topic is not in the settings anymore, or
    /// the address of the server has changed since, this only deletes a message that is loaded.
    ///
    /// During a ``pause()``, the server gets this after ``resume()``. There may be a newer update of
    /// the message, whose notification is late. It arrives first then, and ends the deletion.
    ///
    /// - Parameters:
    ///   - payload: What the server added to the notification
    ///   - sequence: The ``Message/sequence`` of the message, which is not in the payload
    public func delete(_ payload: PushPayload, sequence: String) {
        guard let id = payload.messageID else { return }
        guard let (server, topic) = configuration.source(payload.topicHash) else {
            return delete(id)
        }
        let deletion = Deletion(server: server.id, topic: topic.name, sequence: sequence)
        attempt {
            // The number on the icon does not count messages that were read early.
            try store.markRead(id: id, at: time)
            try store.deleteEarly(deletion, until: payload.time)
        }
        deleteHere(deletion)
        if isPaused {
            attempt { try store.markFailed(deletion) }
        } else {
            startSending(deletion)
        }
        refresh()
    }

    /// Delete a message and its other updates, and remember that the server has to be told.
    private func deleteHere(_ deletion: Deletion) {
        failedDeletion = nil
        attempt { try store.delete(deletion) }
        guard configuration.server(deletion.server) != nil else { return }
        attempt { try store.remember(deletion, at: time) }
        if sending[deletion] != nil {
            sending[deletion] = true
        }
    }

    /// Tell the server about a deletion in the background, with a few attempts.
    private func startSending(_ deletion: Deletion) {
        let start = time
        perform { [self] in
            for pause in deletionRetries {
                guard await send(deletion) else { return }
                try? await Task.sleep(for: pause)
                // If it is too late, this waits for the connection, which first gets what was
                // missed.
                guard isWaiting(deletion), time - start < Self.retryTime else { return }
            }
            _ = await send(deletion)
        }
    }

    /// Whether a deletion still has to be sent. A newer update of its message ends that.
    private func isWaiting(_ deletion: Deletion) -> Bool {
        attempt { try store.deletions() }?.contains(deletion) ?? false
    }

    /// Tell the server about a deletion, unless that already happens.
    ///
    /// - Returns: Whether to try again, because the server cannot be reached, or may not have deleted
    ///   the last update
    private func send(_ deletion: Deletion) async -> Bool {
        guard let server = configuration.server(deletion.server),
            let request = URLRequest(deletion, to: server), sending[deletion] == nil
        else { return false }
        sending[deletion] = false
        // This runs at the end, whatever that is.
        defer {
            sending[deletion] = nil
            refresh()
        }
        do {
            try await request.send()
            if sending[deletion] == true { return true }
        } catch let error where ServerError.isTemporary(error) {
            attempt { try store.markFailed(deletion) }
            return true
        } catch {
            failedDeletion = error.localizedDescription
        }
        attempt { try store.forget(deletion) }
        return false
    }

    /// Tell a server about all deletions that are still waiting, one after the other.
    ///
    /// This is only right after everything has arrived from the server. Otherwise, it could delete a
    /// newer update of a message, which would have made the app forget the deletion.
    private func sendDeletions(to server: Server.ID) {
        let waiting = (attempt { try store.deletions() } ?? []).filter { $0.server == server }
        guard !waiting.isEmpty else { return }
        perform { [self] in
            for deletion in waiting where isWaiting(deletion) {
                if await send(deletion) { return }
            }
        }
    }

    /// Send the request behind a ``MessageButton/send(label:index:)`` in the background.
    ///
    /// The message then counts as read.
    ///
    /// - Parameters:
    ///   - id: Identifier of a loaded message
    ///   - index: Position given by the button
    public func answer(_ id: String, index: Int) {
        if let request = loaded(id)?.message.request(at: index).flatMap({ URLRequest($0) }) {
            perform(ActionID(message: id, index: index)) { try await request.send() }
        }
        markRead(id)
    }

    /// Answer the question of a loaded message in the background.
    ///
    /// The message then counts as read, but not before the server has the answer.
    public func answer(_ id: String, with answer: Answer) {
        guard let stored = loaded(id) else { return }
        _ = send(answer, to: id, in: stored.topic)
    }

    /// Answer the question of a notification, whose message may not have arrived yet.
    ///
    /// - Returns: Why this failed, if it did
    public func answer(_ payload: PushPayload, with answer: Answer) async -> AnswerError? {
        guard let id = payload.messageID,
            let (server, topic) = configuration.source(payload.topicHash)
        else { return .notSent("Its topic is not in the settings anymore.") }
        return await send(answer, to: id, in: TopicID(server: server.id, name: topic.name)).value
    }

    /// Start to send an answer. The list shows the progress, and ``finish()`` waits for it.
    ///
    /// - Returns: A task that ends with the reason why this failed, if it did
    private func send(_ answer: Answer, to id: String, in topic: TopicID)
        -> Task<AnswerError?, Never>
    {
        let request = Task { await self.answer(id, in: topic, with: answer) }
        perform(ActionID(message: id, index: nil)) {
            if let error = await request.value { throw error }
        }
        return request
    }

    private func answer(_ id: String, in topic: TopicID, with answer: Answer) async
        -> AnswerError?
    {
        guard let server = configuration.server(topic.server) else {
            return .notSent("Its server is not in the settings anymore.")
        }
        do {
            let event = try await server.send(answer, to: id, in: topic.name)
            attempt { try store.apply(answerTo: id, event, from: server.id) }
            remove([Removal(event)])
        } catch {
            if !error.canRetry {
                markRead(id)
            }
            return error
        }
        markRead(id)
        return nil
    }

    /// Start an action, and keep track of its progress.
    private func perform(_ action: ActionID, _ operation: @escaping () async throws -> Void) {
        answers[action] = .sending
        perform { [self] in
            do {
                try await operation()
                answers[action] = .sent
            } catch {
                answers[action] = .failed(error.localizedDescription)
            }
        }
    }

    /// Progress of an action of a message, or `nil` if it was not used.
    ///
    /// - Parameters:
    ///   - id: Identifier of the message
    ///   - index: Position of the action, or `nil` for the question
    public func answerStatus(_ id: String, index: Int? = nil) -> AnswerStatus? {
        answers[ActionID(message: id, index: index)]
    }
}
