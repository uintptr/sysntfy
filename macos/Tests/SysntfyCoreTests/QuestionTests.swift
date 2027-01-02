import Foundation
import Testing

@testable import SysntfyCore

/// What the server publishes about a question with the identifier `q`.
private enum Line {
    /// Messages from long ago would be deleted at once.
    static let now = Int(Date.now.timeIntervalSince1970)

    static func question(
        _ fields: String = #""choices":["Yes","No"],"timeout":60,"deadline":\#(now + 60)"#
    ) -> String {
        #"{"id":"q","time":\#(now),"event":"message","topic":"cron","message":"Really?","#
            + #""actions":[{"id":"1","action":"question","label":"","clear":false,\#(fields)}]}"#
    }

    static func answer(_ id: String = "a", _ fields: String = #""choices":["No"]"#) -> String {
        #"{"id":"\#(id)","sequence_id":"q","time":\#(now + 1),"event":"message_clear","topic":"cron","#
            + #""message":"No","actions":[{"id":"2","action":"answer",\#(fields)}]}"#
    }

    static let closing =
        #"{"id":"c","sequence_id":"q","time":\#(now + 60),"event":"message_clear","topic":"cron"}"#
}

private func message(_ line: String) throws -> Message {
    switch try JSONDecoder().decode(StreamLine.self, from: Data(line.utf8)) {
    case .message(let message), .reading(let message): message
    default: throw URLError(.cannotParseResponse)
    }
}

/// A server that gives every answer the same reply.
private func server(_ status: String, _ body: String = "") async throws -> LocalServer {
    try await LocalServer(
        reply: "HTTP/1.1 \(status)\r\nContent-Length: \(body.utf8.count)\r\n\r\n\(body)")
}

/// The notification about the question.
private func push(topic: String, of settings: Configuration) -> PushPayload {
    // Topics are hashed like "<server>/<topic>", and so are notifications.
    let hash = Message(id: topic, time: 0, topic: settings.first.address).notificationID
    return PushPayload(["ntfy": ["topic": hash, "message_id": "q"]])
}

@Suite struct QuestionTests {
    @Test func everyKindOfQuestionIsParsedAndSurvivesStorage() throws {
        let questions = [
            #""choices":["Yes","No"],"deadline":65"#:
                Question(choices: ["Yes", "No"], deadline: 65),
            #""choices":["A","B"],"multiple":true"#:
                Question(choices: ["A", "B"], allowsSeveral: true),
            #""text":true"#: Question(allowsText: true),
        ]
        for (fields, expected) in questions {
            let asked = try message(Line.question(fields))
            #expect(asked.question == expected)
            #expect(asked.buttons.isEmpty)
            let stored = try JSONEncoder().encode(asked)
            #expect(try JSONDecoder().decode(Message.self, from: stored) == asked)
        }
    }

    @Test func questionIsOpenUntilItsDeadline() {
        let (before, end) = (Date(timeIntervalSince1970: 64), Date(timeIntervalSince1970: 65))
        #expect(Question(deadline: 65).end == end)
        #expect(Question(deadline: 65).isOpen(at: before))
        #expect(!Question(deadline: 65).isOpen(at: end))
        #expect(Question().isOpen(at: .distantFuture))
    }

