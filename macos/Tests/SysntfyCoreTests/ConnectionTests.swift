import Foundation
import Testing

@testable import SysntfyCore

private let message = #"{"id":"m1","time":5,"event":"message","topic":"cron"}"#
private let deletion =
    #"{"id":"d1","sequence_id":"m1","time":5,"event":"message_delete","topic":"cron"}"#
private let accepted = "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"

private func stream(_ server: String) throws -> MessageStream {
    var stream = MessageStream(
        try configuration(server: server, topics: "cron builds", token: "tk_test"))
    stream.firstRetry = .milliseconds(10)
    return stream
}

@Suite(.timeLimit(.minutes(1))) struct MessageStreamTests {
    @Test func addressListsTopicsAndResumePoint() throws {
        let stream = try stream("https://ntfy.example")

        let all = try stream.request(after: nil).url?.absoluteString
        #expect(all == "https://ntfy.example/cron,builds/json?since=all")
        #expect(try stream.request(after: "m1").url?.query() == "since=m1")
    }

    @Test func connectionIsAuthenticatedAndResumesAfterItIsLost() async throws {
        let server = try await LocalServer(
            reply: "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n"
                + "not json\n\(message)\n\(deletion)\n")

        let events = try await stream(server.address).events(after: nil).first(5)
        let requests = try await server.requests.first(2)

        let received = [
            StreamEvent.message(Message(id: "m1", time: 5, topic: "cron")),
            .deletion(Message(id: "d1", sequenceID: "m1", time: 5, topic: "cron")),
        ]
        let reconnected = [StreamEvent.offline("The server closed the connection."), .online]
        #expect(events == [.online] + received + reconnected)
        #expect(requests[0].hasPrefix("GET /cron,builds/json?since=all "))
        #expect(requests[0].lowercased().contains("authorization: bearer tk_test"))
        #expect(requests[1].hasPrefix("GET /cron,builds/json?since=d1 "))
    }

    /// A message must not wait until more data arrives, or until the connection ends.
    @Test func messagesArriveWhileTheConnectionStaysOpen() async throws {
        let server = try await LocalServer(
            reply: "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\n\r\n\(message)\n",
            after: .stayOpen)

        let events = try await stream(server.address).events(after: nil).first(2)

        #expect(events.last == .message(Message(id: "m1", time: 5, topic: "cron")))
    }

    @Test func refusedTokenIsExplained() async throws {
        let server = try await LocalServer(
            reply: "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")

        let events = try await stream(server.address).events(after: nil).first(1)

        #expect(events == [.offline("Access denied: check the token.")])
    }
}

@Suite(.timeLimit(.minutes(1))) struct RequestTests {
    private func exchange(method: String, body: String) async throws -> String {
        let server = try await LocalServer(reply: accepted)
        let action = HTTPAction(
            label: "Yes", url: "\(server.address)/cron_answer", method: method,
            headers: ["X-Test": "1"], body: body)

        try await #require(URLRequest(action)).send()

        return try await server.requests.first(1)[0]
    }

    @Test func answerIsPostedWithItsHeaders() async throws {
        let request = try await exchange(method: "POST", body: "yes:abcd")

        #expect(request.hasPrefix("POST /cron_answer "))
        #expect(request.lowercased().contains("x-test: 1"))
        #expect(request.hasSuffix("yes:abcd"))
    }

    @Test func requestCanBeWithoutBody() async throws {
        #expect(try await exchange(method: "GET", body: "").hasPrefix("GET /cron_answer "))
    }

    @Test func deletionUsesTheTokenAndTheSharedIdentifierOfUpdates() async throws {
        let server = try await LocalServer(reply: accepted)
        let configuration = try configuration(server: server.address, token: "tk_test")
        var update = sample("m2")
        update.sequenceID = "backup"

        for message in [sample("m1"), update] {
            try await #require(URLRequest(deleting: message, using: configuration)).send()
        }

        let requests = try await server.requests.first(2)
        #expect(requests[0].hasPrefix("DELETE /cron/m1 "))
        #expect(requests[0].lowercased().contains("authorization: bearer tk_test"))
        #expect(requests[1].hasPrefix("DELETE /cron/backup "))
    }

    @Test func errorsOfTheServerAreReported() async throws {
        let server = try await LocalServer(
            reply: "HTTP/1.1 500 Oops\r\nContent-Length: 0\r\n\r\n")
        let request = try #require(URLRequest(HTTPAction(label: "Yes", url: server.address)))

        await #expect(throws: ServerError.self) { try await request.send() }
    }
}
