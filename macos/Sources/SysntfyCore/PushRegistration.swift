import Foundation
import Observation

/// Which of Apple's two services knows this phone. It depends on how the app was signed.
public enum PushEnvironment: String, Sendable, Encodable {
    /// For apps that Xcode installed.
    case development = "apns-sandbox"
    /// For TestFlight and the App Store.
    case production = "apns"

    /// Find out from the file `embedded.mobileprovision` in the app, which apps from TestFlight and
    /// the App Store do not have.
    public init(provisioningProfile: Data?) {
        // A property list as text, inside of a signature, which is not text.
        let text = String(decoding: provisioningProfile ?? Data(), as: UTF8.self)
        let isDevelopment = text.contains(
            /<key>aps-environment<\/key>\s*<string>development<\/string>/)
        self = isDevelopment ? .development : .production
    }
}

/// Progress of telling the server about this phone.
public enum PushStatus: Equatable, Sendable {
    /// Nothing was sent yet.
    case unknown
    /// The server is being told.
    case registering
    /// The server sends notifications to this phone.
    case registered
    /// That failed, with the reason.
    case failed(String)
}

/// Tells the server which phone wants notifications, and from which topics.
@MainActor
@Observable
public final class PushRegistration {
    /// Progress of the last ``update(_:deviceToken:)``.
    public private(set) var status = PushStatus.unknown

    /// A server that knows this phone.
    private struct Registration: Codable {
        let server: String
        /// Whoever knows this can change or end the registration.
        let id: String
    }

    /// What is remembered between starts of the app.
    private struct State: Codable {
        var current: Registration?
        /// Servers that were used before, and could not be told yet that this is over.
        var old: [Registration] = []
    }

    private struct Request: Encodable {
        struct Topic: Encodable {
            let topic: String
        }

        let id: String?
        let fid: String
        let platform: PushEnvironment
        let version: String
        let delivery = "device"
        let topics: [Topic]
    }

    private struct Response: Decodable {
        struct Topic: Decodable {
            let topic: String
        }

        let id: String
        /// Topics that the user may not read.
        let rejected: [Topic]?
    }

    private struct RejectedTopics: LocalizedError {
        let names: [String]

        var errorDescription: String? {
            "No access to \(names.formatted()): check the token."
        }
    }

    private let file: URL
    private let environment: PushEnvironment
    private let version: String
    private let delay: Duration
    private var task: Task<Void, Never>?
    /// The delay of the last update.
    private var wait: Task<Void, any Error>?
    private static let session = URLSession.ephemeral(silence: 10, total: 10)

    /// - Parameters:
    ///   - directory: Where to remember the registration. It has to exist
    ///   - environment: How the app was signed
    ///   - version: Version of the app
    ///   - delay: How long to wait for more changes. The server only accepts one per minute if there
    ///     are many
    public init(
        directory: URL, environment: PushEnvironment, version: String,
        delay: Duration = .seconds(2)
    ) {
        file = directory.appending(path: "registration.json")
        self.environment = environment
        self.version = version
        self.delay = delay
    }

    /// Whether a server knows this phone, or is about to. That includes old ones that were not
    /// told yet to stop.
    public var isKnown: Bool {
        status != .unknown || state.current != nil || !state.old.isEmpty
    }

    /// Bring the server up to date. This replaces an update that has not started yet.
    ///
    /// One that has started is done first. Otherwise, the server could know this phone without this
    /// app knowing the identifier, and then it could never be told to stop.
    ///
    /// - Parameters:
    ///   - configuration: The server, and its topics
    ///   - deviceToken: The address of this phone, from Apple
    public func update(_ configuration: Configuration, deviceToken: Data) {
        self.wait?.cancel()
        status = .registering
        let (previous, wait) = (task, Task { try await Task.sleep(for: delay) })
        self.wait = wait
        func isLast() -> Bool { self.wait == wait }
        task = Task {
            await previous?.value
            try? await wait.value
            guard isLast() else { return }
            var result = PushStatus.registered
            do {
                try await register(configuration, deviceToken)
            } catch {
                result = .failed(Self.reason(for: error))
            }
            guard isLast() else { return }
            status = result
            await forgetOldServers(while: isLast)
        }
    }

    /// Wait until the last update is done, or has failed.
    public func finish() async {
        await task?.value
    }

    private var state: State {
        (try? Data(contentsOf: file)).flatMap {
            try? JSONDecoder().decode(State.self, from: $0)
        } ?? State()
    }

    private func save(_ state: State) throws {
        try JSONEncoder().encode(state).write(to: file, options: .atomic)
        // Otherwise a second phone that is set up from a backup would take the place of this one.
        var (file, values) = (file, URLResourceValues())
        values.isExcludedFromBackup = true
        try file.setResourceValues(values)
    }

    private func register(_ configuration: Configuration, _ deviceToken: Data) async throws {
        var state = state
        if let current = state.current, current.server != configuration.server {
            state.old.append(current)
            state.current = state.old.first { $0.server == configuration.server }
            state.old.removeAll { $0.server == configuration.server }
            try save(state)
        }
        let request = Request(
            id: state.current?.id, fid: deviceToken.map { String(format: "%02x", $0) }.joined(),
            platform: environment, version: version,
            topics: configuration.topics.filter(\.isEnabled).map { .init(topic: $0.name) })
        let body = try JSONEncoder().encode(request)
        func post() async throws -> Data {
            try await send(
                "POST", to: configuration.server, token: configuration.token, body: body)
        }
        let answer: Data
        do {
            answer = try await post()
        } catch ServerError.status(409) {
            // Something else changed the registration at the same moment.
            answer = try await post()
        }
        let response = try JSONDecoder().decode(Response.self, from: answer)
        state.current = Registration(server: configuration.server, id: response.id)
        // This was not a new server, but another name of the same one, which recognized the phone.
        state.old.removeAll { $0.id == response.id }
        try save(state)
        if let rejected = response.rejected, !rejected.isEmpty {
            throw RejectedTopics(names: rejected.map(\.topic))
        }
    }

    /// Tell servers that are not used anymore to stop sending.
    ///
    /// One that does not answer, or has a problem, stays in the list for the next time.
    private func forgetOldServers(while isLast: () -> Bool) async {
        for old in state.old where isLast() {
            do {
                _ = try await send("DELETE", to: old.server, path: [old.id])
            } catch ServerError.status(404) {
                // It does not send notifications to iPhones anymore, which is just as good.
            } catch {
                continue
            }
            var state = state
            state.old.removeAll { $0.server == old.server }
            try? save(state)
        }
    }

    private func send(
        _ method: String, to server: String, path: [String] = [], token: Token? = nil,
        body: Data? = nil
    ) async throws -> Data {
        guard let address = URL(string: server) else { throw URLError(.badURL) }
        let url = (["v1", "devices"] + path).reduce(address) { $0.appending(component: $1) }
        var request = URLRequest(url: url)
        request.httpMethod = method
        request.httpBody = body
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.authorize(with: token)
        let (data, response) = try await Self.session.data(
            for: request, delegate: PostsAreNotRedirected())
        try ServerError.check(response)
        return data
    }

    private static func reason(for error: any Error) -> String {
        switch error {
        case ServerError.status(404): "This server is not set up to send notifications to iPhones."
        case ServerError.status(429): "Too many changes. Try again in a few minutes."
        default: error.localizedDescription
        }
    }
}