    @Test(arguments: [
        (#""choices":["Red","Blue"],"value":"Pink""#, "Red, Blue, Pink"),
        (#""choices":["Red"]"#, "Red"), (#""value":"Pink""#, "Pink"),
    ])
    func answerIsParsedAndReadable(fields: String, summary: String) throws {
        #expect(try message(Line.answer("a", fields)).answer?.summary == summary)
    }

    /// Three messages with the same sequence. Only the last two ask something.
    private func updates() throws -> [Message] {
        try ["plain", "old", "new"].map { id in
            var update = try message(Line.question())
            (update.id, update.sequenceID) = (id, "q")
            if id == "plain" { update.actions = [] }
            return update
        }
    }

    @Test func onlyTheFirstAnswerToTheLastUpdateIsKept() throws {
        let store = try Store(path: ":memory:")
        for update in try updates() { try store.insert(update) }

        // The reply to this app comes first, and then the same event from the connection.
        try store.apply(answerTo: "new", try message(Line.answer()))
        #expect(try store.latestID() == "new")
        #expect(try store.apply(reading: try message(Line.answer())))
        #expect(try store.apply(reading: try message(Line.answer("b", #""choices":["Yes"]"#))))

        let stored = try store.recent(limit: 10)
        #expect(stored.map(\.message.answer) == [Answer(choices: ["No"]), nil, nil])
        #expect(stored.map(\.isRead) == [true, true, true])
        #expect(stored.first?.message.actions.count == 2)
    }

    /// The app only gets new messages while it is on the screen.
    @Test func answerToAMessageThatIsNotHereDoesNotGoToAnOlderOne() throws {
        let store = try Store(path: ":memory:")
        let updates = try updates()
        try store.insert(updates[0])
        try store.insert(updates[1])

        try store.apply(answerTo: "new", try message(Line.answer()))
        #expect(try store.recent(limit: 10).map(\.message) == [updates[1], updates[0]])
        #expect(try store.unread().count == 0)

        try store.insert(updates[2])
        #expect(try store.apply(reading: try message(Line.answer())))
        #expect(
            try store.recent(limit: 10).map(\.message.answer) == [
                Answer(choices: ["No"]), nil, nil,
            ])
    }

    @Test func replyThatIsSlowerThanAnUpdateLeavesTheUpdateAlone() throws {
        let store = try Store(path: ":memory:")
        for update in try updates() { try store.insert(update) }

        try store.apply(answerTo: "old", try message(Line.answer()))

        let stored = try store.recent(limit: 10)
        #expect(stored.map(\.isRead) == [false, true, true])
        #expect(stored.map(\.message.answer) == [nil, Answer(choices: ["No"]), nil])
    }

    @Test func messageWithoutAQuestionNeverGetsAnAnswer() throws {
        let store = try Store(path: ":memory:")
        let plain = try updates()[0]
        try store.insert(plain)
        try store.apply(answerTo: "plain", try message(Line.answer()))
        #expect(try store.apply(reading: try message(Line.answer())))
        #expect(try store.recent(limit: 1).map(\.message) == [plain])
    }

    @Test func closingAQuestionOnlyMarksItAsRead() throws {
        let store = try Store(path: ":memory:")
        let asked = try message(Line.question())
        try store.insert(asked)
        #expect(try store.apply(reading: try message(Line.closing)))
        #expect(try store.recent(limit: 1).map(\.message) == [asked])
        #expect(try store.unread().count == 0)
    }

    @MainActor @Test(.timeLimit(.minutes(1)))
    func answerIsSentAndShown() async throws {
        try await withDirectory { directory in
            let server = try await server("200 OK", Line.answer())
            let session = try Session(directory: directory, isPaused: true)
            try session.save(configuration(server: server.address, token: "tk_1"))
            session.loadHistory()
            let question = try message(Line.question())
            session.receive(.message(question))
            var removals: [Removal] = []
            session.onRemoval = {
                // iOS needs a moment for this, and must not stop the app before it is done.
                try? await Task.sleep(for: .milliseconds(100))
                removals += $0
            }

            session.answer("q", with: Answer(choices: ["No"]))
            #expect(session.answerStatus("q") == .sending)
            #expect(session.unread.count == 1)
            await session.finish()

            #expect(session.answerStatus("q") == .sent)
            #expect(session.messages.first?.message.answer == Answer(choices: ["No"]))
            #expect(session.unread.count == 0)
            #expect(removals.contains { $0.notificationID == question.notificationID })
            let request = try await server.requests.first(1)[0]
            #expect(request.hasPrefix("POST /cron/q/answer "))
            #expect(request.contains("Authorization: Bearer tk_1"))
            let body = try #require(request.components(separatedBy: "\r\n\r\n").last)
            #expect(
                try JSONSerialization.jsonObject(with: Data(body.utf8)) as? NSDictionary
                    == ["choices": ["No"], "text": ""])
        }
    }

