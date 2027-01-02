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

/// Progress of telling a server about this phone.
public enum PushStatus: Equatable, Sendable {
    /// Nothing was sent yet.
    case unknown
    /// The server is being told.
    case registering
    /// The server sends notifications to this phone.
    case registered
    /// The server cannot send notifications to iPhones. Only our own version of it can.
    case unsupported
    /// That failed, with the reason.
    case failed(String)

    fileprivate var isFailed: Bool {
        if case .failed = self { true } else { false }
    }
}

/// Tells the servers which phone wants notifications, and from which topics.
@MainActor
@Observable
public final class PushRegistration {
    /// Progress of the last ``update(_:deviceToken:)``, by the identifier of the server.
    private var statuses: [Server.ID: PushStatus] = [:]

    /// A server that knows this phone.
    private struct Registration: Codable {
        /// Its address.
        let server: String
        /// Whoever knows this can change or end the registration.
        let id: String
    }

    /// What is remembered between starts of the app.
    private struct State: Codable {
        /// Also of servers that are not in the settings anymore, and could not be told yet.
        var registrations: [Registration] = []

        init() {}

        /// Files from before there could be several servers have one, and the ones before it.
        init(from decoder: Decoder) throws {
            enum OldKeys: CodingKey {
                case current, old
            }
            let fields = try decoder.container(keyedBy: CodingKeys.self)
            if let all = try fields.decodeIfPresent([Registration].self, forKey: .registrations) {
                registrations = all
                return
            }
            let old = try decoder.container(keyedBy: OldKeys.self)
            let current = try old.decodeIfPresent(Registration.self, forKey: .current)
            registrations = (current.map { [$0] } ?? [])
            registrations += try old.decodeIfPresent([Registration].self, forKey: .old) ?? []
        }
    }

    /// What a server has to know.
    private struct Order: Equatable {
        let address: String
        let token: Token?
        let deviceToken: Data
        /// Names of the topics that are on. Quiet hours only matter on this phone.
        let topics: [String]

        init(_ server: Server, _ deviceToken: Data) {
            address = server.address
            token = server.token
            self.deviceToken = deviceToken
            topics = server.topics.filter(\.isEnabled).map(\.name)
        }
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
    /// What to tell the servers, by their identifier, or `nil` before the first update.
    private var orders: [Server.ID: Order]?
    /// What they know already, or could not use.
    private var done: [Server.ID: Order] = [:]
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

    /// Progress of the last ``update(_:deviceToken:)`` for a server.
    public func status(of server: Server.ID) -> PushStatus {
        statuses[server] ?? .unknown
    }

    /// Bring the servers up to date, unless they are. This replaces an update that has not started
    /// yet, and tries again what failed.
    ///
    /// An update that has started is done first. Otherwise, a server could know this phone without
    /// this app knowing the identifier, and then it could never be told to stop.
    ///
    /// This also asks servers of others, which cannot do anything with the address of this phone:
    /// Apple only accepts notifications for this app from whoever has its key.
    ///
    /// - Parameters:
    ///   - configuration: The servers, and their topics
    ///   - deviceToken: The address of this phone, from Apple
    public func update(_ configuration: Configuration, deviceToken: Data) {
        let known = state.registrations.map(\.server)
        let orders: [Server.ID: Order] = configuration.servers.reduce(into: [:]) { orders, server in
            // A server that knows this phone also has to know that the last topic is gone.
            if !server.topics.isEmpty || statuses[server.id] != nil
                || known.contains(server.address)
            {
                orders[server.id] = Order(server, deviceToken)
            }
        }
        guard orders != self.orders || statuses.values.contains(where: \.isFailed) else { return }
        self.orders = orders
        statuses = orders.reduce(into: [:]) { statuses, order in
            let isDone = done[order.key] == order.value
            statuses[order.key] = isDone ? self.statuses[order.key] : .registering
        }
        self.wait?.cancel()
        let (previous, wait) = (task, Task { try await Task.sleep(for: delay) })
        self.wait = wait
        func isLast() -> Bool { self.wait == wait }
        task = Task {
            await previous?.value
            try? await wait.value
            guard isLast() else { return }
            // All at the same time, so that one that does not answer does not delay the others.
            await withTaskGroup(of: Void.self) { group in
                for (server, order) in orders where done[server] != order {
                    group.addTask { await self.carryOut(order, for: server) }
                }
            }
            let addresses = Set(configuration.servers.map(\.address))
            await forgetServers(except: addresses, while: isLast)
        }
    }

    private func carryOut(_ order: Order, for server: Server.ID) async {
        var result = PushStatus.registered
        do {
            try await register(order)
        } catch ServerError.status(404), ServerError.status(400) {
            // The second one is from servers that only send notifications to Google's service.
            result = .unsupported
        } catch {
            result = .failed(Self.reason(for: error))
        }
        done[server] = result.isFailed ? nil : order
        // Otherwise, there is already something else to tell.
        if orders?[server] == order {
            statuses[server] = result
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

    private func register(_ order: Order) async throws {
        let request = Request(
            id: state.registrations.first { $0.server == order.address }?.id,
            fid: order.deviceToken.map { String(format: "%02x", $0) }.joined(),
            platform: environment, version: version, topics: order.topics.map { .init(topic: $0) })
        let body = try JSONEncoder().encode(request)
        func post() async throws -> Data {
            try await send("POST", to: order.address, token: order.token, body: body)
        }
        let answer: Data
        do {
            answer = try await post()
        } catch ServerError.status(409) {
            // Something else changed the registration at the same moment.
            answer = try await post()
        }
        let response = try JSONDecoder().decode(Response.self, from: answer)
        var state = state
        // If another address has the same identifier, this is another name of the same server, which
        // recognized the phone.
        state.registrations.removeAll { $0.server == order.address || $0.id == response.id }
        state.registrations.append(Registration(server: order.address, id: response.id))
        try save(state)
        if let rejected = response.rejected, !rejected.isEmpty {
            throw RejectedTopics(names: rejected.map(\.topic))
        }
    }

    /// Tell servers that are not used anymore to stop sending.
    ///
    /// One that does not answer, or has a problem, stays in the list for the next time.
    private func forgetServers(
        except addresses: Set<String>, while isLast: () -> Bool
    ) async {
        for old in state.registrations where isLast() && !addresses.contains(old.server) {
            do {
                _ = try await send("DELETE", to: old.server, path: [old.id])
            } catch ServerError.status(404) {
                // It does not send notifications to iPhones anymore, which is just as good.
            } catch {
                continue
            }
            var state = state
            state.registrations.removeAll { $0.server == old.server }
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
        case ServerError.status(429): "Too many changes. Try again in a few minutes."
        default: error.localizedDescription
        }
    }
}
