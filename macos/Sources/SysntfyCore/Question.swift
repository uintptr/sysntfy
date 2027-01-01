import Foundation

// Questions are an addition of our own ntfy server, which describes them in its `SYSNTFY.md`. A
// question is one of the actions of a message. Its answer arrives later, in the event that also
// marks the message as read, and is then kept as another action of the message.

/// Something that a message asks.
public struct Question: Equatable, Sendable {
    /// The answers to choose from.
    public var choices: [String] = []
    /// Whether more than one of them can be picked.
    public var allowsSeveral = false
    /// Whether the answer can be typed. If there are choices, this is for another answer.
    public var allowsText = false
    /// Until when it can be answered, in seconds since 1970, if there is a limit.
    var deadline: Int?

    /// Until when it can be answered, if there is a limit.
    public var end: Date? {
        deadline.map { Date(timeIntervalSince1970: TimeInterval($0)) }
    }

    /// Whether there is still time to answer.
    public func isOpen(at date: Date) -> Bool {
        end.map { date < $0 } ?? true
    }
}

/// What someone answered to a question.
public struct Answer: Equatable, Sendable {
    /// What was picked.
    public var choices: [String]
    /// What was typed.
    public var text: String

    public init(choices: [String] = [], text: String = "") {
        self.choices = choices
        self.text = text
    }

    /// The whole answer as text.
    public var summary: String {
        (choices + (text.isEmpty ? [] : [text])).joined(separator: ", ")
    }
}

extension Message {
    /// The question, if there is one.
    public var question: Question? {
        for case .question(let question) in actions { return question }
        return nil
    }

    /// The answer to the question, if there is one already.
    public var answer: Answer? {
        for case .answer(let answer) in actions { return answer }
        return nil
    }
}

/// Why an answer did not count. The description is a complete explanation for the user. It starts
/// with what matters, because a notification only shows about 40 characters of it.
public enum AnswerError: LocalizedError, Equatable {
    /// There was an answer already. It can be one from here whose confirmation got lost.
    case answered
    /// The time is over, or the message was deleted or updated.
    case closed
    /// The connection broke after the answer was on its way, or something else than an ntfy server
    /// replied, such as the login page of a hotel.
    case unclear
    /// It did not get to the server, with the reason.
    case notSent(String)

    public var errorDescription: String? {
        switch self {
        case .answered: "This question was already answered."
        case .closed: "This question is not open anymore."
        case .unclear: "Your answer may not have arrived. Try again to be sure."
        case .notSent(let reason): "Your answer was not sent. \(reason)"
        }
    }

    /// Whether trying again can still work.
    public var canRetry: Bool {
        switch self {
        case .answered, .closed: false
        case .unclear, .notSent: true
        }
    }

    fileprivate init(_ error: any Error) {
        self =
            switch error {
            case ServerError.status(409): .answered
            case ServerError.status(404), ServerError.status(410): .closed
            // A proxy in front of the server did not get its reply.
            case ServerError.status(502), ServerError.status(504): .unclear
            case URLError.timedOut, URLError.networkConnectionLost: .unclear
            default: .notSent(error.localizedDescription)
            }
    }
}

extension Configuration {
    private struct Body: Encodable {
        let choices: [String]
        let text: String
    }

    /// Answer a question. The server only accepts the first answer.
    ///
    /// - Parameters:
    ///   - answer: The answer
    ///   - id: Identifier of the message with the question
    ///   - topic: The topic of that message
    /// - Returns: The event that everyone else gets about this
    func send(
        _ answer: Answer, to id: String, in topic: String
    ) async throws(AnswerError) -> Message {
        let reply: Data
        do {
            guard let url = URL(string: server) else { throw URLError(.badURL) }
            var request = URLRequest(url: url.appending(components: topic, id, "answer"))
            request.httpMethod = "POST"
            request.httpBody = try JSONEncoder().encode(
                Body(choices: answer.choices, text: answer.text))
            request.authorize(with: token)
            reply = try await request.send(delegate: PostsAreNotRedirected())
        } catch {
            throw AnswerError(error)
        }
        guard case .reading(let event) = try? JSONDecoder().decode(StreamLine.self, from: reply)
        else { throw .unclear }
        return event
    }
}

// The JSON format.

extension Question: Codable {
    private enum CodingKeys: String, CodingKey {
        case choices, deadline
        case allowsSeveral = "multiple"
        case allowsText = "text"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        choices = try fields.decodeIfPresent([String].self, forKey: .choices) ?? choices
        allowsSeveral = try fields.decodeIfPresent(Bool.self, forKey: .allowsSeveral) ?? false
        allowsText = try fields.decodeIfPresent(Bool.self, forKey: .allowsText) ?? false
        deadline = try fields.decodeIfPresent(Int.self, forKey: .deadline)
    }
}

extension Answer: Codable {
    private enum CodingKeys: String, CodingKey {
        case choices
        case text = "value"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        choices = try fields.decodeIfPresent([String].self, forKey: .choices) ?? []
        text = try fields.decodeIfPresent(String.self, forKey: .text) ?? ""
    }
}
