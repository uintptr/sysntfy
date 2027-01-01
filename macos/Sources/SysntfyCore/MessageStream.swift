import Foundation
import OSLog

/// What the connection reports to the session.
enum StreamEvent: Equatable, Sendable {
    /// The server is reachable.
    case online
    /// It still is, and everything from before this moment has arrived. Repeated every minute or so.
    case caughtUp
    /// The connection failed; it is retried automatically.
    case offline(String)
    /// A message arrived.
    case message(Message)
    /// A message was deleted, as described by ``StreamLine/deletion(_:)``.
    case deletion(Message)
    /// A message was read, as described by ``StreamLine/reading(_:)``.
    case reading(Message)
}

/// A subscription to the topics of a server.
struct MessageStream: Equatable, Sendable {
    let server: String
    let topics: [String]
    let token: Token?
    /// Delay before the first new attempt. It doubles with every failure.
    var firstRetry = Duration.seconds(2)

    private static let lastRetry = Duration.seconds(60)
    // Servers give a sign of life every 45 seconds by default, so two missed ones mean a dead link.
    private static let session = URLSession.ephemeral(silence: 100)
    private static let logger = Logger(subsystem: "sysntfy", category: "stream")

    init(_ configuration: Configuration) {
        server = configuration.server
        topics = configuration.topics.map(\.name)
        token = configuration.token
    }

    /// The request to the server.
    ///
    /// - Parameter last: Identifier of the last message received, to get only the ones after it.
    ///   Without it, the server sends everything it still has
    func request(after last: String?) throws -> URLRequest {
        let address = "\(server)/\(topics.joined(separator: ","))/json?since=\(last ?? "all")"
        guard let url = URL(string: address) else { throw URLError(.badURL) }
        var request = URLRequest(url: url)
        request.authorize(with: token)
        return request
    }

    /// Receive events until the task that reads them is cancelled.
    ///
    /// - Parameter last: Identifier of the last message received, or `nil` for all of them
    func events(after last: String?) -> AsyncStream<StreamEvent> {
        // Like a Python generator, except that the values come from a task of its own.
        AsyncStream { events in
            let task = Task {
                await run(after: last) { events.yield($0) }
                events.finish()
            }
            events.onTermination = { _ in task.cancel() }
        }
    }

    private func run(after last: String?, report: (StreamEvent) -> Void) async {
        var last = last
        var retry = firstRetry
        while !Task.isCancelled {
            do {
                let (bytes, response) = try await Self.session.bytes(for: request(after: last))
                try ServerError.check(response)
                // The connection works, so a later failure starts over with short delays.
                retry = firstRetry
                report(.online)
                for try await line in bytes.lines {
                    switch Self.parse(line) {
                    case .open: report(.online)
                    case .keepalive: report(.caughtUp)
                    case .message(let message):
                        last = message.id
                        report(.message(message))
                    case .deletion(let deletion):
                        last = deletion.id
                        report(.deletion(deletion))
                    case .reading(let reading):
                        last = reading.id
                        report(.reading(reading))
                    case .other: break
                    }
                }
                throw ServerError.closed
            } catch {
                if Task.isCancelled { return }
                report(.offline(error.localizedDescription))
            }
            // Sleeping only fails when the task is cancelled, and then the loop ends.
            try? await Task.sleep(for: retry)
            retry = min(retry * 2, Self.lastRetry)
        }
    }

    private static func parse(_ line: String) -> StreamLine {
        do {
            return try JSONDecoder().decode(StreamLine.self, from: Data(line.utf8))
        } catch {
            logger.warning("ignoring an unreadable event: \(error.localizedDescription)")
            return .other
        }
    }
}
