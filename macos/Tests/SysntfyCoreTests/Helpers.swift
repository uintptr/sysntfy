import Foundation
import ImageIO
import Network
import Testing
import UniformTypeIdentifiers
import os

@testable import SysntfyCore

/// A minimal message.
func sample(_ id: String, time: Int = Int(Date.now.timeIntervalSince1970), priority: Int = 3)
    -> Message
{
    Message(id: id, time: time, topic: "cron", text: "body", priority: priority)
}

/// A reply that says yes, without a body.
let accepted = "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"

/// Quiet hours from 18:00 to 9:00, and all day on some days.
func quietHours(from start: Int = 18 * 60, to end: Int = 9 * 60, days: Set<Int> = [1, 7])
    -> QuietHours
{
    QuietHours(isEnabled: true, start: start, end: end, days: days)
}

/// The server of new settings, with something else in it.
func server(_ address: String, topics: String = "cron", token: String = "") throws -> Server {
    var server = Configuration().first
    try server.setAddress(address)
    try server.addTopics(topics)
    server.setToken(token)
    return server
}

func configuration(server address: String, topics: String = "cron", token: String = "") throws
    -> Configuration
{
    var configuration = Configuration()
    configuration.first = try server(address, topics: topics, token: token)
    return configuration
}

extension Configuration {
    /// The first server, which is the only one in most tests.
    var first: Server {
        get { servers[0] }
        set { try! update(newValue) }
    }

    /// Add another server.
    ///
    /// - Returns: Its identifier
    mutating func add(_ address: String, topics: String = "cron", token: String = "") throws
        -> Server.ID
    {
        var server = Server()
        try server.setAddress(address)
        try server.addTopics(topics)
        server.setToken(token)
        try update(server)
        return server.id
    }
}

extension Session {
    /// Process something, as if the first server had sent it.
    func receive(_ event: StreamEvent) {
        receive(event, from: configuration.first.id)
    }
}

// The same for the history.
extension Store {
    private var first: Server.ID { Configuration().first.id }

    func insert(_ message: Message) throws { try insert(message, from: first) }
    func discard(_ message: Message) throws { try discard(message, from: first) }
    func delete(_ message: Message) throws { try delete(Deletion(message, from: first)) }
    func latestID() throws -> String? { try latestID(from: first) }

    func apply(deletion: Message) throws -> Bool { try apply(deletion: deletion, from: first) }
    func apply(reading: Message) throws -> Bool { try apply(reading: reading, from: first) }
    func apply(answerTo id: String, _ event: Message) throws {
        try apply(answerTo: id, event, from: first)
    }
}

/// Run a test with a directory that is deleted afterwards.
func withDirectory<Result>(
    isolation: isolated (any Actor)? = #isolation, _ test: (URL) async throws -> Result
) async throws -> Result {
    let directory = URL.temporaryDirectory.appending(path: "sysntfy-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: directory) }
    return try await test(directory)
}

/// Wait until something that happens in the background is done.
@MainActor
func eventually(_ condition: () -> Bool) async throws {
    while !condition() {
        try await Task.sleep(for: .milliseconds(5))
    }
}

/// A web server on this computer that gives every request the same reply.
final class LocalServer: Sendable {
    enum AfterReply {
        case close
        case stayOpen
    }

    let address: String
    /// The requests, as they were received.
    let requests: AsyncStream<String>
    private let received: AsyncStream<String>.Continuation
    private let listener: NWListener

    /// - Parameters:
    ///   - delay: Seconds between a request and its reply
    ///   - delayed: How the requests with this delay start. Without it, all of them have it
    ///   - failures: How many requests fail before the first reply
    init(
        reply: String, body: Data = Data(), after: AfterReply = .close, delay: TimeInterval = 0,
        delayed: String = "", failures: Int = 0
    ) async throws {
        let failures = OSAllocatedUnfairLock(initialState: failures)
        let listener = try NWListener(using: .tcp, on: .any)
        let (requests, received) = AsyncStream<String>.makeStream()
        listener.newConnectionHandler = { connection in
            connection.start(queue: .global())
            Self.receive(connection, Data()) { request in
                received.yield(request)
                let fails = failures.withLock { left in
                    left -= 1
                    return left >= 0
                }
                if fails { return connection.cancel() }
                let pause = request.starts(with: delayed) ? delay : 0
                DispatchQueue.global().asyncAfter(deadline: .now() + pause) {
                    connection.send(
                        content: Data(reply.utf8) + body, isComplete: after == .close,
                        completion: .contentProcessed { _ in
                            if after == .close { connection.cancel() }
                        })
                }
            }
        }
        let (ready, isReady) = AsyncStream<Void>.makeStream()
        listener.stateUpdateHandler = { state in
            if state == .ready { isReady.finish() }
        }
        listener.start(queue: .global())
        for await _ in ready {}
        self.listener = listener
        self.requests = requests
        self.received = received
        address = "http://127.0.0.1:\(listener.port!.rawValue)"
    }

    deinit {
        listener.cancel()
    }

    /// Accept no more requests.
    ///
    /// - Returns: The ones that the test did not wait for
    func stop() async -> [String] {
        listener.cancel()
        received.finish()
        return await requests.reduce(into: []) { $0.append($1) }
    }

    /// Read until the request is complete: its head, then as much as `Content-Length` says.
    private static func receive(
        _ connection: NWConnection, _ start: Data, done: @escaping @Sendable (String) -> Void
    ) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 65_536) { data, _, _, _ in
            guard let data else { return }
            let all = start + data
            let text = String(decoding: all, as: UTF8.self)
            if let head = text.firstRange(of: "\r\n\r\n") {
                let length = text.firstMatch(of: /(?i)content-length: (\d+)/)
                    .flatMap { Int($0.output.1) }
                if text[head.upperBound...].utf8.count >= length ?? 0 {
                    return done(text)
                }
            }
            receive(connection, all, done: done)
        }
    }
}

extension AsyncSequence {
    /// Wait for a number of elements.
    func first(_ count: Int) async throws -> [Element] {
        var elements: [Element] = []
        for try await element in self.prefix(count) {
            elements.append(element)
        }
        return elements
    }
}

/// A black picture as a PNG file.
func png(_ width: Int, _ height: Int) throws -> Data {
    let context = try #require(
        CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceGray(), bitmapInfo: 0))
    let image = try #require(context.makeImage())
    let data = NSMutableData()
    let file = try #require(
        CGImageDestinationCreateWithData(data, UTType.png.identifier as CFString, 1, nil))
    CGImageDestinationAddImage(file, image, nil)
    try #require(CGImageDestinationFinalize(file))
    return data as Data
}