    /// The app gets its messages only once it is on the screen.
    @MainActor @Test(.timeLimit(.minutes(1)))
    func notificationCanBeAnsweredBeforeItsMessageArrives() async throws {
        try await withDirectory { directory in
            let server = try await server("200 OK", Line.answer())
            let session = try Session(directory: directory, isPaused: true)
            let settings = try configuration(server: server.address)
            try session.save(settings)
            session.loadHistory()
            let payload = push(topic: "cron", of: settings)

            #expect(await session.answer(payload, with: Answer(text: "Later")) == nil)
            await session.finish()
            #expect(session.answerStatus("q") == .sent)

            session.receive(.message(try message(Line.question())))
            #expect(session.unread.count == 0)
            session.receive(.reading(try message(Line.answer())))
            #expect(session.messages.first?.message.answer == Answer(choices: ["No"]))

            let other = push(topic: "other", of: settings)
            #expect(
                await session.answer(other, with: Answer(text: "Later"))
                    == .notSent("Its topic is not in the settings anymore."))
        }
    }

    /// The user can answer a notification while the app is open, and leave it at once.
    @MainActor @Test(.timeLimit(.minutes(1)))
    func answerFromANotificationIsWaitedForAndShownInTheList() async throws {
        try await withDirectory { directory in
            let server = try await LocalServer(
                reply: "HTTP/1.1 503 Busy\r\nContent-Length: 0\r\n\r\n", delay: 0.1)
            let session = try Session(directory: directory, isPaused: true)
            let settings = try configuration(server: server.address)
            try session.save(settings)
            let answer = Task {
                await session.answer(push(topic: "cron", of: settings), with: Answer(text: "Hi"))
            }
            try await eventually { session.answerStatus("q") == .sending }

            await session.finish()

            let error = AnswerError.notSent("The server answered with error 503.")
            #expect(session.answerStatus("q") == .failed(error.localizedDescription))
            #expect(await answer.value == error)
        }
    }

    /// The answer may have arrived, so "not sent" would be wrong.
    @MainActor @Test(.timeLimit(.minutes(1)))
    func brokenConnectionIsNotReportedAsNotSent() async throws {
        try await withDirectory { directory in
            let server = try await LocalServer(reply: "", failures: 10)
            let session = try Session(directory: directory, isPaused: true)
            let settings = try configuration(server: server.address)
            try session.save(settings)
            let error = await session.answer(
                push(topic: "cron", of: settings), with: Answer(text: "Hi"))
            #expect(error == .unclear)
            #expect(error?.canRetry == true)
        }
    }

    @MainActor
    @Test(
        .timeLimit(.minutes(1)),
        arguments: [
            ("409 Conflict", AnswerError.answered, 0),
            ("410 Gone", .closed, 0),
            ("404 Not Found", .closed, 0),
            ("403 Forbidden", .notSent("Access denied: check the token."), 1),
            ("502 Bad Gateway", .unclear, 1),
            // Something else that replies to everything.
            ("200 OK", .unclear, 1),
            (
                "301 Moved Permanently\r\nLocation: /elsewhere",
                .notSent("The server has another address now. Enter that one in the settings."), 1
            ),
        ])
    func refusedAnswerIsExplainedAndTheQuestionStaysUnreadIfItIsOpen(
        status: String, error: AnswerError, unread: Int
    ) async throws {
        try await withDirectory { directory in
            let server = try await server(status)
            let session = try Session(directory: directory, isPaused: true)
            try session.save(configuration(server: server.address))
            session.loadHistory()
            session.receive(.message(try message(Line.question())))

            session.answer("q", with: Answer(choices: ["No"]))
            await session.finish()

            #expect(session.answerStatus("q") == .failed(error.localizedDescription))
            #expect(session.unread.count == unread)
        }
    }
}
