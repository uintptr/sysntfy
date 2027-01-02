import Foundation

/// Why a server did not do what it was asked.
enum ServerError: LocalizedError {
    case denied
    case status(Int)
    case redirected
    case closed

    var errorDescription: String? {
        switch self {
        case .denied: "Access denied: check the token."
        case .status(let code): "The server answered with error \(code)."
        case .redirected:
            "The server has another address now. Enter that one in the settings."
        case .closed: "The server closed the connection."
        }
    }

    /// Whether the same request can work later, because it did not fail for what it asks for.
    static func isTemporary(_ error: any Error) -> Bool {
        switch error {
        case status(let code): code == 408 || code == 429 || code >= 500
        case denied, redirected: false
        // The server cannot be reached.
        default: true
        }
    }

    /// Throw an error unless the response reports success.
    static func check(_ response: URLResponse) throws {
        guard let response = response as? HTTPURLResponse else { return }
        switch response.statusCode {
        case 200..<300: return
        case 300..<400: throw redirected
        case 401, 403: throw denied
        case let code: throw status(code)
        }
    }
}

/// Does not follow a redirect of a POST. It would become a GET, as in a browser, and get an answer
/// that is about something else.
final class PostsAreNotRedirected: NSObject, URLSessionTaskDelegate {
    func urlSession(
        _ session: URLSession, task: URLSessionTask,
        willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest
    ) async -> URLRequest? {
        task.originalRequest?.httpMethod == "POST" ? nil : request
    }
}

extension URLSession {
    /// A session that keeps nothing on disk.
    ///
    /// - Parameters:
    ///   - silence: Seconds without any data after which the connection counts as dead
    ///   - total: Seconds that a whole request may take, if limited
    static func ephemeral(silence: TimeInterval, total: TimeInterval? = nil) -> URLSession {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.timeoutIntervalForRequest = silence
        if let total {
            configuration.timeoutIntervalForResource = total
        }
        return URLSession(configuration: configuration)
    }
}

extension URLRequest {
    /// Identify the user, if there is a token.
    mutating func authorize(with token: Token?) {
        if let token {
            setValue("Bearer \(token.secret)", forHTTPHeaderField: "Authorization")
        }
    }

    /// The request behind an answer button, or `nil` if its address is unusable.
    init?(_ action: HTTPAction) {
        guard let url = webURL(action.url) else { return nil }
        self.init(url: url)
        httpMethod = action.method
        for (name, value) in action.headers {
            setValue(value, forHTTPHeaderField: name)
        }
        // Methods such as GET must not have a body, not even an empty one.
        if !action.body.isEmpty {
            httpBody = Data(action.body.utf8)
        }
    }

    /// Asks the server to remove a message from all other devices.
    ///
    /// The server only passes the request on: its own copy stays until it expires.
    init?(_ deletion: Deletion, to server: Server) {
        guard let url = URL(string: server.address) else { return nil }
        self.init(url: url.appending(components: deletion.topic, deletion.sequence))
        httpMethod = "DELETE"
        authorize(with: server.token)
    }

    private static let session = URLSession.ephemeral(silence: 20, total: 20)

    /// Send the request, and throw an error unless the server accepts it.
    ///
    /// - Parameter delegate: Can decide what to do with redirects, which are followed otherwise
    @discardableResult
    func send(delegate: (any URLSessionTaskDelegate)? = nil) async throws -> Data {
        let (data, response) = try await Self.session.data(for: self, delegate: delegate)
        try ServerError.check(response)
        return data
    }
}
